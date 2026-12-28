//! What a revision's page says: the parts it affects by what it asks of
//! them, how far it got with each, and what a person is asked.
//!
//! Pure: [`build`] reads the [`Revision`] and takes titles and workers from
//! the spec's [`SpecBoard`].

use crate::factory::{PartDelivery, PartEffect, Revision, RevisionPart, RevisionStatus};
use crate::spec_board::{Part, SpecBoard};

/// What a person is asked about one part, with what yes and no do
/// (`FactoryCall::RevisionPartAnswer`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub text: String,
    pub yes: &'static str,
    pub no: &'static str,
}

/// One affected part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub ticket: String,
    /// From the board, else the ticket's key.
    pub title: String,
    /// How far the revision got with it. As stored: see [`Row::state`] for
    /// what to say, which also depends on the revision's status.
    pub delivery: PartDelivery,
    pub state: &'static str,
    /// What agreeing does to it, or did.
    pub plan: &'static str,
    pub instruction: String,
    /// What came of it, when that is not in the question.
    pub note: Option<String>,
    pub question: Option<Question>,
    /// Its agent's session, by the client's id, while it is open.
    pub worker: Option<String>,
}

impl Row {
    /// The ticket's key, unless the title already is the key.
    pub fn key(&self) -> &str {
        if self.title == self.ticket {
            ""
        } else {
            &self.ticket
        }
    }
}

/// The affected parts the revision asks the same of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub effect: PartEffect,
    pub title: &'static str,
    pub detail: String,
    /// How the group stands: `1 of 2 confirmed`.
    pub summary: String,
    pub rows: Vec<Row>,
}

impl Group {
    pub fn needs_you(&self) -> bool {
        self.rows.iter().any(|r| r.question.is_some())
    }

    pub fn done(&self) -> bool {
        self.rows
            .iter()
            .all(|r| r.delivery == PartDelivery::Confirmed)
    }

    /// Something of it is on its way.
    pub fn moving(&self) -> bool {
        self.rows
            .iter()
            .any(|r| matches!(r.delivery, PartDelivery::Sending | PartDelivery::Sent))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevisionView {
    /// At most one per effect, in the order the page draws them. An effect
    /// with no part has none.
    pub groups: Vec<Group>,
    /// Parts of the spec the revision leaves alone.
    pub others: usize,
}

const EFFECTS: [PartEffect; 4] = [
    PartEffect::Steer,
    PartEffect::Rebrief,
    PartEffect::Drop,
    PartEffect::FollowUp,
];

pub fn build(revision: &Revision, board: &SpecBoard) -> RevisionView {
    let groups = EFFECTS
        .into_iter()
        .filter_map(|effect| {
            let rows: Vec<Row> = revision
                .parts
                .iter()
                .filter(|p| p.effect == effect)
                .map(|p| row(revision.status, p, board))
                .collect();
            (!rows.is_empty()).then(|| Group {
                effect,
                title: group_title(effect),
                detail: group_detail(revision, effect, rows.len()),
                summary: group_summary(revision.status, effect, &rows),
                rows,
            })
        })
        .collect();
    // A follow-up it filed is a part of the board too, but not one it left
    // alone.
    let touched = |part: &Part| {
        revision.parts.iter().any(|p| {
            p.ticket.eq_ignore_ascii_case(&part.key)
                || (p.effect == PartEffect::FollowUp && p.note.eq_ignore_ascii_case(&part.key))
        })
    };
    RevisionView {
        groups,
        others: board.parts.iter().filter(|p| !touched(p)).count(),
    }
}

/// `Revision 5, agreed 2 min ago`. `when` is how long ago it was decided,
/// or proposed while nobody decided.
pub fn status_line(revision: &Revision, when: &str) -> String {
    let n = revision.number;
    match revision.status {
        RevisionStatus::Proposed => format!("Revision {n}, proposed {when}"),
        RevisionStatus::Agreed if revision.decided_at.is_some() => {
            format!("Revision {n}, agreed {when}")
        }
        RevisionStatus::Agreed => format!("Revision {n}, agreed"),
        RevisionStatus::Rejected if revision.decided_at.is_some() => {
            format!("Revision {n}, rejected {when}")
        }
        RevisionStatus::Rejected => format!("Revision {n}, rejected"),
        // Which of the two decisions the time is of is not known.
        RevisionStatus::Withdrawn => format!("Revision {n}, agreed and then taken back"),
        RevisionStatus::Unknown => format!("Revision {n}"),
    }
}

/// What the page says of the parts the revision leaves alone.
pub fn others_line(status: RevisionStatus, others: usize) -> Option<String> {
    let parts = match others {
        0 => return None,
        1 => "The other part is".to_string(),
        n => format!("The other {n} parts are"),
    };
    Some(if status == RevisionStatus::Agreed {
        format!(
            "{parts} not affected and {} going",
            if others == 1 { "keeps" } else { "keep" }
        )
    } else {
        format!("{parts} not affected")
    })
}

fn row(status: RevisionStatus, p: &RevisionPart, board: &SpecBoard) -> Row {
    let part = board
        .parts
        .iter()
        .find(|b| b.key.eq_ignore_ascii_case(&p.ticket));
    let question = (status == RevisionStatus::Agreed)
        .then(|| question(p))
        .flatten();
    let note = p.note.trim();
    let note = (question.is_none() && !note.is_empty()).then(|| note.to_string());
    Row {
        ticket: p.ticket.clone(),
        title: part.map_or_else(|| p.ticket.clone(), |b| b.title.clone()),
        delivery: p.delivery,
        state: state(status, p.delivery),
        plan: plan(p.effect),
        instruction: p.instruction.trim().to_string(),
        note,
        question,
        worker: part.and_then(|b| b.worker.clone()),
    }
}

fn state(status: RevisionStatus, delivery: PartDelivery) -> &'static str {
    match delivery {
        // Before a yes nothing is on its way, so there is nothing to say.
        PartDelivery::Waiting if status == RevisionStatus::Proposed => "",
        PartDelivery::Waiting if status != RevisionStatus::Agreed => "Not sent",
        PartDelivery::Waiting => "Waiting",
        PartDelivery::Sending => "Sending",
        PartDelivery::Sent => "Sent",
        PartDelivery::Confirmed => "Confirmed",
        PartDelivery::Objected => "Objected",
        PartDelivery::NeedsYou => "Needs you",
        PartDelivery::Unknown => "Not known",
    }
}

fn plan(effect: PartEffect) -> &'static str {
    match effect {
        PartEffect::Steer => "Its worker is told, and its merge waits until the worker confirms",
        PartEffect::Rebrief => "Its ticket is rewritten before anyone starts on it",
        PartEffect::Drop => "You are asked first, then it is stopped and its ticket cancelled",
        PartEffect::FollowUp => "It stays merged, and a new part is filed for the change",
    }
}

fn question(p: &RevisionPart) -> Option<Question> {
    let note = p.note.trim();
    let objects = match p.delivery {
        PartDelivery::Objected => true,
        PartDelivery::NeedsYou => false,
        _ => return None,
    };
    let key = &p.ticket;
    if p.effect == PartEffect::Drop {
        let mut text = format!("Stop {key} and cancel its ticket?");
        if !note.is_empty() {
            text = format!("{text} {note}");
        }
        return Some(Question {
            text,
            yes: "Drop it",
            no: "Keep it",
        });
    }
    let text = if objects && note.is_empty() {
        format!("The worker on {key} objects, and did not say why.")
    } else if objects {
        format!("The worker on {key} objects: {note}")
    } else if !note.is_empty() {
        format!("{key}: {note}")
    } else {
        match (p.effect, p.nudges) {
            (PartEffect::Rebrief, _) => format!("The ticket of {key} may not be rewritten."),
            (PartEffect::FollowUp, _) => format!("The new part for {key} may not be filed."),
            (_, 0) => format!("The worker on {key} may not have been told."),
            (_, 1) => format!("The worker on {key} did not confirm after a reminder."),
            (_, n) => format!("The worker on {key} did not confirm after {n} reminders."),
        }
    };
    Some(Question {
        text,
        yes: "Send again",
        no: "Take as confirmed",
    })
}

fn group_title(effect: PartEffect) -> &'static str {
    match effect {
        PartEffect::Steer => "Being built",
        PartEffect::Rebrief => "Not started",
        PartEffect::Drop => "No longer needed",
        PartEffect::FollowUp => "Already merged",
    }
}

fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn group_detail(revision: &Revision, effect: PartEffect, n: usize) -> String {
    match (revision.status, effect) {
        (RevisionStatus::Proposed, PartEffect::Steer) => {
            format!("Tells {}", counted(n, "worker", "workers"))
        }
        (RevisionStatus::Proposed, PartEffect::Rebrief) => {
            format!("Rewrites {}", counted(n, "ticket", "tickets"))
        }
        (RevisionStatus::Proposed, PartEffect::Drop) => "Asks you before it stops".into(),
        (RevisionStatus::Proposed, PartEffect::FollowUp) => {
            format!("Files {}", counted(n, "new part", "new parts"))
        }
        (RevisionStatus::Agreed, PartEffect::Steer) => "Merges once confirmed".into(),
        (RevisionStatus::Agreed, PartEffect::Rebrief) => {
            format!("Starts on revision {}", revision.number)
        }
        (RevisionStatus::Agreed, PartEffect::Drop) => "Stops once you say yes".into(),
        (RevisionStatus::Agreed, PartEffect::FollowUp) => "Stays merged".into(),
        _ => counted(n, "part", "parts"),
    }
}

fn group_summary(status: RevisionStatus, effect: PartEffect, rows: &[Row]) -> String {
    match status {
        RevisionStatus::Proposed => return "Nothing sent yet".into(),
        RevisionStatus::Rejected => return "Nothing was sent".into(),
        _ => {}
    }
    let asks = rows.iter().filter(|r| r.question.is_some()).count();
    if asks > 0 {
        return match effect {
            PartEffect::Drop => "Needs your yes".into(),
            _ => counted(asks, "needs you", "need you"),
        };
    }
    let done = rows
        .iter()
        .filter(|r| r.delivery == PartDelivery::Confirmed)
        .count();
    format!("{done} of {} confirmed", rows.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec_board::{Stage, Standing};

    fn part(ticket: &str, effect: PartEffect, delivery: PartDelivery, note: &str) -> RevisionPart {
        RevisionPart {
            delivery,
            note: note.into(),
            ..RevisionPart::new(ticket, effect, format!("Do {ticket} the new way"))
        }
    }

    fn revision(status: RevisionStatus, parts: Vec<RevisionPart>) -> Revision {
        Revision {
            id: "c/2".into(),
            root: "r".into(),
            change: "c".into(),
            number: 2,
            summary: "s".into(),
            diff: vec![],
            commit: None,
            status,
            parts,
            proposed_at: 0,
            decided_at: Some(0),
        }
    }

    fn board(keys: &[&str]) -> SpecBoard {
        SpecBoard {
            stage: Stage::Build,
            parts: keys
                .iter()
                .map(|key| Part {
                    key: key.to_string(),
                    title: format!("Title of {key}"),
                    url: String::new(),
                    standing: Standing::Building,
                    step: "building",
                    line: None,
                    worker: Some(format!("s-{key}")),
                    pr: None,
                    from_qa: false,
                })
                .collect(),
        }
    }

    #[test]
    fn parts_are_grouped_by_what_happens_to_them_and_empty_groups_are_left_out() {
        use PartDelivery::Waiting;
        let r = revision(
            RevisionStatus::Proposed,
            vec![
                part("A-4", PartEffect::FollowUp, Waiting, ""),
                part("a-1", PartEffect::Steer, Waiting, ""),
                part("A-9", PartEffect::Steer, Waiting, ""),
            ],
        );
        let v = build(&r, &board(&["A-1", "A-2", "A-3", "A-4"]));
        let titles: Vec<_> = v.groups.iter().map(|g| (g.title, g.rows.len())).collect();
        assert_eq!(titles, [("Being built", 2), ("Already merged", 1)]);
        assert_eq!(v.others, 2);
        let rows = &v.groups[0].rows;
        assert_eq!(rows[0].title, "Title of A-1", "keys match in any case");
        assert_eq!(rows[0].worker.as_deref(), Some("s-A-1"));
        assert_eq!((rows[1].title.as_str(), rows[1].key()), ("A-9", ""));
        assert_eq!(v.groups[0].detail, "Tells 2 workers");
        assert_eq!(rows[0].instruction, "Do a-1 the new way");
    }

    #[test]
    fn a_filed_follow_up_is_not_one_of_the_parts_left_alone() {
        let r = revision(
            RevisionStatus::Agreed,
            vec![part(
                "A-1",
                PartEffect::FollowUp,
                PartDelivery::Confirmed,
                "A-7",
            )],
        );
        let v = build(&r, &board(&["A-1", "A-2", "A-7"]));
        assert_eq!(v.others, 1);
        assert_eq!(v.groups[0].rows[0].note.as_deref(), Some("A-7"));
        assert_eq!(
            others_line(r.status, v.others).as_deref(),
            Some("The other part is not affected and keeps going")
        );
        assert_eq!(others_line(r.status, 0), None);
    }

    #[test]
    fn only_a_part_that_waits_on_the_person_asks_and_only_once_agreed() {
        use PartDelivery::*;
        let parts = vec![
            part("A-1", PartEffect::Steer, Objected, "It breaks the import"),
            part("A-2", PartEffect::Steer, Sent, ""),
            part("A-3", PartEffect::Drop, NeedsYou, ""),
            part("A-4", PartEffect::Rebrief, NeedsYou, "Linear said no"),
        ];
        let b = board(&[]);
        let v = build(&revision(RevisionStatus::Agreed, parts.clone()), &b);
        let asks: Vec<_> = v
            .groups
            .iter()
            .flat_map(|g| &g.rows)
            .map(|r| r.question.as_ref().map(|q| (q.yes, q.no)))
            .collect();
        let resend = Some(("Send again", "Take as confirmed"));
        assert_eq!(asks, [resend, None, resend, Some(("Drop it", "Keep it"))]);
        let q = v.groups[0].rows[0].question.as_ref().unwrap();
        assert!(q.text.contains("It breaks the import"));
        assert!(v.groups[0].needs_you() && v.groups[0].moving());
        assert_eq!(v.groups[2].summary, "Needs your yes");

        let v = build(&revision(RevisionStatus::Withdrawn, parts), &b);
        assert!(v.groups.iter().all(|g| !g.needs_you()));
    }

    #[test]
    fn a_silent_worker_says_how_often_it_was_reminded() {
        let mut p = part("A-1", PartEffect::Steer, PartDelivery::NeedsYou, "");
        p.nudges = 2;
        let v = build(&revision(RevisionStatus::Agreed, vec![p]), &board(&[]));
        let q = v.groups[0].rows[0].question.as_ref().unwrap();
        assert_eq!(
            q.text,
            "The worker on A-1 did not confirm after 2 reminders."
        );
    }

    #[test]
    fn a_part_that_got_nothing_never_reads_as_on_its_way() {
        let p = vec![part("A-1", PartEffect::Steer, PartDelivery::Waiting, "")];
        let say = |status| {
            let v = build(&revision(status, p.clone()), &board(&[]));
            (v.groups[0].rows[0].state, v.groups[0].summary.clone())
        };
        assert_eq!(
            say(RevisionStatus::Proposed),
            ("", "Nothing sent yet".into())
        );
        assert_eq!(
            say(RevisionStatus::Rejected),
            ("Not sent", "Nothing was sent".into())
        );
        assert_eq!(
            say(RevisionStatus::Agreed),
            ("Waiting", "0 of 1 confirmed".into())
        );
        assert_eq!(say(RevisionStatus::Withdrawn).0, "Not sent");
    }

    #[test]
    fn the_head_says_the_status_and_when() {
        let say = |status| status_line(&revision(status, vec![]), "5 min ago");
        assert_eq!(
            say(RevisionStatus::Proposed),
            "Revision 2, proposed 5 min ago"
        );
        assert_eq!(say(RevisionStatus::Agreed), "Revision 2, agreed 5 min ago");
        assert_eq!(
            say(RevisionStatus::Rejected),
            "Revision 2, rejected 5 min ago"
        );
    }
}
