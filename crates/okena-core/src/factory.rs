//! The software factory's wire types: spec owners, spec revisions, and what
//! clients ask the daemon about them. Lines are in [`crate::lines`].
//!
//! A **spec owner** is the one long-lived session that answers for an
//! OpenSpec change and may edit it. A **revision** is a numbered change of
//! the spec a person agreed to; okena, not a model, brings it to every part
//! it affects and keeps track of who confirmed.
//! See `docs/sprints/sprint-2026-12-25-software-factory.md`.

use crate::lines::{LineBook, LineEdit};
use serde::{Deserialize, Serialize};

/// One spec's owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecOwner {
    /// The spec origin, by Library key (`spec:store:plans`).
    pub root: String,
    pub change: String,
    /// Its session (daemon project id). It may be closed: the next open
    /// starts another.
    pub session: String,
}

/// What a revision asks of one part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartEffect {
    /// A worker is on it: tell it, and hold its merge until it confirms.
    Steer,
    /// Not started: rewrite the ticket.
    Rebrief,
    /// Merged: file a new part.
    FollowUp,
    /// No longer needed: a person says yes, then it is stopped and cancelled.
    Drop,
}

/// How far a revision got with one part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartDelivery {
    /// Nothing was sent.
    #[default]
    Waiting,
    /// The send was saved as begun. A restart here does not send again; the
    /// part is raised to the person when it does not move on.
    Sending,
    /// Sent; the worker has not confirmed.
    Sent,
    /// Confirmed, or done when there is nobody to confirm (a rewritten
    /// ticket, a filed follow-up, a dropped part).
    Confirmed,
    /// The worker objects; the builder and the person see why.
    Objected,
    /// A person has to act: a drop to say yes to, a worker that stayed
    /// silent, a send that failed.
    NeedsYou,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionPart {
    /// The ticket, by key.
    pub ticket: String,
    pub effect: PartEffect,
    /// What to do differently, for the worker or the ticket.
    pub instruction: String,
    #[serde(default)]
    pub delivery: PartDelivery,
    /// Why it objected or needs a person, or the follow-up's key.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Times the worker was reminded.
    #[serde(default)]
    pub nudges: u32,
    /// Unix seconds of the last send or reminder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<i64>,
    /// The head commit of the worker's pull request when it was told. `None`:
    /// it had none, or it could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told_head: Option<String>,
    /// Unix seconds the worker confirmed at, while the push it confirmed is
    /// still awaited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acked_at: Option<i64>,
    /// Unix seconds a person last had it sent again. Only a worker started
    /// after that has it in its brief.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resent_at: Option<i64>,
    /// The ticket's text carries the revision's section.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rewritten: bool,
}

impl RevisionPart {
    pub fn new(
        ticket: impl Into<String>,
        effect: PartEffect,
        instruction: impl Into<String>,
    ) -> Self {
        Self {
            ticket: ticket.into(),
            effect,
            instruction: instruction.into(),
            delivery: PartDelivery::Waiting,
            note: String::new(),
            nudges: 0,
            sent_at: None,
            told_head: None,
            acked_at: None,
            resent_at: None,
            rewritten: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevisionStatus {
    /// The owner wrote it; the person has not agreed. No agent hears of it.
    #[default]
    Proposed,
    /// Agreed: being delivered, or delivered.
    Agreed,
    Rejected,
    /// Agreed, then taken back. Workers it reached were told.
    Withdrawn,
    #[serde(other)]
    Unknown,
}

/// One line of what changed in the spec.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecDiffLine {
    /// Added, else removed.
    pub added: bool,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    /// `<change>/<number>`.
    pub id: String,
    pub root: String,
    pub change: String,
    /// The first one a change gets is 2: 1 is the spec as first agreed.
    pub number: u32,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diff: Vec<SpecDiffLine>,
    /// The spec commit it is in, when committed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default)]
    pub status: RevisionStatus,
    #[serde(default)]
    pub parts: Vec<RevisionPart>,
    /// Unix seconds.
    pub proposed_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<i64>,
}

impl Revision {
    /// Parts that are through, and all of them.
    pub fn progress(&self) -> (usize, usize) {
        (
            self.parts
                .iter()
                .filter(|p| p.delivery == PartDelivery::Confirmed)
                .count(),
            self.parts.len(),
        )
    }

    /// Agreed, with a part that is not through.
    pub fn outstanding(&self) -> bool {
        let (done, all) = self.progress();
        self.status == RevisionStatus::Agreed && done < all
    }

    /// Whether it waits on a person.
    pub fn needs_you(&self) -> bool {
        self.status == RevisionStatus::Proposed
            || (self.status == RevisionStatus::Agreed
                && self
                    .parts
                    .iter()
                    .any(|p| matches!(p.delivery, PartDelivery::NeedsYou | PartDelivery::Objected)))
    }

    /// Whether `ticket`'s pull request may not merge because of it: every
    /// part that is not through holds it, whatever it asks. `worked_on`: an
    /// agent is on the ticket. Without one, a ticket still to be rewritten or
    /// followed up has no pull request to hold.
    pub fn holds_merge(&self, ticket: &str, worked_on: bool) -> bool {
        self.status == RevisionStatus::Agreed
            && self.parts.iter().any(|p| {
                let nobody_to_hold = !worked_on
                    && p.delivery == PartDelivery::Waiting
                    && matches!(p.effect, PartEffect::Rebrief | PartEffect::FollowUp);
                p.delivery != PartDelivery::Confirmed
                    && !nobody_to_hold
                    && p.ticket.eq_ignore_ascii_case(ticket)
            })
    }
}

/// What a daemon keeps for the factory, and answers `FactoryCall::Get` with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FactoryState {
    pub book: LineBook,
    pub owners: Vec<SpecOwner>,
    /// Oldest first.
    pub revisions: Vec<Revision>,
    /// What agents on the same work told each other, oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<TeamNote>,
}

/// Something an agent shared with the others on its work: a spec, else a
/// Linear project or a ticket.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TeamNote {
    /// The work, as `okena_state::spec_index` names it (`change:add-login`).
    pub work: String,
    /// Who shared it: its session, and its name then.
    pub session: String,
    pub name: String,
    pub text: String,
    /// The sessions it was sent to; empty when it is only kept to read.
    pub to: Vec<String>,
    /// Unix seconds.
    pub at: i64,
}

/// The most notes kept of one piece of work, and in all.
pub const NOTES_OF_WORK: usize = 40;
pub const NOTES_KEPT: usize = 400;
/// The longest a note may be, in characters.
pub const NOTE_MAX: usize = 2000;

impl FactoryState {
    pub fn owner(&self, change: &str) -> Option<&SpecOwner> {
        self.owners.iter().find(|o| o.change == change)
    }

    /// The owner of `change` in the spec origin `root`: two origins may each
    /// hold a change of one name. The only owner a change has is its owner
    /// under whatever root it was recorded.
    pub fn owner_in(&self, root: &str, change: &str) -> Option<&SpecOwner> {
        let mut of = self.owners.iter().filter(|o| o.change == change);
        match of.clone().find(|o| o.root == root) {
            Some(owner) => Some(owner),
            None => of.next().filter(|_| of.next().is_none()),
        }
    }

    /// The notes on `work`, newest first.
    pub fn notes_of<'a>(&'a self, work: &'a str) -> impl Iterator<Item = &'a TeamNote> {
        self.notes.iter().rev().filter(move |n| n.work == work)
    }

    /// Keep `note`, letting go of the oldest past the limits.
    pub fn add_note(&mut self, note: TeamNote) {
        let work = note.work.clone();
        self.notes.push(note);
        let drop = |notes: &mut Vec<TeamNote>, of: Option<&str>| {
            if let Some(at) = notes.iter().position(|n| of.is_none_or(|w| n.work == w)) {
                notes.remove(at);
            }
        };
        if self.notes_of(&work).count() > NOTES_OF_WORK {
            drop(&mut self.notes, Some(&work));
        }
        if self.notes.len() > NOTES_KEPT {
            drop(&mut self.notes, None);
        }
    }

    /// A change's revisions, newest first.
    pub fn revisions_of<'a>(&'a self, change: &'a str) -> impl Iterator<Item = &'a Revision> {
        self.revisions
            .iter()
            .rev()
            .filter(move |r| r.change == change)
    }

    /// The spec's number now: the newest agreed revision, else 1.
    pub fn revision_number(&self, change: &str) -> u32 {
        self.revisions_of(change)
            .filter(|r| r.status == RevisionStatus::Agreed)
            .map(|r| r.number)
            .max()
            .unwrap_or(1)
    }
}

/// Which work a builder is opened for. Either the change or the project is
/// named, or both.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct BuilderAsk {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<String>,
    /// The spec origin the change is in, by Library key, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<BuildProject>,
    /// The repository to build in, a project on the daemon. Else the one the
    /// agents on the work are in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// An open session to make the builder, in place of any other.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

/// The Linear project tickets are in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildProject {
    pub provider: String,
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// What a person asks (`ActionRequest::Factory`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum FactoryCall {
    /// Replies [`FactoryState`].
    Get,
    /// Replies the new [`LineBook`]. Lines live on the desktop's own daemon.
    EditLines { edit: LineEdit },
    /// Open the spec's owner, or start one, and send it `message` when there
    /// is one. Replies `{project_id, started}`.
    OwnerOpen {
        root: String,
        change: String,
        #[serde(default)]
        message: Option<String>,
    },
    /// Open the builder of a spec or a Linear project, or start one: the
    /// orchestrator that gets it built. Replies `{project_id, started}`, with
    /// `note` when its tickets could not be read.
    BuilderOpen { ask: BuilderAsk },
    /// Agree to a proposed revision or reject it. Replies the [`Revision`].
    RevisionDecide { id: String, agree: bool },
    /// Answer for a part that needs a person: for a drop, yes stops and
    /// cancels it and no keeps it; for a silent or failed worker, yes sends
    /// it again and no takes it as confirmed. Replies the [`Revision`].
    RevisionPartAnswer {
        id: String,
        ticket: String,
        yes: bool,
    },
    /// Take an agreed revision back: workers it reached are told, and their
    /// merges are let go. Replies the [`Revision`].
    RevisionWithdraw { id: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn revision(parts: Vec<RevisionPart>) -> Revision {
        Revision {
            id: "c/2".into(),
            root: "r".into(),
            change: "c".into(),
            number: 2,
            summary: "s".into(),
            diff: vec![],
            commit: None,
            status: RevisionStatus::Agreed,
            parts,
            proposed_at: 0,
            decided_at: None,
        }
    }

    fn part(ticket: &str, effect: PartEffect, delivery: PartDelivery) -> RevisionPart {
        RevisionPart {
            delivery,
            ..RevisionPart::new(ticket, effect, "")
        }
    }

    #[test]
    fn a_part_that_is_not_through_holds_its_merge_whatever_it_asks() {
        let mut r = revision(vec![
            part("A-1", PartEffect::Steer, PartDelivery::Sent),
            part("A-2", PartEffect::Steer, PartDelivery::Confirmed),
            part("A-3", PartEffect::Rebrief, PartDelivery::Waiting),
        ]);
        assert!(r.holds_merge("a-1", true));
        assert!(!r.holds_merge("A-2", true) && !r.holds_merge("A-4", true));
        // Nobody works on it: there is nothing to hold.
        assert!(!r.holds_merge("A-3", false) && r.holds_merge("A-3", true));
        assert_eq!(r.progress(), (1, 3));
        assert!(r.outstanding() && !r.needs_you());
        r.status = RevisionStatus::Proposed;
        assert!(!r.holds_merge("A-1", true) && r.needs_you());

        // A worker briefed with it that objects, and a drop nobody answered.
        let r = revision(vec![
            part("A-1", PartEffect::Rebrief, PartDelivery::Objected),
            part("A-2", PartEffect::Drop, PartDelivery::NeedsYou),
        ]);
        assert!(r.holds_merge("A-1", true) && r.holds_merge("A-2", true));
    }

    #[test]
    fn an_owner_is_found_by_its_origin_first() {
        let owner = |root: &str, change: &str| SpecOwner {
            root: root.into(),
            change: change.into(),
            session: format!("{root}-{change}"),
        };
        let mut s = FactoryState {
            owners: vec![owner("a", "c"), owner("b", "c"), owner("a", "d")],
            ..Default::default()
        };
        assert_eq!(s.owner_in("b", "c").unwrap().session, "b-c");
        assert!(s.owner_in("x", "c").is_none(), "either could be meant");
        assert_eq!(s.owner_in("x", "d").unwrap().session, "a-d");
        s.owners.clear();
        assert!(s.owner_in("a", "c").is_none());
    }

    #[test]
    fn a_part_from_before_the_push_check_still_loads() {
        let old = serde_json::json!({ "ticket": "A-1", "effect": "steer", "instruction": "x" });
        let p: RevisionPart = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(p, RevisionPart::new("A-1", PartEffect::Steer, "x"));
        let back = serde_json::to_value(&p).unwrap();
        for new in ["told_head", "acked_at", "resent_at", "rewritten"] {
            assert!(back.get(new).is_none(), "{new} is written only when set");
        }
    }

    #[test]
    fn a_change_starts_at_one_and_counts_agreed_revisions() {
        let mut s = FactoryState::default();
        assert_eq!(s.revision_number("c"), 1);
        s.revisions.push(revision(vec![]));
        assert_eq!(s.revision_number("c"), 2);
        s.revisions[0].status = RevisionStatus::Rejected;
        assert_eq!(s.revision_number("c"), 1);
    }
}
