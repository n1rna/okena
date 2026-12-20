//! The Projects list's cards view, drawn in a test window: which cards there
//! are, in what order, and which agents each one lists.
//!
//! In its own file for the reason `from_project_test` gives. Drawn rather
//! than asked: the cards' cursor list is built by the render pass.

use super::{Sidebar, SidebarCursorItem, SidebarList};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use okena_ui::theme::{DARK_THEME, GlobalThemeProvider};
use okena_workspace::focus::FocusManager;
use okena_workspace::request_broker::RequestBroker;
use okena_workspace::state::{ProjectData, WindowId, Workspace, WorkspaceData};

fn project(json: serde_json::Value) -> ProjectData {
    serde_json::from_value(json).unwrap()
}

fn task(external: &str) -> serde_json::Value {
    serde_json::json!({
        "id": { "provider": "linear", "external_id": external },
        "display_key": external.to_uppercase(), "title": "t", "url": "http://x",
    })
}

/// A remote project listed first; a local repo with a worktree on task u1,
/// an agent on u1 and the sub-agent it started; a coordinator given the repo;
/// a second local repo with nothing on it; a spec session tied to no repo.
fn workspace_data() -> WorkspaceData {
    let mut data = WorkspaceData::empty();
    data.projects = vec![
        project(serde_json::json!({
            "id": "remote:box:api", "name": "api", "path": "/srv/api",
            "connection_id": "box",
        })),
        project(serde_json::json!({
            "id": "repo", "name": "repo", "path": "/r", "worktree_ids": ["wt1"],
        })),
        project(serde_json::json!({
            "id": "wt1", "name": "wt1", "path": "/r/wt1", "task_ref": task("u1"),
            "worktree_info": {
                "parent_project_id": "repo", "main_repo_path": "/r",
                "worktree_path": "/r/wt1", "branch_name": "wt1",
            },
        })),
        project(serde_json::json!({
            "id": "lead", "name": "lead", "path": "/projects", "task_ref": task("u1"),
        })),
        project(serde_json::json!({
            "id": "helper", "name": "helper", "path": "/projects", "task_ref": task("u1"),
            "started_by": "lead",
        })),
        project(serde_json::json!({
            "id": "coord", "name": "coord", "path": "/projects",
            "custom_session": "goal", "repo_ids": ["repo"],
        })),
        project(serde_json::json!({
            "id": "quiet", "name": "quiet", "path": "/q",
        })),
        project(serde_json::json!({
            "id": "spec", "name": "spec", "path": "/specs", "spec_change": "add-login",
        })),
    ];
    data.project_order = ["remote:box:api", "repo", "lead", "helper", "coord", "quiet", "spec"]
        .map(String::from)
        .to_vec();
    data
}

fn draw(cx: &mut TestAppContext) -> (Entity<Sidebar>, &mut VisualTestContext) {
    cx.update(|cx| cx.set_global(GlobalThemeProvider(|_| DARK_THEME)));
    let data = workspace_data();
    let (sidebar, vcx) = cx.add_window_view(|_window, cx| {
        let workspace = cx.new(|_| Workspace::new(data));
        let focus = cx.new(|_| FocusManager::new());
        let broker = cx.new(|_| RequestBroker::new());
        let mut sidebar = Sidebar::new(
            WindowId::Main,
            workspace,
            focus,
            broker,
            Default::default(),
            cx,
        );
        sidebar.list = SidebarList::Projects;
        sidebar
    });
    vcx.run_until_parked();
    (sidebar, vcx)
}

fn rows(sidebar: &Entity<Sidebar>, vcx: &mut VisualTestContext) -> Vec<String> {
    sidebar.update(vcx, |s, cx| {
        s.build_cursor_items(cx)
            .into_iter()
            .map(|item| match item {
                SidebarCursorItem::Project { project_id } => format!("card:{project_id}"),
                SidebarCursorItem::Agent { project_id } => format!("agent:{project_id}"),
                other => format!("{other:?}"),
            })
            .collect()
    })
}

#[gpui::test]
fn each_project_is_a_card_with_its_top_level_agents(cx: &mut TestAppContext) {
    let (sidebar, vcx) = draw(cx);
    let rows = rows(&sidebar, vcx);
    // This machine's projects before the remote one; no worktree rows; the
    // sub-agent left to the Agents list; the agent tied to no project on a
    // card of its own, which has no heading to stop on.
    assert_eq!(rows[0], "card:repo");
    let mut on_repo: Vec<&str> = rows[1..3].iter().map(String::as_str).collect();
    on_repo.sort();
    assert_eq!(on_repo, ["agent:coord", "agent:lead"]);
    assert_eq!(rows[3..], ["card:quiet", "card:remote:box:api", "agent:spec"]);
}

#[gpui::test]
fn a_folded_card_keeps_its_heading_and_hides_its_agents(cx: &mut TestAppContext) {
    let (sidebar, vcx) = draw(cx);
    sidebar.update(vcx, |s, cx| s.toggle_project_card("repo", cx));
    vcx.run_until_parked();
    assert_eq!(
        rows(&sidebar, vcx),
        ["card:repo", "card:quiet", "card:remote:box:api", "agent:spec"]
    );

    sidebar.update(vcx, |s, cx| s.toggle_project_card("repo", cx));
    vcx.run_until_parked();
    assert_eq!(rows(&sidebar, vcx).len(), 6);
}

#[gpui::test]
fn the_tree_is_one_choice_away(cx: &mut TestAppContext) {
    let (sidebar, vcx) = draw(cx);
    sidebar.update(vcx, |s, cx| {
        s.set_projects_view(okena_workspace::state::ProjectsView::Tree, cx)
    });
    vcx.run_until_parked();
    // The tree lists the worktree under its repo again.
    assert!(
        sidebar.update(vcx, |s, cx| s.build_cursor_items(cx)).iter().any(
            |item| matches!(item, SidebarCursorItem::WorktreeProject { project_id } if project_id == "wt1")
        )
    );
}
