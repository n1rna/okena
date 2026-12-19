//! Where the Cmd+P switcher can take you: the agent sessions and projects of
//! the active space, found by typing part of a name, what an agent is about,
//! or its project. The file finder lists the same agent sessions above its
//! files.

use crate::workspace::state::{ProjectData, Workspace};
use okena_core::agent_activity::AgentActivity;
use okena_files::file_search::{JumpTarget, JumpTone};
use okena_views_sidebar::sidebar::agent_outline::OutlineRow;

/// A state's word, as an agent's card shows it.
fn state_label(state: AgentActivity) -> &'static str {
    match state {
        AgentActivity::Working => "Working",
        AgentActivity::Waiting => "Waiting",
        AgentActivity::NeedsInput => "Needs input",
        AgentActivity::ReadyForReview => "Ready for review",
        AgentActivity::Blocked => "Blocked",
        AgentActivity::Done => "Done",
        AgentActivity::Stopped => "Stopped",
        AgentActivity::Unknown => "Needs attention",
    }
}

/// One agent session as a finder target, with what it is doing now.
fn session_target(ws: &Workspace, p: &ProjectData) -> JumpTarget {
    let repos: Vec<String> = okena_workspace::state::agent_links::session_repos(p, &ws.data().projects)
        .into_iter()
        .filter_map(|id| ws.project(&id).map(|repo| repo.name.clone()))
        .collect();
    let activity = p
        .layout
        .as_ref()
        .map(|layout| layout.collect_terminal_ids())
        .unwrap_or_default()
        .iter()
        .find_map(|tid| ws.agent_activity(&p.id, tid));
    target(p, &repos, activity)
}

/// Every agent session in the active space as a finder target: the live
/// ones, then the closed ones, each group most recently active first.
pub(crate) fn agent_jump_targets(ws: &Workspace) -> Vec<JumpTarget> {
    let mut sessions: Vec<&ProjectData> = ws
        .projects_in_active_space()
        .filter(|p| p.agent_role().is_some())
        .collect();
    sessions.sort_by_key(|p| {
        (
            p.closed_at.is_some(),
            std::cmp::Reverse(p.last_activity_at.unwrap_or(0)),
        )
    });
    sessions.into_iter().map(|p| session_target(ws, p)).collect()
}

/// Everything the switcher lists, and the row to start on: the live agent
/// sessions in the order and under the headings the sidebar's Agents list
/// draws them (`outline`), then the projects, most recently active first,
/// then the closed sessions — what you are most likely going to first, and
/// history last. It starts on the first session after `current` that waits
/// on you, so Cmd+P then Enter goes to the next thing to answer; with none,
/// on the top row.
pub(crate) fn switch_targets(
    ws: &Workspace,
    outline: &[OutlineRow],
    current: Option<&str>,
) -> (Vec<JumpTarget>, usize) {
    let mut targets: Vec<JumpTarget> = outline
        .iter()
        .filter_map(|row| {
            let p = ws.project(&row.id)?;
            let mut t = session_target(ws, p);
            t.section = row.section.clone();
            t.depth = row.depth;
            if current == Some(row.id.as_str()) {
                t.tag = format!("{} · here", t.tag);
            }
            Some(t)
        })
        .collect();
    let waiting: Vec<usize> = outline
        .iter()
        .enumerate()
        .filter(|(_, row)| row.needs_you && current != Some(row.id.as_str()))
        .map(|(i, _)| i)
        .collect();
    let at = current.and_then(|id| outline.iter().position(|row| row.id == id));
    let selected = waiting
        .iter()
        .find(|&&i| at.is_none_or(|at| i > at))
        .or_else(|| waiting.first())
        .copied()
        .unwrap_or(0);

    let mut projects: Vec<&ProjectData> = ws
        .projects_in_active_space()
        .filter(|p| p.agent_role().is_none() && p.closed_at.is_none())
        .collect();
    projects.sort_by_key(|p| std::cmp::Reverse(p.last_activity_at.unwrap_or(0)));
    targets.extend(projects.into_iter().map(|p| JumpTarget {
        section: PROJECTS_SECTION.to_string(),
        ..project_target(p)
    }));

    let mut closed: Vec<&ProjectData> = ws
        .projects_in_active_space()
        .filter(|p| p.agent_role().is_some() && p.closed_at.is_some())
        .collect();
    closed.sort_by_key(|p| std::cmp::Reverse(p.closed_at.unwrap_or(0)));
    targets.extend(closed.into_iter().map(|p| JumpTarget {
        section: CLOSED_SECTION.to_string(),
        ..session_target(ws, p)
    }));
    (targets, selected)
}

/// What the recent-session switcher lists: the open agent sessions and
/// projects of the active space, the ones you were in most recently first
/// (this run's focus history, then their last activity), so the one on
/// screen is first and the one before it second.
pub(crate) fn recent_targets(ws: &Workspace, current: Option<&str>) -> Vec<JumpTarget> {
    let mut places: Vec<&ProjectData> = ws
        .projects_in_active_space()
        .filter(|p| p.closed_at.is_none())
        .collect();
    places.sort_by(|a, b| {
        let here = |p: &ProjectData| current != Some(p.id.as_str());
        here(a)
            .cmp(&here(b))
            .then_with(|| ws.access_history.cmp_by_recency(&a.id, &b.id))
            .then_with(|| b.last_activity_at.unwrap_or(0).cmp(&a.last_activity_at.unwrap_or(0)))
    });
    places
        .into_iter()
        .map(|p| {
            if p.agent_role().is_some() {
                session_target(ws, p)
            } else {
                project_target(p)
            }
        })
        .collect()
}

const PROJECTS_SECTION: &str = "Projects";
const CLOSED_SECTION: &str = "Closed";

/// A project as a switcher row: its name over its path.
fn project_target(p: &ProjectData) -> JumpTarget {
    let branch = p
        .worktree_info
        .as_ref()
        .map(|w| w.branch_name.clone())
        .filter(|b| !b.is_empty());
    JumpTarget {
        id: p.id.clone(),
        title: p.name.clone(),
        detail: p.path.clone(),
        tag: String::new(),
        tone: JumpTone::Normal,
        keywords: branch.unwrap_or_default(),
        kind: "project",
        icon: "icons/folder.svg",
        ..Default::default()
    }
}

const CLOSED_TAG: &str = "closed";

fn target(p: &ProjectData, repos: &[String], activity: Option<AgentActivity>) -> JumpTarget {
    let tasks = || p.task_ref.iter().chain(p.also_tasks.iter());
    // A ticket session is usually named after its ticket's key: the ticket's
    // title says more than the key twice.
    let title = match p.task_ref.as_ref() {
        Some(task) if task.display_key == p.name && !task.title.trim().is_empty() => {
            format!("{} — {}", task.display_key, task.title)
        }
        _ => p.name.clone(),
    };
    // What it last said, else what it was started for.
    let about = p
        .agent
        .as_ref()
        .and_then(|a| a.status.clone())
        .or_else(|| p.custom_session.clone())
        .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|text| !text.is_empty());
    let detail = [(!repos.is_empty()).then(|| repos.join(", ")), about]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let mut keywords: Vec<String> = tasks()
        .flat_map(|t| [t.display_key.clone(), t.title.clone()])
        .collect();
    keywords.push(p.name.clone());
    keywords.push(p.path.clone());
    keywords.extend(p.custom_session.clone());
    keywords.extend(p.spec_change.clone());
    keywords.extend(p.task_draft.clone());
    let (tag, tone) = match (p.closed_at.is_some(), activity) {
        (true, _) => (CLOSED_TAG.to_string(), JumpTone::Muted),
        (false, None) => ("session".to_string(), JumpTone::Normal),
        (false, Some(activity)) => (
            state_label(activity).to_lowercase(),
            match activity {
                AgentActivity::NeedsInput
                | AgentActivity::ReadyForReview
                | AgentActivity::Blocked
                | AgentActivity::Unknown => JumpTone::Attention,
                AgentActivity::Stopped | AgentActivity::Done => JumpTone::Muted,
                _ => JumpTone::Normal,
            },
        ),
    };
    JumpTarget {
        id: p.id.clone(),
        title,
        detail,
        tag,
        tone,
        keywords: keywords.join(" "),
        kind: "agent",
        icon: "",
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::{project_target, switch_targets, target};
    use crate::workspace::state::{Workspace, WorkspaceData};
    use okena_views_sidebar::sidebar::agent_outline::OutlineRow;

    fn row(id: &str, depth: usize, section: &str, needs_you: bool) -> OutlineRow {
        OutlineRow {
            id: id.into(),
            depth,
            section: section.into(),
            shown: true,
            needs_you,
        }
    }

    #[test]
    fn the_switcher_lists_agents_as_the_sidebar_heads_them_and_starts_on_the_next_waiting() {
        let mut data = WorkspaceData::empty();
        data.projects = vec![
            project(serde_json::json!({ "id": "a", "name": "a", "path": "/p", "custom_session": "x" })),
            project(serde_json::json!({ "id": "b", "name": "b", "path": "/p", "custom_session": "x" })),
            project(serde_json::json!({ "id": "c", "name": "c", "path": "/p", "custom_session": "x" })),
            project(serde_json::json!({ "id": "gone", "name": "gone", "path": "/p", "custom_session": "x", "closed_at": 3 })),
            project(serde_json::json!({ "id": "repo", "name": "repo", "path": "/r" })),
        ];
        data.project_order = ["a", "b", "c", "gone", "repo"].map(String::from).to_vec();
        let ws = Workspace::new(data);
        let outline = [
            row("a", 0, "Needs you", true),
            row("b", 1, "Needs you", true),
            row("c", 0, "Working", false),
        ];

        let (targets, selected) = switch_targets(&ws, &outline, Some("a"));
        let listed: Vec<(&str, &str, usize)> = targets
            .iter()
            .map(|t| (t.id.as_str(), t.section.as_str(), t.depth))
            .collect();
        assert_eq!(
            listed,
            [
                ("a", "Needs you", 0),
                ("b", "Needs you", 1),
                ("c", "Working", 0),
                ("repo", "Projects", 0),
                ("gone", "Closed", 0),
            ]
        );
        // On `a`, the next one waiting is `b`; past the last, back to the first.
        assert_eq!(selected, 1);
        assert_eq!(switch_targets(&ws, &outline, Some("b")).1, 0);
        // Nothing waiting: the top.
        let quiet = [row("c", 0, "Working", false)];
        assert_eq!(switch_targets(&ws, &quiet, None).1, 0);
    }
    use crate::workspace::state::ProjectData;
    use okena_core::agent_activity::AgentActivity;
    use okena_files::file_search::JumpTone;

    fn project(json: serde_json::Value) -> ProjectData {
        serde_json::from_value(json).expect("a minimal project deserializes")
    }

    #[test]
    fn a_ticket_session_is_titled_by_its_ticket_and_found_by_all_its_tickets() {
        let task = |key: &str, title: &str| {
            serde_json::json!({
                "id": { "provider": "linear", "external_id": key },
                "display_key": key, "title": title, "url": "",
            })
        };
        let p = project(serde_json::json!({
            "id": "s", "name": "QBL-1", "path": "/work/s",
            "task_ref": task("QBL-1", "Fix login"),
            "also_tasks": [task("QBL-2", "Token expiry")],
        }));
        let t = target(&p, &["okena".to_string()], Some(AgentActivity::NeedsInput));
        assert_eq!(t.title, "QBL-1 — Fix login");
        assert_eq!(t.detail, "okena");
        assert!(t.keywords.contains("QBL-2") && t.keywords.contains("Token expiry"));
        assert_eq!((t.tag.as_str(), t.tone), ("needs input", JumpTone::Attention));
    }

    #[test]
    fn a_goal_session_says_what_it_is_for_until_it_reports_and_closed_is_history() {
        let mut p = project(serde_json::json!({
            "id": "s", "name": "web", "path": "/work/s",
            "custom_session": "port the\n  agents view",
        }));
        let t = target(&p, &[], None);
        assert_eq!(t.detail, "port the agents view");
        assert_eq!(t.tag, "session");

        p.closed_at = Some(5);
        let t = target(&p, &[], Some(AgentActivity::Working));
        assert_eq!((t.tag.as_str(), t.tone), ("closed", JumpTone::Muted));
    }

    #[test]
    fn a_project_is_listed_by_name_over_its_path_and_found_by_its_branch() {
        let p = project(serde_json::json!({
            "id": "p", "name": "okena", "path": "/work/okena",
            "worktree_info": {
                "parent_project_id": "root", "branch_name": "feat/island",
                "main_repo_path": "/work/main", "worktree_path": "/work/okena",
            },
        }));
        let t = project_target(&p);
        assert_eq!((t.title.as_str(), t.detail.as_str()), ("okena", "/work/okena"));
        assert_eq!((t.kind, t.icon), ("project", "icons/folder.svg"));
        assert!(t.keywords.contains("feat/island"));
    }
}
