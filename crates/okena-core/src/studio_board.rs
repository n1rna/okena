//! The studio's Board: a session's work as one row per ticket, read across —
//! the ticket, the agents on it, its pull requests with their CI — and what
//! needs you on the row it is about.
//!
//! Built from the same [`StudioInput`] as the canvas ([`crate::agent_studio`]),
//! for a session that drives many tickets at once, where a graph of a card
//! per thing is too much to read. Pure: the desktop draws it.

use crate::agent_activity::AgentActivity;
use crate::agent_studio::{Relation, StudioInput, pr_state};
use crate::api::{CiCheckSummary, CiStatus, MergeState, PrState, ReviewDecision};
use crate::session_assets::SessionAsset;
use crate::tasks::TaskState;

/// How a row stands, most pressing first: the order the board lists by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RowRank {
    /// Something on it waits on you: an agent asks, a PR conflicts, CI fails,
    /// a review asks for changes.
    NeedsYou,
    /// An agent on it is working.
    Working,
    /// Open, nobody working: waiting on a review, a merge, an agent's turn.
    Open,
    /// The ticket is closed and nothing on it is open.
    Done,
}

impl RowRank {
    pub fn label(self) -> &'static str {
        match self {
            RowRank::NeedsYou => "Needs you",
            RowRank::Working => "Working",
            RowRank::Open => "Open",
            RowRank::Done => "Done",
        }
    }
}

/// An agent session on a row.
#[derive(Clone, Debug, PartialEq)]
pub struct BoardAgent {
    pub project_id: String,
    pub name: String,
    pub activity: AgentActivity,
    /// What it last said.
    pub status: Option<String>,
}

/// A pull request on a row.
#[derive(Clone, Debug, PartialEq)]
pub struct BoardPr {
    pub number: Option<u32>,
    pub title: String,
    pub url: Option<String>,
    pub state: Option<PrState>,
    pub merge: Option<MergeState>,
    pub review: Option<ReviewDecision>,
    pub unresolved_threads: usize,
    pub ci: Option<CiCheckSummary>,
}

impl BoardPr {
    /// Whether it is still in play: open or a draft.
    pub fn is_open(&self) -> bool {
        matches!(self.state, Some(PrState::Open | PrState::Draft) | None)
    }

    /// The names of its failing checks.
    pub fn failing_checks(&self) -> Vec<String> {
        self.ci
            .iter()
            .flat_map(|ci| &ci.checks)
            .filter(|c| c.status == CiStatus::Failure)
            .map(|c| c.name.clone())
            .collect()
    }

    /// What about it waits on you, in a few words; `None` when nothing does.
    pub fn problem(&self) -> Option<String> {
        if !self.is_open() {
            return None;
        }
        let n = self.number.map(|n| format!("#{n} ")).unwrap_or_default();
        if self.merge == Some(MergeState::Conflicting) {
            return Some(format!("{n}conflicts with its base"));
        }
        if let Some(ci) = &self.ci
            && ci.status == CiStatus::Failure
        {
            return Some(format!("{n}{} of {} checks failing", ci.failed, ci.total));
        }
        if self.review == Some(ReviewDecision::ChangesRequested) {
            return Some(format!("{n}changes requested"));
        }
        None
    }
}

/// One ticket and the work on it.
#[derive(Clone, Debug, PartialEq)]
pub struct BoardRow {
    pub key: String,
    pub title: String,
    pub url: Option<String>,
    pub state: Option<TaskState>,
    pub agents: Vec<BoardAgent>,
    pub prs: Vec<BoardPr>,
    /// What on the row waits on you, one line each.
    pub needs: Vec<String>,
    pub rank: RowRank,
}

/// A session's work as rows, most pressing first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    pub rows: Vec<BoardRow>,
    /// Agents it started that are on no ticket listed.
    pub loose_agents: Vec<BoardAgent>,
    /// Open PRs on no ticket listed.
    pub loose_prs: Vec<BoardPr>,
}

impl Board {
    /// How many rows are in `rank`.
    pub fn count(&self, rank: RowRank) -> usize {
        self.rows.iter().filter(|r| r.rank == rank).count()
    }
}

/// Whether the board is the better first view of `input`: the session drives
/// several tickets or agents, which the canvas draws as a card each.
pub fn suits(input: &StudioInput) -> bool {
    let children = input
        .related
        .iter()
        .filter(|r| r.relation == Relation::Child)
        .count();
    input.tasks.len() >= 3 || children >= 3
}

/// A task state as its provider would say it.
pub fn task_state_label(state: TaskState) -> &'static str {
    match state {
        TaskState::Backlog => "Backlog",
        TaskState::Todo => "Todo",
        TaskState::InProgress => "In progress",
        TaskState::InReview => "In review",
        TaskState::Done => "Done",
        TaskState::Canceled => "Canceled",
        #[allow(unreachable_patterns)]
        _ => "Unknown",
    }
}

/// Whether `text` names the ticket `key` (case aside), not merely a longer
/// one that starts like it: `eng-12` is in `fix/eng-12-login` but not in
/// `fix/eng-123`.
fn names(text: &str, key: &str) -> bool {
    let text = text.to_lowercase();
    let key = key.to_lowercase();
    if key.is_empty() {
        return false;
    }
    let mut from = 0;
    while let Some(at) = text[from..].find(&key) {
        let start = from + at;
        let end = start + key.len();
        let before = text[..start].chars().next_back();
        let after = text[end..].chars().next();
        let edge = |c: Option<char>| c.is_none_or(|c| !c.is_ascii_alphanumeric());
        if edge(before) && edge(after) {
            return true;
        }
        from = end;
    }
    false
}

fn board_pr(asset: &SessionAsset) -> Option<BoardPr> {
    let is_pr = asset.pr.is_some()
        || asset.kind == crate::harness::AgentAssetKind::PullRequest
        || matches!(
            asset.state,
            Some(crate::session_assets::DetectedState::PullRequest { .. })
        );
    if !is_pr {
        return None;
    }
    let readiness = asset.pr.as_ref().and_then(|p| p.readiness.as_ref());
    Some(BoardPr {
        number: asset.pr.as_ref().map(|p| p.number).or(match &asset.state {
            Some(crate::session_assets::DetectedState::PullRequest { number, .. }) => {
                Some(*number)
            }
            _ => None,
        }),
        title: asset.title.clone(),
        url: asset
            .pr
            .as_ref()
            .map(|p| p.url.clone())
            .or_else(|| asset.url.clone()),
        state: pr_state(asset),
        merge: readiness.map(|r| r.merge_state),
        review: readiness.and_then(|r| r.review_decision),
        unresolved_threads: readiness.map(|r| r.unresolved_threads).unwrap_or(0),
        ci: asset.ci.clone(),
    })
}

/// The key of the ticket `asset` is about, among `keys`.
fn ticket_of<'k>(asset: &SessionAsset, keys: &'k [String]) -> Option<&'k String> {
    keys.iter().find(|key| {
        asset.task.as_ref().is_some_and(|t| t.display_key.eq_ignore_ascii_case(key))
            || asset.branch.as_deref().is_some_and(|b| names(b, key))
            || names(&asset.title, key)
    })
}

/// The board for `input`.
pub fn build(input: &StudioInput) -> Board {
    let keys: Vec<String> = input.tasks.iter().map(|t| t.key.clone()).collect();
    let mut rows: Vec<BoardRow> = input
        .tasks
        .iter()
        .map(|t| BoardRow {
            key: t.key.clone(),
            title: t.title.clone(),
            url: t.url.clone(),
            state: t.state,
            agents: Vec::new(),
            prs: Vec::new(),
            needs: Vec::new(),
            rank: RowRank::Open,
        })
        .collect();
    let mut board = Board::default();

    // The agents it started, and the other agents on its change, each on
    // the row of its ticket.
    for r in input
        .related
        .iter()
        .filter(|r| matches!(r.relation, Relation::Child | Relation::SpecPeer))
    {
        let agent = BoardAgent {
            project_id: r.project_id.clone(),
            name: r.name.clone(),
            activity: r.activity,
            status: r.status.clone().filter(|s| !s.trim().is_empty()),
        };
        let row = r
            .key
            .as_ref()
            .and_then(|k| rows.iter_mut().find(|row| row.key.eq_ignore_ascii_case(k)));
        match row {
            Some(row) => row.agents.push(agent),
            None if r.relation == Relation::Child => board.loose_agents.push(agent),
            None => {}
        }
    }

    // Its PRs, each on the row of the ticket its branch or title names. The
    // same PR seen twice (two checkouts) is one.
    let mut seen: Vec<u32> = Vec::new();
    for asset in &input.assets {
        let Some(pr) = board_pr(asset) else { continue };
        if let Some(n) = pr.number {
            if seen.contains(&n) {
                continue;
            }
            seen.push(n);
        }
        match ticket_of(asset, &keys).and_then(|k| rows.iter_mut().find(|r| &r.key == k)) {
            Some(row) => row.prs.push(pr),
            None if pr.is_open() => board.loose_prs.push(pr),
            None => {}
        }
    }

    for row in &mut rows {
        for a in &row.agents {
            if a.activity.wants_attention() {
                row.needs.push(match &a.status {
                    Some(s) => format!("{}: {}", a.activity.label(), s),
                    None => format!("{} {}", a.name, a.activity.label()),
                });
            }
        }
        row.needs.extend(row.prs.iter().filter_map(BoardPr::problem));
        // Open PRs first, newest first.
        row.prs.sort_by(|a, b| b.is_open().cmp(&a.is_open()).then(b.number.cmp(&a.number)));
        let closed = row.state.is_some_and(TaskState::is_closed);
        row.rank = if !row.needs.is_empty() {
            RowRank::NeedsYou
        } else if row.agents.iter().any(|a| a.activity == AgentActivity::Working) {
            RowRank::Working
        } else if closed && !row.prs.iter().any(BoardPr::is_open) {
            RowRank::Done
        } else {
            RowRank::Open
        };
    }
    // Most pressing first; in a rank, as the tickets were listed.
    rows.sort_by_key(|r| r.rank);
    board.rows = rows;
    board
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_studio::{AgentFacts, RelatedSession, TaskFacts};
    use crate::api::{PrInfo, PrReadiness};

    fn task(key: &str, state: TaskState) -> TaskFacts {
        TaskFacts {
            key: key.into(),
            title: format!("title {key}"),
            url: None,
            state: Some(state),
            labels: Vec::new(),
        }
    }

    fn child(id: &str, key: &str, activity: AgentActivity) -> RelatedSession {
        RelatedSession {
            project_id: id.into(),
            name: key.into(),
            key: Some(key.into()),
            activity,
            relation: Relation::Child,
            group: None,
            status: Some(format!("status of {id}")),
        }
    }

    fn pr(number: u32, branch: &str, merge: MergeState) -> SessionAsset {
        SessionAsset {
            kind: crate::harness::AgentAssetKind::PullRequest,
            title: format!("PR {number}"),
            url: None,
            project: None,
            branch: Some(branch.into()),
            state: None,
            uncommitted: None,
            pr: Some(PrInfo {
                url: format!("https://example.com/pull/{number}"),
                state: PrState::Open,
                number,
                base: None,
                readiness: Some(PrReadiness {
                    merge_state: merge,
                    review_decision: None,
                    unresolved_threads: 0,
                    threads_truncated: false,
                }),
                readiness_unavailable: false,
                merge_queue: None,
            }),
            ci: None,
            task: None,
            registered: false,
        }
    }

    fn input() -> StudioInput {
        StudioInput {
            agent: AgentFacts::default(),
            tasks: vec![
                task("ENG-1", TaskState::Done),
                task("ENG-2", TaskState::InProgress),
                task("ENG-3", TaskState::InProgress),
                task("ENG-12", TaskState::Todo),
            ],
            related: vec![
                child("a", "ENG-2", AgentActivity::Working),
                child("b", "ENG-3", AgentActivity::NeedsInput),
                child("c", "ENG-99", AgentActivity::Waiting),
            ],
            assets: vec![
                pr(10, "fix/eng-3-login", MergeState::Clean),
                pr(11, "fix/eng-12-form", MergeState::Conflicting),
                pr(12, "chore/other", MergeState::Clean),
                // The same PR from a second checkout.
                pr(11, "fix/eng-12-form", MergeState::Conflicting),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn each_ticket_carries_its_agents_and_prs_most_pressing_first() {
        let board = build(&input());
        let keys: Vec<&str> = board.rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["ENG-3", "ENG-12", "ENG-2", "ENG-1"]);
        let nan3 = &board.rows[0];
        assert_eq!(nan3.rank, RowRank::NeedsYou);
        assert_eq!(nan3.agents[0].project_id, "b");
        assert_eq!(nan3.prs[0].number, Some(10));
        // A conflicting PR puts its ticket in Needs you with no agent on it.
        assert_eq!(board.rows[1].rank, RowRank::NeedsYou);
        assert_eq!(board.rows[1].needs, ["#11 conflicts with its base"]);
        assert_eq!(board.rows[1].prs.len(), 1, "the same PR twice is one");
        assert_eq!(board.rows[2].rank, RowRank::Working);
        assert_eq!(board.rows[3].rank, RowRank::Done);
    }

    #[test]
    fn work_on_no_listed_ticket_is_kept_apart() {
        let board = build(&input());
        assert_eq!(board.loose_agents.len(), 1);
        assert_eq!(board.loose_agents[0].project_id, "c");
        assert_eq!(board.loose_prs.len(), 1);
        assert_eq!(board.loose_prs[0].number, Some(12));
    }

    #[test]
    fn a_key_is_matched_whole() {
        assert!(names("fix/eng-12-form", "ENG-12"));
        assert!(names("ENG-12: fix the form", "eng-12"));
        assert!(!names("fix/eng-123-form", "ENG-12"));
        assert!(!names("xeng-12", "ENG-12"));
    }

    #[test]
    fn the_board_suits_a_session_with_several_tickets() {
        assert!(suits(&input()));
        assert!(!suits(&StudioInput::default()));
    }
}
