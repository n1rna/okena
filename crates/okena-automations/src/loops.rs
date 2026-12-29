//! Loops: what the supervisor does about a looped session's PR, decided
//! from facts alone.
//!
//! Each minute the daemon reads the PR (one GraphQL call), looks at the
//! agent, and asks [`decide`] what to do. The answer is a short list of
//! [`LoopAction`]s: wake the agent with a nudge, arm auto-merge, ask a
//! reviewer, tell a person, or end the loop. No model is asked anything:
//! whether CI is green is a fact, and so is whether the agent has been told.
//!
//! The rules, in the order they are tried:
//!
//! - One nudge per new fact. A fact is remembered once told (a failing set on
//!   a head commit, a thread count, a conflict on a head commit, a "done"
//!   report), so the next minute does not repeat it.
//! - Only an idle agent is nudged; a working one is left to finish its turn,
//!   and the fact stays new until it stops.
//! - Waiting on CI, a reviewer or GitHub's merge spends nothing. The budget
//!   (`max_nudges`) counts nudges only, and running out ends the loop failed.
//! - While a revision of the spec is not through for its ticket the PR is
//!   held: auto-merge is not armed, one that is armed is disarmed, and a
//!   `reviewed` loop does not end.
//! - `reviewed` ends when the PR is approved, CI is green and no thread is
//!   open. `merged` ends only when GitHub says MERGED.
//! - A PR GitHub threw out of its merge queue goes to the agent, with what
//!   failed there. An agent that leaves the branch as it was has said it is
//!   not its fault, and the PR is queued again.
//! - What only a person can settle is a [`Question`]: it stays on the loop
//!   until the PR shows it was answered.
//!
//! See `docs/reference/automations.md#loops`.

use std::collections::BTreeMap;

use okena_core::agent_loop::{AgentLoop, LoopGoal, LoopPhase};
use okena_core::api::{CiStatus, MergeState, PrState, ReviewDecision};
use serde::{Deserialize, Serialize};

use crate::config::LoopsConfig;

/// Finished loops kept for status, newest last.
pub const FINISHED_KEPT: usize = 30;

/// Times a PR may be thrown out of the merge queue on one head commit before
/// a person is asked instead of queueing it again.
pub const MAX_QUEUE_EVICTIONS: u32 = 3;

/// How long the agent sits idle after hearing of an eviction, its branch
/// unchanged, before the PR is queued again.
const REQUEUE_AFTER_SECS: i64 = 3 * 60;

/// How long a PR ready for review may have nobody asked before you are told:
/// the agent, CODEOWNERS or a person may still ask someone.
const UNASKED_SECS: i64 = 5 * 60;

/// What the supervisor remembers of one looped session.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoopState {
    /// The agent session's project id.
    pub session: String,
    pub goal: LoopGoal,
    pub phase: LoopPhase,
    /// Unix seconds.
    pub started_at: i64,
    pub finished_at: Option<i64>,
    /// Why it ended, or the last thing it did.
    pub detail: String,
    /// Nudges sent, against `max_nudges`.
    pub nudges: u32,
    /// Where to look for the PR before one is known: a project run knows the
    /// branch it started the work on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<BranchRef>,
    /// The PR followed, once found.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr: Option<PrRef>,
    /// Facts the agent has already been told.
    pub nudged: Nudged,
    /// Auto-merge armed by this loop, so cancelling disarms only its own.
    pub auto_merge_armed: bool,
    /// The head commit auto-merge was last armed on. GitHub clears auto-merge
    /// in some cases (a merge-queue eviction); it is armed again once per
    /// new head, never once a minute.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub armed_sha: Option<String>,
    /// The reviewer asked (or found already asked), and when.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_requested_at: Option<i64>,
    /// The head commit the reviewer was last asked (or found asked) on. A
    /// reviewer who left the request list is asked again only on a newer
    /// head: once per push, never once a minute.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asked_sha: Option<String>,
    pub reminded: bool,
    pub escalated: bool,
    /// Since when the agent has been idle at its prompt, as seen by the ticks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_since: Option<i64>,
    /// The last tick the agent was seen working, or the loop started.
    pub last_activity: i64,
    /// Who the loop waits on: `agent`, `ci`, `reviewer` or `merge`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<String>,
    /// Since when the PR has been ready for review with nobody asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unasked_since: Option<i64>,
    /// The PR in GitHub's merge queue, as this loop has followed it.
    pub queue: QueueWatch,
    /// What only a person can settle, until it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<Question>,
}

/// What a loop remembers of its PR's merge queue.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueueWatch {
    /// The head commit this is about: a push starts over.
    pub head: String,
    /// The last removal looked at (its time), so each is acted on once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
    /// Evictions on `head`.
    pub evictions: u32,
    /// Thrown out, and not back in yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub out: Option<QueuedOut>,
}

/// An eviction the agent has to look at.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedOut {
    /// Why, in words.
    pub why: String,
    /// When the agent was told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told_at: Option<i64>,
}

/// Something only a person can settle. Unlike a notification it is kept, and
/// shown on the session, until the PR says it was settled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub kind: QuestionKind,
    pub text: String,
    /// Unix seconds.
    pub asked_at: i64,
}

/// What a question is about, which decides what answers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionKind {
    /// The reviewer has not reviewed: their review, or new work on the PR.
    Review,
    /// Nobody was asked to review: someone being asked.
    NobodyAsked,
    /// The PR stays out of the merge queue: back in it, or a push.
    Queue,
    /// The loop ended on its budget: the PR merged or closed.
    Budget,
    /// The loop ended on a closed PR: it merged or reopened.
    Closed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchRef {
    /// The repository's main checkout.
    pub repo_path: String,
    pub branch: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrRef {
    /// A checkout of the PR's repository, for `gh` to run in.
    pub repo_path: String,
    pub number: u32,
    pub url: String,
}

/// What the agent has been told, so each fact is told once.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Nudged {
    /// `<head sha>:<failing checks>` of the last CI failure told.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci: Option<String>,
    /// Unresolved threads told about. Falls with the count, so a thread
    /// opened after others were resolved is new again.
    pub threads: usize,
    /// Head commit a "changes requested" was told on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes_requested: Option<String>,
    /// Head commit a conflict was told on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict: Option<String>,
    /// Head commit "behind base" was told on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind: Option<String>,
    /// The `reported_at` of the "done" report last answered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<u64>,
    /// The idle stretch (its `idle_since`) a stall was told about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stalled: Option<i64>,
}

impl LoopState {
    pub fn new(session: &str, goal: LoopGoal, now: i64) -> Self {
        Self {
            session: session.to_string(),
            goal,
            started_at: now,
            last_activity: now,
            ..Self::default()
        }
    }

    /// What the session's card shows.
    pub fn summary(&self, config: &LoopsConfig) -> AgentLoop {
        AgentLoop {
            goal: self.goal,
            phase: self.phase,
            nudges: self.nudges,
            max_nudges: config.max_nudges,
            waiting_on: if self.phase.is_finished() {
                None
            } else {
                self.waiting_on.clone()
            },
            detail: Some(self.detail.clone()).filter(|d| !d.is_empty()),
            pr_url: self.pr.as_ref().map(|p| p.url.clone()),
            reviewer: self.reviewer.clone(),
            question: self.question.as_ref().map(|q| q.text.clone()),
        }
    }
}

/// A PR as one read of it says.
#[derive(Clone, Debug, PartialEq)]
pub struct PrFacts {
    pub number: u32,
    pub url: String,
    pub state: PrState,
    pub head_sha: String,
    pub base: String,
    pub author: String,
    pub merge_state: MergeState,
    pub review_decision: Option<ReviewDecision>,
    /// Approved: the review decision says so, or, on a repo that requires no
    /// review, someone's latest review approves.
    pub approved: bool,
    pub unresolved_threads: usize,
    /// `None`: no checks at all.
    pub ci: Option<CiStatus>,
    /// Checks still running.
    pub pending: usize,
    /// Names of the failing checks, sorted.
    pub failing: Vec<String>,
    /// Actions run ids behind the failing checks, for their logs.
    pub failing_runs: Vec<u64>,
    pub auto_merge: bool,
    /// Logins whose review is requested and not yet given.
    pub requested_reviewers: Vec<String>,
    /// A team's review is requested: someone is asked, though nobody by name.
    pub team_requested: bool,
    /// When the head commit was made, as GitHub writes times (UTC).
    pub committed_at: String,
    /// Sitting in GitHub's merge queue.
    pub in_queue: bool,
    /// The last thing its merge queue did, when that was taking it out
    /// without merging it.
    pub eviction: Option<Eviction>,
}

/// A PR taken out of the merge queue without being merged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Eviction {
    /// When, as GitHub writes times (UTC): also what identifies it.
    pub at: String,
    /// GitHub's word for why: `failed_checks`, `merge_conflict`, …
    pub reason: String,
    /// The person who took it out; `None` when the queue did.
    pub by: Option<String>,
    /// The checks that failed on the queue's own merge commit, sorted.
    pub failing: Vec<String>,
    /// Actions run ids behind them, for their logs.
    pub failing_runs: Vec<u64>,
}

impl Eviction {
    fn why(&self, base: &str) -> String {
        match self.reason.as_str() {
            "failed_checks" => "its checks failed there".into(),
            "merge_conflict" => {
                format!("it conflicts with `{base}` or with a pull request ahead of it")
            }
            "" => "GitHub does not say why".into(),
            other => other.replace('_', " "),
        }
    }

    /// [`Self::why`], with the failing checks named.
    fn why_named(&self, base: &str) -> String {
        let why = self.why(base);
        if self.failing.is_empty() {
            why
        } else {
            format!("{why} ({})", self.failing.join(", "))
        }
    }
}

/// The agent, as the daemon sees it this minute.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgentFacts {
    /// The session was closed or deleted.
    pub gone: bool,
    /// Idle at its prompt: its turn has ended.
    pub idle: bool,
    /// It reported `done` or `ready_for_review`: the report's `reported_at`
    /// (0 when unstamped).
    pub claimed_done: Option<u64>,
    /// It is waiting for an answer from you.
    pub asking: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Observed {
    /// Unix seconds.
    pub now: i64,
    pub agent: AgentFacts,
    /// `None`: no PR found for the session yet.
    pub pr: Option<PrFacts>,
    /// A spec revision the agent has not confirmed holds the merge
    /// (`okena_core::factory::Revision::holds_merge`).
    pub held: bool,
}

/// The loop's detail while its merge is held.
const HELD: &str = "held: a revision of the spec is not through for its ticket";

/// Which nudge: each is a flow in the knowledge store (`loop-*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NudgeKind {
    CiFailed,
    Review,
    Conflict,
    Behind,
    /// Thrown out of the merge queue.
    Queue,
    NotDone,
    Stalled,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LoopAction {
    /// Wake the agent with this flow. For `CiFailed` and `Queue` the daemon
    /// fills `log` from `runs` before rendering.
    Nudge {
        kind: NudgeKind,
        vars: BTreeMap<&'static str, String>,
        runs: Vec<u64>,
    },
    /// `gh pr merge --auto --<method>`.
    ArmAutoMerge,
    /// `gh pr merge --disable-auto`.
    DisarmAutoMerge,
    /// `gh pr edit --add-reviewer <login>`.
    RequestReviewer(String),
    /// A comment on the PR mentioning the reviewer.
    RemindReviewer(String),
    /// Tell a person: a notification.
    Escalate(String),
    /// The loop ended in this phase.
    Finished(LoopPhase),
}

/// What to do this minute. Updates `state` as if every action is carried
/// out: a nudge counts once decided, so a failure to deliver one is not
/// retried every minute.
///
/// `rotation` is the shared cursor into `config.merge.reviewers`, so loops
/// take turns asking each reviewer.
pub fn decide(
    state: &mut LoopState,
    config: &LoopsConfig,
    observed: &Observed,
    rotation: &mut usize,
) -> Vec<LoopAction> {
    if state.phase.is_finished() {
        return Vec::new();
    }
    let now = observed.now;
    let mut out = Vec::new();

    if observed.agent.gone {
        if state.auto_merge_armed {
            out.push(LoopAction::DisarmAutoMerge);
            state.auto_merge_armed = false;
        }
        finish(
            state,
            LoopPhase::Cancelled,
            "the session was closed",
            now,
            &mut out,
        );
        return out;
    }

    if observed.agent.idle {
        state.idle_since.get_or_insert(now);
    } else {
        state.idle_since = None;
        state.last_activity = now;
    }

    let Some(pr) = &observed.pr else {
        state.question = None;
        state.phase = LoopPhase::Implementing;
        state.waiting_on = Some("agent".into());
        let missing = vec![
            "no pull request is open for this work yet: run the checks that cover what you changed, commit, push and open one".to_string(),
        ];
        let base = BTreeMap::from([
            ("pr", "this session's pull request".to_string()),
            ("number", String::new()),
            ("url", "not opened yet".to_string()),
        ]);
        nudge_agent(
            state, config, observed, None, &missing, &missing, base, &mut out,
        );
        return out;
    };

    match pr.state {
        PrState::Merged => {
            state.auto_merge_armed = false;
            finish(state, LoopPhase::Merged, "the PR merged", now, &mut out);
            return out;
        }
        PrState::Closed => {
            state.auto_merge_armed = false;
            let text = format!(
                "PR #{} ({}) was closed without merging; its loop has stopped.",
                pr.number, pr.url
            );
            ask(state, QuestionKind::Closed, text, now, &mut out);
            finish(
                state,
                LoopPhase::Failed,
                "the PR was closed without merging",
                now,
                &mut out,
            );
            return out;
        }
        PrState::Open | PrState::Draft => {}
    }

    if matches!(pr.ci, Some(CiStatus::Success | CiStatus::Failure))
        || state.phase == LoopPhase::CiAndReviews
    {
        state.phase = LoopPhase::CiAndReviews;
    } else {
        state.phase = LoopPhase::PrOpen;
    }
    state.nudged.threads = state.nudged.threads.min(pr.unresolved_threads);

    let draft = pr.state == PrState::Draft;
    let ci_green = matches!(pr.ci, None | Some(CiStatus::Success));
    let ci_failed = pr.ci == Some(CiStatus::Failure) && pr.pending == 0;
    let ci_running = pr.pending > 0 && !ci_failed;
    let conflicting = pr.merge_state == MergeState::Conflicting;
    let behind = pr.merge_state == MergeState::Behind;
    let changes_requested = pr.review_decision == Some(ReviewDecision::ChangesRequested);

    if observed.held {
        // Whoever armed it: the PR is not what the spec asks for any more.
        if pr.auto_merge || state.auto_merge_armed {
            out.push(LoopAction::DisarmAutoMerge);
            state.auto_merge_armed = false;
        }
        // Armed again on the same head once it is let go.
        state.armed_sha = None;
        state.detail = HELD.to_string();
    } else if state.detail == HELD {
        state.detail.clear();
    }

    if state.goal == LoopGoal::Reviewed
        && !observed.held
        && pr.approved
        && ci_green
        && pr.unresolved_threads == 0
        && !conflicting
        && !draft
    {
        finish(
            state,
            LoopPhase::Done,
            "approved, green, no open threads",
            now,
            &mut out,
        );
        return out;
    }

    follow_queue(state, pr, now, &mut out);

    // What the agent has to do, and what everyone else does.
    let mut for_agent = Vec::new();
    // Once told it is with the agent, whose answer may be to leave the
    // branch alone: that is not work left undone.
    if let Some(QueuedOut { why, told_at: None }) = &state.queue.out {
        for_agent.push(format!("it was taken out of the merge queue: {why}"));
    }
    if draft {
        for_agent.push("the PR is still a draft".to_string());
    }
    if conflicting {
        for_agent.push(format!("it conflicts with `{}`", pr.base));
    }
    if ci_failed {
        for_agent.push(format!("CI is failing: {}", pr.failing.join(", ")));
    }
    if pr.unresolved_threads > 0 {
        for_agent.push(format!(
            "{} unresolved review thread(s)",
            pr.unresolved_threads
        ));
    }
    if changes_requested {
        for_agent.push("a reviewer requested changes".to_string());
    }
    if behind {
        for_agent.push(format!("it is behind `{}`", pr.base));
    }
    let mut waiting = Vec::new();
    if ci_running || pr.ci == Some(CiStatus::Pending) {
        waiting.push("CI is still running".to_string());
    }
    if !pr.approved && !changes_requested {
        waiting.push("no approving review yet".to_string());
    }
    if state.goal == LoopGoal::Merged && waiting.is_empty() && for_agent.is_empty() {
        waiting.push("GitHub has not merged it yet".to_string());
    }
    settle_question(state, pr, for_agent.is_empty());
    state.waiting_on = Some(
        if !for_agent.is_empty() || state.queue.out.is_some() || observed.held {
            "agent"
        } else if ci_running || pr.ci == Some(CiStatus::Pending) {
            "ci"
        } else if !pr.approved {
            "reviewer"
        } else {
            "merge"
        }
        .to_string(),
    );

    // Supervisor chores, which never spend the budget.
    let requeue = for_agent.is_empty() && agent_left_it(state, &observed.agent, now);
    if state.goal == LoopGoal::Merged
        && !observed.held
        && !draft
        && !pr.auto_merge
        && !pr.in_queue
        && (requeue
            || state.queue.out.is_none()
                && state.armed_sha.as_deref() != Some(pr.head_sha.as_str()))
    {
        out.push(LoopAction::ArmAutoMerge);
        state.auto_merge_armed = true;
        state.armed_sha = Some(pr.head_sha.clone());
        state.queue.out = None;
    }
    if !pr.approved && !draft {
        // Ready for the reviewer to look again: green, nothing open, and a
        // "changes requested" answered by a push since it was told.
        let ready_again = ci_green
            && pr.pending == 0
            && pr.unresolved_threads == 0
            && !conflicting
            && (!changes_requested
                || state
                    .nudged
                    .changes_requested
                    .as_deref()
                    .is_some_and(|told| told != pr.head_sha));
        reviewer_ladder(
            state,
            config,
            pr,
            rotation,
            for_agent.is_empty(),
            ready_again,
            now,
            &mut out,
        );
    }

    let mut missing = for_agent.clone();
    missing.extend(waiting);
    let base = BTreeMap::from([
        ("pr", format!("PR #{}", pr.number)),
        ("number", pr.number.to_string()),
        ("url", pr.url.clone()),
    ]);
    nudge_agent(
        state,
        config,
        observed,
        Some(pr),
        &for_agent,
        &missing,
        base,
        &mut out,
    );
    out
}

/// Tell a person, and keep it on the loop until it is settled.
fn ask(
    state: &mut LoopState,
    kind: QuestionKind,
    text: String,
    now: i64,
    out: &mut Vec<LoopAction>,
) {
    out.push(LoopAction::Escalate(text.clone()));
    state.question = Some(Question {
        kind,
        text,
        asked_at: now,
    });
}

/// Drop the question once the PR shows it was settled.
fn settle_question(state: &mut LoopState, pr: &PrFacts, nothing_for_agent: bool) {
    let Some(q) = &state.question else {
        return;
    };
    let review_moved = pr.approved || !nothing_for_agent || !ci_ready(pr);
    let settled = match q.kind {
        QuestionKind::Review => review_moved,
        QuestionKind::NobodyAsked => {
            review_moved || pr.team_requested || !pr.requested_reviewers.is_empty()
        }
        // `follow_queue` drops it: back in the queue, or a push.
        QuestionKind::Queue => false,
        QuestionKind::Budget | QuestionKind::Closed => true,
    };
    if settled {
        state.question = None;
        // Waiting on the same reviewer again after this is asked anew.
        state.escalated = false;
        state.unasked_since = None;
    }
}

/// Whether an ended loop's question is settled, by its PR's state now.
/// `None`: the PR is gone.
pub fn settle_ended(state: &mut LoopState, session_gone: bool, pr: Option<PrState>) {
    let Some(q) = &state.question else {
        return;
    };
    let settled = session_gone
        || match (q.kind, pr) {
            (_, None | Some(PrState::Merged)) => true,
            (QuestionKind::Closed, Some(s)) => s != PrState::Closed,
            (_, Some(s)) => s == PrState::Closed,
        };
    if settled {
        state.question = None;
    }
}

fn ci_ready(pr: &PrFacts) -> bool {
    matches!(pr.ci, None | Some(CiStatus::Success)) && pr.pending == 0
}

/// Follow the PR through GitHub's merge queue. A new eviction is put to the
/// agent ([`QueueWatch::out`]), or to a person when someone took the PR out
/// by hand or it keeps being thrown out on one head commit.
fn follow_queue(state: &mut LoopState, pr: &PrFacts, now: i64, out: &mut Vec<LoopAction>) {
    if state.goal != LoopGoal::Merged {
        // Nobody queued it for this loop; one raised to `merged` looks afresh.
        state.queue = QueueWatch::default();
        return;
    }
    let pushed = !state.queue.head.is_empty() && state.queue.head != pr.head_sha;
    if state.queue.head != pr.head_sha {
        state.queue.head.clone_from(&pr.head_sha);
        state.queue.evictions = 0;
        state.queue.out = None;
    }
    let back_in = pr.in_queue || pr.auto_merge;
    if back_in {
        state.queue.out = None;
    }
    if (back_in || pushed)
        && state
            .question
            .as_ref()
            .is_some_and(|q| q.kind == QuestionKind::Queue)
    {
        state.question = None;
    }

    let Some(e) = &pr.eviction else {
        return;
    };
    if state.queue.seen.as_ref() == Some(&e.at) {
        return;
    }
    state.queue.seen = Some(e.at.clone());
    // Old news: back in already, or about a commit since replaced. (A push
    // takes a queued PR out by itself, in the pusher's name.)
    if back_in || pushed || e.at <= pr.committed_at {
        return;
    }
    if let Some(who) = &e.by {
        // Before this loop queued it, a loop set since says to go on.
        if state.armed_sha.is_some() {
            let text = format!(
                "@{who} took PR #{} ({}) out of the merge queue. Queue it again on GitHub to go on, or stop its loop.",
                pr.number, pr.url
            );
            ask(state, QuestionKind::Queue, text, now, out);
        }
        return;
    }
    state.queue.evictions += 1;
    let why = e.why_named(&pr.base);
    if state.queue.evictions >= MAX_QUEUE_EVICTIONS {
        let text = format!(
            "PR #{} ({}) was thrown out of the merge queue {} times on the same commit: {why}. Queue it again on GitHub to go on, or stop its loop.",
            pr.number, pr.url, state.queue.evictions
        );
        ask(state, QuestionKind::Queue, text, now, out);
        return;
    }
    state.queue.out = Some(QueuedOut { why, told_at: None });
}

/// GitHub refused auto-merge ([`LoopAction::ArmAutoMerge`] failed). On a PR
/// the queue threw out nothing else would put it back, so that is for a
/// person; otherwise it can still be merged by hand once reviewed.
pub fn arming_failed(state: &mut LoopState, error: &str, now: i64) -> Vec<LoopAction> {
    let mut out = Vec::new();
    state.auto_merge_armed = false;
    state.detail = format!("could not arm auto-merge: {error}");
    if state.queue.evictions > 0
        && let Some(pr) = &state.pr
    {
        let text = format!(
            "PR #{} ({}) was thrown out of the merge queue and could not be put back: {error}. Queue it again on GitHub to go on, or stop its loop.",
            pr.number, pr.url
        );
        ask(state, QuestionKind::Queue, text, now, &mut out);
    }
    out
}

/// The agent heard of the eviction, stopped, and left the branch as it was:
/// not its change's fault, by its own account.
fn agent_left_it(state: &LoopState, agent: &AgentFacts, now: i64) -> bool {
    state
        .queue
        .out
        .as_ref()
        .is_some_and(|o| o.told_at.is_some())
        && agent.idle
        && !agent.asking
        && state
            .idle_since
            .is_some_and(|since| now - since >= REQUEUE_AFTER_SECS)
}

/// Ask a reviewer once CI allows, remind, then tell a person. A reviewer
/// who has left the request list without approving (they reviewed, or a
/// push dismissed their approval) is asked again once the PR is
/// `ready_again` on a newer head than the one they were asked on.
#[allow(clippy::too_many_arguments)]
fn reviewer_ladder(
    state: &mut LoopState,
    config: &LoopsConfig,
    pr: &PrFacts,
    rotation: &mut usize,
    nothing_for_agent: bool,
    ready_again: bool,
    now: i64,
    out: &mut Vec<LoopAction>,
) {
    let merge = &config.merge;
    match (&state.reviewer, state.review_requested_at) {
        (None, _) => {
            // Someone is already asked (CODEOWNERS, the agent, a person):
            // follow them rather than asking another.
            if let Some(login) = pr.requested_reviewers.first() {
                state.reviewer = Some(login.clone());
                state.review_requested_at = Some(now);
                state.asked_sha = Some(pr.head_sha.clone());
                return;
            }
            if merge.wait_for_ci_before_review && !ci_ready(pr) {
                return;
            }
            let Some(login) = next_in_rotation(&merge.reviewers, &pr.author, *rotation) else {
                nobody_to_ask(state, pr, nothing_for_agent, now, out);
                return;
            };
            *rotation = rotation.wrapping_add(1);
            out.push(LoopAction::RequestReviewer(login.clone()));
            state.reviewer = Some(login);
            state.review_requested_at = Some(now);
            state.asked_sha = Some(pr.head_sha.clone());
        }
        (Some(login), Some(_))
            if ready_again
                && !pr
                    .requested_reviewers
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case(login))
                && state.asked_sha.as_deref() != Some(pr.head_sha.as_str()) =>
        {
            let login = login.clone();
            out.push(LoopAction::RequestReviewer(login.clone()));
            state.asked_sha = Some(pr.head_sha.clone());
            state.review_requested_at = Some(now);
            state.reminded = false;
            state.escalated = false;
            state.question = None;
            state.detail = format!("review asked again from @{login}");
        }
        (Some(login), Some(at)) => {
            // Only while the PR is truly waiting on them: a red PR or open
            // threads are the agent's to fix first.
            if !(nothing_for_agent && ci_ready(pr)) {
                return;
            }
            let minutes = (now - at) / 60;
            if !state.reminded && minutes >= merge.remind_minutes as i64 {
                state.reminded = true;
                out.push(LoopAction::RemindReviewer(login.clone()));
            }
            if !state.escalated && minutes >= merge.escalate_minutes as i64 {
                state.escalated = true;
                let text = format!(
                    "PR #{} ({}) has waited {} for a review from @{login}. CI is green and nothing is left for the agent.",
                    pr.number,
                    pr.url,
                    duration(minutes)
                );
                ask(state, QuestionKind::Review, text, now, out);
            }
        }
        (Some(_), None) => state.review_requested_at = Some(now),
    }
}

/// The PR is ready for a review and the loop has nobody to ask for one: a
/// person has to pick someone, or it waits forever.
fn nobody_to_ask(
    state: &mut LoopState,
    pr: &PrFacts,
    nothing_for_agent: bool,
    now: i64,
    out: &mut Vec<LoopAction>,
) {
    // A repository that requires no review merges without one.
    let needed = state.goal == LoopGoal::Reviewed
        || pr.review_decision == Some(ReviewDecision::ReviewRequired);
    if !needed || pr.team_requested || !nothing_for_agent || !ci_ready(pr) {
        state.unasked_since = None;
        return;
    }
    let since = *state.unasked_since.get_or_insert(now);
    if state.question.is_none() && now - since >= UNASKED_SECS {
        let text = format!(
            "PR #{} ({}) is ready for review, but nobody is asked: no reviewers are set for loops on this machine. Ask someone, and the loop follows them.",
            pr.number, pr.url
        );
        ask(state, QuestionKind::NobodyAsked, text, now, out);
    }
}

/// The login the shared rotation asks next for a PR by `author`: the
/// configured reviewers, blanks and the author left out, taken in turn by
/// `rotation`. `None` when nobody is left. Advancing `rotation` is the
/// caller's, once it has asked.
pub fn next_in_rotation(reviewers: &[String], author: &str, rotation: usize) -> Option<String> {
    let candidates: Vec<&String> = reviewers
        .iter()
        .filter(|r| !r.trim().is_empty() && !r.eq_ignore_ascii_case(author))
        .collect();
    if candidates.is_empty() {
        return None;
    }
    Some(candidates[rotation % candidates.len()].trim().to_string())
}

/// A review a person asked for by hand ([`crate::review_request`]): the loop
/// is raised to `merged` and follows `login` from now, so the rotation asks
/// nobody else and reminders count from now. Returns what raising the goal
/// takes (nothing: only leaving `merged` disarms).
pub fn adopt_reviewer(state: &mut LoopState, login: &str, now: i64) -> Vec<LoopAction> {
    let out = set_goal(state, LoopGoal::Merged);
    state.reviewer = Some(login.to_string());
    state.review_requested_at = Some(now);
    state.reminded = false;
    state.escalated = false;
    state.question = None;
    state.detail = format!("review requested from @{login}");
    out
}

/// At most one nudge, the most blocking new fact first, and only to an idle
/// agent.
#[allow(clippy::too_many_arguments)]
fn nudge_agent(
    state: &mut LoopState,
    config: &LoopsConfig,
    observed: &Observed,
    pr: Option<&PrFacts>,
    for_agent: &[String],
    missing: &[String],
    mut vars: BTreeMap<&'static str, String>,
    out: &mut Vec<LoopAction>,
) {
    if !observed.agent.idle {
        return;
    }
    let now = observed.now;
    let head = pr.map(|p| p.head_sha.clone()).unwrap_or_default();
    let mut chosen: Option<(NudgeKind, Vec<u64>)> = None;

    if let Some(pr) = pr {
        let ci_failed = pr.ci == Some(CiStatus::Failure) && pr.pending == 0;
        let ci_key = format!("{}:{}", pr.head_sha, pr.failing.join(","));
        let changes_requested = pr.review_decision == Some(ReviewDecision::ChangesRequested);
        if pr.merge_state == MergeState::Conflicting
            && state.nudged.conflict.as_deref() != Some(&head)
        {
            state.nudged.conflict = Some(head.clone());
            // Also what the queue would have said.
            if let Some(o) = &mut state.queue.out {
                o.told_at = Some(now);
            }
            vars.insert("base", pr.base.clone());
            chosen = Some((NudgeKind::Conflict, Vec::new()));
        } else if let Some(o) = &mut state.queue.out
            && o.told_at.is_none()
            && let Some(e) = &pr.eviction
        {
            o.told_at = Some(now);
            vars.insert("base", pr.base.clone());
            vars.insert("reason", e.why(&pr.base));
            vars.insert(
                "checks",
                if e.failing.is_empty() {
                    String::new()
                } else {
                    format!(
                        "\n\nFailing checks in the queue's run:\n{}",
                        bullets(&e.failing)
                    )
                },
            );
            vars.insert("log", String::new());
            chosen = Some((NudgeKind::Queue, e.failing_runs.clone()));
        } else if ci_failed && state.nudged.ci.as_deref() != Some(&ci_key) {
            state.nudged.ci = Some(ci_key);
            vars.insert("checks", bullets(&pr.failing));
            vars.insert("log", String::new());
            chosen = Some((NudgeKind::CiFailed, pr.failing_runs.clone()));
        } else if pr.unresolved_threads > state.nudged.threads
            || (changes_requested && state.nudged.changes_requested.as_deref() != Some(&head))
        {
            state.nudged.threads = pr.unresolved_threads;
            if changes_requested {
                state.nudged.changes_requested = Some(head.clone());
            }
            vars.insert("count", pr.unresolved_threads.to_string());
            vars.insert(
                "decision",
                if changes_requested {
                    ", and a reviewer requested changes".to_string()
                } else {
                    String::new()
                },
            );
            chosen = Some((NudgeKind::Review, Vec::new()));
        } else if pr.merge_state == MergeState::Behind
            && state.nudged.behind.as_deref() != Some(&head)
        {
            state.nudged.behind = Some(head.clone());
            vars.insert("base", pr.base.clone());
            chosen = Some((NudgeKind::Behind, Vec::new()));
        }
    }

    if chosen.is_none()
        && let Some(report) = observed.agent.claimed_done
        && state.nudged.report != Some(report)
    {
        // Answered either way; but stopping to wait on others is right,
        // and is not worth a nudge.
        state.nudged.report = Some(report);
        if !for_agent.is_empty() {
            vars.insert("goal", state.goal.label().to_string());
            vars.insert("missing", bullets(missing));
            chosen = Some((NudgeKind::NotDone, Vec::new()));
        }
    }

    if chosen.is_none()
        && !for_agent.is_empty()
        && let Some(since) = state.idle_since
        && now - since >= config.stall_minutes as i64 * 60
        && state.nudged.stalled != Some(since)
    {
        state.nudged.stalled = Some(since);
        vars.insert("goal", state.goal.label().to_string());
        vars.insert("missing", bullets(missing));
        vars.insert("minutes", ((now - since) / 60).to_string());
        chosen = Some((NudgeKind::Stalled, Vec::new()));
    }

    let Some((kind, runs)) = chosen else {
        return;
    };
    if state.nudges >= config.max_nudges {
        let text = format!(
            "The loop on {} spent its {} nudges and stopped: {}",
            vars.get("pr").cloned().unwrap_or_default(),
            config.max_nudges,
            for_agent.join("; ")
        );
        ask(state, QuestionKind::Budget, text, now, out);
        if state.auto_merge_armed {
            out.push(LoopAction::DisarmAutoMerge);
            state.auto_merge_armed = false;
        }
        finish(state, LoopPhase::Failed, "nudge budget spent", now, out);
        return;
    }
    state.nudges += 1;
    // A report the nudge answers is answered.
    if let Some(report) = observed.agent.claimed_done {
        state.nudged.report = Some(report);
    }
    // The agent is woken now; a stall counts from here.
    state.idle_since = Some(now);
    state.detail = format!("nudged: {}", kind_label(kind));
    out.push(LoopAction::Nudge { kind, vars, runs });
}

/// Stop the loop by hand. Disarms the auto-merge it armed.
pub fn cancel(state: &mut LoopState, now: i64) -> Vec<LoopAction> {
    let mut out = Vec::new();
    if state.phase.is_finished() {
        return out;
    }
    if state.auto_merge_armed {
        out.push(LoopAction::DisarmAutoMerge);
        state.auto_merge_armed = false;
    }
    finish(
        state,
        LoopPhase::Cancelled,
        "stopped by hand",
        now,
        &mut out,
    );
    out
}

/// Change a running loop's goal. Leaving `merged` disarms its auto-merge.
pub fn set_goal(state: &mut LoopState, goal: LoopGoal) -> Vec<LoopAction> {
    let mut out = Vec::new();
    if state.goal == LoopGoal::Merged && goal != LoopGoal::Merged && state.auto_merge_armed {
        out.push(LoopAction::DisarmAutoMerge);
        state.auto_merge_armed = false;
    }
    if state.goal != goal {
        state.armed_sha = None;
    }
    // Setting it again is the answer to "queue it again, or stop?".
    if state
        .question
        .as_ref()
        .is_some_and(|q| q.kind == QuestionKind::Queue)
    {
        state.question = None;
        state.armed_sha = None;
        state.queue.evictions = 0;
    }
    state.goal = goal;
    out
}

fn finish(state: &mut LoopState, phase: LoopPhase, why: &str, now: i64, out: &mut Vec<LoopAction>) {
    state.phase = phase;
    state.finished_at = Some(now);
    state.detail = why.to_string();
    state.waiting_on = None;
    // A loop that failed leaves its question; any other end settles it.
    if phase != LoopPhase::Failed {
        state.question = None;
    }
    out.push(LoopAction::Finished(phase));
}

pub fn kind_label(kind: NudgeKind) -> &'static str {
    match kind {
        NudgeKind::CiFailed => "CI failed",
        NudgeKind::Review => "review threads",
        NudgeKind::Conflict => "conflicts",
        NudgeKind::Behind => "behind base",
        NudgeKind::Queue => "out of the merge queue",
        NudgeKind::NotDone => "not done yet",
        NudgeKind::Stalled => "stalled",
    }
}

fn bullets(items: &[String]) -> String {
    items
        .iter()
        .map(|i| format!("- {i}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn duration(minutes: i64) -> String {
    if minutes < 60 {
        format!("{minutes} min")
    } else if minutes % 60 == 0 {
        format!("{} h", minutes / 60)
    } else {
        format!("{} h {} min", minutes / 60, minutes % 60)
    }
}

/// Keep running loops, those with a question open, and the newest finished
/// ones.
pub fn prune(loops: &mut Vec<LoopState>) {
    let over = |l: &LoopState| l.phase.is_finished() && l.question.is_none();
    let finished = loops.iter().filter(|l| over(l)).count();
    let mut drop = finished.saturating_sub(FINISHED_KEPT);
    if drop == 0 {
        return;
    }
    loops.sort_by_key(|l| (l.phase.is_finished(), l.finished_at.unwrap_or(0)));
    loops.retain(|l| {
        if drop > 0 && over(l) {
            drop -= 1;
            false
        } else {
            true
        }
    });
}

/// Everything a tick reads of a PR, in one GraphQL request.
pub const PR_FACTS_QUERY: &str = r#"
query LoopPr($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      number url state isDraft headRefOid baseRefName mergeable mergeStateStatus reviewDecision
      author { login }
      autoMergeRequest { enabledAt }
      latestReviews(first: 30) { nodes { state } }
      reviewRequests(first: 20) { nodes { requestedReviewer { ... on User { login } ... on Team { slug } } } }
      mergeQueueEntry { state }
      timelineItems(last: 1, itemTypes: [ADDED_TO_MERGE_QUEUE_EVENT, REMOVED_FROM_MERGE_QUEUE_EVENT]) { nodes {
        __typename
        ... on RemovedFromMergeQueueEvent {
          createdAt reason actor { __typename login }
          beforeCommit { statusCheckRollup { contexts(first: 100) { nodes {
            __typename
            ... on CheckRun { name status conclusion detailsUrl }
            ... on StatusContext { context state }
          } } } }
        }
      } }
      reviewThreads(first: 100) { nodes { isResolved } }
      commits(last: 1) { nodes { commit { committedDate statusCheckRollup { contexts(first: 100) { nodes {
        __typename
        ... on CheckRun { name status conclusion detailsUrl }
        ... on StatusContext { context state }
      } } } } } }
    }
  }
}"#;

/// `owner`, `name` and number of a PR from its URL.
pub fn parse_pr_url(url: &str) -> Option<(String, String, u32)> {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let mut parts = rest.split('/');
    let _host = parts.next()?;
    let owner = parts.next()?.to_string();
    let name = parts.next()?.to_string();
    (parts.next()? == "pull").then_some(())?;
    let number = parts.next()?.parse().ok()?;
    Some((owner, name, number))
}

/// [`PrFacts`] from the answer to [`PR_FACTS_QUERY`].
pub fn parse_pr_facts(answer: &serde_json::Value) -> Option<PrFacts> {
    let pr = answer
        .pointer("/data/repository/pullRequest")
        .filter(|p| !p.is_null())?;
    let s = |key: &str| pr.get(key).and_then(|v| v.as_str()).unwrap_or_default();
    let draft = pr.get("isDraft").and_then(|v| v.as_bool()).unwrap_or(false);
    let state = match s("state") {
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        _ if draft => PrState::Draft,
        _ => PrState::Open,
    };
    let merge_state = match (s("mergeable"), s("mergeStateStatus")) {
        ("CONFLICTING", _) | (_, "DIRTY") => MergeState::Conflicting,
        (_, "BEHIND") => MergeState::Behind,
        ("MERGEABLE", _) => MergeState::Clean,
        _ => MergeState::Unknown,
    };
    let review_decision = match s("reviewDecision") {
        "APPROVED" => Some(ReviewDecision::Approved),
        "CHANGES_REQUESTED" => Some(ReviewDecision::ChangesRequested),
        "REVIEW_REQUIRED" => Some(ReviewDecision::ReviewRequired),
        "" => None,
        _ => Some(ReviewDecision::Other),
    };
    let nodes = |path: &str| {
        pr.pointer(path)
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
    };
    let approved = match review_decision {
        Some(ReviewDecision::Approved) => true,
        None => nodes("/latestReviews/nodes")
            .iter()
            .any(|r| r["state"] == "APPROVED"),
        _ => false,
    };
    let unresolved_threads = nodes("/reviewThreads/nodes")
        .iter()
        .filter(|t| t["isResolved"] == false)
        .count();
    let requested_reviewers = nodes("/reviewRequests/nodes")
        .iter()
        .filter_map(|r| r.pointer("/requestedReviewer/login")?.as_str())
        .map(str::to_string)
        .collect();
    let team_requested = nodes("/reviewRequests/nodes")
        .iter()
        .any(|r| r.pointer("/requestedReviewer/slug").is_some());

    let Checks {
        ci,
        pending,
        failing,
        failing_runs,
    } = read_checks(&nodes(
        "/commits/nodes/0/commit/statusCheckRollup/contexts/nodes",
    ));
    let eviction = nodes("/timelineItems/nodes")
        .last()
        .filter(|e| e["__typename"] == "RemovedFromMergeQueueEvent" && e["reason"] != "merged")
        .map(|e| {
            let text = |path: &str| {
                e.pointer(path)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string()
            };
            let checks = read_checks(
                e.pointer("/beforeCommit/statusCheckRollup/contexts/nodes")
                    .and_then(|v| v.as_array())
                    .map_or(&[], Vec::as_slice),
            );
            Eviction {
                at: text("/createdAt"),
                reason: text("/reason"),
                by: (text("/actor/__typename") == "User").then(|| text("/actor/login")),
                failing: checks.failing,
                failing_runs: checks.failing_runs,
            }
        });

    Some(PrFacts {
        number: pr.get("number").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
        url: s("url").to_string(),
        state,
        head_sha: s("headRefOid").to_string(),
        base: s("baseRefName").to_string(),
        author: pr
            .pointer("/author/login")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        merge_state,
        review_decision,
        approved,
        unresolved_threads,
        ci,
        pending,
        failing,
        failing_runs,
        auto_merge: pr.get("autoMergeRequest").is_some_and(|v| !v.is_null()),
        requested_reviewers,
        team_requested,
        committed_at: pr
            .pointer("/commits/nodes/0/commit/committedDate")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        in_queue: pr.get("mergeQueueEntry").is_some_and(|v| !v.is_null()),
        eviction,
    })
}

/// A commit's checks, added up.
struct Checks {
    ci: Option<CiStatus>,
    pending: usize,
    failing: Vec<String>,
    failing_runs: Vec<u64>,
}

/// Add up a status rollup's contexts.
fn read_checks(contexts: &[serde_json::Value]) -> Checks {
    let (mut passed, mut pending) = (0, 0);
    let mut failing = Vec::new();
    let mut failing_runs = Vec::new();
    for c in contexts {
        let get = |k: &str| c.get(k).and_then(|v| v.as_str()).unwrap_or_default();
        match get("__typename") {
            "CheckRun" => {
                if get("status") != "COMPLETED" {
                    pending += 1;
                } else if matches!(
                    get("conclusion"),
                    "FAILURE" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" | "STARTUP_FAILURE"
                ) {
                    failing.push(get("name").to_string());
                    if let Some(id) = run_id(get("detailsUrl"))
                        && !failing_runs.contains(&id)
                    {
                        failing_runs.push(id);
                    }
                } else {
                    passed += 1;
                }
            }
            "StatusContext" => match get("state") {
                "FAILURE" | "ERROR" => failing.push(get("context").to_string()),
                "PENDING" | "EXPECTED" => pending += 1,
                _ => passed += 1,
            },
            _ => {}
        }
    }
    failing.sort();
    failing.dedup();
    let ci = if !failing.is_empty() {
        Some(CiStatus::Failure)
    } else if pending > 0 {
        Some(CiStatus::Pending)
    } else if passed > 0 {
        Some(CiStatus::Success)
    } else {
        None
    };

    Checks {
        ci,
        pending,
        failing,
        failing_runs,
    }
}

/// The run id in an Actions job URL: `…/actions/runs/<id>/job/<id>`.
fn run_id(url: &str) -> Option<u64> {
    let (_, rest) = url.split_once("/actions/runs/")?;
    rest.split('/').next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60;

    fn config() -> LoopsConfig {
        let mut c = LoopsConfig::default();
        c.merge.reviewers = vec!["alice".into(), "bob".into()];
        c
    }

    fn pr() -> PrFacts {
        PrFacts {
            number: 7,
            url: "https://github.com/o/r/pull/7".into(),
            state: PrState::Open,
            head_sha: "a1".into(),
            base: "main".into(),
            author: "agent".into(),
            merge_state: MergeState::Clean,
            review_decision: Some(ReviewDecision::ReviewRequired),
            approved: false,
            unresolved_threads: 0,
            ci: Some(CiStatus::Pending),
            pending: 3,
            failing: vec![],
            failing_runs: vec![],
            auto_merge: false,
            requested_reviewers: vec![],
            team_requested: false,
            committed_at: "2026-12-01T10:00:00Z".into(),
            in_queue: false,
            eviction: None,
        }
    }

    fn red(pr: &mut PrFacts, checks: &[&str]) {
        pr.ci = Some(CiStatus::Failure);
        pr.pending = 0;
        pr.failing = checks.iter().map(|c| c.to_string()).collect();
        pr.failing_runs = vec![42];
    }

    fn green(pr: &mut PrFacts) {
        pr.ci = Some(CiStatus::Success);
        pr.pending = 0;
        pr.failing.clear();
        pr.failing_runs.clear();
    }

    fn idle() -> AgentFacts {
        AgentFacts {
            idle: true,
            ..AgentFacts::default()
        }
    }

    fn working() -> AgentFacts {
        AgentFacts::default()
    }

    /// A loop and the minutes that pass over it.
    struct Timeline {
        state: LoopState,
        config: LoopsConfig,
        rotation: usize,
        now: i64,
        held: bool,
    }

    impl Timeline {
        fn new(goal: LoopGoal) -> Self {
            Self {
                state: LoopState::new("s1", goal, 0),
                config: config(),
                rotation: 0,
                now: 0,
                held: false,
            }
        }

        fn tick(&mut self, agent: AgentFacts, pr: Option<&PrFacts>) -> Vec<LoopAction> {
            self.now += MIN;
            let observed = Observed {
                now: self.now,
                agent,
                pr: pr.cloned(),
                held: self.held,
            };
            decide(&mut self.state, &self.config, &observed, &mut self.rotation)
        }
    }

    fn nudges(actions: &[LoopAction]) -> Vec<NudgeKind> {
        actions
            .iter()
            .filter_map(|a| match a {
                LoopAction::Nudge { kind, .. } => Some(*kind),
                _ => None,
            })
            .collect()
    }

    fn count(actions: &[LoopAction], pred: impl Fn(&LoopAction) -> bool) -> usize {
        actions.iter().filter(|a| pred(a)).count()
    }

    #[test]
    fn a_held_pr_is_disarmed_and_armed_again_once_the_revision_is_confirmed() {
        let armed = |a: &[LoopAction]| count(a, |a| *a == LoopAction::ArmAutoMerge);
        let disarmed = |a: &[LoopAction]| count(a, |a| *a == LoopAction::DisarmAutoMerge);
        let mut t = Timeline::new(LoopGoal::Merged);
        let mut p = pr();
        assert_eq!(armed(&t.tick(working(), Some(&p))), 1);
        p.auto_merge = true;
        t.held = true;
        let a = t.tick(working(), Some(&p));
        assert_eq!((disarmed(&a), armed(&a)), (1, 0));
        p.auto_merge = false;
        let a = t.tick(working(), Some(&p));
        assert_eq!((disarmed(&a), armed(&a)), (0, 0), "off already");
        t.held = false;
        assert_eq!(armed(&t.tick(working(), Some(&p))), 1, "same head, let go");
    }

    #[test]
    fn a_reviewed_loop_does_not_finish_while_held() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        green(&mut p);
        p.approved = true;
        p.review_decision = Some(ReviewDecision::Approved);
        t.held = true;
        t.tick(working(), Some(&p));
        assert!(!t.state.phase.is_finished());
        t.held = false;
        t.tick(working(), Some(&p));
        assert_eq!(t.state.phase, LoopPhase::Done);
    }

    #[test]
    fn one_nudge_per_new_ci_failure() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        assert!(nudges(&t.tick(idle(), Some(&p))).is_empty(), "CI running");
        assert_eq!(t.state.phase, LoopPhase::PrOpen);
        red(&mut p, &["test"]);
        let a = t.tick(idle(), Some(&p));
        assert_eq!(nudges(&a), [NudgeKind::CiFailed]);
        assert_eq!(t.state.phase, LoopPhase::CiAndReviews);
        let LoopAction::Nudge { vars, runs, .. } = &a[0] else {
            panic!("{a:?}")
        };
        assert_eq!(vars["checks"], "- test");
        assert_eq!(vars["pr"], "PR #7");
        assert_eq!(runs, &[42]);
        // The same failure, minute after minute: told once (until the agent
        // sits idle on it past `stall_minutes`, a fact of its own).
        for _ in 0..15 {
            assert!(nudges(&t.tick(idle(), Some(&p))).is_empty());
        }
        // A push fails again on the new head: a new fact.
        p.head_sha = "b2".into();
        assert_eq!(nudges(&t.tick(idle(), Some(&p))), [NudgeKind::CiFailed]);
        // Another check fails on the same head after a rerun: new too.
        red(&mut p, &["lint", "test"]);
        assert_eq!(nudges(&t.tick(idle(), Some(&p))), [NudgeKind::CiFailed]);
        assert_eq!(t.state.nudges, 3);
    }

    #[test]
    fn a_failure_waits_for_the_agent_to_stop_working() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        red(&mut p, &["test"]);
        assert!(nudges(&t.tick(working(), Some(&p))).is_empty());
        assert!(nudges(&t.tick(working(), Some(&p))).is_empty());
        assert_eq!(nudges(&t.tick(idle(), Some(&p))), [NudgeKind::CiFailed]);
    }

    #[test]
    fn a_failure_while_other_checks_run_waits_for_them() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        red(&mut p, &["lint"]);
        p.pending = 2;
        assert!(nudges(&t.tick(idle(), Some(&p))).is_empty());
        red(&mut p, &["lint", "test"]);
        assert_eq!(nudges(&t.tick(idle(), Some(&p))), [NudgeKind::CiFailed]);
    }

    #[test]
    fn no_nudge_while_waiting_on_review() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        green(&mut p);
        let a = t.tick(idle(), Some(&p));
        assert_eq!(
            a,
            [LoopAction::RequestReviewer("alice".into())],
            "asked once CI is green"
        );
        // A weekend of waiting: no nudge, no budget, even a "done" report and
        // a long idle are fine.
        let mut claimed = idle();
        claimed.claimed_done = Some(1);
        t.tick(claimed, Some(&p));
        for _ in 0..(3 * 24 * 60) {
            let a = t.tick(idle(), Some(&p));
            assert!(nudges(&a).is_empty(), "{a:?}");
        }
        assert_eq!(t.state.nudges, 0);
        assert_eq!(t.state.waiting_on.as_deref(), Some("reviewer"));
        assert!(!t.state.phase.is_finished());
    }

    #[test]
    fn reviewed_finishes_when_approved_green_and_no_threads() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        green(&mut p);
        p.unresolved_threads = 2;
        p.review_decision = Some(ReviewDecision::ChangesRequested);
        let a = t.tick(idle(), Some(&p));
        assert_eq!(nudges(&a), [NudgeKind::Review]);
        let LoopAction::Nudge { vars, .. } = a
            .iter()
            .find(|a| matches!(a, LoopAction::Nudge { .. }))
            .unwrap()
        else {
            unreachable!()
        };
        assert_eq!(vars["count"], "2");
        assert!(vars["decision"].contains("requested changes"));
        // Same threads, same head: told once.
        assert!(nudges(&t.tick(idle(), Some(&p))).is_empty());
        // One more thread: new.
        p.unresolved_threads = 3;
        assert_eq!(nudges(&t.tick(idle(), Some(&p))), [NudgeKind::Review]);
        // Resolved, then a fresh one: new again.
        p.unresolved_threads = 0;
        p.review_decision = Some(ReviewDecision::ReviewRequired);
        assert!(nudges(&t.tick(idle(), Some(&p))).is_empty());
        p.unresolved_threads = 1;
        assert_eq!(nudges(&t.tick(idle(), Some(&p))), [NudgeKind::Review]);
        p.unresolved_threads = 0;
        p.approved = true;
        p.review_decision = Some(ReviewDecision::Approved);
        let a = t.tick(working(), Some(&p));
        assert_eq!(a, [LoopAction::Finished(LoopPhase::Done)]);
        assert_eq!(t.state.phase, LoopPhase::Done);
        assert!(
            t.tick(idle(), Some(&p)).is_empty(),
            "finished loops stay quiet"
        );
    }

    #[test]
    fn the_budget_running_out_fails_the_loop() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        t.config.max_nudges = 2;
        let mut p = pr();
        red(&mut p, &["test"]);
        for sha in ["a", "b"] {
            p.head_sha = sha.into();
            assert_eq!(nudges(&t.tick(idle(), Some(&p))), [NudgeKind::CiFailed]);
        }
        p.head_sha = "c".into();
        let a = t.tick(idle(), Some(&p));
        assert!(nudges(&a).is_empty());
        assert_eq!(count(&a, |a| matches!(a, LoopAction::Escalate(_))), 1);
        assert_eq!(a.last(), Some(&LoopAction::Finished(LoopPhase::Failed)));
        assert_eq!(t.state.phase, LoopPhase::Failed);
        assert_eq!(t.state.nudges, 2);
    }

    #[test]
    fn merged_arms_auto_merge_once_and_ends_only_on_merged() {
        let mut t = Timeline::new(LoopGoal::Merged);
        let mut p = pr();
        let armed = |a: &[LoopAction]| count(a, |a| *a == LoopAction::ArmAutoMerge);
        assert_eq!(armed(&t.tick(idle(), Some(&p))), 1);
        // GitHub has not reported it yet, or refused: not again on this head.
        for _ in 0..10 {
            assert_eq!(armed(&t.tick(idle(), Some(&p))), 0);
        }
        green(&mut p);
        p.auto_merge = true;
        p.approved = true;
        p.review_decision = Some(ReviewDecision::Approved);
        // Approved, green, no threads: `reviewed` would end here; `merged` waits.
        let a = t.tick(idle(), Some(&p));
        assert_eq!(armed(&a), 0);
        assert!(nudges(&a).is_empty());
        assert!(!t.state.phase.is_finished());
        assert_eq!(t.state.waiting_on.as_deref(), Some("merge"));
        // Evicted from a queue: GitHub cleared auto-merge, the agent pushed a
        // fix. Armed again, once, on the new head.
        p.auto_merge = false;
        p.head_sha = "fix".into();
        assert_eq!(armed(&t.tick(idle(), Some(&p))), 1);
        assert_eq!(armed(&t.tick(idle(), Some(&p))), 0);
        p.state = PrState::Merged;
        let a = t.tick(idle(), Some(&p));
        assert_eq!(a, [LoopAction::Finished(LoopPhase::Merged)]);
        assert_eq!(t.state.nudges, 0);
    }

    #[test]
    fn a_draft_is_not_armed() {
        let mut t = Timeline::new(LoopGoal::Merged);
        let mut p = pr();
        p.state = PrState::Draft;
        assert!(!t.tick(idle(), Some(&p)).contains(&LoopAction::ArmAutoMerge));
    }

    #[test]
    fn reviewers_are_asked_in_turn_reminded_then_escalated() {
        let mut t = Timeline::new(LoopGoal::Merged);
        let mut p = pr();
        // CI running: nobody asked yet.
        let a = t.tick(idle(), Some(&p));
        assert_eq!(
            count(&a, |a| matches!(a, LoopAction::RequestReviewer(_))),
            0
        );
        green(&mut p);
        let a = t.tick(idle(), Some(&p));
        assert!(a.contains(&LoopAction::RequestReviewer("alice".into())));
        let ladder = |a: &LoopAction| {
            matches!(
                a,
                LoopAction::RemindReviewer(_)
                    | LoopAction::Escalate(_)
                    | LoopAction::RequestReviewer(_)
            )
        };
        let mut seen = Vec::new();
        for _ in 0..300 {
            seen.extend(t.tick(idle(), Some(&p)).into_iter().filter(ladder));
        }
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert_eq!(seen[0], LoopAction::RemindReviewer("alice".into()));
        assert!(matches!(&seen[1], LoopAction::Escalate(t) if t.contains("@alice")));
        assert_eq!(t.state.nudges, 0);

        // The next loop asks the next reviewer.
        let mut other = LoopState::new("s2", LoopGoal::Merged, 0);
        let observed = Observed {
            now: 10,
            agent: idle(),
            pr: Some(p.clone()),
            held: false,
        };
        let a = decide(&mut other, &t.config, &observed, &mut t.rotation);
        assert!(a.contains(&LoopAction::RequestReviewer("bob".into())));
    }

    #[test]
    fn the_author_is_not_asked_and_an_existing_request_is_followed() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        green(&mut p);
        p.author = "alice".into();
        assert!(
            t.tick(idle(), Some(&p))
                .contains(&LoopAction::RequestReviewer("bob".into()))
        );

        let mut t = Timeline::new(LoopGoal::Reviewed);
        p.requested_reviewers = vec!["carol".into()];
        let a = t.tick(idle(), Some(&p));
        assert!(
            !a.iter()
                .any(|a| matches!(a, LoopAction::RequestReviewer(_)))
        );
        assert_eq!(t.state.reviewer.as_deref(), Some("carol"));
    }

    #[test]
    fn no_reminder_while_the_pr_is_the_agents_to_fix() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        green(&mut p);
        t.tick(idle(), Some(&p));
        p.unresolved_threads = 1;
        let mut seen = Vec::new();
        for _ in 0..300 {
            seen.extend(
                t.tick(working(), Some(&p)).into_iter().filter(|a| {
                    matches!(a, LoopAction::RemindReviewer(_) | LoopAction::Escalate(_))
                }),
            );
        }
        assert!(seen.is_empty(), "{seen:?}");
    }

    #[test]
    fn cancel_disarms_auto_merge() {
        let mut t = Timeline::new(LoopGoal::Merged);
        let p = pr();
        t.tick(idle(), Some(&p));
        assert!(t.state.auto_merge_armed);
        let a = cancel(&mut t.state, t.now);
        assert_eq!(
            a,
            [
                LoopAction::DisarmAutoMerge,
                LoopAction::Finished(LoopPhase::Cancelled)
            ]
        );
        assert!(cancel(&mut t.state, t.now).is_empty());

        // Nothing armed, nothing to disarm.
        let mut s = LoopState::new("s", LoopGoal::Reviewed, 0);
        assert_eq!(
            cancel(&mut s, 1),
            [LoopAction::Finished(LoopPhase::Cancelled)]
        );
    }

    #[test]
    fn leaving_merged_disarms() {
        let mut t = Timeline::new(LoopGoal::Merged);
        t.tick(idle(), Some(&pr()));
        assert_eq!(
            set_goal(&mut t.state, LoopGoal::Reviewed),
            [LoopAction::DisarmAutoMerge]
        );
        assert!(set_goal(&mut t.state, LoopGoal::Merged).is_empty());
        // Back on merged: armed again on the same head.
        assert!(
            t.tick(idle(), Some(&pr()))
                .contains(&LoopAction::ArmAutoMerge)
        );
    }

    #[test]
    fn a_done_report_before_the_goal_holds_is_answered_once() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        red(&mut p, &["test"]);
        assert_eq!(nudges(&t.tick(idle(), Some(&p))), [NudgeKind::CiFailed]);
        // The agent says it is done, with CI still red.
        let mut claimed = idle();
        claimed.claimed_done = Some(100);
        let a = t.tick(claimed.clone(), Some(&p));
        assert_eq!(nudges(&a), [NudgeKind::NotDone]);
        let LoopAction::Nudge { vars, .. } = &a[0] else {
            panic!()
        };
        assert_eq!(vars["goal"], "reviewed");
        assert!(
            vars["missing"].contains("CI is failing: test"),
            "{}",
            vars["missing"]
        );
        // The same report is not answered twice.
        assert!(nudges(&t.tick(claimed, Some(&p))).is_empty());
    }

    #[test]
    fn no_pr_yet_a_done_report_is_not_done() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        assert!(nudges(&t.tick(working(), None)).is_empty());
        assert_eq!(t.state.phase, LoopPhase::Implementing);
        let mut claimed = idle();
        claimed.claimed_done = Some(5);
        let a = t.tick(claimed, None);
        assert_eq!(nudges(&a), [NudgeKind::NotDone]);
        let LoopAction::Nudge { vars, .. } = &a[0] else {
            panic!()
        };
        assert!(vars["missing"].contains("no pull request"));
    }

    #[test]
    fn an_idle_agent_with_work_left_is_nudged_once_per_stall() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        p.merge_state = MergeState::Conflicting;
        assert_eq!(nudges(&t.tick(idle(), Some(&p))), [NudgeKind::Conflict]);
        let mut stalls = 0;
        for _ in 0..19 {
            stalls += nudges(&t.tick(idle(), Some(&p))).len();
        }
        assert_eq!(stalls, 0, "not before stall_minutes");
        let a = t.tick(idle(), Some(&p));
        assert_eq!(nudges(&a), [NudgeKind::Stalled]);
        let LoopAction::Nudge { vars, .. } = &a[0] else {
            panic!()
        };
        assert_eq!(vars["minutes"], "20");
        // It works for a while, then stops again: a new stretch.
        t.tick(working(), Some(&p));
        for _ in 0..20 {
            assert!(nudges(&t.tick(idle(), Some(&p))).is_empty());
        }
        assert_eq!(nudges(&t.tick(idle(), Some(&p))), [NudgeKind::Stalled]);
    }

    #[test]
    fn behind_and_conflict_are_told_once_per_head() {
        let mut t = Timeline::new(LoopGoal::Merged);
        let mut p = pr();
        green(&mut p);
        p.merge_state = MergeState::Behind;
        let a = t.tick(idle(), Some(&p));
        assert_eq!(nudges(&a), [NudgeKind::Behind]);
        let LoopAction::Nudge { vars, .. } = a
            .iter()
            .find(|a| matches!(a, LoopAction::Nudge { .. }))
            .unwrap()
        else {
            unreachable!()
        };
        assert_eq!(vars["base"], "main");
        assert!(nudges(&t.tick(idle(), Some(&p))).is_empty());
        p.head_sha = "b".into();
        p.merge_state = MergeState::Conflicting;
        assert_eq!(nudges(&t.tick(idle(), Some(&p))), [NudgeKind::Conflict]);
    }

    #[test]
    fn a_closed_pr_or_session_ends_the_loop() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        p.state = PrState::Closed;
        let a = t.tick(idle(), Some(&p));
        assert!(matches!(a[0], LoopAction::Escalate(_)));
        assert_eq!(t.state.phase, LoopPhase::Failed);

        let mut t = Timeline::new(LoopGoal::Merged);
        t.tick(idle(), Some(&pr()));
        let gone = AgentFacts {
            gone: true,
            ..AgentFacts::default()
        };
        assert_eq!(
            t.tick(gone, Some(&pr())),
            [
                LoopAction::DisarmAutoMerge,
                LoopAction::Finished(LoopPhase::Cancelled)
            ]
        );
    }

    #[test]
    fn the_summary_says_where_it_is() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        red(&mut p, &["test"]);
        t.tick(idle(), Some(&p));
        t.state.pr = Some(PrRef {
            repo_path: "/r".into(),
            number: 7,
            url: p.url.clone(),
        });
        let s = t.state.summary(&t.config);
        assert_eq!(s.phase, LoopPhase::CiAndReviews);
        assert_eq!((s.nudges, s.max_nudges), (1, 8));
        assert_eq!(s.waiting_on.as_deref(), Some("agent"));
        assert_eq!(s.pr_url.as_deref(), Some(p.url.as_str()));
    }

    #[test]
    fn finished_loops_are_pruned_oldest_first() {
        let mut loops: Vec<LoopState> = (0..40)
            .map(|i| {
                let mut l = LoopState::new(&i.to_string(), LoopGoal::Reviewed, 0);
                l.phase = LoopPhase::Done;
                l.finished_at = Some(i);
                l
            })
            .collect();
        loops.push(LoopState::new("live", LoopGoal::Reviewed, 0));
        prune(&mut loops);
        assert_eq!(loops.len(), FINISHED_KEPT + 1);
        assert!(loops.iter().any(|l| l.session == "live"));
        assert!(!loops.iter().any(|l| l.session == "0"));
    }

    /// A PR the queue is ready for: approved, green, auto-merge used up.
    fn queued_pr() -> PrFacts {
        let mut p = pr();
        green(&mut p);
        p.approved = true;
        p.review_decision = Some(ReviewDecision::Approved);
        p
    }

    fn evicted(at: &str) -> Option<Eviction> {
        Some(Eviction {
            at: at.into(),
            reason: "failed_checks".into(),
            by: None,
            failing: vec!["pytest (2/8)".into()],
            failing_runs: vec![51],
        })
    }

    /// A merged loop whose PR went into the queue and was thrown out at
    /// 11:00, one hour after its commit.
    fn thrown_out() -> (Timeline, PrFacts) {
        let mut t = Timeline::new(LoopGoal::Merged);
        let mut p = queued_pr();
        assert_eq!(t.tick(idle(), Some(&p)), [LoopAction::ArmAutoMerge]);
        p.in_queue = true;
        assert!(t.tick(idle(), Some(&p)).is_empty());
        assert_eq!(t.state.waiting_on.as_deref(), Some("merge"));
        p.in_queue = false;
        p.eviction = evicted("2026-12-01T11:00:00Z");
        (t, p)
    }

    #[test]
    fn a_pr_thrown_out_of_the_queue_goes_to_the_agent_with_what_failed() {
        let (mut t, p) = thrown_out();
        // A working agent is told once it stops; nothing is queued meanwhile.
        assert!(t.tick(working(), Some(&p)).is_empty());
        let a = t.tick(idle(), Some(&p));
        assert_eq!(nudges(&a), [NudgeKind::Queue]);
        assert_eq!(
            a.len(),
            1,
            "not queued again before the agent looked: {a:?}"
        );
        let LoopAction::Nudge { vars, runs, .. } = &a[0] else {
            panic!("{a:?}")
        };
        assert_eq!(vars["reason"], "its checks failed there");
        assert!(vars["checks"].contains("- pytest (2/8)"));
        assert_eq!(vars["base"], "main");
        assert_eq!(runs, &[51]);
        assert_eq!(t.state.waiting_on.as_deref(), Some("agent"));
        assert!(t.state.question.is_none());
    }

    #[test]
    fn a_fix_pushed_after_an_eviction_is_queued_again() {
        let (mut t, mut p) = thrown_out();
        t.tick(idle(), Some(&p));
        for _ in 0..10 {
            assert!(t.tick(working(), Some(&p)).is_empty());
        }
        p.head_sha = "b2".into();
        p.committed_at = "2026-12-01T11:10:00Z".into();
        assert_eq!(t.tick(working(), Some(&p)), [LoopAction::ArmAutoMerge]);
        assert!(t.state.queue.out.is_none());
    }

    #[test]
    fn an_agent_that_leaves_the_branch_as_it_was_gets_it_queued_again() {
        let (mut t, p) = thrown_out();
        t.tick(idle(), Some(&p));
        assert!(t.tick(working(), Some(&p)).is_empty());
        // It reports done: its answer, not work left undone.
        let mut done = idle();
        done.claimed_done = Some(9);
        let mut seen = Vec::new();
        for _ in 0..30 {
            seen.extend(t.tick(done.clone(), Some(&p)));
        }
        assert_eq!(seen, [LoopAction::ArmAutoMerge], "once, and no nudge");
    }

    #[test]
    fn a_pr_that_cannot_be_put_back_is_put_to_you() {
        let (mut t, mut p) = thrown_out();
        t.state.pr = Some(PrRef {
            number: 7,
            url: p.url.clone(),
            ..PrRef::default()
        });
        for _ in 0..10 {
            t.tick(idle(), Some(&p));
        }
        let a = arming_failed(&mut t.state, "not allowed", t.now);
        assert!(matches!(&a[..], [LoopAction::Escalate(s)] if s.contains("not allowed")));
        for _ in 0..60 {
            assert!(t.tick(idle(), Some(&p)).is_empty());
        }
        assert!(t.state.question.is_some());
        p.in_queue = true;
        t.tick(idle(), Some(&p));
        assert!(t.state.question.is_none());
        // Never in the queue: it is merged by hand once reviewed.
        let mut fresh = LoopState::new("s1", LoopGoal::Merged, 0);
        assert!(arming_failed(&mut fresh, "not allowed", 0).is_empty());
    }

    #[test]
    fn a_question_from_the_agent_keeps_the_pr_out_of_the_queue() {
        let (mut t, p) = thrown_out();
        t.tick(idle(), Some(&p));
        let mut asking = idle();
        asking.asking = true;
        for _ in 0..30 {
            assert!(t.tick(asking.clone(), Some(&p)).is_empty());
        }
    }

    #[test]
    fn the_same_commit_thrown_out_again_and_again_is_put_to_you() {
        let (mut t, mut p) = thrown_out();
        for round in 1..MAX_QUEUE_EVICTIONS {
            p.eviction = evicted(&format!("2026-12-01T1{round}:00:00Z"));
            p.in_queue = false;
            let mut seen = Vec::new();
            for _ in 0..6 {
                seen.extend(t.tick(idle(), Some(&p)));
            }
            assert_eq!(nudges(&seen), [NudgeKind::Queue]);
            assert_eq!(count(&seen, |a| *a == LoopAction::ArmAutoMerge), 1);
            p.in_queue = true;
            t.tick(idle(), Some(&p));
        }
        p.in_queue = false;
        p.eviction = evicted("2026-12-01T20:00:00Z");
        let mut seen = Vec::new();
        for _ in 0..30 {
            seen.extend(t.tick(idle(), Some(&p)));
        }
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert!(
            matches!(&seen[0], LoopAction::Escalate(s) if s.contains("3 times") && s.contains("pytest (2/8)"))
        );
        assert!(t.state.question.is_some());
        // Setting the goal again is an answer: it is queued once more.
        let mut again = t.state.clone();
        set_goal(&mut again, LoopGoal::Merged);
        assert!(again.question.is_none());
        t.state = again;
        assert_eq!(t.tick(idle(), Some(&p)), [LoopAction::ArmAutoMerge]);
    }

    #[test]
    fn a_person_who_takes_it_out_is_not_overruled() {
        let (mut t, mut p) = thrown_out();
        p.eviction.as_mut().unwrap().by = Some("carol".into());
        let mut seen = Vec::new();
        for _ in 0..60 {
            seen.extend(t.tick(idle(), Some(&p)));
        }
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert!(matches!(&seen[0], LoopAction::Escalate(s) if s.contains("@carol")));
        // Queued again by hand: settled.
        p.in_queue = true;
        t.tick(idle(), Some(&p));
        assert!(t.state.question.is_none());
    }

    #[test]
    fn a_push_that_takes_the_pr_out_is_no_eviction() {
        let (mut t, mut p) = thrown_out();
        p.head_sha = "b2".into();
        p.committed_at = "2026-12-01T10:59:00Z".into();
        p.eviction.as_mut().unwrap().by = Some("agent".into());
        assert_eq!(t.tick(idle(), Some(&p)), [LoopAction::ArmAutoMerge]);
        for _ in 0..10 {
            assert!(t.tick(idle(), Some(&p)).is_empty());
        }
        assert!(t.state.question.is_none());
    }

    #[test]
    fn an_eviction_before_the_last_commit_is_old_news() {
        let mut t = Timeline::new(LoopGoal::Merged);
        let mut p = queued_pr();
        p.eviction = evicted("2026-12-01T09:00:00Z");
        assert_eq!(t.tick(idle(), Some(&p)), [LoopAction::ArmAutoMerge]);
        // One the loop finds still standing is the agent's, before arming.
        let mut t = Timeline::new(LoopGoal::Merged);
        p.eviction = evicted("2026-12-01T11:00:00Z");
        assert_eq!(nudges(&t.tick(idle(), Some(&p))), [NudgeKind::Queue]);
    }

    #[test]
    fn a_question_stays_until_the_review_is_in() {
        let mut t = Timeline::new(LoopGoal::Merged);
        let mut p = pr();
        green(&mut p);
        for _ in 0..(5 * 60) {
            t.tick(idle(), Some(&p));
        }
        let q = t.state.question.clone().expect("asked after four hours");
        assert_eq!(q.kind, QuestionKind::Review);
        for _ in 0..(24 * 60) {
            let a = t.tick(idle(), Some(&p));
            assert_eq!(count(&a, |a| matches!(a, LoopAction::Escalate(_))), 0);
        }
        assert_eq!(t.state.question.as_ref(), Some(&q));
        assert_eq!(t.state.summary(&t.config).question, Some(q.text));
        p.approved = true;
        p.review_decision = Some(ReviewDecision::Approved);
        t.tick(idle(), Some(&p));
        assert!(t.state.question.is_none());
    }

    #[test]
    fn nobody_to_ask_is_put_to_you_until_someone_is_asked() {
        let mut t = Timeline::new(LoopGoal::Merged);
        t.config.merge.reviewers.clear();
        let mut p = pr();
        green(&mut p);
        t.tick(idle(), Some(&p));
        assert!(t.state.question.is_none(), "someone may still be asked");
        let mut told = 0;
        for _ in 0..60 {
            told += count(&t.tick(idle(), Some(&p)), |a| {
                matches!(a, LoopAction::Escalate(_))
            });
        }
        assert_eq!(told, 1);
        assert_eq!(
            t.state.question.as_ref().map(|q| q.kind),
            Some(QuestionKind::NobodyAsked)
        );
        p.requested_reviewers = vec!["dave".into()];
        t.tick(idle(), Some(&p));
        assert!(t.state.question.is_none());
        assert_eq!(t.state.reviewer.as_deref(), Some("dave"));
    }

    #[test]
    fn a_team_or_no_required_review_needs_nobody_picked() {
        for team in [true, false] {
            let mut t = Timeline::new(LoopGoal::Merged);
            t.config.merge.reviewers.clear();
            let mut p = pr();
            green(&mut p);
            p.team_requested = team;
            if !team {
                p.review_decision = None;
            }
            for _ in 0..60 {
                t.tick(idle(), Some(&p));
            }
            assert!(t.state.question.is_none(), "team: {team}");
        }
    }

    #[test]
    fn an_ended_loop_keeps_its_question_until_the_pr_settles_it() {
        let mut t = Timeline::new(LoopGoal::Merged);
        let mut p = pr();
        p.state = PrState::Closed;
        t.tick(idle(), Some(&p));
        assert_eq!(t.state.phase, LoopPhase::Failed);
        let closed = t.state;
        assert!(closed.question.is_some());
        let after = |state: &LoopState, gone, pr| {
            let mut s = state.clone();
            settle_ended(&mut s, gone, pr);
            s.question.is_some()
        };
        assert!(after(&closed, false, Some(PrState::Closed)));
        assert!(!after(&closed, false, Some(PrState::Open)), "reopened");
        assert!(!after(&closed, true, Some(PrState::Closed)), "session gone");
        let mut budget = closed.clone();
        budget.question.as_mut().unwrap().kind = QuestionKind::Budget;
        assert!(after(&budget, false, Some(PrState::Open)));
        assert!(!after(&budget, false, Some(PrState::Merged)));
        assert!(!after(&budget, false, Some(PrState::Closed)));
        // Pruning leaves it.
        let mut loops = vec![closed];
        loops.extend((0..FINISHED_KEPT as i64 + 5).map(|i| LoopState {
            phase: LoopPhase::Merged,
            finished_at: Some(1_000_000 + i),
            ..LoopState::new("x", LoopGoal::Merged, 0)
        }));
        prune(&mut loops);
        assert_eq!(loops.len(), FINISHED_KEPT + 1);
        assert!(loops.iter().any(|l| l.question.is_some()));
    }

    /// As GitHub answered for a PR its queue threw out (names changed).
    #[test]
    fn an_eviction_is_read_with_the_checks_of_the_queues_commit() {
        let answer = |event: serde_json::Value, entry: serde_json::Value| {
            serde_json::json!({ "data": { "repository": { "pullRequest": {
                "number": 7, "url": "https://github.com/o/r/pull/7", "state": "OPEN",
                "headRefOid": "a1", "baseRefName": "main",
                "reviewRequests": { "nodes": [
                    { "requestedReviewer": {} }, { "requestedReviewer": { "slug": "core" } }
                ] },
                "mergeQueueEntry": entry,
                "timelineItems": { "nodes": [event] },
                "commits": { "nodes": [ { "commit": {
                    "committedDate": "2026-12-23T19:00:00Z",
                    "statusCheckRollup": { "contexts": { "nodes": [
                        { "__typename": "CheckRun", "name": "pytest (2/8)", "status": "COMPLETED", "conclusion": "SUCCESS" }
                    ] } }
                } } ] }
            } } } })
        };
        let removed = |reason: &str, actor: &str| {
            serde_json::json!({
                "__typename": "RemovedFromMergeQueueEvent",
                "createdAt": "2026-12-23T19:42:54Z", "reason": reason,
                "actor": { "__typename": actor, "login": "someone" },
                "beforeCommit": { "statusCheckRollup": { "contexts": { "nodes": [
                    { "__typename": "CheckRun", "name": "pytest (2/8)", "status": "COMPLETED", "conclusion": "FAILURE",
                      "detailsUrl": "https://github.com/o/r/actions/runs/51/job/2" },
                    { "__typename": "CheckRun", "name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS" }
                ] } } }
            })
        };
        let null = serde_json::Value::Null;
        let facts = parse_pr_facts(&answer(removed("failed_checks", "Bot"), null.clone())).unwrap();
        assert_eq!(facts.ci, Some(CiStatus::Success), "the PR's own checks");
        assert_eq!(facts.committed_at, "2026-12-23T19:00:00Z");
        assert!(facts.team_requested && !facts.in_queue);
        let e = facts.eviction.unwrap();
        assert_eq!(e.at, "2026-12-23T19:42:54Z");
        assert_eq!(
            (e.failing, e.failing_runs),
            (vec!["pytest (2/8)".to_string()], vec![51])
        );
        assert_eq!(e.by, None);

        let by_hand = parse_pr_facts(&answer(removed("manual", "User"), null.clone())).unwrap();
        assert_eq!(by_hand.eviction.unwrap().by.as_deref(), Some("someone"));
        // A conflict has no commit to have failed.
        let mut conflict = removed("merge_conflict", "Bot");
        conflict["beforeCommit"] = null.clone();
        let conflict = parse_pr_facts(&answer(conflict, null.clone())).unwrap();
        assert!(conflict.eviction.unwrap().failing.is_empty());
        let merged = parse_pr_facts(&answer(removed("merged", "Bot"), null)).unwrap();
        assert!(merged.eviction.is_none());
        let added = serde_json::json!({ "__typename": "AddedToMergeQueueEvent" });
        let queued = parse_pr_facts(&answer(added, serde_json::json!({ "state": "QUEUED" })));
        let queued = queued.unwrap();
        assert!(queued.in_queue && queued.eviction.is_none());
    }

    #[test]
    fn a_pr_url_names_its_repository() {
        assert_eq!(
            parse_pr_url("https://github.com/nance-ai/okena/pull/12"),
            Some(("nance-ai".into(), "okena".into(), 12))
        );
        assert_eq!(parse_pr_url("https://github.com/o/r/issues/12"), None);
    }

    #[test]
    fn facts_are_read_from_the_graphql_answer() {
        let answer = serde_json::json!({ "data": { "repository": { "pullRequest": {
            "number": 12, "url": "https://github.com/o/r/pull/12", "state": "OPEN",
            "isDraft": false, "headRefOid": "abc", "baseRefName": "main",
            "mergeable": "MERGEABLE", "mergeStateStatus": "BEHIND", "reviewDecision": null,
            "author": { "login": "me" },
            "autoMergeRequest": { "enabledAt": "2026-01-01T00:00:00Z" },
            "latestReviews": { "nodes": [ { "state": "APPROVED" } ] },
            "reviewRequests": { "nodes": [ { "requestedReviewer": { "login": "bob" } }, { "requestedReviewer": {} } ] },
            "reviewThreads": { "nodes": [ { "isResolved": true }, { "isResolved": false } ] },
            "commits": { "nodes": [ { "commit": { "statusCheckRollup": { "contexts": { "nodes": [
                { "__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "FAILURE",
                  "detailsUrl": "https://github.com/o/r/actions/runs/991/job/5" },
                { "__typename": "CheckRun", "name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS", "detailsUrl": "" },
                { "__typename": "CheckRun", "name": "e2e", "status": "IN_PROGRESS", "conclusion": null, "detailsUrl": "" },
                { "__typename": "StatusContext", "context": "vercel", "state": "ERROR" }
            ] } } } } ] }
        } } } });
        let f = parse_pr_facts(&answer).unwrap();
        assert_eq!(f.number, 12);
        assert_eq!(f.state, PrState::Open);
        assert_eq!(f.merge_state, MergeState::Behind);
        assert!(f.approved, "no review required, but approved");
        assert_eq!(f.unresolved_threads, 1);
        assert_eq!(f.ci, Some(CiStatus::Failure));
        assert_eq!(f.pending, 1);
        assert_eq!(f.failing, ["test", "vercel"]);
        assert_eq!(f.failing_runs, [991]);
        assert!(f.auto_merge);
        assert_eq!(f.requested_reviewers, ["bob"]);
        assert_eq!(f.author, "me");

        let none = serde_json::json!({ "data": { "repository": { "pullRequest": null } } });
        assert_eq!(parse_pr_facts(&none), None);
        let bare = serde_json::json!({ "data": { "repository": { "pullRequest": {
            "number": 1, "state": "MERGED", "mergeable": "UNKNOWN", "commits": { "nodes": [] }
        } } } });
        let f = parse_pr_facts(&bare).unwrap();
        assert_eq!(
            (f.state, f.ci, f.merge_state),
            (PrState::Merged, None, MergeState::Unknown)
        );
    }

    #[test]
    fn state_round_trips() {
        let mut t = Timeline::new(LoopGoal::Merged);
        t.state.hint = Some(BranchRef {
            repo_path: "/r".into(),
            branch: "feat/x".into(),
        });
        t.tick(idle(), Some(&pr()));
        let json = serde_json::to_string(&t.state).unwrap();
        let back: LoopState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, t.state);
    }

    #[test]
    fn the_rotation_skips_blanks_and_the_author() {
        let list = vec![
            "alice".to_string(),
            " ".into(),
            "Bob".into(),
            "carol".into(),
        ];
        assert_eq!(next_in_rotation(&list, "bob", 0).as_deref(), Some("alice"));
        assert_eq!(next_in_rotation(&list, "bob", 1).as_deref(), Some("carol"));
        assert_eq!(next_in_rotation(&list, "bob", 2).as_deref(), Some("alice"));
        assert_eq!(next_in_rotation(&["bob".into()], "bob", 0), None);
        assert_eq!(next_in_rotation(&[], "bob", 0), None);
    }

    #[test]
    fn an_adopted_reviewer_is_followed_not_rotated_past() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        t.tick(idle(), Some(&p));
        assert!(adopt_reviewer(&mut t.state, "carol", t.now).is_empty());
        assert_eq!(t.state.goal, LoopGoal::Merged);
        assert_eq!(
            t.state.summary(&t.config).reviewer.as_deref(),
            Some("carol")
        );
        green(&mut p);
        p.requested_reviewers = vec!["carol".into()];
        let mut seen = Vec::new();
        for _ in 0..300 {
            seen.extend(t.tick(idle(), Some(&p)).into_iter().filter(|a| {
                matches!(
                    a,
                    LoopAction::RemindReviewer(_) | LoopAction::RequestReviewer(_)
                )
            }));
        }
        assert_eq!(seen, [LoopAction::RemindReviewer("carol".into())]);
        assert_eq!(t.rotation, 0, "the rotation was not used");
    }

    fn asks(actions: &[LoopAction]) -> Vec<String> {
        actions
            .iter()
            .filter_map(|a| match a {
                LoopAction::RequestReviewer(login) => Some(login.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_push_that_dismisses_the_approval_asks_the_reviewer_again_once() {
        let mut t = Timeline::new(LoopGoal::Merged);
        let mut p = pr();
        green(&mut p);
        assert_eq!(asks(&t.tick(idle(), Some(&p))), ["alice"]);
        p.requested_reviewers = vec!["alice".into()];
        t.tick(idle(), Some(&p));

        // alice approves; then a push dismisses it and CI runs again.
        p.approved = true;
        p.requested_reviewers.clear();
        assert!(asks(&t.tick(idle(), Some(&p))).is_empty());
        p.approved = false;
        p.head_sha = "a2".into();
        p.ci = Some(CiStatus::Pending);
        p.pending = 2;
        assert!(asks(&t.tick(idle(), Some(&p))).is_empty(), "CI running");

        green(&mut p);
        assert_eq!(asks(&t.tick(idle(), Some(&p))), ["alice"]);
        for _ in 0..5 {
            assert!(asks(&t.tick(idle(), Some(&p))).is_empty(), "once per head");
        }
        assert_eq!(t.state.nudges, 0);
    }

    #[test]
    fn a_reviewer_who_commented_is_asked_again_only_after_a_push() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        green(&mut p);
        assert_eq!(asks(&t.tick(idle(), Some(&p))), ["alice"]);
        // alice leaves a comment without approving: off the request list,
        // same head.
        for _ in 0..5 {
            assert!(asks(&t.tick(idle(), Some(&p))).is_empty());
        }
        p.head_sha = "a2".into();
        assert_eq!(asks(&t.tick(idle(), Some(&p))), ["alice"]);
    }

    #[test]
    fn requested_changes_are_asked_again_only_once_answered_by_a_push() {
        let mut t = Timeline::new(LoopGoal::Reviewed);
        let mut p = pr();
        green(&mut p);
        assert_eq!(asks(&t.tick(idle(), Some(&p))), ["alice"]);
        p.review_decision = Some(ReviewDecision::ChangesRequested);
        p.unresolved_threads = 1;
        let a = t.tick(idle(), Some(&p));
        assert_eq!(nudges(&a), [NudgeKind::Review]);
        assert!(asks(&a).is_empty());

        // Threads resolved, but nothing pushed yet.
        p.unresolved_threads = 0;
        assert!(asks(&t.tick(working(), Some(&p))).is_empty());
        p.head_sha = "a2".into();
        assert_eq!(asks(&t.tick(working(), Some(&p))), ["alice"]);
    }
}
