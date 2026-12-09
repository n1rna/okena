//! What each card of the Projects overview says, independent of drawing it.
//!
//! One card per repository the window shows. Worktrees and agent sessions are
//! projects of their own in okena; here they are folded into the repository
//! they belong to, so one real project is one card. Everything is read from
//! the workspace mirror the daemon keeps up to date — git status, PRs, CI and
//! agent activity all arrive on its snapshot — plus, for "your own" pull
//! requests, the GitHub login the page asked the local daemon for once.

use crate::views::components::WorktreeSummary;
use crate::views::components::agent_state::{session_state, state_rank};
use crate::views::project_info::GitFacts;
use crate::workspace::state::agent_links::{place_sessions, session_repos};
use crate::workspace::state::{AgentSortMode, ProjectData, WindowId, Workspace};
use okena_core::agent_activity::AgentActivity;
use okena_core::api::{
    ApiGitStatus, CiCheckSummary, CiStatus, MergeState, PrInfo, PrState, RepoPullRequest,
    ReviewDecision,
};
use okena_workspace::visibility::compute_visible_projects;
use std::collections::HashSet;

/// One repository and the checkouts of it the window shows: the ids a card
/// is made of, before anything is read about them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardMembers {
    pub repo_id: String,
    /// Its worktrees that are not hidden in this window, in sidebar order.
    pub worktree_ids: Vec<String>,
}

/// The repositories the Projects overview gives a card, in the order the
/// overview lists them.
///
/// The same filtering the column overview had — the active space, the
/// window's folder filter, its hidden set — through
/// [`compute_visible_projects`], then only the repositories are kept: a
/// worktree is listed on its repository's card, and an agent session on the
/// card of the repository it works in. A repository hidden in the window gets
/// no card, even when some of its worktrees are shown.
pub fn card_members(ws: &Workspace, window_id: WindowId) -> Vec<CardMembers> {
    let data = ws.data();
    let Some(window) = data.window(window_id) else {
        return Vec::new();
    };
    // The cards are the projects overview whatever the window's last overview
    // was, and have nothing to do with terminals.
    let mut window = window.clone();
    window.agents_overview = false;
    let visible =
        compute_visible_projects(data, None, false, false, false, &window, ws.active_space());
    let shown: HashSet<&str> = visible.iter().map(|p| p.id.as_str()).collect();
    visible
        .iter()
        .filter(|p| is_repository(p))
        .map(|repo| CardMembers {
            repo_id: repo.id.clone(),
            worktree_ids: repo
                .worktree_ids
                .iter()
                .filter(|id| shown.contains(id.as_str()))
                .cloned()
                .collect(),
        })
        .collect()
}

/// A top-level project: neither a worktree nor any kind of agent session.
fn is_repository(p: &ProjectData) -> bool {
    p.worktree_info.is_none() && p.agent_role().is_none() && !p.is_any_agent_session()
}

/// Everything one card shows.
#[derive(Clone, Debug)]
pub struct ProjectCard {
    pub project_id: String,
    pub name: String,
    pub path: String,
    /// The repository's own checkout: branch, divergence, diff, its branch's
    /// PR.
    pub git: GitFacts,
    /// Its branch's PR, whole, for the CI chip's checks list.
    pub pr_info: Option<PrInfo>,
    /// Its branch's CI rollup.
    pub ci: Option<CiCheckSummary>,
    /// What wants you, most urgent first. Empty when nothing does.
    pub attention: Vec<Attention>,
    /// Live sessions working in the repository or any of its worktrees,
    /// wanting you first.
    pub agents: Vec<CardAgent>,
    pub worktrees: Vec<CardWorktree>,
    /// The repository's open pull requests, yours first. `None` when there
    /// is no list: not on github.com, no token, or no poll answered yet.
    pub pull_requests: Option<Vec<CardPullRequest>>,
    /// Where sections added later go.
    pub extras: CardExtras,
}

/// Room for what a card will show beyond today's sections — the merge queue,
/// the skills detected in the repository, its project map — so each slots in
/// as a field here and a block in `render_card_extras` without restructuring
/// the card. Empty today.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CardExtras {}

/// One agent session on a card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardAgent {
    pub project_id: String,
    pub name: String,
    pub state: AgentActivity,
    /// The task it is on, as `KEY — title`, when it is linked to one.
    pub task: Option<String>,
    /// The worktree it works in, by name; `None` for the repository itself.
    pub checkout: Option<String>,
    /// What it last said it is doing.
    pub status: Option<String>,
}

impl CardAgent {
    /// Whether anything runs in the session.
    pub fn running(&self) -> bool {
        self.state != AgentActivity::Stopped
    }
}

/// One worktree on a card.
#[derive(Clone, Debug)]
pub struct CardWorktree {
    pub summary: WorktreeSummary,
    pub ci: Option<CiCheckSummary>,
    /// The sessions working in it, by name.
    pub agents: Vec<String>,
    /// Still being checked out.
    pub creating: bool,
    /// Being closed.
    pub closing: bool,
}

/// One open pull request of the repository.
#[derive(Clone, Debug)]
pub struct CardPullRequest {
    pub pr: RepoPullRequest,
    /// Opened by the GitHub account the local daemon's `gh` is logged in as.
    pub mine: bool,
    /// Opened from a branch checked out in the repository or one of its
    /// worktrees.
    pub from_here: bool,
}

/// Something on a card that wants you.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Attention {
    /// An agent session waiting on you (a question, a permission prompt, work
    /// to review, a blocker) or saying it is done.
    Agent {
        project_id: String,
        name: String,
        state: AgentActivity,
    },
    /// A pull request of yours, or from one of this repository's checkouts,
    /// that cannot merge as it is.
    PullRequest {
        number: u32,
        title: String,
        url: String,
        problems: Vec<PrProblem>,
    },
}

/// Why a pull request cannot merge as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrProblem {
    /// This many checks failed.
    ChecksFailing(usize),
    Conflicts,
    ChangesRequested,
}

impl PrProblem {
    pub fn label(self) -> String {
        match self {
            PrProblem::ChecksFailing(n) => format!("{n} failing"),
            PrProblem::Conflicts => "conflicts".to_string(),
            PrProblem::ChangesRequested => "changes requested".to_string(),
        }
    }
}

/// Whether an agent in `state` goes into the card's "needs attention": what
/// Home calls needing you (`AgentActivity::wants_attention`), and an agent
/// that said it is done.
pub fn agent_needs_attention(state: AgentActivity) -> bool {
    state.wants_attention() || state == AgentActivity::Done
}

/// Why `pr` cannot merge as it is, given its head commit's CI. Nothing for a
/// merged or closed one.
pub fn pr_problems(pr: &PrInfo, ci: Option<&CiCheckSummary>) -> Vec<PrProblem> {
    if !matches!(pr.state, PrState::Open | PrState::Draft) {
        return Vec::new();
    }
    let mut problems = Vec::new();
    if let Some(ci) = ci
        && ci.status == CiStatus::Failure
    {
        problems.push(PrProblem::ChecksFailing(ci.failed));
    }
    if let Some(readiness) = &pr.readiness {
        if readiness.merge_state == MergeState::Conflicting {
            problems.push(PrProblem::Conflicts);
        }
        if readiness.review_decision == Some(ReviewDecision::ChangesRequested) {
            problems.push(PrProblem::ChangesRequested);
        }
    }
    problems
}

/// Build every card the window shows. `running` says whether a terminal is
/// alive in this client; `me` is the GitHub login, when known.
pub fn project_cards(
    ws: &Workspace,
    window_id: WindowId,
    running: &dyn Fn(&str) -> bool,
    me: Option<&str>,
) -> Vec<ProjectCard> {
    card_members(ws, window_id)
        .iter()
        .filter_map(|members| project_card(ws, members, running, me))
        .collect()
}

/// Build one card, or `None` if its repository is gone.
pub fn project_card(
    ws: &Workspace,
    members: &CardMembers,
    running: &dyn Fn(&str) -> bool,
    me: Option<&str>,
) -> Option<ProjectCard> {
    let repo = ws.project(&members.repo_id)?;
    let projects = ws.projects();
    let git_of = |id: &str| ws.remote_snapshot(id).and_then(|s| s.git_status.as_ref());
    let repo_git = git_of(&repo.id);

    // Every worktree of the repository counts as "here" for its PRs and its
    // agents, hidden or not; only the shown ones get a row.
    let all_worktrees: Vec<&ProjectData> = repo
        .worktree_ids
        .iter()
        .filter_map(|id| ws.project(id))
        .collect();

    // ── Agents ──────────────────────────────────────────────────────────────
    let placement = place_sessions(projects, &ws.data().project_order, AgentSortMode::default());
    let checkout_of = |session: &ProjectData| -> Option<String> {
        let path = session.path.trim_end_matches('/');
        all_worktrees
            .iter()
            .find(|wt| {
                placement.for_worktree(&wt.id).contains(&session.id)
                    || wt.path.trim_end_matches('/') == path
            })
            .map(|wt| wt.name.clone())
    };
    let mut agents: Vec<CardAgent> = projects
        .iter()
        .filter(|p| p.agent_role().is_some() && !p.is_closed())
        .filter(|p| p.space_id == repo.space_id)
        .filter(|p| session_repos(p, projects).contains(&repo.id))
        .map(|p| CardAgent {
            project_id: p.id.clone(),
            name: p.name.clone(),
            state: session_state(ws, p, running),
            task: p
                .task_ref
                .as_ref()
                .map(|t| format!("{} — {}", t.display_key, t.title)),
            checkout: checkout_of(p),
            status: p
                .agent
                .as_ref()
                .and_then(|a| a.status.clone())
                .filter(|s| !s.trim().is_empty()),
        })
        .collect();
    agents.sort_by_key(|a| (state_rank(a.state), a.name.to_lowercase()));

    // ── Worktrees ───────────────────────────────────────────────────────────
    let worktrees: Vec<CardWorktree> = members
        .worktree_ids
        .iter()
        .filter_map(|id| {
            let project = ws.project(id)?;
            let summary = WorktreeSummary::collect(ws, id)?;
            Some(CardWorktree {
                ci: git_of(id).and_then(|g| g.ci_checks.clone()),
                agents: agents
                    .iter()
                    .filter(|a| a.checkout.as_deref() == Some(project.name.as_str()))
                    .map(|a| a.name.clone())
                    .collect(),
                creating: project.is_creating,
                closing: project.is_closing,
                summary,
            })
        })
        .collect();

    // ── Pull requests ───────────────────────────────────────────────────────
    let branches: HashSet<String> = std::iter::once(repo_git)
        .chain(all_worktrees.iter().map(|wt| git_of(&wt.id)))
        .flatten()
        .filter_map(|g| g.branch.clone())
        .chain(
            all_worktrees
                .iter()
                .filter_map(|wt| wt.worktree_info.as_ref())
                .map(|info| info.branch_name.clone()),
        )
        .filter(|b| !b.is_empty())
        .collect();
    let pull_requests = repo_pull_requests(repo_git, &all_worktrees, &git_of).map(|list| {
        order_pull_requests(
            list.into_iter()
                .map(|pr| CardPullRequest {
                    mine: me.is_some() && pr.author.as_deref() == me,
                    from_here: branches.contains(&pr.head),
                    pr,
                })
                .collect(),
        )
    });

    // ── Needs attention ─────────────────────────────────────────────────────
    let mut attention: Vec<Attention> = agents
        .iter()
        .filter(|a| agent_needs_attention(a.state))
        .map(|a| Attention::Agent {
            project_id: a.project_id.clone(),
            name: a.name.clone(),
            state: a.state,
        })
        .collect();
    attention.extend(pr_attention(
        pull_requests.as_deref(),
        repo_git,
        &all_worktrees,
        &git_of,
    ));

    Some(ProjectCard {
        project_id: repo.id.clone(),
        name: repo.name.clone(),
        path: repo.path.clone(),
        git: GitFacts::collect(ws, &repo.id),
        pr_info: repo_git.and_then(|g| g.pr_info.clone()),
        ci: repo_git.and_then(|g| g.ci_checks.clone()),
        attention,
        agents,
        worktrees,
        pull_requests,
        extras: CardExtras::default(),
    })
}

/// The repository's open PR list: the repository's own, else the one any of
/// its worktrees carries (they all carry the same list).
fn repo_pull_requests<'a>(
    repo_git: Option<&'a ApiGitStatus>,
    worktrees: &[&ProjectData],
    git_of: &dyn Fn(&str) -> Option<&'a ApiGitStatus>,
) -> Option<Vec<RepoPullRequest>> {
    std::iter::once(repo_git)
        .chain(worktrees.iter().map(|wt| git_of(&wt.id)))
        .flatten()
        .find_map(|g| g.repo_pull_requests.clone())
}

/// Yours first, then those from this repository's branches, then the rest;
/// each group in the order GitHub listed it.
pub fn order_pull_requests(mut prs: Vec<CardPullRequest>) -> Vec<CardPullRequest> {
    prs.sort_by_key(|p| match (p.mine, p.from_here) {
        (true, _) => 0,
        (false, true) => 1,
        (false, false) => 2,
    });
    prs
}

/// Pull requests that want you. From the repository's list when there is
/// one: yours and those opened from its branches. Without a list, each
/// checkout's own branch PR, which is from here by definition.
fn pr_attention<'a>(
    list: Option<&[CardPullRequest]>,
    repo_git: Option<&'a ApiGitStatus>,
    worktrees: &[&ProjectData],
    git_of: &dyn Fn(&str) -> Option<&'a ApiGitStatus>,
) -> Vec<Attention> {
    let item = |number, title: String, url: String, problems: Vec<PrProblem>| {
        (!problems.is_empty()).then_some(Attention::PullRequest {
            number,
            title,
            url,
            problems,
        })
    };
    if let Some(list) = list {
        return list
            .iter()
            .filter(|p| p.mine || p.from_here)
            .filter_map(|p| {
                item(
                    p.pr.pr.number,
                    p.pr.title.clone(),
                    p.pr.pr.url.clone(),
                    pr_problems(&p.pr.pr, p.pr.ci.as_ref()),
                )
            })
            .collect();
    }
    let mut seen = HashSet::new();
    std::iter::once(repo_git)
        .chain(worktrees.iter().map(|wt| git_of(&wt.id)))
        .flatten()
        .filter_map(|g| {
            let pr = g.pr_info.as_ref()?;
            if !seen.insert(pr.number) {
                return None;
            }
            // No title without the list: the branch names it.
            let title = g.branch.clone().unwrap_or_default();
            item(
                pr.number,
                title,
                pr.url.clone(),
                pr_problems(pr, g.ci_checks.as_ref()),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    // Not `use super::*`: the gpui glob would shadow `#[test]` with
    // `gpui::test`, which expands into itself forever.
    use super::{Attention, PrProblem, card_members, project_cards};
    use crate::workspace::state::LayoutNode;
    use crate::workspace::state::{ProjectData, WindowId, Workspace, WorkspaceData};
    use okena_core::agent_activity::AgentActivity;
    use okena_core::api::{
        ApiGitStatus, CiCheckSummary, CiStatus, MergeState, PrInfo, PrReadiness, PrState,
        RepoPullRequest, ReviewDecision,
    };
    use okena_workspace::remote_sync::RemoteProjectSnapshot;

    fn project(json: serde_json::Value) -> ProjectData {
        serde_json::from_value(json).unwrap()
    }

    fn repo(id: &str, name: &str) -> ProjectData {
        project(serde_json::json!({ "id": id, "name": name, "path": format!("/src/{name}") }))
    }

    fn worktree(id: &str, parent: &str, branch: &str) -> ProjectData {
        project(serde_json::json!({
            "id": id, "name": format!("{parent}-{branch}"), "path": format!("/wt/{id}"),
            "worktree_info": {
                "parent_project_id": parent,
                "worktree_path": format!("/wt/{id}"),
                "branch_name": branch,
            },
        }))
    }

    /// A task session working the repo `repo_id`, with one terminal `term`.
    fn session(id: &str, repo_id: &str, term: &str) -> ProjectData {
        let mut p = project(serde_json::json!({
            "id": id, "name": format!("agent {id}"), "path": "/agents",
            "task_ref": {
                "id": { "provider": "linear", "external_id": format!("ext-{id}") },
                "display_key": format!("ABC-{id}"), "title": "Fix the widget", "url": "http://x",
            },
            "repo_ids": [repo_id],
        }));
        let mut node = LayoutNode::new_terminal();
        if let LayoutNode::Terminal { terminal_id, .. } = &mut node {
            *terminal_id = Some(term.to_string());
        }
        p.layout = Some(node);
        p
    }

    fn workspace(projects: Vec<ProjectData>) -> Workspace {
        workspace_with(projects, |_| {})
    }

    /// Every project in `project_order`, worktrees linked to their parent,
    /// then `tweak` before the workspace is built.
    fn workspace_with(
        projects: Vec<ProjectData>,
        tweak: impl FnOnce(&mut WorkspaceData),
    ) -> Workspace {
        let mut data = WorkspaceData::empty();
        data.project_order = projects.iter().map(|p| p.id.clone()).collect();
        let links: Vec<(String, String)> = projects
            .iter()
            .filter_map(|p| {
                let info = p.worktree_info.as_ref()?;
                Some((info.parent_project_id.clone(), p.id.clone()))
            })
            .collect();
        data.projects = projects;
        for (parent, child) in links {
            if let Some(p) = data.projects.iter_mut().find(|p| p.id == parent) {
                p.worktree_ids.push(child);
            }
        }
        tweak(&mut data);
        Workspace::new(data)
    }

    fn set_git(ws: &mut Workspace, id: &str, git: ApiGitStatus) {
        let mut snap = ws.remote_snapshot(id).cloned().unwrap_or_default();
        snap.git_status = Some(git);
        ws.remote_sync.set_snapshot(id, snap);
    }

    fn set_activity(ws: &mut Workspace, id: &str, term: &str, state: AgentActivity) {
        let mut snap: RemoteProjectSnapshot = ws.remote_snapshot(id).cloned().unwrap_or_default();
        snap.agent_activity.insert(term.to_string(), state);
        ws.remote_sync.set_snapshot(id, snap);
    }

    fn pr_info(number: u32) -> PrInfo {
        PrInfo {
            url: format!("https://github.com/acme/widgets/pull/{number}"),
            state: PrState::Open,
            number,
            base: Some("main".into()),
            readiness: None,
            readiness_unavailable: false,
            merge_queue: None,
        }
    }

    fn repo_pr(number: u32, author: &str, head: &str) -> RepoPullRequest {
        RepoPullRequest {
            pr: pr_info(number),
            title: format!("Change {number}"),
            author: Some(author.into()),
            head: head.into(),
            head_repo: None,
            ci: None,
        }
    }

    fn failing() -> CiCheckSummary {
        CiCheckSummary {
            status: CiStatus::Failure,
            passed: 3,
            failed: 2,
            pending: 0,
            total: 5,
            checks: Vec::new(),
        }
    }

    fn all_running(_: &str) -> bool {
        true
    }

    fn ids(ws: &Workspace) -> Vec<String> {
        card_members(ws, WindowId::Main)
            .into_iter()
            .map(|m| m.repo_id)
            .collect()
    }

    #[test]
    fn one_card_per_repository_with_worktrees_and_sessions_folded_in() {
        let ws = workspace(vec![
            repo("r1", "widgets"),
            repo("r2", "gadgets"),
            worktree("w1", "r1", "feat/a"),
            worktree("w2", "r1", "feat/b"),
            session("s1", "r1", "t1"),
        ]);
        assert_eq!(ids(&ws), ["r1", "r2"]);
        let members = card_members(&ws, WindowId::Main);
        assert_eq!(members[0].worktree_ids, ["w1", "w2"]);
        assert!(members[1].worktree_ids.is_empty());

        let cards = project_cards(&ws, WindowId::Main, &all_running, None);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].worktrees.len(), 2);
        assert_eq!(cards[0].agents.len(), 1);
        assert_eq!(
            cards[0].agents[0].task.as_deref(),
            Some("ABC-s1 — Fix the widget")
        );
        assert!(cards[1].agents.is_empty());
    }

    #[test]
    fn only_the_active_space_gets_cards() {
        let mut other = repo("r2", "gadgets");
        other.space_id = "client-a".into();
        let ws = workspace(vec![repo("r1", "widgets"), other]);
        assert_eq!(ids(&ws), ["r1"]);
    }

    #[test]
    fn hidden_projects_and_the_folder_filter_are_respected() {
        let ws = workspace_with(
            vec![
                repo("r1", "widgets"),
                repo("r2", "gadgets"),
                worktree("w1", "r1", "feat/a"),
                worktree("w2", "r1", "feat/b"),
            ],
            |data| {
                data.main_window.hidden_project_ids.insert("r2".into());
                data.main_window.hidden_project_ids.insert("w2".into());
            },
        );
        let members = card_members(&ws, WindowId::Main);
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].repo_id, "r1");
        assert_eq!(
            members[0].worktree_ids,
            ["w1"],
            "a hidden worktree has no row"
        );

        // A folder filter shows only the folder's repositories.
        let ws = workspace_with(vec![repo("r1", "widgets"), repo("r2", "gadgets")], |data| {
            data.project_order.retain(|id| id != "r2");
            data.folders.push(
                serde_json::from_value(serde_json::json!({
                    "id": "f1", "name": "Tools", "project_ids": ["r2"],
                }))
                .unwrap(),
            );
            data.project_order.push("f1".into());
            data.main_window.folder_filter = Some("f1".into());
        });
        assert_eq!(ids(&ws), ["r2"]);
    }

    #[test]
    fn nothing_needs_attention_when_all_is_well() {
        let mut ws = workspace(vec![
            repo("r1", "widgets"),
            worktree("w1", "r1", "feat/a"),
            session("s1", "r1", "t1"),
        ]);
        set_activity(&mut ws, "s1", "t1", AgentActivity::Working);
        set_git(
            &mut ws,
            "r1",
            ApiGitStatus {
                branch: Some("main".into()),
                repo_pull_requests: Some(vec![repo_pr(7, "someone", "feat/a")]),
                ..Default::default()
            },
        );
        let cards = project_cards(&ws, WindowId::Main, &all_running, Some("me"));
        assert!(cards[0].attention.is_empty());
        assert_eq!(cards[0].agents[0].state, AgentActivity::Working);
    }

    #[test]
    fn agents_waiting_blocked_done_or_ready_need_attention() {
        let mut ws = workspace(vec![
            repo("r1", "widgets"),
            session("s1", "r1", "t1"),
            session("s2", "r1", "t2"),
            session("s3", "r1", "t3"),
            session("s4", "r1", "t4"),
            session("s5", "r1", "t5"),
            session("s6", "r1", "t6"),
        ]);
        for (id, term, state) in [
            ("s1", "t1", AgentActivity::NeedsInput),
            ("s2", "t2", AgentActivity::Blocked),
            ("s3", "t3", AgentActivity::Done),
            ("s4", "t4", AgentActivity::ReadyForReview),
            ("s5", "t5", AgentActivity::Working),
            ("s6", "t6", AgentActivity::Waiting),
        ] {
            set_activity(&mut ws, id, term, state);
        }
        let cards = project_cards(&ws, WindowId::Main, &all_running, None);
        let mut waiting: Vec<String> = cards[0]
            .attention
            .iter()
            .map(|a| match a {
                Attention::Agent { project_id, .. } => project_id.clone(),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        waiting.sort();
        assert_eq!(waiting, ["s1", "s2", "s3", "s4"]);
        // The agent list has every live session, wanting you first.
        assert_eq!(cards[0].agents.len(), 6);
        assert!(cards[0].agents[0].state.wants_attention());
    }

    #[test]
    fn a_stopped_agent_does_not_need_attention_whatever_it_last_said() {
        let mut ws = workspace(vec![repo("r1", "widgets"), session("s1", "r1", "t1")]);
        set_activity(&mut ws, "s1", "t1", AgentActivity::Blocked);
        let cards = project_cards(&ws, WindowId::Main, &|_| false, None);
        assert!(cards[0].attention.is_empty());
        assert!(!cards[0].agents[0].running());
    }

    #[test]
    fn an_agent_in_a_worktree_is_named_on_its_row() {
        let mut s = session("s1", "r1", "t1");
        s.repo_ids.clear();
        s.path = "/wt/w1".into();
        let ws = workspace(vec![
            repo("r1", "widgets"),
            worktree("w1", "r1", "feat/a"),
            s,
        ]);
        let cards = project_cards(&ws, WindowId::Main, &all_running, None);
        assert_eq!(
            cards[0].agents.len(),
            1,
            "a session in a worktree is its repo's"
        );
        assert_eq!(cards[0].agents[0].checkout.as_deref(), Some("r1-feat/a"));
        assert_eq!(cards[0].worktrees[0].agents, ["agent s1"]);
    }

    #[test]
    fn closed_sessions_and_other_repos_sessions_are_left_out() {
        let mut closed = session("s1", "r1", "t1");
        closed.closed_at = Some(1);
        let ws = workspace(vec![
            repo("r1", "widgets"),
            repo("r2", "gadgets"),
            closed,
            session("s2", "r2", "t2"),
        ]);
        let cards = project_cards(&ws, WindowId::Main, &all_running, None);
        assert!(cards[0].agents.is_empty());
        assert_eq!(cards[1].agents.len(), 1);
    }

    #[test]
    fn prs_that_cannot_merge_need_attention_when_yours_or_from_here() {
        let mut ws = workspace(vec![repo("r1", "widgets"), worktree("w1", "r1", "feat/a")]);
        let mut ci_fails = repo_pr(1, "someone", "feat/a"); // from a worktree
        ci_fails.ci = Some(failing());
        let mut conflicts = repo_pr(2, "me", "elsewhere"); // yours
        conflicts.pr.readiness = Some(PrReadiness {
            merge_state: MergeState::Conflicting,
            review_decision: Some(ReviewDecision::ChangesRequested),
            unresolved_threads: 0,
            threads_truncated: false,
        });
        let mut not_ours = repo_pr(3, "someone", "other"); // neither
        not_ours.ci = Some(failing());
        let healthy = repo_pr(4, "me", "fine");
        set_git(
            &mut ws,
            "r1",
            ApiGitStatus {
                branch: Some("main".into()),
                repo_pull_requests: Some(vec![ci_fails, conflicts, not_ours, healthy]),
                ..Default::default()
            },
        );
        let cards = project_cards(&ws, WindowId::Main, &all_running, Some("me"));
        let prs: Vec<(u32, Vec<PrProblem>)> = cards[0]
            .attention
            .iter()
            .map(|a| match a {
                Attention::PullRequest {
                    number, problems, ..
                } => (*number, problems.clone()),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(
            prs,
            [
                (2, vec![PrProblem::Conflicts, PrProblem::ChangesRequested]),
                (1, vec![PrProblem::ChecksFailing(2)]),
            ]
        );
    }

    #[test]
    fn without_a_pr_list_a_checkouts_own_failing_pr_still_shows() {
        let mut ws = workspace(vec![repo("r1", "widgets"), worktree("w1", "r1", "feat/a")]);
        set_git(
            &mut ws,
            "w1",
            ApiGitStatus {
                branch: Some("feat/a".into()),
                pr_info: Some(pr_info(9)),
                ci_checks: Some(failing()),
                ..Default::default()
            },
        );
        let cards = project_cards(&ws, WindowId::Main, &all_running, None);
        assert!(cards[0].pull_requests.is_none());
        assert_eq!(
            cards[0].attention,
            [Attention::PullRequest {
                number: 9,
                title: "feat/a".into(),
                url: "https://github.com/acme/widgets/pull/9".into(),
                problems: vec![PrProblem::ChecksFailing(2)],
            }]
        );
        assert_eq!(
            cards[0].worktrees[0].ci.as_ref().map(|c| c.status.clone()),
            Some(CiStatus::Failure)
        );
    }

    #[test]
    fn a_merged_pr_needs_nothing() {
        let mut pr = pr_info(5);
        pr.state = PrState::Merged;
        assert!(super::pr_problems(&pr, Some(&failing())).is_empty());
    }

    #[test]
    fn your_own_prs_come_first_then_those_from_here() {
        let mut ws = workspace(vec![repo("r1", "widgets"), worktree("w1", "r1", "feat/a")]);
        set_git(
            &mut ws,
            "r1",
            ApiGitStatus {
                branch: Some("main".into()),
                repo_pull_requests: Some(vec![
                    repo_pr(1, "someone", "x"),
                    repo_pr(2, "someone", "feat/a"),
                    repo_pr(3, "me", "y"),
                    repo_pr(4, "someone", "z"),
                ]),
                ..Default::default()
            },
        );
        let cards = project_cards(&ws, WindowId::Main, &all_running, Some("me"));
        let order: Vec<u32> = cards[0]
            .pull_requests
            .as_ref()
            .unwrap()
            .iter()
            .map(|p| p.pr.pr.number)
            .collect();
        assert_eq!(order, [3, 2, 1, 4]);

        // Without a login, nothing is "yours", and branches still lead.
        let cards = project_cards(&ws, WindowId::Main, &all_running, None);
        let first = &cards[0].pull_requests.as_ref().unwrap()[0];
        assert_eq!(first.pr.pr.number, 2);
        assert!(!first.mine && first.from_here);
    }
}
