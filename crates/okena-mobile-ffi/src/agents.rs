//! The agents of one connection, grouped and ordered as the desktop's Agents
//! list shows them in its Active view.
//!
//! Every rule comes from `okena-state`, the same code the desktop sidebar
//! draws from: who sits under whom ([`agent_tree::arrange`]), which panes of
//! a session run agents of their own ([`agent_groups::split_panes`]), what
//! a group shows as ([`agent_groups::as_entry`]) and the tiers it is listed
//! in ([`active_agents::arrange`]). What is new here is reading those inputs
//! off the daemon's [`StateResponse`] instead of the desktop's mirror.

use std::collections::HashMap;

use okena_core::agent_activity::AgentActivity;
use okena_core::api::{ApiLayoutNode, ApiProject, StateResponse};
use okena_core::harness::AgentPurpose;
use okena_state::active_agents::{self, ActiveAgent, AgentTier};
use okena_state::agent_groups;
use okena_state::agent_tree::{self, AgentNode};

/// One line of a group: a session's own agent, or an agent opened in another
/// pane of a session's window (`pane`).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AgentRow {
    /// The session (project) the agent belongs to.
    pub session_id: String,
    /// The terminal the agent runs in: what to open, stream and prompt.
    /// `None` while nothing runs.
    pub terminal_id: Option<String>,
    pub name: String,
    /// What the session was started to do: `build`, `task`, `spec`, `docs`,
    /// `scan` or `agent`, as the desktop's badge says. `pane` for a pane agent.
    pub badge: String,
    /// The keys of the tickets it works on, its own first.
    pub tickets: Vec<String>,
    /// The OpenSpec change it works on.
    pub spec: Option<String>,
    /// `working`, `waiting`, `needs_input`, `ready_for_review`, `blocked`,
    /// `done`, `stopped` or `unknown`.
    pub activity: String,
    /// `needs_you`, `working` or `idle`: what the activity asks of you.
    pub tier: String,
    /// The status line the agent last reported.
    pub status: Option<String>,
    /// What it asks, while it needs input.
    pub question: Option<String>,
    /// Next steps it offers: each sends its instruction to the agent.
    pub suggestions: Vec<AgentSuggestionInfo>,
    /// 0 for the group's top session, 1 for what sits under it, and so on.
    /// A pane agent is one deeper than its session.
    pub depth: u32,
    pub pane: bool,
    /// The folder the session runs in, which names the repository.
    pub folder: String,
    pub last_activity_at: Option<u64>,
    /// The machine's orchestrator.
    pub orchestrator: bool,
    pub space_id: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AgentSuggestionInfo {
    pub label: String,
    pub instruction: String,
}

/// One piece of work: a top session and everything listed under it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AgentGroup {
    pub root_id: String,
    /// The tier of the member that asks most of you: which section it is in.
    pub tier: String,
    /// The most recent activity of any member.
    pub last_activity_at: Option<u64>,
    /// Idle and quiet for longer than a day: the desktop leaves it out of the
    /// Active view until asked to show everything.
    pub stale: bool,
    /// The top session first, then the rest in list order.
    pub members: Vec<AgentRow>,
}

/// The live agents of `state` in Active-view order: groups that need you,
/// then working ones, then the rest, most recent first in each. Every space
/// is listed: the phone is about all of a machine's agents.
pub fn agent_groups(state: &StateResponse, now: u64) -> Vec<AgentGroup> {
    let sessions: Vec<(usize, &ApiProject)> = state
        .projects
        .iter()
        .enumerate()
        .filter(|(_, p)| p.closed_at.is_none() && badge(p).is_some())
        .collect();

    // Most recent first, as the desktop's activity sort: never-active last.
    let mut sorted = sessions.clone();
    sorted.sort_by(|(_, a), (_, b)| {
        b.last_activity_at
            .cmp(&a.last_activity_at)
            .then_with(|| a.name.cmp(&b.name))
    });
    let nodes: Vec<AgentNode> = sorted
        .iter()
        .map(|(seq, p)| AgentNode {
            id: p.id.clone(),
            task_id: p.task_ref.as_ref().map(|t| t.id.external_id.clone()),
            parent_task_id: p.task_ref.as_ref().and_then(|t| t.parent_id.clone()),
            started_by: p.started_by.clone(),
            spec_change: spec_key(p).map(str::to_string),
            machine: None,
            seq: *seq,
            head: None,
        })
        .collect();
    let placed = agent_tree::arrange(&nodes);
    let by_id: HashMap<&str, &ApiProject> =
        sessions.iter().map(|(_, p)| (p.id.as_str(), *p)).collect();

    let depths: Vec<(String, usize)> = placed.iter().map(|a| (a.id.clone(), a.depth)).collect();
    let mut groups: Vec<AgentGroup> = Vec::new();
    let mut entries: Vec<ActiveAgent> = Vec::new();
    for group in agent_groups::groups_of(&depths) {
        let mut members: Vec<AgentRow> = Vec::new();
        let ids = std::iter::once((group.root.clone(), 0)).chain(group.members.iter().cloned());
        for (id, depth) in ids {
            if let Some(p) = by_id.get(id.as_str()) {
                members.extend(session_rows(p, depth as u32));
            }
        }
        // A running top session takes its members' reviews, as on the
        // desktop (`agent_groups::shown_to_you`).
        let parent_takes = members
            .first()
            .is_some_and(|root| agent_groups::parent_takes_reports(activity_of(&root.activity)));
        let agents: Vec<ActiveAgent> = members
            .iter()
            .map(|m| {
                let activity = activity_of(&m.activity);
                ActiveAgent {
                    id: format!(
                        "{}/{}",
                        m.session_id,
                        m.terminal_id.as_deref().unwrap_or("")
                    ),
                    activity: if m.session_id == group.root {
                        activity
                    } else {
                        agent_groups::shown_to_you(activity, parent_takes)
                    },
                    last_activity_at: m.last_activity_at,
                }
            })
            .collect();
        let Some(entry) = agent_groups::as_entry(&group.root, &agents) else {
            continue;
        };
        groups.push(AgentGroup {
            root_id: group.root,
            tier: tier_name(AgentTier::of(entry.activity)).to_string(),
            last_activity_at: entry.last_activity_at,
            stale: active_agents::is_stale(&entry, now, active_agents::DEFAULT_IDLE_CUTOFF_MS),
            members,
        });
        entries.push(entry);
    }

    let order = active_agents::arrange(entries, now, active_agents::DEFAULT_IDLE_CUTOFF_MS, true);
    let mut by_root: HashMap<String, AgentGroup> =
        groups.into_iter().map(|g| (g.root_id.clone(), g)).collect();
    order
        .rows
        .into_iter()
        .filter_map(|(_, root)| by_root.remove(&root))
        .collect()
}

/// A session's own agent and its pane agents, in that order.
fn session_rows(p: &ApiProject, depth: u32) -> Vec<AgentRow> {
    let terminals = layout_terminals(p.layout.as_ref());
    let agent_pane = p.layout.as_ref().and_then(agent_pane);
    let split = agent_groups::split_panes(
        agent_pane.is_some(),
        agent_pane.and_then(|pane| pane.as_deref()),
        &terminals,
        |tid| p.agent_activity.contains_key(tid),
    );
    // Whether its agent runs: a session with an agent pane only while that
    // pane has a terminal, one without while any pane does.
    let running = match &split.lead {
        Some(_) => true,
        None if agent_pane.is_some() => false,
        None => !terminals.is_empty(),
    };
    let activity = card_activity(
        running,
        split
            .lead
            .as_deref()
            .and_then(|lead| p.agent_activity.get(lead))
            .copied(),
    );
    let report = p.agent.as_ref();
    // What its loop needs a person for: not the agent's question, so it is
    // said as the status rather than offered an answer.
    let loop_question = report
        .and_then(|a| a.looped.as_ref())
        .and_then(|l| l.question.clone());
    let activity = activity.with_loop_question(loop_question.is_some());
    let mut rows = vec![AgentRow {
        session_id: p.id.clone(),
        terminal_id: split.lead.clone().or_else(|| {
            // Nothing reports yet (a fresh session): its agent pane, else the
            // first terminal, is still where it will run.
            agent_pane
                .and_then(Option::clone)
                .or_else(|| terminals.first().cloned())
        }),
        name: listed_name(p).to_string(),
        badge: session_badge(p, split.lead.as_deref()),
        tickets: p
            .task_ref
            .iter()
            .chain(p.also_tasks.iter())
            .map(|t| t.display_key.clone())
            .collect(),
        spec: spec_key(p).map(str::to_string),
        activity: activity_name(activity).to_string(),
        tier: tier_name(AgentTier::of(activity)).to_string(),
        status: loop_question
            .or_else(|| report.and_then(|a| a.status.clone()))
            .filter(|s| !s.trim().is_empty()),
        question: report
            .and_then(|a| a.question.clone())
            .filter(|q| !q.trim().is_empty() && activity == AgentActivity::NeedsInput),
        suggestions: report
            .map(|a| {
                a.suggestions
                    .iter()
                    .map(|s| AgentSuggestionInfo {
                        label: s.label.clone(),
                        instruction: s.instruction.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        depth,
        pane: false,
        folder: folder_of(&p.path),
        last_activity_at: p.last_activity_at,
        orchestrator: matches!(p.agent_purpose, Some(AgentPurpose::Orchestrator)),
        space_id: p.space_id.clone(),
    }];
    for tid in &split.others {
        let activity = card_activity(true, p.agent_activity.get(tid).copied());
        let report = report.and_then(|a| a.panes.get(tid));
        rows.push(AgentRow {
            session_id: p.id.clone(),
            terminal_id: Some(tid.clone()),
            name: p
                .terminal_names
                .get(tid)
                .filter(|n| !n.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| "Pane agent".to_string()),
            badge: p
                .terminal_agents
                .get(tid)
                .cloned()
                .unwrap_or_else(|| "pane".to_string()),
            tickets: Vec::new(),
            spec: None,
            activity: activity_name(activity).to_string(),
            tier: tier_name(AgentTier::of(activity)).to_string(),
            status: report
                .and_then(|r| r.status.clone())
                .filter(|s| !s.trim().is_empty()),
            question: None,
            suggestions: Vec::new(),
            depth: depth + 1,
            pane: true,
            folder: folder_of(&p.path),
            last_activity_at: p.last_activity_at,
            orchestrator: false,
            space_id: p.space_id.clone(),
        });
    }
    rows
}

/// What a card shows: stopped while nothing runs, else what the agent is
/// doing, working until it says otherwise (the desktop's `card_state`).
fn card_activity(running: bool, activity: Option<AgentActivity>) -> AgentActivity {
    if !running {
        return AgentActivity::Stopped;
    }
    activity.unwrap_or(AgentActivity::Working)
}

/// The coding agent running in `p` (`claude`, `opencode`, `codex`, …), if
/// detected from the daemon's `terminal_agents`, the agent pane's shell, or
/// the session's `default_shell`.
fn session_agent(p: &ApiProject, lead: Option<&str>) -> Option<String> {
    if let Some(agent) = lead.and_then(|tid| p.terminal_agents.get(tid)) {
        return Some(agent.clone());
    }
    if let Some(shell) = p.layout.as_ref().and_then(agent_pane_shell)
        && let Some(agent) = okena_core::agents::detect_session_agent(shell, None, true)
    {
        return Some(agent);
    }
    p.default_shell
        .as_ref()
        .and_then(|shell| okena_core::agents::detect_session_agent(shell, None, true))
}

fn agent_pane_shell(node: &ApiLayoutNode) -> Option<&okena_core::shell::ShellType> {
    match node {
        ApiLayoutNode::Terminal {
            agent: true,
            shell_type,
            ..
        } => Some(shell_type),
        ApiLayoutNode::Terminal { .. } => None,
        ApiLayoutNode::Split { children, .. } | ApiLayoutNode::Tabs { children, .. } => {
            children.iter().find_map(agent_pane_shell)
        }
    }
}

/// The badge a session row displays: for a free-form `agent` session, prefer
/// the detected coding agent (`claude`, `opencode`, `codex`, …) over `"agent"`.
fn session_badge(p: &ApiProject, lead: Option<&str>) -> String {
    let role = badge(p).unwrap_or("agent");
    if role == "agent"
        && let Some(agent) = session_agent(p, lead)
    {
        return agent;
    }
    role.to_string()
}

/// The badge of an agent session, `None` for a plain project. The desktop's
/// `ProjectData::agent_role`, read off the wire project.
fn badge(p: &ApiProject) -> Option<&'static str> {
    match &p.agent_purpose {
        Some(
            AgentPurpose::SpecDraft { .. }
            | AgentPurpose::SpecOwner { .. }
            | AgentPurpose::SpecEdit { .. },
        ) => return Some("spec"),
        Some(
            AgentPurpose::KnowledgeDraft { .. }
            | AgentPurpose::KnowledgeEdit { .. }
            | AgentPurpose::FreeformDraft { .. }
            | AgentPurpose::FreeformEdit { .. },
        ) => return Some("docs"),
        _ => {}
    }
    if p.spec_change.is_some() {
        return Some("spec");
    }
    if p.knowledge_root.is_some() {
        return Some("docs");
    }
    if p.project_scan.is_some() {
        return Some("scan");
    }
    if p.task_draft.is_some() {
        return Some("task");
    }
    if p.custom_session.is_some() {
        return Some(if p.task_ref.is_some() {
            "task"
        } else {
            "agent"
        });
    }
    (p.task_ref.is_some() && p.worktree_info.is_none()).then_some("build")
}

/// A session's name without the kind suffix older sessions carry.
fn listed_name(p: &ApiProject) -> &str {
    let suffix = match badge(p) {
        Some("spec") => " (spec)",
        Some("build" | "task" | "agent") => " (agent)",
        _ => return &p.name,
    };
    p.name.strip_suffix(suffix).unwrap_or(&p.name)
}

/// The OpenSpec change a session works on: the one linked to it, else the
/// one it drafts.
fn spec_key(p: &ApiProject) -> Option<&str> {
    p.agent
        .as_ref()
        .and_then(|a| a.spec.as_ref())
        .and_then(|link| link.change.as_deref())
        .or(p.spec_change.as_deref())
        .filter(|change| !change.trim().is_empty())
}

/// The layout's terminals in order.
fn layout_terminals(layout: Option<&ApiLayoutNode>) -> Vec<String> {
    fn walk(node: &ApiLayoutNode, out: &mut Vec<String>) {
        match node {
            ApiLayoutNode::Terminal { terminal_id, .. } => out.extend(terminal_id.clone()),
            ApiLayoutNode::Split { children, .. } | ApiLayoutNode::Tabs { children, .. } => {
                children.iter().for_each(|c| walk(c, out))
            }
        }
    }
    let mut out = Vec::new();
    if let Some(layout) = layout {
        walk(layout, &mut out);
    }
    out
}

/// The session's agent pane, when the layout marks one: `Some(terminal)`,
/// whose terminal is `None` while it is not running.
fn agent_pane(node: &ApiLayoutNode) -> Option<&Option<String>> {
    match node {
        ApiLayoutNode::Terminal {
            terminal_id, agent, ..
        } => agent.then_some(terminal_id),
        ApiLayoutNode::Split { children, .. } | ApiLayoutNode::Tabs { children, .. } => {
            children.iter().find_map(agent_pane)
        }
    }
}

fn folder_of(path: &str) -> String {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|f| !f.is_empty())
        .unwrap_or(path)
        .to_string()
}

fn activity_name(a: AgentActivity) -> &'static str {
    match a {
        AgentActivity::Working => "working",
        AgentActivity::Waiting => "waiting",
        AgentActivity::NeedsInput => "needs_input",
        AgentActivity::ReadyForReview => "ready_for_review",
        AgentActivity::Blocked => "blocked",
        AgentActivity::Done => "done",
        AgentActivity::Stopped => "stopped",
        AgentActivity::Unknown => "unknown",
    }
}

fn activity_of(name: &str) -> AgentActivity {
    match name {
        "working" => AgentActivity::Working,
        "waiting" => AgentActivity::Waiting,
        "needs_input" => AgentActivity::NeedsInput,
        "ready_for_review" => AgentActivity::ReadyForReview,
        "blocked" => AgentActivity::Blocked,
        "done" => AgentActivity::Done,
        "stopped" => AgentActivity::Stopped,
        _ => AgentActivity::Unknown,
    }
}

fn tier_name(t: AgentTier) -> &'static str {
    match t {
        AgentTier::NeedsYou => "needs_you",
        AgentTier::Working => "working",
        AgentTier::Idle => "idle",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn project(v: serde_json::Value) -> ApiProject {
        let mut base = json!({
            "id": "p", "name": "p", "path": "/src/okena", "show_in_overview": true,
            "layout": null, "terminal_names": {}, "folder_color": "default",
        });
        base.as_object_mut()
            .unwrap()
            .extend(v.as_object().unwrap().clone());
        serde_json::from_value(base).expect("project")
    }

    fn pane(id: &str, agent: bool) -> serde_json::Value {
        json!({ "type": "terminal", "terminal_id": id, "minimized": false,
                "detached": false, "agent": agent })
    }

    fn state(projects: Vec<ApiProject>) -> StateResponse {
        let mut s: StateResponse = serde_json::from_value(json!({
            "state_version": 1, "projects": [], "focused_project_id": null,
            "fullscreen_terminal": null,
        }))
        .expect("state");
        s.projects = projects;
        s
    }

    #[test]
    fn plain_projects_and_closed_sessions_are_not_agents() {
        let s = state(vec![
            project(json!({ "id": "repo" })),
            project(json!({ "id": "gone", "custom_session": "x", "closed_at": 5 })),
            project(
                json!({ "id": "a", "name": "Fix login", "custom_session": "x",
                            "layout": pane("t1", true) }),
            ),
        ]);
        let groups = agent_groups(&s, 0);
        assert_eq!(groups.len(), 1);
        let row = &groups[0].members[0];
        assert_eq!(
            (row.name.as_str(), row.badge.as_str()),
            ("Fix login", "agent")
        );
        assert_eq!(row.terminal_id.as_deref(), Some("t1"));
        assert_eq!(row.folder, "okena");
        // Running with nothing reported yet reads as working.
        assert_eq!(row.activity, "working");
    }

    #[test]
    fn custom_session_badge_shows_detected_coding_agent() {
        let s = state(vec![
            project(json!({
                "id": "a", "name": "Build", "custom_session": "x",
                "layout": pane("t1", true),
                "terminal_agents": { "t1": "opencode" }
            })),
            project(json!({
                "id": "b", "name": "Review", "custom_session": "y",
                "layout": pane("t2", true),
                "default_shell": { "type": "Custom", "path": "/usr/local/bin/codex", "args": [] }
            })),
        ]);
        let groups = agent_groups(&s, 0);
        let badges: Vec<(&str, &str)> = groups
            .iter()
            .map(|g| (g.members[0].name.as_str(), g.members[0].badge.as_str()))
            .collect();
        assert!(badges.contains(&("Build", "opencode")), "{badges:?}");
        assert!(badges.contains(&("Review", "codex")), "{badges:?}");
    }

    #[test]
    fn a_started_agent_sits_under_its_starter_with_its_pane_agents() {
        let s = state(vec![
            project(json!({
                "id": "lead", "custom_session": "x",
                "layout": { "type": "split", "direction": "horizontal", "sizes": [0.5, 0.5],
                            "children": [pane("t1", true), pane("t2", false)] },
                "agent_activity": { "t1": "working", "t2": "needs_input" },
                "terminal_names": { "t2": "codex" },
            })),
            project(
                json!({ "id": "sub", "custom_session": "y", "started_by": "lead",
                            "layout": pane("t3", true),
                            "agent_activity": { "t3": "waiting" } }),
            ),
        ]);
        let groups = agent_groups(&s, 0);
        assert_eq!(groups.len(), 1, "one piece of work");
        let g = &groups[0];
        let lines: Vec<(&str, u32, bool, &str)> = g
            .members
            .iter()
            .map(|m| {
                (
                    m.terminal_id.as_deref().unwrap(),
                    m.depth,
                    m.pane,
                    m.activity.as_str(),
                )
            })
            .collect();
        assert_eq!(
            lines,
            [
                ("t1", 0, false, "working"),
                ("t2", 1, true, "needs_input"),
                ("t3", 1, false, "waiting")
            ]
        );
        assert_eq!(g.members[1].name, "codex");
        // The pane agent that asks for you sets the group's section.
        assert_eq!(g.tier, "needs_you");
    }

    #[test]
    fn groups_that_need_you_come_first_then_working_then_recent() {
        let s = state(vec![
            project(
                json!({ "id": "idle", "custom_session": "x", "layout": pane("a", true),
                            "agent_activity": { "a": "waiting" }, "last_activity_at": 30 }),
            ),
            project(
                json!({ "id": "busy", "custom_session": "x", "layout": pane("b", true),
                            "agent_activity": { "b": "working" }, "last_activity_at": 10 }),
            ),
            project(
                json!({ "id": "asks", "custom_session": "x", "layout": pane("c", true),
                            "agent_activity": { "c": "needs_input" }, "last_activity_at": 20,
                            "agent": { "question": "Merge it?", "suggestions": [
                                { "label": "Merge", "instruction": "Merge the PR." } ] } }),
            ),
        ]);
        let groups = agent_groups(&s, 100);
        let roots: Vec<&str> = groups.iter().map(|g| g.root_id.as_str()).collect();
        assert_eq!(roots, ["asks", "busy", "idle"]);
        let asks = &groups[0].members[0];
        assert_eq!(asks.question.as_deref(), Some("Merge it?"));
        assert_eq!(asks.suggestions[0].instruction, "Merge the PR.");
    }

    #[test]
    fn a_session_whose_agent_pane_is_not_running_is_stopped() {
        let s = state(vec![project(json!({
            "id": "a", "task_ref": null, "custom_session": "x",
            "layout": { "type": "terminal", "terminal_id": null, "minimized": false,
                        "detached": false, "agent": true },
        }))]);
        let row = &agent_groups(&s, 0)[0].members[0];
        assert_eq!(
            (row.activity.as_str(), row.tier.as_str()),
            ("stopped", "idle")
        );
        assert_eq!(row.terminal_id, None);
    }

    #[test]
    fn a_quiet_group_older_than_a_day_is_stale() {
        let day = active_agents::DEFAULT_IDLE_CUTOFF_MS;
        let s = state(vec![project(json!({
            "id": "a", "custom_session": "x", "layout": pane("t", true),
            "agent_activity": { "t": "waiting" }, "last_activity_at": 1,
        }))]);
        assert!(agent_groups(&s, day + 10)[0].stale);
        assert!(!agent_groups(&s, 10)[0].stale);
    }
}
