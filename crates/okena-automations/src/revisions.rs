//! What happens next to each part of a spec revision, from facts alone: the
//! run's tickets, what each worker is doing and the time. Pure: the daemon's
//! supervisor loop looks these up, calls [`next`] and carries out the
//! [`Step`]. Types are `okena_core::factory`.
//!
//! See `docs/reference/automations.md#revisions`.

use okena_core::factory::{
    PartDelivery, PartEffect, Revision, RevisionPart, RevisionStatus, SpecDiffLine,
};
use okena_core::project_run::{
    CloseState, ProjectRun, QaPhase, RevisionHold, RunStatus, RunTicket, TicketPhase, TicketRole,
};
use serde::Deserialize;

/// Seconds a told worker may sit idle without answering before a reminder.
pub const ANSWER_SECS: i64 = 10 * 60;
/// Reminders before a person is asked.
pub const MAX_NUDGES: u32 = 2;
/// Revisions kept per change, newest first.
pub const KEPT_PER_CHANGE: usize = 50;

/// What a drop asks the person.
pub const ASK_DROP: &str = "stop its agent and cancel the ticket?";
/// A send okena was restarted in the middle of.
pub const MAYBE_LOST: &str = "okena restarted while sending this: it may not have been delivered";
/// A worker that answered nothing, not even reminders. One started by an
/// older okena keeps the tools it started with.
pub const SILENT: &str = "its agent has not answered after two reminders; if it says it has no \
                          okena_ack_revision tool, restart its agent, then send it again";
/// What a part says while its worker is on a question of its own.
pub const ASKING: &str = "its agent asks you something: it is told once you answered";
/// The same, once it confirmed and its work is not pushed.
pub const NOT_PUSHED: &str = "it confirmed; its merge waits for the push";

/// The agent on a ticket.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Worker {
    /// No session, or a closed one.
    #[default]
    Gone,
    /// The session is open, its agent is not running.
    Stopped,
    /// It asks the person something: what is typed at it could answer that.
    Asking,
    /// Working.
    Busy,
    /// At its prompt, its turn over.
    Idle,
}

/// What is known of a part's ticket now.
#[derive(Clone, Copy, Debug, Default)]
pub struct PartView<'a> {
    /// The ticket in the change's run; `None` when there is no run.
    pub ticket: Option<&'a RunTicket>,
    pub worker: Worker,
    /// The worker's loop reached its goal. A run nobody follows any more (a
    /// stopped one) does not say so on the ticket.
    pub merged: bool,
    /// Its pull request has another head than when it was told. Looked up
    /// only for a part that waits for it.
    pub pushed: bool,
}

/// Where a ticket is, as far as a revision cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Working,
    NotStarted,
    /// Another machine or a session started by hand has it.
    Elsewhere,
    /// Its work is in: a change of it is a new part.
    Finished,
    /// Skipped, cancelled or dropped: nobody wants it changed.
    LeftOut,
    /// No run and no session say anything about it.
    Unknown,
}

impl PartView<'_> {
    pub fn place(&self) -> Place {
        let Some(t) = self.ticket else {
            return match (self.merged, self.worker) {
                (true, _) => Place::Finished,
                (false, Worker::Gone) => Place::Unknown,
                (false, _) => Place::Working,
            };
        };
        // QA's ticket is never built or merged: it is tested by its text.
        if t.role == TicketRole::Verify {
            return Place::NotStarted;
        }
        match t.phase {
            TicketPhase::Done => Place::Finished,
            TicketPhase::Skipped => Place::LeftOut,
            TicketPhase::External => Place::Elsewhere,
            p if p.is_working() && self.merged => Place::Finished,
            p if p.is_working() && self.worker != Worker::Gone => Place::Working,
            _ => Place::NotStarted,
        }
    }

    /// The effect a revision has on this ticket now. A drop stays a drop.
    pub fn effect(&self, asked: PartEffect) -> PartEffect {
        match (asked, self.place()) {
            (PartEffect::Drop, _) => PartEffect::Drop,
            (_, Place::Working) => PartEffect::Steer,
            (_, Place::NotStarted | Place::Elsewhere) => PartEffect::Rebrief,
            (_, Place::Finished) => PartEffect::FollowUp,
            (asked, Place::LeftOut | Place::Unknown) => asked,
        }
    }
}

/// What the daemon does about one part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Tell the worker.
    Steer,
    /// Rewrite the ticket.
    Rebrief,
    /// File the new part.
    FollowUp,
    /// Remind the worker.
    Nudge,
    /// The ticket moved on: the same change, brought another way.
    Become(PartEffect),
    /// Not yet, and what for.
    Wait(&'static str),
    /// Through, with a note for the person.
    Confirm(&'static str),
    /// A person has to act, and why.
    NeedsYou(&'static str),
}

/// Decide `part`'s next step. `decided_at` is when the revision was agreed.
pub fn next(part: &RevisionPart, view: PartView<'_>, decided_at: i64, now: i64) -> Step {
    if part.delivery == PartDelivery::Confirmed {
        return Step::Nothing;
    }
    // Never a new ticket under one that nobody wants any more. A drop still
    // cancels it, and that is the person's to say.
    if part.effect != PartEffect::Drop && view.place() == Place::LeftOut {
        return Step::Confirm("its ticket was left out");
    }
    // A worker started after the agreement has the revision in its brief,
    // whatever became of telling the one before it. Not when it objected, or
    // when a person had it told again since.
    if part.effect == PartEffect::Steer
        && part.delivery != PartDelivery::Objected
        && view.place() == Place::Working
        && briefed(view, part.resent_at.unwrap_or(decided_at))
    {
        return Step::Confirm("its new agent was started with it");
    }
    // Also when it was given up on: the push it confirmed came late.
    if part.acked_at.is_some()
        && view.pushed
        && matches!(part.delivery, PartDelivery::Sent | PartDelivery::NeedsYou)
    {
        return Step::Confirm("its work for it is pushed");
    }
    match part.delivery {
        PartDelivery::Waiting => {
            let effect = view.effect(part.effect);
            if effect != part.effect {
                return Step::Become(effect);
            }
            match effect {
                PartEffect::Steer if view.worker == Worker::Gone => {
                    Step::NeedsYou("no agent is on it")
                }
                PartEffect::Steer if view.worker == Worker::Asking => Step::Wait(ASKING),
                PartEffect::Steer => Step::Steer,
                PartEffect::Rebrief => Step::Rebrief,
                PartEffect::FollowUp => Step::FollowUp,
                PartEffect::Drop => Step::NeedsYou(ASK_DROP),
            }
        }
        // Sends are saved as begun and finished within one step, so one found
        // here was cut off.
        PartDelivery::Sending => Step::NeedsYou(MAYBE_LOST),
        PartDelivery::Sent => {
            match view.effect(part.effect) {
                PartEffect::Steer => {}
                other => return Step::Become(other),
            }
            let since = part.sent_at.max(part.acked_at).unwrap_or(decided_at);
            if now - since < ANSWER_SECS {
                return Step::Nothing;
            }
            match view.worker {
                Worker::Gone | Worker::Stopped if part.acked_at.is_some() => {
                    Step::NeedsYou("its agent stopped before it pushed what it confirmed")
                }
                Worker::Gone => Step::NeedsYou("its session was closed before it answered"),
                Worker::Stopped => Step::NeedsYou("its agent stopped before it answered"),
                Worker::Busy | Worker::Asking => Step::Nothing,
                Worker::Idle if part.nudges < MAX_NUDGES => Step::Nudge,
                Worker::Idle if part.acked_at.is_some() => {
                    Step::NeedsYou("its agent confirmed it, but pushed nothing since it was told")
                }
                Worker::Idle => Step::NeedsYou(SILENT),
            }
        }
        PartDelivery::Confirmed
        | PartDelivery::Objected
        | PartDelivery::NeedsYou
        | PartDelivery::Unknown => Step::Nothing,
    }
}

/// What `okena_propose_revision` takes.
#[derive(Clone, Debug, Deserialize)]
pub struct Proposal {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub diff: Vec<SpecDiffLine>,
    #[serde(default)]
    pub parts: Vec<ProposedPart>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ProposedPart {
    pub ticket: String,
    pub effect: PartEffect,
    #[serde(default)]
    pub instruction: String,
}

/// The number the change's next revision gets. Past the replaced and rejected
/// ones too: an id a person may still have on screen never means another text.
/// Two origins with a change of one name count on together, since the id
/// names the change only.
pub fn next_number(revisions: &[Revision], change: &str) -> u32 {
    revisions
        .iter()
        .filter(|r| r.change == change)
        .map(|r| r.number)
        .max()
        .unwrap_or(1)
        + 1
}

/// Check a proposal and make it a revision, each effect as the ticket's phase
/// has it. Also returns what was corrected, in a line each.
pub fn propose<'a>(
    proposal: Proposal,
    (root, change): (&str, &str),
    number: u32,
    run: Option<&'a ProjectRun>,
    view: impl Fn(&str) -> PartView<'a>,
    now: i64,
) -> Result<(Revision, Vec<String>), String> {
    let summary = proposal.summary.trim().to_string();
    if summary.is_empty() {
        return Err("say in `summary` what changes".into());
    }
    let diff: Vec<SpecDiffLine> = proposal
        .diff
        .into_iter()
        .filter(|l| !l.text.trim().is_empty())
        .collect();
    if diff.is_empty() {
        return Err("`diff` needs at least one line that changed in the spec".into());
    }
    let mut parts: Vec<RevisionPart> = Vec::new();
    let mut corrected = Vec::new();
    for p in proposal.parts {
        let asked = p.ticket.trim();
        if asked.is_empty() {
            return Err("a part names no ticket".into());
        }
        let key = match run {
            Some(run) => run
                .ticket(asked)
                .map(|t| t.key.clone())
                .ok_or_else(|| format!("{asked} is not a ticket of this spec's run"))?,
            None => asked.to_string(),
        };
        if parts.iter().any(|q| q.ticket.eq_ignore_ascii_case(&key)) {
            return Err(format!("{key} is listed twice: give it one part"));
        }
        let instruction = p.instruction.trim().to_string();
        if instruction.is_empty() {
            return Err(format!(
                "say in `instruction` what {key} is to do differently"
            ));
        }
        let view = view(&key);
        if view.place() == Place::LeftOut {
            return Err(format!(
                "{key} was skipped or cancelled: leave it out, or have the person start it \
                 again first"
            ));
        }
        if p.effect == PartEffect::Drop {
            if view.ticket.is_some_and(|t| t.role == TicketRole::Verify) {
                return Err(format!("{key} is the spec's QA and cannot be dropped"));
            }
            if view.place() == Place::Finished {
                return Err(format!(
                    "{key} is finished and cannot be dropped: ask for a follow_up that takes it out"
                ));
            }
        }
        let effect = view.effect(p.effect);
        if effect != p.effect {
            corrected.push(format!(
                "{key}: {} instead of {}, since {}",
                effect_name(effect),
                effect_name(p.effect),
                match effect {
                    PartEffect::Steer => "an agent is on it",
                    PartEffect::Rebrief => "no agent of the run is on it",
                    PartEffect::FollowUp => "it is finished",
                    PartEffect::Drop => "it is dropped",
                }
            ));
        }
        parts.push(RevisionPart::new(key, effect, instruction));
    }
    let revision = Revision {
        id: format!("{change}/{number}"),
        root: root.to_string(),
        change: change.to_string(),
        number,
        summary,
        diff,
        commit: proposal
            .commit
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty()),
        status: RevisionStatus::Proposed,
        parts,
        proposed_at: now,
        decided_at: None,
    };
    Ok((revision, corrected))
}

pub fn effect_name(effect: PartEffect) -> &'static str {
    match effect {
        PartEffect::Steer => "steer",
        PartEffect::Rebrief => "rebrief",
        PartEffect::FollowUp => "follow_up",
        PartEffect::Drop => "drop",
    }
}

/// Add a proposal: it takes the place of the change's open one, and the
/// oldest settled revisions beyond [`KEPT_PER_CHANGE`] go.
pub fn add(revisions: &mut Vec<Revision>, revision: Revision) {
    let (root, change) = (revision.root.clone(), revision.change.clone());
    let same = |r: &Revision| r.root == root && r.change == change;
    revisions.retain(|r| !same(r) || r.status != RevisionStatus::Proposed);
    revisions.push(revision);
    let mut over = revisions
        .iter()
        .filter(|r| same(r))
        .count()
        .saturating_sub(KEPT_PER_CHANGE);
    // One still being delivered holds merges: it is the last to go.
    for keep_outstanding in [true, false] {
        revisions.retain(|r| {
            let goes = over > 0 && same(r) && !(keep_outstanding && r.outstanding());
            over -= usize::from(goes);
            !goes
        });
    }
}

/// A person agreed: effects as the tickets are now, drops waiting for their
/// own yes.
pub fn agree<'a>(revision: &mut Revision, view: impl Fn(&str) -> PartView<'a>, now: i64) {
    revision.status = RevisionStatus::Agreed;
    revision.decided_at = Some(now);
    for p in &mut revision.parts {
        p.effect = view(&p.ticket).effect(p.effect);
        if p.effect == PartEffect::Drop {
            p.delivery = PartDelivery::NeedsYou;
            p.note = ASK_DROP.to_string();
        }
    }
}

/// QA tested, or is testing, the spec as it was before `revision`: it runs
/// again once the revision is through, and a run that was done goes on. The
/// round it made void does not use up the run's limit.
pub fn reopen_qa(run: &mut ProjectRun, revision: &Revision, now: i64) {
    if !revision.parts.iter().any(|p| p.effect != PartEffect::Drop) {
        return;
    }
    if matches!(run.qa.phase, QaPhase::Testing | QaPhase::Passed) {
        run.qa.phase = QaPhase::Waiting;
        if run.qa.rounds > 0 {
            run.spec.max_qa_rounds = run.spec.max_qa_rounds.saturating_add(1);
        }
        // The change is closed on what the next round proves.
        run.close = CloseState {
            before: run.close.session.take().or(run.close.before.take()),
            ..CloseState::default()
        };
        run.log(
            now,
            format!(
                "The spec changed (revision {}): QA runs again",
                revision.number
            ),
        );
    }
    if run.status == RunStatus::Done {
        run.status = RunStatus::Running;
        run.log(
            now,
            format!("Running again for revision {}", revision.number),
        );
    }
}

/// Whether `run` builds `change` of the spec origin `root`. One that does
/// not know its origin goes by the change's name.
pub fn builds(run: &ProjectRun, root: &str, change: &str) -> bool {
    run.change() == Some(change) && run.spec_root.as_deref().is_none_or(|r| r == root)
}

/// Write what the change's revisions hold back onto its run.
pub fn apply(run: &mut ProjectRun, revisions: &[Revision]) {
    let mut hold = RevisionHold::default();
    for r in revisions
        .iter()
        .filter(|r| r.status == RevisionStatus::Agreed && builds(run, &r.root, &r.change))
    {
        let mut open = Vec::new();
        for p in &r.parts {
            if p.delivery != PartDelivery::Confirmed {
                open.push(p.ticket.as_str());
                if matches!(p.effect, PartEffect::Rebrief | PartEffect::Drop) {
                    hold.tickets.push(p.ticket.clone());
                }
            } else if p.effect == PartEffect::FollowUp
                && run.ticket(&p.note).is_some_and(|t| !t.phase.unblocks())
            {
                open.push(p.note.as_str());
            }
        }
        if !open.is_empty() && hold.qa.is_none() {
            hold.qa = Some(format!(
                "revision {} is not through: {}",
                r.number,
                open.join(", ")
            ));
        }
    }
    run.revision_hold = hold;
}

/// The agreed revisions of `run`'s spec that a new worker on `ticket` is told.
pub fn for_ticket<'a>(
    revisions: &'a [Revision],
    run: &'a ProjectRun,
    ticket: &'a str,
) -> impl Iterator<Item = (&'a Revision, &'a RevisionPart)> {
    revisions
        .iter()
        .filter(move |r| r.status == RevisionStatus::Agreed && builds(run, &r.root, &r.change))
        .flat_map(|r| r.parts.iter().map(move |p| (r, p)))
        .filter(move |(_, p)| {
            matches!(p.effect, PartEffect::Steer | PartEffect::Rebrief)
                && p.ticket.eq_ignore_ascii_case(ticket)
        })
}

/// The heading of a revision's section in a ticket.
pub fn heading(revision: &Revision) -> String {
    format!("## Revision {} ({})", revision.number, revision.change)
}

/// `description` with a section under `heading` at its end; `None` when it
/// has one, so a rewrite tried again does not add a second.
pub fn with_section(description: &str, heading: &str, body: &str) -> Option<String> {
    // A tracker may hand Markdown back with its own escapes.
    if description
        .lines()
        .any(|l| l.replace('\\', "").trim() == heading)
    {
        return None;
    }
    let description = description.trim_end();
    let gap = if description.is_empty() { "" } else { "\n\n" };
    Some(format!("{description}{gap}{heading}\n\n{}", body.trim()))
}

/// Whether the ticket's worker was started after `at`: what was agreed until
/// then is in its brief.
fn briefed(view: PartView<'_>, at: i64) -> bool {
    view.ticket
        .and_then(|t| t.started_at)
        .is_some_and(|started| started > at)
}

/// Whether the worker on `part` heard of the revision: told by a message, or
/// started with it in its brief.
pub fn reached(part: &RevisionPart, view: PartView<'_>, decided_at: i64) -> bool {
    if view.worker == Worker::Gone {
        return false;
    }
    let briefed = briefed(view, decided_at);
    match part.effect {
        PartEffect::Steer => part.sent_at.is_some() || briefed,
        PartEffect::Rebrief => briefed,
        PartEffect::FollowUp | PartEffect::Drop => false,
    }
}

/// What a worker answers to a revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer<'a> {
    /// Its work follows the revision, and is pushed.
    Follows,
    /// Its work followed the revision already.
    NoChange,
    Objects(&'a str),
}

/// Record a worker's answer on the parts of `revision` that are its own
/// (`mine`). Returns the tickets answered for. A part that was told with a
/// pull request open stays held, [`PartDelivery::Sent`] with `acked_at` set,
/// until a push is seen: the head okena knows is from before the revision.
pub fn ack<'a>(
    revision: &mut Revision,
    mine: &[String],
    view: impl Fn(&str) -> PartView<'a>,
    answer: Answer<'_>,
    now: i64,
) -> Result<Vec<String>, String> {
    if revision.status != RevisionStatus::Agreed {
        return Err(match revision.status {
            RevisionStatus::Withdrawn => {
                format!("revision {} was withdrawn: ignore it", revision.id)
            }
            _ => format!("revision {} is not agreed", revision.id),
        });
    }
    let decided_at = revision.decided_at.unwrap_or(revision.proposed_at);
    let mut answered = Vec::new();
    for p in &mut revision.parts {
        if !mine.iter().any(|k| k.eq_ignore_ascii_case(&p.ticket))
            || !reached(p, view(&p.ticket), decided_at)
        {
            continue;
        }
        answered.push(p.ticket.clone());
        // A worker started after the last one was told has pushed nothing yet
        // that is compared with.
        let head_known =
            p.told_head.is_some() && !p.sent_at.is_some_and(|sent| briefed(view(&p.ticket), sent));
        match answer {
            Answer::Objects(why) => {
                // One that had it in its brief is on the ticket now.
                p.effect = PartEffect::Steer;
                p.delivery = PartDelivery::Objected;
                p.note = why.to_string();
                p.acked_at = None;
            }
            Answer::Follows if p.delivery == PartDelivery::Confirmed => {}
            Answer::Follows if head_known => {
                p.delivery = PartDelivery::Sent;
                p.note = NOT_PUSHED.to_string();
                p.acked_at = Some(now);
                p.nudges = 0;
            }
            Answer::Follows | Answer::NoChange => {
                p.delivery = PartDelivery::Confirmed;
                p.note.clear();
                p.acked_at = None;
            }
        }
    }
    if answered.is_empty() {
        return Err(format!(
            "revision {} asks nothing of the ticket you work on",
            revision.id
        ));
    }
    Ok(answered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use okena_core::project_run::ProjectRunSpec;

    fn ticket(key: &str, phase: TicketPhase) -> RunTicket {
        let mut t = RunTicket::new(key.to_lowercase(), key);
        t.phase = phase;
        t
    }

    fn at(t: &RunTicket, worker: Worker) -> PartView<'_> {
        PartView {
            ticket: Some(t),
            worker,
            ..PartView::default()
        }
    }

    fn part(effect: PartEffect, delivery: PartDelivery) -> RevisionPart {
        RevisionPart {
            delivery,
            ..RevisionPart::new("A-1", effect, "use names")
        }
    }

    fn revision(number: u32, status: RevisionStatus, parts: Vec<RevisionPart>) -> Revision {
        Revision {
            id: format!("c/{number}"),
            root: "r".into(),
            change: "c".into(),
            number,
            summary: "s".into(),
            diff: vec![],
            commit: None,
            status,
            parts,
            proposed_at: 0,
            decided_at: Some(0),
        }
    }

    fn proposal(parts: serde_json::Value) -> Proposal {
        serde_json::from_value(serde_json::json!({
            "summary": "Names, not ids",
            "diff": [{ "added": true, "text": "Shows the name" }],
            "parts": parts,
        }))
        .unwrap()
    }

    fn run(tickets: Vec<RunTicket>) -> ProjectRun {
        let mut spec = ProjectRunSpec::new("none", "p");
        spec.change = Some("c".into());
        let mut run = ProjectRun::new("r", spec, 0);
        run.tickets = tickets;
        run
    }

    #[test]
    fn effects_are_corrected_to_the_ticket_and_said_so() {
        let run = run(vec![
            ticket("A-1", TicketPhase::Building),
            ticket("A-2", TicketPhase::Queued),
            ticket("A-3", TicketPhase::Done),
            ticket("A-4", TicketPhase::Building),
        ]);
        let view = |key: &str| at(run.ticket(key).unwrap(), Worker::Busy);
        let parts = serde_json::json!([
            { "ticket": "a-1", "effect": "rebrief", "instruction": "x" },
            { "ticket": "A-2", "effect": "rebrief", "instruction": "x" },
            { "ticket": "A-3", "effect": "steer", "instruction": "x" },
            { "ticket": "A-4", "effect": "drop", "instruction": "x" },
        ]);
        let (r, corrected) =
            propose(proposal(parts), ("root", "c"), 2, Some(&run), view, 5).unwrap();
        let effects: Vec<_> = r
            .parts
            .iter()
            .map(|p| (p.ticket.as_str(), p.effect))
            .collect();
        assert_eq!(
            effects,
            [
                ("A-1", PartEffect::Steer),
                ("A-2", PartEffect::Rebrief),
                ("A-3", PartEffect::FollowUp),
                ("A-4", PartEffect::Drop),
            ]
        );
        assert_eq!(corrected.len(), 2, "{corrected:?}");
        assert_eq!((r.id.as_str(), r.status), ("c/2", RevisionStatus::Proposed));
    }

    #[test]
    fn a_proposal_that_does_not_hold_together_is_refused() {
        let run = run(vec![ticket("A-1", TicketPhase::Queued)]);
        let view = |key: &str| at(run.ticket(key).unwrap(), Worker::Gone);
        let ask = |p: Proposal| propose(p, ("root", "c"), 2, Some(&run), view, 5).unwrap_err();
        let one = serde_json::json!({ "ticket": "A-1", "effect": "rebrief", "instruction": "x" });
        assert!(ask(proposal(serde_json::json!([one, one]))).contains("twice"));
        let other = serde_json::json!([{ "ticket": "B-9", "effect": "steer", "instruction": "x" }]);
        assert!(ask(proposal(other)).contains("B-9"));
        let mut p = proposal(serde_json::json!([one]));
        p.diff.clear();
        assert!(ask(p).contains("diff"));
        let mut p = proposal(serde_json::json!([one]));
        p.summary = " ".into();
        assert!(ask(p).contains("summary"));
    }

    #[test]
    fn a_silent_idle_worker_is_reminded_twice_then_a_person_is_asked() {
        let t = ticket("A-1", TicketPhase::Building);
        let mut p = part(PartEffect::Steer, PartDelivery::Sent);
        p.sent_at = Some(100);
        let later = 100 + ANSWER_SECS;
        assert_eq!(next(&p, at(&t, Worker::Idle), 0, later - 1), Step::Nothing);
        assert_eq!(next(&p, at(&t, Worker::Busy), 0, later), Step::Nothing);
        for n in 0..MAX_NUDGES {
            p.nudges = n;
            assert_eq!(next(&p, at(&t, Worker::Idle), 0, later), Step::Nudge);
        }
        p.nudges = MAX_NUDGES;
        assert!(matches!(
            next(&p, at(&t, Worker::Idle), 0, later),
            Step::NeedsYou(_)
        ));
        p.nudges = 0;
        assert!(matches!(
            next(&p, at(&t, Worker::Stopped), 0, later),
            Step::NeedsYou(_)
        ));
    }

    #[test]
    fn a_part_follows_its_ticket_when_the_worker_ends() {
        let mut p = part(PartEffect::Steer, PartDelivery::Sent);
        p.sent_at = Some(100);
        let failed = ticket("A-1", TicketPhase::Failed);
        assert_eq!(
            next(&p, at(&failed, Worker::Gone), 50, 110),
            Step::Become(PartEffect::Rebrief)
        );
        let done = ticket("A-1", TicketPhase::Done);
        assert_eq!(
            next(&p, at(&done, Worker::Idle), 50, 110),
            Step::Become(PartEffect::FollowUp)
        );
        // Retried before anyone looked: the new worker was briefed with it.
        let mut again = ticket("A-1", TicketPhase::Building);
        again.started_at = Some(105);
        assert!(matches!(
            next(&p, at(&again, Worker::Busy), 50, 110),
            Step::Confirm(_)
        ));
    }

    #[test]
    fn a_send_cut_off_by_a_restart_is_the_persons_to_settle() {
        let t = ticket("A-1", TicketPhase::Building);
        for effect in [PartEffect::Steer, PartEffect::FollowUp] {
            let p = part(effect, PartDelivery::Sending);
            assert_eq!(
                next(&p, at(&t, Worker::Idle), 0, 9),
                Step::NeedsYou(MAYBE_LOST)
            );
        }
    }

    #[test]
    fn a_revision_holds_its_tickets_qa_and_the_end_of_the_run() {
        let mut run = run(vec![
            ticket("A-1", TicketPhase::Queued),
            ticket("A-2", TicketPhase::Queued),
        ]);
        run.led = true;
        let mut r = revision(
            2,
            RevisionStatus::Proposed,
            vec![part(PartEffect::Rebrief, PartDelivery::Waiting)],
        );
        apply(&mut run, std::slice::from_ref(&r));
        assert!(run.revision_hold.is_empty(), "nothing before agreement");
        r.status = RevisionStatus::Agreed;
        apply(&mut run, std::slice::from_ref(&r));
        let started = crate::project_run::plan(&mut run, &[]).ready;
        assert_eq!(started, ["a-2"]);

        for t in &mut run.tickets {
            t.phase = TicketPhase::Done;
        }
        assert_eq!(crate::project_run::plan(&mut run, &[]).finished, None);
        // A follow-up that is not built yet holds it as well.
        r.parts[0].effect = PartEffect::FollowUp;
        r.parts[0].delivery = PartDelivery::Confirmed;
        r.parts[0].note = "A-3".into();
        run.tickets.push(ticket("A-3", TicketPhase::Building));
        apply(&mut run, std::slice::from_ref(&r));
        assert!(run.revision_hold.qa.is_some());
        run.ticket_mut("A-3").unwrap().phase = TicketPhase::Done;
        apply(&mut run, std::slice::from_ref(&r));
        assert_eq!(
            crate::project_run::plan(&mut run, &[]).finished,
            Some(RunStatus::Done)
        );
    }

    #[test]
    fn a_pass_from_before_a_revision_does_not_count() {
        let mut verify = ticket("A-9", TicketPhase::Done);
        verify.role = TicketRole::Verify;
        let mut run = run(vec![ticket("A-1", TicketPhase::Done), verify]);
        run.status = RunStatus::Done;
        run.qa.phase = QaPhase::Passed;
        run.qa.rounds = 1;
        run.qa.session = Some("qa".into());
        let mut p = part(PartEffect::FollowUp, PartDelivery::Confirmed);
        p.note = "A-1".into();
        let r = revision(2, RevisionStatus::Agreed, vec![p]);
        reopen_qa(&mut run, &r, 1);
        apply(&mut run, std::slice::from_ref(&r));
        assert_eq!(run.status, RunStatus::Running);
        let plan = crate::project_run::plan(&mut run, &[]);
        assert!(plan.rerun_qa && !plan.start_qa && !plan.close, "{plan:?}");
        assert_eq!(plan.finished, None);
    }

    #[test]
    fn a_new_proposal_replaces_the_open_one_under_a_new_number() {
        let mut all = vec![revision(2, RevisionStatus::Agreed, vec![])];
        add(&mut all, revision(3, RevisionStatus::Proposed, vec![]));
        assert_eq!(next_number(&all, "c"), 4);
        add(&mut all, revision(4, RevisionStatus::Proposed, vec![]));
        let numbers: Vec<u32> = all.iter().map(|r| r.number).collect();
        assert_eq!(numbers, [2, 4]);
        assert_eq!(next_number(&all, "other"), 2);
    }

    #[test]
    fn old_revisions_go_but_not_one_still_under_way() {
        let mut all = vec![revision(
            2,
            RevisionStatus::Agreed,
            vec![part(PartEffect::Steer, PartDelivery::Sent)],
        )];
        for n in 3..60 {
            add(&mut all, revision(n, RevisionStatus::Rejected, vec![]));
        }
        assert_eq!(all.len(), KEPT_PER_CHANGE);
        assert_eq!((all[0].number, all[1].number), (2, 11));
    }

    #[test]
    fn a_ticket_gets_a_revisions_section_once() {
        let once = with_section("Build it.\n", "## Revision 2 (c_d)", "Use names.").unwrap();
        assert_eq!(once, "Build it.\n\n## Revision 2 (c_d)\n\nUse names.");
        let escaped = once.replace("c_d", "c\\_d");
        assert_eq!(
            with_section(&escaped, "## Revision 2 (c_d)", "Use names."),
            None
        );
        assert_eq!(with_section("", "## R", "x").unwrap(), "## R\n\nx");
    }

    #[test]
    fn an_objection_and_a_part_sent_again_outlast_the_briefing() {
        let mut t = ticket("A-1", TicketPhase::Building);
        t.started_at = Some(60);
        let view = at(&t, Worker::Idle);
        let mut p = part(PartEffect::Steer, PartDelivery::Objected);
        assert_eq!(next(&p, view, 50, 100), Step::Nothing);
        // A person has it sent again: that worker hears of it.
        p.delivery = PartDelivery::Waiting;
        p.resent_at = Some(90);
        assert_eq!(next(&p, view, 50, 100), Step::Steer);
        // One started after that has it in its brief once more.
        t.started_at = Some(95);
        assert!(matches!(
            next(&p, at(&t, Worker::Idle), 50, 100),
            Step::Confirm(_)
        ));
    }

    #[test]
    fn a_ticket_left_out_never_files_a_follow_up() {
        let t = ticket("A-1", TicketPhase::Skipped);
        for effect in [PartEffect::Steer, PartEffect::Rebrief, PartEffect::FollowUp] {
            for delivery in [PartDelivery::Waiting, PartDelivery::Sent] {
                let p = part(effect, delivery);
                assert_eq!(
                    next(&p, at(&t, Worker::Idle), 50, 60),
                    Step::Confirm("its ticket was left out"),
                    "{effect:?} {delivery:?}"
                );
            }
        }
        let run = run(vec![t]);
        let one = serde_json::json!([{ "ticket": "A-1", "effect": "steer", "instruction": "x" }]);
        let view = |key: &str| at(run.ticket(key).unwrap(), Worker::Gone);
        let e = propose(proposal(one), ("r", "c"), 2, Some(&run), view, 5).unwrap_err();
        assert!(e.contains("skipped or cancelled"), "{e}");
    }

    #[test]
    fn a_worker_that_asks_something_is_told_later() {
        let t = ticket("A-1", TicketPhase::Building);
        let mut p = part(PartEffect::Steer, PartDelivery::Waiting);
        assert_eq!(next(&p, at(&t, Worker::Asking), 0, 9), Step::Wait(ASKING));
        assert_eq!(next(&p, at(&t, Worker::Busy), 0, 9), Step::Steer);
        p.delivery = PartDelivery::Sent;
        assert_eq!(next(&p, at(&t, Worker::Asking), 0, 9_999), Step::Nothing);
    }

    #[test]
    fn a_confirmation_counts_once_its_push_is_seen() {
        let t = ticket("A-1", TicketPhase::InReview);
        let mut told = part(PartEffect::Steer, PartDelivery::Sent);
        told.sent_at = Some(100);
        told.told_head = Some("old".into());
        let mine = ["A-1".to_string()];
        let answer = |part: &RevisionPart, answer| {
            let mut r = revision(2, RevisionStatus::Agreed, vec![part.clone()]);
            ack(&mut r, &mine, |_| at(&t, Worker::Busy), answer, 200).unwrap();
            r.parts.remove(0)
        };
        let p = answer(&told, Answer::Follows);
        assert_eq!((p.delivery, p.acked_at), (PartDelivery::Sent, Some(200)));
        let view = |pushed| PartView {
            pushed,
            ..at(&t, Worker::Idle)
        };
        assert_eq!(next(&p, view(false), 0, 201), Step::Nothing);
        assert!(matches!(next(&p, view(true), 0, 201), Step::Confirm(_)));
        let later = 200 + ANSWER_SECS;
        assert_eq!(next(&p, view(false), 0, later), Step::Nudge);
        // Nothing to push, or no pull request there was when it was told.
        assert_eq!(
            answer(&told, Answer::NoChange).delivery,
            PartDelivery::Confirmed
        );
        told.told_head = None;
        assert_eq!(
            answer(&told, Answer::Follows).delivery,
            PartDelivery::Confirmed
        );
    }

    #[test]
    fn a_revision_is_of_one_origin() {
        let mut ours = run(vec![ticket("A-1", TicketPhase::Queued)]);
        let mut theirs = ours.clone();
        ours.spec_root = Some("r".into());
        theirs.spec_root = Some("other".into());
        let p = part(PartEffect::Rebrief, PartDelivery::Waiting);
        let all = [revision(2, RevisionStatus::Agreed, vec![p])];
        apply(&mut ours, &all);
        apply(&mut theirs, &all);
        assert!(ours.revision_hold.holds("A-1") && theirs.revision_hold.is_empty());
        assert_eq!(for_ticket(&all, &theirs, "A-1").count(), 0);
        // One that does not know its origin goes by the name.
        theirs.spec_root = None;
        apply(&mut theirs, &all);
        assert!(theirs.revision_hold.holds("A-1"));

        // Nor does a proposal in one replace the other's.
        let mut kept = vec![revision(2, RevisionStatus::Proposed, vec![])];
        let mut other = revision(next_number(&kept, "c"), RevisionStatus::Proposed, vec![]);
        other.root = "other".into();
        add(&mut kept, other);
        assert_eq!(kept.len(), 2);
        assert_ne!(kept[0].number, kept[1].number, "an id names one of them");
    }

    #[test]
    fn a_round_a_revision_voids_does_not_use_up_the_limit() {
        let mut run = run(vec![ticket("A-1", TicketPhase::Done)]);
        let limit = run.spec.max_qa_rounds;
        run.close.session = Some("closer".into());
        let r = revision(
            2,
            RevisionStatus::Agreed,
            vec![part(PartEffect::Steer, PartDelivery::Waiting)],
        );
        for round in 1..=2 {
            run.qa.phase = QaPhase::Passed;
            run.qa.rounds = round;
            reopen_qa(&mut run, &r, 1);
            // Agreed while QA waits: no other round was lost.
            reopen_qa(&mut run, &r, 1);
        }
        assert_eq!(run.spec.max_qa_rounds, limit + 2);
        // The close-out starts over, and knows of the first.
        assert_eq!(
            run.close.phase,
            okena_core::project_run::ClosePhase::Waiting
        );
        assert_eq!(run.close.before.as_deref(), Some("closer"));

        // Passed by hand: there was no round.
        run.qa.phase = QaPhase::Passed;
        run.qa.rounds = 0;
        reopen_qa(&mut run, &r, 1);
        assert_eq!(run.spec.max_qa_rounds, limit + 2);
    }
}
