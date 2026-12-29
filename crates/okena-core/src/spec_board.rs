//! A spec being built, as one page: which stage it is in and one row per
//! part.
//!
//! The project studio's canvas draws a ticket, the agent on it and its pull
//! request as three cards joined by edges. Here they are one [`Part`]: a part
//! of the spec, with who works on it, its pull request and what it waits on.
//! The Verify ticket is not a part: it is the spec's [`Stage::Verify`].
//!
//! Pure: [`build`] reads the same [`ProjectStudioInput`] the canvas does.
//! See `docs/sprints/sprint-2026-12-25-software-factory.md`.

use crate::agent_activity::AgentActivity;
use crate::agent_loop::LoopPhase;
use crate::api::CiCheckSummary;
use crate::project_run::{
    ClosePhase, ProjectRun, QaPhase, RunStatus, RunTicket, TicketPhase, TicketRole,
};
use crate::project_studio::{ProjectStudioInput, key_number};
use crate::spec_work::{SpecLink, SpecPhase};
use crate::tasks::TaskState;

/// The stations a spec passes, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage {
    /// Being written and agreed; nothing is built yet.
    Shape,
    /// Its parts are being built.
    Build,
    /// Every part landed once: QA tests it, and what QA finds is fixed.
    Verify,
    /// QA passed: a person signs off.
    Accept,
}

impl Stage {
    pub const ALL: [Stage; 4] = [Stage::Shape, Stage::Build, Stage::Verify, Stage::Accept];

    pub const fn label(self) -> &'static str {
        match self {
            Stage::Shape => "Shape",
            Stage::Build => "Build",
            Stage::Verify => "Verify",
            Stage::Accept => "Accept",
        }
    }
}

/// Where a part stands, in the order the page lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Standing {
    /// A person has to answer, unblock or retry it.
    NeedsYou,
    /// An agent is on it.
    Building,
    /// Ready, waiting for a free worker.
    Next,
    /// Another part has to finish first.
    Held,
    /// Finished or skipped.
    Done,
}

/// A part's pull request.
#[derive(Clone, Debug, PartialEq)]
pub struct PartPr {
    pub url: String,
    /// `None` when the url does not carry one.
    pub number: Option<u32>,
    pub merged: bool,
    /// CI while the part is still being worked on. A finished part's last
    /// reading is old news, so it has none.
    pub ci: Option<CiCheckSummary>,
}

/// One part of the spec: its ticket, the agent on it and its pull request.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub key: String,
    /// The ticket's title, else its key.
    pub title: String,
    pub url: String,
    pub standing: Standing,
    /// Where it is in a word or two: `building`, `PR open`, `queued`.
    pub step: &'static str,
    /// What to say about it now: the question it asks, why it failed, what
    /// it waits on, else what its agent last reported.
    pub line: Option<String>,
    /// The agent's session, by the client's id, while it is open.
    pub worker: Option<String>,
    pub pr: Option<PartPr>,
    /// QA asked for it.
    pub from_qa: bool,
}

/// The page.
#[derive(Clone, Debug, PartialEq)]
pub struct SpecBoard {
    pub stage: Stage,
    /// What needs a person first, then as [`Standing`] orders them; by
    /// ticket number inside each.
    pub parts: Vec<Part>,
}

impl SpecBoard {
    pub fn count(&self, standing: Standing) -> usize {
        self.parts.iter().filter(|p| p.standing == standing).count()
    }

    /// Finished parts and all of them.
    pub fn progress(&self) -> (usize, usize) {
        (self.count(Standing::Done), self.parts.len())
    }
}

pub fn build(input: &ProjectStudioInput) -> SpecBoard {
    let run = input.run.as_ref();
    let tickets = run.map_or(input.tickets.as_slice(), |r| r.tickets.as_slice());
    let mut parts: Vec<Part> = tickets
        .iter()
        .filter(|t| t.role != TicketRole::Verify)
        .map(|t| part(input, tickets, t))
        .collect();
    parts.sort_by_cached_key(|p| (p.standing, key_number(&p.key), p.key.clone()));
    SpecBoard {
        stage: stage(run, tickets),
        parts,
    }
}

fn stage(run: Option<&ProjectRun>, tickets: &[RunTicket]) -> Stage {
    if let Some(run) = run {
        if run.status == RunStatus::Done
            || run.qa.phase == QaPhase::Passed
            || matches!(run.close.phase, ClosePhase::Starting | ClosePhase::Started)
        {
            return Stage::Accept;
        }
        if run.qa.rounds > 0 {
            return Stage::Verify;
        }
    }
    let builds = || tickets.iter().filter(|t| t.role == TicketRole::Build);
    if builds().next().is_none() {
        return Stage::Shape;
    }
    if builds().all(finished) {
        return Stage::Verify;
    }
    // With no run, tickets nobody has touched are still the shaped plan.
    if run.is_none() && !builds().any(|t| finished(t) || started(t)) {
        return Stage::Shape;
    }
    Stage::Build
}

/// The stage of a spec wherever it is shown: `run` is its run's stage, when
/// it has one, and `links` what its open sessions say of the change.
///
/// Archived is over, whatever the run says. With no run it is what its agents
/// last said, else whether one of them builds a ticket of it.
pub fn stage_of(run: Option<Stage>, links: &[&SpecLink]) -> Stage {
    if links.iter().any(|l| l.phase == Some(SpecPhase::Done)) {
        return Stage::Accept;
    }
    run.unwrap_or_else(|| {
        links
            .iter()
            .filter_map(|l| match l.phase {
                Some(SpecPhase::Done) => Some(Stage::Accept),
                Some(SpecPhase::Testing) => Some(Stage::Verify),
                Some(SpecPhase::Building) => Some(Stage::Build),
                Some(SpecPhase::Shaping) => None,
                None => (l.group.is_some() || l.ticket.is_some()).then_some(Stage::Build),
            })
            .max()
            .unwrap_or(Stage::Shape)
    })
}

fn started(t: &RunTicket) -> bool {
    matches!(t.state, TaskState::InProgress | TaskState::InReview)
}

fn finished(t: &RunTicket) -> bool {
    t.phase.unblocks() || t.state.is_closed()
}

fn part(input: &ProjectStudioInput, all: &[RunTicket], t: &RunTicket) -> Part {
    let done = finished(t);
    let session = t
        .session
        .as_ref()
        .and_then(|s| input.sessions.get(s))
        .filter(|s| !s.closed);
    let asks = session.is_some_and(|s| {
        s.question.is_some()
            || matches!(
                s.activity,
                Some(AgentActivity::NeedsInput | AgentActivity::Blocked)
            )
    });
    let blockers = t.open_blockers(all);
    let standing = if done {
        Standing::Done
    } else if asks || t.phase == TicketPhase::Failed {
        Standing::NeedsYou
    } else if t.phase.is_working()
        || t.phase == TicketPhase::External
        || (input.run.is_none() && started(t))
    {
        Standing::Building
    } else if blockers.is_empty() {
        Standing::Next
    } else {
        Standing::Held
    };
    let step = match standing {
        Standing::Done if t.phase == TicketPhase::Skipped => "skipped",
        Standing::Done => "done",
        Standing::NeedsYou if t.phase != TicketPhase::Failed => "asks you",
        Standing::Building if input.run.is_none() => "in progress",
        Standing::Next => "next up",
        Standing::Held => "held",
        _ => t.phase.label(),
    };
    let said = || session.and_then(|s| s.status.clone());
    let reason = || (!t.reason.is_empty()).then(|| t.reason.clone());
    let line = match standing {
        Standing::Done => reason(),
        Standing::NeedsYou if asks => session.and_then(|s| s.question.clone()).or_else(said),
        Standing::NeedsYou => reason(),
        Standing::Building => said().or_else(reason),
        Standing::Next => None,
        Standing::Held => Some(format!("after {}", blockers.join(", "))),
    };
    Part {
        key: t.key.clone(),
        title: if t.title.is_empty() {
            t.key.clone()
        } else {
            t.title.clone()
        },
        url: t.url.clone(),
        standing,
        step,
        line,
        worker: session.map(|s| s.project_id.clone()),
        pr: t.pr_url.as_ref().map(|url| PartPr {
            url: url.clone(),
            number: pr_number(url),
            merged: t.loop_phase == Some(LoopPhase::Merged),
            ci: session.filter(|_| !done).and_then(|s| s.ci.clone()),
        }),
        from_qa: t.role == TicketRole::Fix,
    }
}

fn pr_number(url: &str) -> Option<u32> {
    let (_, rest) = url.rsplit_once("/pull/")?;
    rest.split(['/', '?', '#']).next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::CiStatus;
    use crate::project_run::{Blocker, ProjectRunSpec};
    use crate::project_studio::SessionFacts;

    fn ticket(key: &str, phase: TicketPhase) -> RunTicket {
        let mut t = RunTicket::new(format!("id-{key}"), key);
        t.phase = phase;
        t
    }

    fn input(tickets: Vec<RunTicket>) -> ProjectStudioInput {
        let mut run = ProjectRun::new("r", ProjectRunSpec::new("linear", "p"), 0);
        run.tickets = tickets;
        ProjectStudioInput {
            run: Some(run),
            ..Default::default()
        }
    }

    fn worker(input: &mut ProjectStudioInput, id: &str, activity: AgentActivity) {
        input.sessions.insert(
            id.into(),
            SessionFacts {
                project_id: format!("remote:local:{id}"),
                activity: Some(activity),
                status: Some("fixing 2 threads".into()),
                ci: Some(CiCheckSummary {
                    status: CiStatus::Success,
                    passed: 3,
                    failed: 0,
                    pending: 0,
                    total: 3,
                    checks: Vec::new(),
                }),
                ..Default::default()
            },
        );
    }

    #[test]
    fn a_ticket_its_agent_and_its_pr_are_one_part() {
        let mut t = ticket("ENG-2", TicketPhase::InReview);
        t.session = Some("s".into());
        t.pr_url = Some("https://github.com/acme/web/pull/42/files".into());
        let mut i = input(vec![t]);
        worker(&mut i, "s", AgentActivity::Working);
        let b = build(&i);
        assert_eq!(b.parts.len(), 1);
        let p = &b.parts[0];
        assert_eq!(p.standing, Standing::Building);
        assert_eq!(p.worker.as_deref(), Some("remote:local:s"));
        assert_eq!(p.line.as_deref(), Some("fixing 2 threads"));
        let pr = p.pr.as_ref().unwrap();
        assert_eq!((pr.number, pr.merged), (Some(42), false));
        assert!(pr.ci.is_some());
    }

    #[test]
    fn what_needs_a_person_comes_first_then_by_ticket_number() {
        let mut asks = ticket("ENG-100", TicketPhase::Building);
        asks.session = Some("s".into());
        let mut held = ticket("ENG-4", TicketPhase::Waiting);
        held.blocked_by = vec![Blocker {
            issue_id: "id-ENG-100".into(),
            key: "ENG-100".into(),
            state: TaskState::Todo,
        }];
        let mut failed = ticket("ENG-20", TicketPhase::Failed);
        failed.reason = "PR closed unmerged".into();
        let mut i = input(vec![
            ticket("ENG-1", TicketPhase::Done),
            held,
            ticket("ENG-3", TicketPhase::Queued),
            asks,
            failed,
        ]);
        worker(&mut i, "s", AgentActivity::NeedsInput);
        i.sessions.get_mut("s").unwrap().question = Some("Which one?".into());
        let b = build(&i);
        let keys: Vec<&str> = b.parts.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["ENG-20", "ENG-100", "ENG-3", "ENG-4", "ENG-1"]);
        assert_eq!(b.parts[0].line.as_deref(), Some("PR closed unmerged"));
        assert_eq!(b.parts[1].line.as_deref(), Some("Which one?"));
        assert_eq!(b.parts[3].line.as_deref(), Some("after ENG-100"));
        assert_eq!(b.progress(), (1, 5));
    }

    #[test]
    fn a_finished_part_drops_what_its_agent_last_said_and_its_ci() {
        // The canvas showed merged tickets as "CI and reviews".
        let mut t = ticket("ENG-1", TicketPhase::Done);
        t.session = Some("s".into());
        t.pr_url = Some("https://github.com/acme/web/pull/7".into());
        t.loop_phase = Some(LoopPhase::CiAndReviews);
        let mut i = input(vec![t]);
        worker(&mut i, "s", AgentActivity::NeedsInput);
        let p = &build(&i).parts[0];
        assert_eq!((p.standing, p.step), (Standing::Done, "done"));
        assert_eq!(p.line, None);
        assert_eq!(p.pr.as_ref().unwrap().ci, None);
    }

    #[test]
    fn a_spec_moves_through_its_stages() {
        assert_eq!(build(&input(vec![])).stage, Stage::Shape);

        let mut verify = ticket("ENG-9", TicketPhase::Waiting);
        verify.role = TicketRole::Verify;
        let mut i = input(vec![ticket("ENG-1", TicketPhase::Building), verify]);
        assert_eq!(build(&i).stage, Stage::Build);
        assert_eq!(build(&i).parts.len(), 1, "the Verify ticket is no part");

        let run = i.run.as_mut().unwrap();
        run.tickets[0].phase = TicketPhase::Done;
        run.qa.rounds = 1;
        run.qa.phase = QaPhase::Failed;
        let mut fix = ticket("ENG-10", TicketPhase::Building);
        fix.role = TicketRole::Fix;
        run.tickets.push(fix);
        let b = build(&i);
        assert_eq!(b.stage, Stage::Verify, "fixing is part of verifying");
        assert!(b.parts[0].from_qa);

        i.run.as_mut().unwrap().qa.phase = QaPhase::Passed;
        assert_eq!(build(&i).stage, Stage::Accept);
    }

    #[test]
    fn without_a_run_untouched_tickets_are_still_being_shaped() {
        let mut i = ProjectStudioInput {
            tickets: vec![ticket("ENG-1", TicketPhase::Waiting)],
            ..Default::default()
        };
        i.tickets[0].state = TaskState::Todo;
        assert_eq!(build(&i).stage, Stage::Shape);
        i.tickets[0].state = TaskState::InProgress;
        let b = build(&i);
        assert_eq!((b.stage, b.parts[0].step), (Stage::Build, "in progress"));
    }
}
