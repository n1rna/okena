//! The sidebar drawn in a real (test) window, driven by keys and the mouse.
//!
//! In its own file for the reason `from_project_test` gives. These tests go
//! through the window on purpose: what they pin is how a keystroke or a drag
//! reaches the sidebar, which a call to the handler would skip.

use super::{Sidebar, SidebarList};
use crate::{SidebarConfirm, SidebarDown, SidebarEscape, SidebarToggleExpand, SidebarUp};
use gpui::{
    AppContext as _, Entity, KeyBinding, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    point, px,
};
use okena_core::api::ActionRequest;
use okena_ui::theme::{DARK_THEME, GlobalThemeProvider};
use okena_workspace::focus::FocusManager;
use okena_workspace::request_broker::RequestBroker;
use okena_workspace::state::{ProjectData, WindowId, Workspace, WorkspaceData};
use std::cell::RefCell;
use std::rc::Rc;

/// Every action the sidebar dispatched, in order.
type Actions = Rc<RefCell<Vec<ActionRequest>>>;

fn project(json: serde_json::Value) -> ProjectData {
    serde_json::from_value(json).unwrap()
}

/// A repo with a worktree, a repo filed in a folder, and an agent session.
fn workspace_data() -> WorkspaceData {
    let mut data = WorkspaceData::empty();
    data.projects = vec![
        project(serde_json::json!({
            "id": "repo", "name": "repo", "path": "/r", "worktree_ids": ["wt"],
        })),
        project(serde_json::json!({
            "id": "wt", "name": "wt", "path": "/r/wt",
            "worktree_info": {
                "parent_project_id": "repo", "main_repo_path": "/r",
                "worktree_path": "/r/wt", "branch_name": "wt",
            },
        })),
        project(serde_json::json!({ "id": "filed", "name": "filed", "path": "/f" })),
        project(serde_json::json!({
            "id": "agent", "name": "agent", "path": "/projects", "custom_session": "goal",
        })),
    ];
    data.folders = vec![
        serde_json::from_value(serde_json::json!({
            "id": "folder", "name": "folder", "project_ids": ["filed"],
        }))
        .unwrap(),
    ];
    data.project_order = ["repo", "folder", "agent"].map(String::from).to_vec();
    data
}

/// The sidebar's keys as `okena-app` binds them by default. Repeated here
/// because the bindings live in the app crate, above this one.
fn bind_sidebar_keys(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.bind_keys([
            KeyBinding::new("up", SidebarUp, Some("Sidebar")),
            KeyBinding::new("down", SidebarDown, Some("Sidebar")),
            KeyBinding::new("enter", SidebarConfirm, Some("Sidebar")),
            KeyBinding::new("space", SidebarToggleExpand, Some("Sidebar")),
            KeyBinding::new("left", SidebarToggleExpand, Some("Sidebar")),
            KeyBinding::new("right", SidebarToggleExpand, Some("Sidebar")),
            KeyBinding::new("escape", SidebarEscape, Some("Sidebar")),
        ]);
    });
}

/// Draw the sidebar over `data`, showing `list`.
fn draw(
    cx: &mut TestAppContext,
    mut data: WorkspaceData,
    list: SidebarList,
) -> (Entity<Sidebar>, Actions, &mut VisualTestContext) {
    // These cover the tree, not the default project cards.
    data.main_window.projects_view = okena_workspace::state::ProjectsView::Tree;
    cx.update(|cx| cx.set_global(GlobalThemeProvider(|_| DARK_THEME)));
    bind_sidebar_keys(cx);
    let actions: Actions = Rc::default();
    let (for_project, for_connection) = (actions.clone(), actions.clone());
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
        sidebar.list = list;
        sidebar.set_dispatch_action(Box::new(move |_, action, _| {
            for_project.borrow_mut().push(action);
        }));
        sidebar.set_dispatch_for_connection(Box::new(move |_, action, _| {
            for_connection.borrow_mut().push(action);
        }));
        sidebar
    });
    vcx.run_until_parked();
    (sidebar, actions, vcx)
}

/// Type `fix login bug` over the name the rename box opened on, press Enter.
fn type_a_name_with_spaces(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.simulate_keystrokes("f i x space l o g i n space b u g enter");
    vcx.run_until_parked();
}

fn renamed_to(actions: &Actions) -> Vec<String> {
    actions
        .borrow()
        .iter()
        .filter_map(|action| match action {
            ActionRequest::RenameProject { name, .. }
            | ActionRequest::RenameFolder { name, .. }
            | ActionRequest::RenameTerminal { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect()
}

// ---- rename (QBL-438) ----

#[gpui::test]
fn renaming_an_agent_session_keeps_the_spaces_typed(cx: &mut TestAppContext) {
    let (sidebar, actions, vcx) = draw(cx, workspace_data(), SidebarList::Agents);
    sidebar.update_in(vcx, |s, window, cx| {
        s.start_project_rename("agent".into(), "agent".into(), window, cx);
    });
    type_a_name_with_spaces(vcx);
    assert_eq!(renamed_to(&actions), ["fix login bug"]);
}

#[gpui::test]
fn renaming_a_project_keeps_the_spaces_typed(cx: &mut TestAppContext) {
    let (sidebar, actions, vcx) = draw(cx, workspace_data(), SidebarList::Projects);
    sidebar.update_in(vcx, |s, window, cx| {
        s.start_project_rename("repo".into(), "repo".into(), window, cx);
    });
    type_a_name_with_spaces(vcx);
    assert_eq!(renamed_to(&actions), ["fix login bug"]);
}

#[gpui::test]
fn renaming_a_worktree_keeps_the_spaces_typed(cx: &mut TestAppContext) {
    let (sidebar, actions, vcx) = draw(cx, workspace_data(), SidebarList::Projects);
    sidebar.update_in(vcx, |s, window, cx| {
        s.start_project_rename("wt".into(), "wt".into(), window, cx);
    });
    type_a_name_with_spaces(vcx);
    assert_eq!(renamed_to(&actions), ["fix login bug"]);
}

#[gpui::test]
fn renaming_a_folder_keeps_the_spaces_typed(cx: &mut TestAppContext) {
    let (sidebar, actions, vcx) = draw(cx, workspace_data(), SidebarList::Projects);
    sidebar.update_in(vcx, |s, window, cx| {
        s.start_folder_rename("folder".into(), "folder".into(), window, cx);
    });
    type_a_name_with_spaces(vcx);
    assert_eq!(renamed_to(&actions), ["fix login bug"]);
}

#[gpui::test]
fn renaming_a_terminal_keeps_the_spaces_typed(cx: &mut TestAppContext) {
    // A project with one terminal, expanded so the terminal's row — and with
    // it the rename box — is on screen.
    let mut data = workspace_data();
    let mut solo = project(serde_json::json!({ "id": "solo", "name": "solo", "path": "/s" }));
    solo.layout = Some(okena_workspace::state::LayoutNode::Terminal {
        start_page: None,
        terminal_id: Some("t1".into()),
        minimized: false,
        detached: false,
        shell_type: Default::default(),
        zoom_level: 1.0,
        agent: false,
        pending_agent_resume: None,
    });
    data.projects.push(solo);
    data.project_order.push("solo".into());
    let (sidebar, actions, vcx) = draw(cx, data, SidebarList::Projects);
    sidebar.update_in(vcx, |s, window, cx| {
        s.toggle_expanded("solo", cx);
        s.start_rename("solo".into(), "t1".into(), "zsh".into(), window, cx);
    });
    type_a_name_with_spaces(vcx);
    assert_eq!(renamed_to(&actions), ["fix login bug"]);
}

#[gpui::test]
fn the_arrow_keys_move_the_caret_in_a_rename(cx: &mut TestAppContext) {
    // Left and right are bound in the sidebar too, to the same expand toggle
    // as space, and were lost to a rename the same way.
    let (sidebar, actions, vcx) = draw(cx, workspace_data(), SidebarList::Agents);
    sidebar.update_in(vcx, |s, window, cx| {
        s.start_project_rename("agent".into(), "ab".into(), window, cx);
    });
    vcx.run_until_parked();
    // The name opens selected; End drops the selection with the caret after
    // it, and left then steps back one.
    vcx.simulate_keystrokes("end left space enter");
    vcx.run_until_parked();
    assert_eq!(renamed_to(&actions), ["a b"]);
}

#[gpui::test]
fn a_rename_opens_with_the_name_selected(cx: &mut TestAppContext) {
    // Typing straight away replaces the old name rather than adding to it…
    let (sidebar, actions, vcx) = draw(cx, workspace_data(), SidebarList::Agents);
    sidebar.update_in(vcx, |s, window, cx| {
        s.start_project_rename("agent".into(), "agent".into(), window, cx);
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("x enter");
    vcx.run_until_parked();
    assert_eq!(renamed_to(&actions), ["x"]);

    // …while moving the caret first keeps it, to be edited. A folder this
    // time, so in the list that draws folders.
    let (sidebar, actions, vcx) = draw(cx, workspace_data(), SidebarList::Projects);
    sidebar.update_in(vcx, |s, window, cx| {
        s.start_folder_rename("folder".into(), "folder".into(), window, cx);
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("end s enter");
    vcx.run_until_parked();
    assert_eq!(renamed_to(&actions), ["folders"]);
}

// ---- pinning and arranging agents (QBL-438) ----

fn agent(id: &str, pinned: bool) -> ProjectData {
    let mut p = project(serde_json::json!({
        "id": id, "name": id, "path": "/projects", "custom_session": "goal",
    }));
    p.pinned = pinned;
    p
}

/// An agent on the task `task`, whose parent task is `parent`.
fn on_task(id: &str, task: &str, parent: Option<&str>) -> ProjectData {
    project(serde_json::json!({
        "id": id, "name": id, "path": "/projects",
        "task_ref": {
            "id": { "provider": "linear", "external_id": task },
            "display_key": task, "title": "t", "url": "http://x", "parent_id": parent,
        },
    }))
}

/// `p1` and `p2` pinned, in that order; `u1` and `u2` not; an `epic` with a
/// `story` under it, not pinned. A repo sits among them in `project_order`.
fn agents_data() -> WorkspaceData {
    let mut data = WorkspaceData::empty();
    data.projects = vec![
        project(serde_json::json!({ "id": "repo", "name": "repo", "path": "/r" })),
        agent("p1", true),
        agent("u1", false),
        agent("p2", true),
        agent("u2", false),
        on_task("epic", "E", None),
        on_task("story", "S", Some("E")),
    ];
    data.project_order = ["repo", "p1", "u1", "p2", "u2", "epic", "story"]
        .map(String::from)
        .to_vec();
    data
}

fn center(vcx: &mut VisualTestContext, selector: &'static str) -> gpui::Point<gpui::Pixels> {
    vcx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} was painted"))
        .center()
}

/// Press on `from`, carry it to `to`, let go. `to` is looked up once the
/// drag is under way, since the list makes room as one starts.
fn drag(vcx: &mut VisualTestContext, from: &'static str, to: &'static str) {
    let start = center(vcx, from);
    vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(
        start + point(px(6.0), px(6.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    vcx.run_until_parked();
    let end = center(vcx, to);
    vcx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
}

/// What was dispatched, as `move <id> <index>` and `pin <id>`.
fn dispatched(actions: &Actions) -> Vec<String> {
    actions
        .borrow()
        .iter()
        .map(|action| match action {
            ActionRequest::MoveProject {
                project_id,
                new_index,
            } => format!("move {project_id} {new_index}"),
            ActionRequest::ToggleProjectPinned { project_id } => format!("pin {project_id}"),
            other => format!("{other:?}"),
        })
        .collect()
}

#[gpui::test]
fn dragging_an_unpinned_agent_onto_a_pinned_one_pins_it_there(cx: &mut TestAppContext) {
    let (_sidebar, actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    drag(vcx, "agent-card-u2", "agent-card-p2");
    // Just above p2: index 3 of the order without u2 (repo, p1, u1, p2, …).
    assert_eq!(dispatched(&actions), ["move u2 3", "pin u2"]);
}

#[gpui::test]
fn dragging_a_pinned_agent_within_the_pinned_ones_only_moves_it(cx: &mut TestAppContext) {
    let (_sidebar, actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    drag(vcx, "agent-card-p2", "agent-card-p1");
    assert_eq!(dispatched(&actions), ["move p2 1"]);
}

#[gpui::test]
fn dragging_below_the_last_pinned_agent_pins_at_the_end(cx: &mut TestAppContext) {
    let (_sidebar, actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    drag(vcx, "agent-card-u1", "agent-pin-tail-");
    // After p2 in the order without u1 (repo, p1, p2, …).
    assert_eq!(dispatched(&actions), ["move u1 3", "pin u1"]);
}

#[gpui::test]
fn dragging_a_pinned_agent_out_among_the_rest_unpins_it(cx: &mut TestAppContext) {
    let (_sidebar, actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    drag(vcx, "agent-card-p1", "agent-card-u1");
    // The same action unpins as pins: it is a toggle.
    assert_eq!(dispatched(&actions), ["pin p1"]);
}

#[gpui::test]
fn dragging_an_unpinned_agent_among_the_unpinned_does_nothing(cx: &mut TestAppContext) {
    let (_sidebar, actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    drag(vcx, "agent-card-u1", "agent-card-u2");
    assert_eq!(dispatched(&actions), Vec::<String>::new());
}

#[gpui::test]
fn the_first_pin_can_be_made_by_dragging(cx: &mut TestAppContext) {
    let mut data = agents_data();
    for p in &mut data.projects {
        p.pinned = false;
    }
    let (_sidebar, actions, vcx) = draw(cx, data, SidebarList::Agents);
    let resting = vcx.debug_bounds("agent-pin-head").unwrap().size.height;

    let start = center(vcx, "agent-card-u1");
    vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(
        start + point(px(6.0), px(6.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    vcx.run_until_parked();
    // With nothing pinned the strip at the top opens up into somewhere to aim.
    let carrying = vcx.debug_bounds("agent-pin-head").unwrap().size.height;
    assert!(
        carrying > resting,
        "the pin strip stayed {resting:?} tall while an agent was carried"
    );
    let end = center(vcx, "agent-pin-head");
    vcx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    // Nothing else is pinned, so there is no place to take: it is only pinned.
    assert_eq!(dispatched(&actions), ["pin u1"]);
}

#[gpui::test]
fn a_group_is_dragged_by_its_parent_and_never_by_a_sub_agent(cx: &mut TestAppContext) {
    let (_sidebar, actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    // The sub-agent's card is not something that can be picked up.
    let start = center(vcx, "agent-card-story");
    vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(
        start + point(px(6.0), px(6.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    vcx.run_until_parked();
    assert!(!vcx.update(|_, cx| cx.has_active_drag()));
    let end = center(vcx, "agent-card-p1");
    vcx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(dispatched(&actions), Vec::<String>::new());

    // Its parent is, and one move and one pin carry the whole group: the
    // sub-agent is listed under its parent wherever the parent is.
    drag(vcx, "agent-card-epic", "agent-card-p1");
    assert_eq!(dispatched(&actions), ["move epic 1", "pin epic"]);
}

fn right_click(vcx: &mut VisualTestContext, selector: &'static str) {
    let at = center(vcx, selector);
    vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    vcx.run_until_parked();
}

fn press(vcx: &mut VisualTestContext, selector: &'static str) {
    let at = center(vcx, selector);
    vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
}

#[gpui::test]
fn the_menu_pins_at_the_end_of_the_pinned_agents_and_unpins(cx: &mut TestAppContext) {
    let (_sidebar, actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    right_click(vcx, "agent-card-u1");
    press(vcx, "agent-menu-pin");
    // Below p2, so agents sit in the order they were pinned.
    assert_eq!(dispatched(&actions), ["move u1 3", "pin u1"]);
    // And the menu has closed.
    assert!(vcx.debug_bounds("agent-menu-pin").is_none());

    actions.borrow_mut().clear();
    right_click(vcx, "agent-card-p1");
    press(vcx, "agent-menu-pin");
    assert_eq!(dispatched(&actions), ["pin p1"]);
}

/// Default, showing, and Client A beside it.
fn publish_two_spaces(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let state = cx.new(|_| okena_workspace::spaces_state::SpacesState::new());
        state.update(cx, |state, cx| {
            state.set(
                vec![
                    okena_core::spaces::SpaceData::new("default", "Default"),
                    okena_core::spaces::SpaceData::new("client-a", "Client A"),
                ],
                "default".into(),
                cx,
            );
        });
        cx.set_global(okena_workspace::spaces_state::GlobalSpacesState(state));
    });
}

/// The agents as the window holds them: mirrored from its own daemon, under
/// that daemon's connection.
fn from_the_local_daemon(mut data: WorkspaceData) -> WorkspaceData {
    for project in &mut data.projects {
        project.connection_id =
            Some(okena_transport::client::LOCAL_DAEMON_CONNECTION_ID.to_string());
    }
    data
}

fn moves(actions: &Actions) -> Vec<String> {
    actions
        .borrow()
        .iter()
        .filter_map(|action| match action {
            ActionRequest::AgentMoveToSpace { project_id, space } => {
                Some(format!("{project_id} -> {space}"))
            }
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn an_agents_menu_offers_every_other_space_to_move_to(cx: &mut TestAppContext) {
    publish_two_spaces(cx);
    let data = from_the_local_daemon(agents_data());
    let (_sidebar, actions, vcx) = draw(cx, data, SidebarList::Agents);
    right_click(vcx, "agent-card-epic");
    assert!(
        vcx.debug_bounds("agent-menu-move-default").is_none(),
        "not the space it is already in"
    );
    press(vcx, "agent-menu-move-client-a");
    assert_eq!(moves(&actions), ["epic -> client-a"]);
    assert!(vcx.debug_bounds("agent-menu-move-client-a").is_none(), "the menu closed");
}

#[gpui::test]
fn an_agent_dropped_on_a_space_moves_there(cx: &mut TestAppContext) {
    publish_two_spaces(cx);
    let data = from_the_local_daemon(agents_data());
    let (_sidebar, actions, vcx) = draw(cx, data, SidebarList::Agents);
    drag(vcx, "agent-card-u1", "space-dot-client-a");
    assert_eq!(moves(&actions), ["u1 -> client-a"]);

    // Dropped on the space it is already in, nothing is asked.
    actions.borrow_mut().clear();
    drag(vcx, "agent-card-u1", "space-dot-default");
    assert!(moves(&actions).is_empty());
}

#[gpui::test]
fn an_agent_from_another_machine_offers_no_space_to_move_to(cx: &mut TestAppContext) {
    publish_two_spaces(cx);
    let mut data = agents_data();
    for project in &mut data.projects {
        project.connection_id = Some("office-mac".to_string());
    }
    let (_sidebar, actions, vcx) = draw(cx, data, SidebarList::Agents);
    right_click(vcx, "agent-card-epic");
    assert!(vcx.debug_bounds("agent-menu-move-client-a").is_none());
    drag(vcx, "agent-card-u1", "space-dot-client-a");
    assert!(moves(&actions).is_empty());
}

#[gpui::test]
fn a_sub_agents_menu_does_not_offer_to_pin_it(cx: &mut TestAppContext) {
    let (_sidebar, _actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    // The sub-agent first: the parent's menu, once open, covers the card
    // below it.
    right_click(vcx, "agent-card-story");
    assert!(vcx.debug_bounds("agent-menu-pin").is_none());
    right_click(vcx, "agent-card-epic");
    assert!(vcx.debug_bounds("agent-menu-pin").is_some());
}

#[gpui::test]
fn folding_a_group_hides_its_sub_agents_and_nothing_else(cx: &mut TestAppContext) {
    let (_sidebar, actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    assert!(vcx.debug_bounds("agent-card-story").is_some());

    press(vcx, "agent-fold-epic");
    assert!(vcx.debug_bounds("agent-card-story").is_none());
    // The parent's card and the fold control stay, and every other agent.
    for still in [
        "agent-card-epic",
        "agent-fold-epic",
        "agent-card-p1",
        "agent-card-u1",
    ] {
        assert!(vcx.debug_bounds(still).is_some(), "{still} went with it");
    }
    // Folding is the sidebar's own: nothing about pins or order is sent.
    assert_eq!(dispatched(&actions), Vec::<String>::new());

    press(vcx, "agent-fold-epic");
    assert!(vcx.debug_bounds("agent-card-story").is_some());
}

/// The agents' cards as painted, top to bottom.
fn painted_order(vcx: &mut VisualTestContext) -> Vec<&'static str> {
    let mut cards: Vec<(f32, &'static str)> = [
        ("p1", "agent-card-p1"),
        ("p2", "agent-card-p2"),
        ("u1", "agent-card-u1"),
        ("u2", "agent-card-u2"),
        ("epic", "agent-card-epic"),
        ("story", "agent-card-story"),
    ]
    .into_iter()
    .map(|(id, selector)| (f32::from(center(vcx, selector).y), id))
    .collect();
    cards.sort_by(|a, b| a.0.total_cmp(&b.0));
    cards.into_iter().map(|(_, id)| id).collect()
}

#[gpui::test]
fn the_list_paints_pinned_agents_first_in_both_sorts(cx: &mut TestAppContext) {
    use okena_workspace::state::AgentSortMode;
    // Arranged p2-then-p1, against both the name and the activity order, and
    // with the unpinned agents the more recently active.
    let mut data = agents_data();
    data.project_order = ["p2", "repo", "u1", "p1", "u2", "epic", "story"]
        .map(String::from)
        .to_vec();
    for (id, at) in [
        ("p1", 5),
        ("p2", 1),
        ("u1", 50),
        ("u2", 60),
        ("epic", 40),
        ("story", 70),
    ] {
        let p = data.projects.iter_mut().find(|p| p.id == id).unwrap();
        p.last_activity_at = Some(at);
    }

    data.main_window.agent_sort_mode = AgentSortMode::Activity;
    let (_sidebar, _actions, vcx) = draw(cx, data.clone(), SidebarList::Agents);
    assert_eq!(
        painted_order(vcx),
        ["p2", "p1", "u2", "u1", "epic", "story"]
    );

    data.main_window.agent_sort_mode = AgentSortMode::Name;
    let (_sidebar, _actions, vcx) = draw(cx, data, SidebarList::Agents);
    assert_eq!(
        painted_order(vcx),
        ["p2", "p1", "epic", "story", "u1", "u2"]
    );
}

/// Agents in two repos and one in none: `web-job` runs in `web`'s checkout,
/// `fix` works on two tickets in `api`, `free` is tied to no repo.
fn agents_by_project_data() -> WorkspaceData {
    let mut data = WorkspaceData::empty();
    let mut fix = on_task("fix", "API-1", None);
    fix.also_tasks = vec![
        serde_json::from_value(serde_json::json!({
            "id": { "provider": "linear", "external_id": "API-2" },
            "display_key": "API-2", "title": "second", "url": "http://x",
        }))
        .unwrap(),
    ];
    fix.repo_ids = vec!["api".to_string()];
    let mut web_job = agent("web-job", false);
    web_job.path = "/w".to_string();
    data.projects = vec![
        project(serde_json::json!({ "id": "web", "name": "web", "path": "/w" })),
        project(serde_json::json!({ "id": "api", "name": "api", "path": "/a" })),
        web_job,
        fix,
        agent("free", false),
    ];
    data.project_order = ["web", "api", "web-job", "fix", "free"]
        .map(String::from)
        .to_vec();
    data
}

#[gpui::test]
fn agents_sit_under_their_project_by_name_and_unlinked_ones_last(cx: &mut TestAppContext) {
    let (_sidebar, _actions, vcx) = draw(cx, agents_by_project_data(), SidebarList::Agents);
    let y = |vcx: &mut VisualTestContext, s: &'static str| f32::from(center(vcx, s).y);
    let api = y(vcx, "agent-project-project:api");
    let fix = y(vcx, "agent-card-fix");
    let web = y(vcx, "agent-project-project:web");
    let job = y(vcx, "agent-card-web-job");
    let none = y(vcx, "agent-project-project:");
    let free = y(vcx, "agent-card-free");
    assert!(api < fix && fix < web && web < job && job < none && none < free);
    // A ticket session's badge is its tickets, not its kind.
    assert!(vcx.debug_bounds("agent-tickets-fix").is_some());
    assert!(vcx.debug_bounds("agent-tickets-free").is_none());
}

#[gpui::test]
fn folding_a_project_hides_its_agents_and_nothing_else(cx: &mut TestAppContext) {
    let (_sidebar, actions, vcx) = draw(cx, agents_by_project_data(), SidebarList::Agents);
    press(vcx, "agent-project-project:api");
    assert!(vcx.debug_bounds("agent-card-fix").is_none());
    assert!(vcx.debug_bounds("agent-project-project:api").is_some());
    assert!(vcx.debug_bounds("agent-card-web-job").is_some());
    assert!(dispatched(&actions).is_empty(), "a fold is the window's, not the daemon's");
    press(vcx, "agent-project-project:api");
    assert!(vcx.debug_bounds("agent-card-fix").is_some());
}

// ---- residents ----

fn resident(id: &str, name: &str) -> okena_core::residents::ApiResident {
    okena_core::residents::ApiResident {
        id: id.into(),
        name: name.into(),
        role: String::new(),
        color: "#56b6c2".into(),
        shape: Default::default(),
    }
}

/// Like `draw`, with the local daemon listing `residents`; also hands back
/// the broker, where a click on a face sends its request.
fn draw_with_residents(
    cx: &mut TestAppContext,
    data: WorkspaceData,
    list: SidebarList,
    residents: Vec<okena_core::residents::ApiResident>,
) -> (Entity<RequestBroker>, &mut VisualTestContext) {
    let (broker, _sidebar, vcx) = draw_with_a_devbox(cx, data, list, residents, Vec::new());
    (broker, vcx)
}

/// As [`draw_with_residents`], with a connected `devbox` listing its own.
fn draw_with_a_devbox(
    cx: &mut TestAppContext,
    data: WorkspaceData,
    list: SidebarList,
    residents: Vec<okena_core::residents::ApiResident>,
    on_devbox: Vec<okena_core::residents::ApiResident>,
) -> (Entity<RequestBroker>, Entity<Sidebar>, &mut VisualTestContext) {
    let (sidebar, _actions, vcx) = draw(cx, data, list);
    let broker = vcx.update(|_, cx| sidebar.read(cx).request_broker.clone());
    sidebar.update_in(vcx, |sidebar, _window, cx| {
        sidebar.set_remote_connections(Box::new(move |_| {
            [
                (
                    okena_transport::client::LOCAL_DAEMON_CONNECTION_ID,
                    &residents,
                ),
                ("devbox", &on_devbox),
            ]
            .into_iter()
            .map(|(id, residents)| crate::RemoteConnectionSnapshot {
                config: serde_json::from_value(serde_json::json!({
                    "id": id, "name": id, "host": "127.0.0.1", "port": 1,
                }))
                .expect("config"),
                status: okena_transport::client::ConnectionStatus::Connected,
                system_stats: None,
                orchestrator_enabled: true,
                residents: residents.clone(),
            })
            .collect()
        }));
        cx.notify();
    });
    vcx.run_until_parked();
    (broker, sidebar, vcx)
}

#[gpui::test]
fn dragging_a_face_onto_another_puts_it_there_across_machines(cx: &mut TestAppContext) {
    let (broker, sidebar, vcx) = draw_with_a_devbox(
        cx,
        agents_by_project_data(),
        SidebarList::Agents,
        vec![resident("orchestrator", "Otto"), resident("jeff", "Jeff")],
        vec![resident("orchestrator", "Devo")],
    );
    let faces = [
        "resident-local-daemon-orchestrator",
        "resident-local-daemon-jeff",
        "resident-devbox-orchestrator",
    ];
    let painted = |vcx: &mut VisualTestContext| {
        let mut faces = faces;
        faces.sort_by_key(|f| f32::from(center(vcx, f).x) as i32);
        faces
    };
    assert_eq!(painted(vcx), faces);
    drag(vcx, faces[2], faces[0]);
    assert_eq!(painted(vcx), [faces[2], faces[0], faces[1]]);
    drag(vcx, faces[2], faces[1]);
    assert_eq!(painted(vcx), [faces[0], faces[1], faces[2]]);
    // A drag is not a click: nothing was opened.
    let sent = vcx.update(|_, cx| broker.update(cx, |b, _| b.drain_workbench_requests()));
    assert!(sent.is_empty(), "{sent:?}");
    let order = sidebar.read_with(vcx, |s, cx| {
        s.workspace.read(cx).data().main_window.residents_order.clone()
    });
    assert_eq!(
        order,
        ["local-daemon:orchestrator", "local-daemon:jeff", "devbox:orchestrator"]
    );
}

#[gpui::test]
fn only_a_resident_on_another_machine_carries_the_machine_mark(cx: &mut TestAppContext) {
    let (_broker, _sidebar, vcx) = draw_with_a_devbox(
        cx,
        agents_by_project_data(),
        SidebarList::Agents,
        vec![resident("orchestrator", "Otto")],
        vec![resident("orchestrator", "Devo")],
    );
    assert!(vcx.debug_bounds("resident-machine-devbox-orchestrator").is_some());
    assert!(vcx.debug_bounds("resident-machine-local-daemon-orchestrator").is_none());
}

#[gpui::test]
fn the_heading_folds_the_faces_and_then_says_who_waits(cx: &mut TestAppContext) {
    let mut data = agents_by_project_data();
    let mut jeff = agent("jeff-s", false);
    jeff.agent_purpose = Some(okena_core::harness::AgentPurpose::Resident { id: "jeff".into() });
    data.projects.push(jeff);
    data.project_order.push("jeff-s".into());
    let (_broker, vcx) = draw_with_residents(
        cx,
        data,
        SidebarList::Agents,
        vec![resident("jeff", "Jeff")],
    );
    assert!(vcx.debug_bounds("resident-local-daemon-jeff").is_some());
    press(vcx, "residents-header");
    assert!(vcx.debug_bounds("resident-local-daemon-jeff").is_none());
    assert!(vcx.debug_bounds("resident-add").is_some(), "adding stays in reach");
    // Nobody waits, so nothing says so.
    assert!(vcx.debug_bounds("residents-waiting").is_none());
    press(vcx, "residents-header");
    assert!(vcx.debug_bounds("resident-local-daemon-jeff").is_some());
}

#[gpui::test]
fn residents_sit_in_a_row_above_the_list_whether_or_not_they_run(cx: &mut TestAppContext) {
    let (_broker, vcx) = draw_with_residents(
        cx,
        agents_by_project_data(),
        SidebarList::Agents,
        vec![resident("orchestrator", "Otto"), resident("jeff", "Jeff")],
    );
    let otto = center(vcx, "resident-local-daemon-orchestrator");
    let jeff = center(vcx, "resident-local-daemon-jeff");
    let first_heading = center(vcx, "agent-project-project:api");
    assert!(otto.y < first_heading.y && jeff.y < first_heading.y);
    assert_eq!(otto.y, jeff.y, "one row");
    assert!(otto.x < jeff.x, "in the daemon's order");
}

#[gpui::test]
fn a_residents_session_is_its_face_not_a_card(cx: &mut TestAppContext) {
    let mut data = agents_by_project_data();
    let mut orchestrator = agent("orch", false);
    orchestrator.path = "/a".to_string();
    orchestrator.agent_purpose = Some(okena_core::harness::AgentPurpose::Orchestrator);
    let mut jeff = agent("jeff-session", false);
    jeff.agent_purpose = Some(okena_core::harness::AgentPurpose::Resident { id: "jeff".into() });
    for p in [orchestrator, jeff] {
        data.project_order.push(p.id.clone());
        data.projects.push(p);
    }
    let (_broker, vcx) = draw_with_residents(
        cx,
        data,
        SidebarList::Agents,
        vec![resident("orchestrator", "Otto"), resident("jeff", "Jeff")],
    );
    assert!(vcx.debug_bounds("resident-local-daemon-orchestrator").is_some());
    assert!(vcx.debug_bounds("agent-card-orch").is_none());
    assert!(vcx.debug_bounds("agent-card-jeff-session").is_none());
    assert!(vcx.debug_bounds("agent-card-fix").is_some(), "other agents stay");
}

#[gpui::test]
fn clicking_a_face_opens_that_resident_on_its_machine(cx: &mut TestAppContext) {
    let (broker, vcx) = draw_with_residents(
        cx,
        agents_by_project_data(),
        SidebarList::Projects,
        vec![resident("jeff", "Jeff")],
    );
    press(vcx, "resident-local-daemon-jeff");
    let sent = vcx.update(|_, cx| broker.update(cx, |b, _| b.drain_workbench_requests()));
    assert!(
        sent.iter().any(|r| matches!(
            r,
            okena_workspace::requests::WorkbenchRequest::OpenResident { connection_id, resident }
                if connection_id == okena_transport::client::LOCAL_DAEMON_CONNECTION_ID
                    && resident == "jeff"
        )),
        "{sent:?}"
    );
}

/// The resident forms asked for since the last drain.
fn resident_forms(
    vcx: &mut VisualTestContext,
    broker: &Entity<RequestBroker>,
) -> Vec<okena_workspace::requests::ResidentForm> {
    vcx.update(|_, cx| broker.update(cx, |b, _| b.drain_workbench_requests()))
        .into_iter()
        .filter_map(|r| match r {
            okena_workspace::requests::WorkbenchRequest::ResidentForm { form, .. } => Some(form),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn the_rows_plus_asks_for_a_new_resident(cx: &mut TestAppContext) {
    let (broker, vcx) = draw_with_residents(
        cx,
        agents_by_project_data(),
        SidebarList::Agents,
        vec![resident("orchestrator", "Otto")],
    );
    press(vcx, "resident-add");
    assert_eq!(
        resident_forms(vcx, &broker),
        [okena_workspace::requests::ResidentForm::Add]
    );
}

#[gpui::test]
fn a_faces_menu_edits_any_resident_and_removes_all_but_the_orchestrator(cx: &mut TestAppContext) {
    use okena_workspace::requests::ResidentForm;
    let (broker, vcx) = draw_with_residents(
        cx,
        agents_by_project_data(),
        SidebarList::Agents,
        vec![resident("orchestrator", "Otto"), resident("jeff", "Jeff")],
    );
    let right_click = |vcx: &mut VisualTestContext, s: &'static str| {
        let at = center(vcx, s);
        vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        vcx.run_until_parked();
    };
    right_click(vcx, "resident-local-daemon-orchestrator");
    assert!(vcx.debug_bounds("resident-menu-remove").is_none());
    press(vcx, "resident-menu-edit");
    right_click(vcx, "resident-local-daemon-jeff");
    press(vcx, "resident-menu-remove");
    assert_eq!(
        resident_forms(vcx, &broker),
        [
            ResidentForm::Edit { resident: "orchestrator".into() },
            ResidentForm::Remove { resident: "jeff".into(), name: "Jeff".into() },
        ]
    );
}

#[gpui::test]
fn only_a_free_form_agent_offers_to_become_a_resident(cx: &mut TestAppContext) {
    use okena_workspace::requests::ResidentForm;
    let (broker, vcx) = draw_with_residents(
        cx,
        agents_by_project_data(),
        SidebarList::Agents,
        vec![resident("orchestrator", "Otto")],
    );
    let right_click = |vcx: &mut VisualTestContext, s: &'static str| {
        let at = center(vcx, s);
        vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        vcx.run_until_parked();
    };
    right_click(vcx, "agent-card-free");
    press(vcx, "agent-menu-resident");
    let forms = resident_forms(vcx, &broker);
    assert!(
        matches!(&forms[..], [ResidentForm::Adopt { project_id, .. }] if project_id == "free"),
        "{forms:?}"
    );
    // On a ticket. Second, since its menu would cover the other card.
    right_click(vcx, "agent-card-fix");
    assert!(vcx.debug_bounds("agent-menu-view").is_some());
    assert!(vcx.debug_bounds("agent-menu-resident").is_none());
}

#[gpui::test]
fn no_residents_no_row(cx: &mut TestAppContext) {
    let (_broker, vcx) =
        draw_with_residents(cx, agents_by_project_data(), SidebarList::Agents, Vec::new());
    assert!(vcx.debug_bounds("residents-dock").is_none());
}

#[gpui::test]
fn a_pinned_agent_leads_its_own_projects_section(cx: &mut TestAppContext) {
    let mut data = agents_by_project_data();
    let mut second = agent("web-pinned", true);
    second.path = "/w".to_string();
    data.projects.push(second);
    data.project_order.push("web-pinned".to_string());
    let (_sidebar, _actions, vcx) = draw(cx, data, SidebarList::Agents);
    let y = |vcx: &mut VisualTestContext, s: &'static str| f32::from(center(vcx, s).y);
    let web = y(vcx, "agent-project-project:web");
    let pinned = y(vcx, "agent-card-web-pinned");
    let job = y(vcx, "agent-card-web-job");
    let api = y(vcx, "agent-project-project:api");
    assert!(api < web && web < pinned && pinned < job);
}

// ---- the Active agents view ----

/// Three idle agents: `recent` active an hour ago, `older` two hours ago,
/// `stale` two days ago; the window on the Active view.
fn active_view_data() -> WorkspaceData {
    let now = okena_ui::ago::now_millis();
    let hour = 60 * 60 * 1000;
    let mut data = WorkspaceData::empty();
    let stamped = |id: &str, ago: u64| {
        let mut p = agent(id, false);
        p.last_activity_at = Some(now - ago);
        p
    };
    data.projects = vec![
        stamped("older", 2 * hour),
        stamped("stale", 48 * hour),
        stamped("recent", hour),
    ];
    data.project_order = ["older", "stale", "recent"].map(String::from).to_vec();
    data.main_window.agent_list_view = okena_workspace::state::AgentListView::Active;
    data
}

#[gpui::test]
fn the_active_view_lists_recent_first_and_hides_long_quiet_agents(cx: &mut TestAppContext) {
    let (_sidebar, _actions, vcx) = draw(cx, active_view_data(), SidebarList::Agents);
    let recent = center(vcx, "agent-card-recent").y;
    let older = center(vcx, "agent-card-older").y;
    assert!(recent < older, "most recently active first");
    assert!(vcx.debug_bounds("agent-card-stale").is_none(), "quiet for two days");
    // Nothing needs you and nothing is open: no headings, just the agents.
    assert!(vcx.debug_bounds("needs-you-strip").is_none());
    assert!(vcx.debug_bounds("active-agents-tier-Recent").is_none());

    press(vcx, "active-agents-show-all");
    let stale = center(vcx, "agent-card-stale").y;
    assert!(older < stale, "shown last");
}

#[gpui::test]
fn clicking_an_active_card_focuses_its_session(cx: &mut TestAppContext) {
    let (sidebar, _actions, vcx) = draw(cx, active_view_data(), SidebarList::Agents);
    press(vcx, "agent-card-older");
    let focused = vcx.update(|_, cx| {
        sidebar
            .read(cx)
            .focus_manager
            .read(cx)
            .focused_project_id()
            .cloned()
    });
    assert_eq!(focused.as_deref(), Some("older"));
}

#[gpui::test]
fn the_grouped_view_is_still_the_default(cx: &mut TestAppContext) {
    let (_sidebar, _actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    assert!(vcx.debug_bounds("active-agents-tier-Recent").is_none());
    assert!(vcx.debug_bounds("agent-project-project:").is_some());
}

#[gpui::test]
fn the_open_agent_leads_the_active_view_whatever_it_is_doing(cx: &mut TestAppContext) {
    let (_sidebar, _actions, vcx) = draw(cx, active_view_data(), SidebarList::Agents);
    assert!(vcx.debug_bounds("active-agents-tier-Open").is_none(), "nothing open yet");
    press(vcx, "agent-card-older");
    let open = center(vcx, "active-agents-tier-Open").y;
    let older = center(vcx, "agent-card-older").y;
    let heading = center(vcx, "active-agents-tier-Recent").y;
    let recent = center(vcx, "agent-card-recent").y;
    assert!(
        open < older && older < heading && heading < recent,
        "the open agent above the rest"
    );
}

#[gpui::test]
fn opening_an_agent_scrolls_to_it_once(cx: &mut TestAppContext) {
    let mut data = active_view_data();
    let now = okena_ui::ago::now_millis();
    // More than fits, `a0` the most recent.
    for i in 0..60 {
        let mut p = agent(&format!("a{i}"), false);
        p.last_activity_at = Some(now - 1000 * (i + 1));
        data.project_order.push(p.id.clone());
        data.projects.push(p);
    }
    let (sidebar, _actions, vcx) = draw(cx, data, SidebarList::Agents);
    let scroll_to = |vcx: &mut VisualTestContext, y: f32| {
        sidebar.update(vcx, |s, cx| {
            s.scroll_handle.set_offset(point(px(0.0), px(y)));
            cx.notify();
        });
        vcx.run_until_parked();
    };
    let shows = |vcx: &mut VisualTestContext, card: &'static str| {
        let view = sidebar.read_with(vcx, |s, _| s.scroll_handle.bounds());
        let card = vcx.debug_bounds(card).expect("drawn");
        card.top() >= view.top() && card.bottom() <= view.bottom()
    };
    scroll_to(vcx, -900.0);
    let far = (0..60)
        .map(|i| -> &'static str { Box::leak(format!("agent-card-a{i}").into_boxed_str()) })
        .find(|card| shows(vcx, card))
        .expect("a card in view");
    press(vcx, far);
    assert!(shows(vcx, far), "it went to the top, and the list with it");
    assert!(shows(vcx, "active-agents-tier-Open"), "its heading too");
    // From here on the list is the user's to scroll.
    scroll_to(vcx, -900.0);
    assert!(!shows(vcx, far));
}

#[gpui::test]
fn the_open_agent_leads_the_grouped_view(cx: &mut TestAppContext) {
    let mut data = agents_by_project_data();
    let mut pinned = agent("web-pinned", true);
    pinned.path = "/w".to_string();
    data.projects.push(pinned);
    data.project_order.push("web-pinned".to_string());
    let (_sidebar, _actions, vcx) = draw(cx, data, SidebarList::Agents);
    press(vcx, "agent-card-web-job");
    let open = center(vcx, "active-agents-tier-Open").y;
    let job = center(vcx, "agent-card-web-job").y;
    let api = center(vcx, "agent-project-project:api").y;
    let pinned = center(vcx, "agent-card-web-pinned").y;
    assert!(open < job && job < api && job < pinned, "above the projects and the pinned");
}

#[gpui::test]
fn the_view_button_sets_the_view_and_both_orders_of_the_project_one(cx: &mut TestAppContext) {
    use okena_workspace::state::{AgentListView as View, AgentProjectSort, AgentSortMode};
    let (sidebar, _actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    let window = |vcx: &mut VisualTestContext| {
        vcx.update(|_, cx| sidebar.read(cx).workspace.read(cx).data().main_window.clone())
    };
    for (item, view) in [
        ("agents-view-activity", View::Active),
        ("agents-view-project", View::ByProject),
        ("agents-view-custom", View::Custom),
    ] {
        press(vcx, "list-view");
        press(vcx, item);
        assert!(vcx.debug_bounds(item).is_none(), "{item}: the menu closed");
        assert_eq!(window(vcx).agent_list_view, view);
    }
    // An order is the project view's: choosing one shows it, and the menu
    // stays for the other.
    press(vcx, "list-view");
    press(vcx, "agents-projects-activity");
    press(vcx, "agents-sort-name");
    let now = window(vcx);
    assert_eq!(now.agent_list_view, View::ByProject);
    assert_eq!(now.agent_project_sort, AgentProjectSort::Activity);
    assert_eq!(now.agent_sort_mode, AgentSortMode::Name);
}

/// The project sections as drawn, top to bottom.
fn painted_sections(vcx: &mut VisualTestContext) -> Vec<&'static str> {
    let mut sections = ["web", "api", ""];
    sections.sort_by_key(|id| {
        let key: &'static str = Box::leak(format!("agent-project-project:{id}").into_boxed_str());
        f32::from(center(vcx, key).y) as i32
    });
    sections.to_vec()
}

#[gpui::test]
fn projects_are_ordered_apart_from_their_agents(cx: &mut TestAppContext) {
    use okena_workspace::state::AgentProjectSort;
    let mut data = agents_by_project_data();
    for p in &mut data.projects {
        p.last_activity_at = match p.id.as_str() {
            "web-job" => Some(9),
            "fix" => Some(1),
            "free" => Some(99),
            _ => None,
        };
    }
    let (sidebar, actions, vcx) = draw(cx, data, SidebarList::Agents);
    assert_eq!(painted_sections(vcx), ["api", "web", ""], "by name");
    press(vcx, "list-view");
    press(vcx, "agents-projects-activity");
    assert_eq!(painted_sections(vcx), ["web", "api", ""], "no project stays last");
    press(vcx, "agents-projects-name");
    press(vcx, "list-view");
    assert_eq!(painted_sections(vcx), ["api", "web", ""]);
    // Dragged under a sort: the list on screen becomes the Custom order.
    drag(vcx, "agent-project-project:web", "agent-project-project:api");
    assert_eq!(painted_sections(vcx), ["web", "api", ""]);
    let sort = vcx.update(|_, cx| {
        sidebar.read(cx).workspace.read(cx).data().main_window.agent_project_sort
    });
    assert_eq!(sort, AgentProjectSort::Custom);
    drag(vcx, "agent-project-project:api", "agent-project-project:web");
    assert_eq!(painted_sections(vcx), ["api", "web", ""]);
    // Dropped on the agents tied to none: the last of the projects.
    drag(vcx, "agent-project-project:api", "agent-project-project:");
    assert_eq!(painted_sections(vcx), ["web", "api", ""]);
    let outline: Vec<String> = vcx.update(|_, cx| {
        sidebar.read(cx).agent_outline(cx).into_iter().map(|row| row.id).collect()
    });
    assert_eq!(outline, ["web-job", "fix", "free"], "Next Agent walks the list as drawn");
    assert_eq!(dispatched(&actions), Vec::<String>::new());
}

#[gpui::test]
fn a_project_card_is_dragged_to_another_ones_place(cx: &mut TestAppContext) {
    let mut data = WorkspaceData::empty();
    data.projects = ["a", "b", "c", "f1", "f2"]
        .map(|id| project(serde_json::json!({ "id": id, "name": id, "path": format!("/{id}") })))
        .to_vec();
    data.projects.push(project(serde_json::json!({
        "id": "a-tree", "name": "a-tree", "path": "/a-tree",
        "worktree_info": { "parent_project_id": "a" },
    })));
    data.folders = vec![
        serde_json::from_value(serde_json::json!({
            "id": "folder", "name": "folder", "project_ids": ["f1", "f2"],
        }))
        .unwrap(),
    ];
    data.project_order = ["a", "a-tree", "b", "c", "folder"].map(String::from).to_vec();
    let (sidebar, actions, vcx) = draw(cx, data, SidebarList::Projects);
    let workspace = vcx.update(|_, cx| sidebar.read(cx).workspace.clone());
    workspace.update(vcx, |ws, cx| {
        ws.set_projects_view(WindowId::Main, okena_workspace::state::ProjectsView::Cards, cx);
    });
    vcx.run_until_parked();
    // Down, past its own worktree, which goes along: after `c`.
    drag(vcx, "project-card-head-a", "project-card-head-c");
    drag(vcx, "project-card-head-c", "project-card-head-b");
    assert_eq!(dispatched(&actions), ["move a 2", "move c 2"]);
    drag(vcx, "project-card-head-b", "project-card-head-f1");
    assert!(matches!(
        actions.borrow().last(),
        Some(ActionRequest::MoveProjectToFolder { project_id, folder_id, position: Some(1) })
            if project_id == "b" && folder_id == "folder"
    ));
}

#[gpui::test]
fn agents_are_arranged_by_hand_inside_their_project_only(cx: &mut TestAppContext) {
    let mut data = agents_by_project_data();
    for (id, at) in [("web-a", 5), ("web-b", 3)] {
        let mut session = agent(id, id == "web-b");
        session.path = "/w".to_string();
        session.last_activity_at = Some(at);
        data.project_order.push(id.to_string());
        data.projects.push(session);
    }
    let (sidebar, actions, vcx) = draw(cx, data, SidebarList::Agents);
    press(vcx, "list-view");
    press(vcx, "agents-sort-custom");
    press(vcx, "list-view");
    let web = |vcx: &mut VisualTestContext| {
        let mut ids = ["agent-card-web-job", "agent-card-web-a", "agent-card-web-b"];
        ids.sort_by_key(|id| f32::from(center(vcx, id).y) as i32);
        ids.map(|id| id.trim_start_matches("agent-card-"))
    };
    assert_eq!(web(vcx), ["web-b", "web-a", "web-job"], "starts as the list was, pinned first");
    drag(vcx, "agent-card-web-job", "agent-card-web-b");
    assert_eq!(web(vcx), ["web-job", "web-b", "web-a"], "above a pinned one: pins do not count");
    drag(vcx, "agent-card-web-job", "agent-arranged-tail-web");
    assert_eq!(web(vcx), ["web-b", "web-a", "web-job"]);
    // Another project is no place for it.
    let order = |vcx: &mut VisualTestContext| {
        vcx.update(|_, cx| {
            let ws = sidebar.read(cx).workspace.read(cx);
            ws.data().main_window.agents_custom_order.clone()
        })
    };
    let kept = order(vcx);
    drag(vcx, "agent-card-web-a", "agent-card-fix");
    assert_eq!(order(vcx), kept);
    // Opening one leaves it in its place.
    press(vcx, "agent-card-web-job");
    assert_eq!(web(vcx), ["web-b", "web-a", "web-job"]);
    assert_eq!(dispatched(&actions), Vec::<String>::new());
}

#[gpui::test]
fn the_custom_view_is_arranged_by_dragging_and_opening_moves_nothing(cx: &mut TestAppContext) {
    let (sidebar, actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    let before = painted_order(vcx);
    press(vcx, "list-view");
    press(vcx, "agents-view-custom");
    assert_eq!(painted_order(vcx), before, "starts as the list was");

    drag(vcx, "agent-card-u2", "agent-card-p1");
    let order = painted_order(vcx);
    let at = |id: &str| order.iter().position(|o| *o == id).unwrap();
    assert_eq!(at("u2") + 1, at("p1"), "{order:?}");
    assert_eq!(at("epic") + 1, at("story"), "a sub-agent stays under its parent");

    press(vcx, "agent-card-u1");
    assert_eq!(painted_order(vcx), order, "opening one leaves it where it is");
    let outline: Vec<String> = vcx.update(|_, cx| {
        let rows = sidebar.read(cx).agent_outline(cx);
        rows.into_iter().map(|row| row.id).collect()
    });
    assert_eq!(outline, order, "Next Agent walks the list as drawn");

    drag(vcx, "agent-card-u2", "agent-custom-tail");
    assert_eq!(painted_order(vcx).last(), Some(&"u2"));
    // This window's own order: no daemon is told, nothing gets pinned.
    assert_eq!(dispatched(&actions), Vec::<String>::new());
}

#[gpui::test]
fn okenas_own_agents_sit_in_the_folded_system_row(cx: &mut TestAppContext) {
    for view in [
        okena_workspace::state::AgentListView::ByProject,
        okena_workspace::state::AgentListView::Active,
    ] {
        let mut data = active_view_data();
        data.main_window.agent_list_view = view;
        let mut curator = agent("curator", false);
        curator.agent_purpose = Some(okena_core::harness::AgentPurpose::FleetCurator);
        data.projects.push(curator);
        data.project_order.push("curator".to_string());
        let (_sidebar, _actions, vcx) = draw(cx, data, SidebarList::Agents);
        assert!(vcx.debug_bounds("agent-card-curator").is_none(), "{view:?}: not a card");
        assert!(vcx.debug_bounds("system-agent-curator").is_none(), "{view:?}: folded");
        let recent = center(vcx, "agent-card-recent").y;
        let row = center(vcx, "system-agents").y;
        assert!(recent < row, "{view:?}: at the foot");

        press(vcx, "system-agents");
        assert!(vcx.debug_bounds("system-agent-curator").is_some(), "{view:?}: opened");
        assert!(vcx.debug_bounds("agent-card-curator").is_none());
    }
}

#[gpui::test]
fn agents_on_one_curator_topic_are_drawn_together(cx: &mut TestAppContext) {
    use okena_core::fleet_map::{FleetMap, MapTopic, TopicState};
    let mut data = active_view_data();
    let now = okena_ui::ago::now_millis();
    let hour = 60 * 60 * 1000;
    for (id, ago) in [("middle", 3 * hour), ("sibling", 5 * hour)] {
        let mut p = agent(id, false);
        p.last_activity_at = Some(now - ago);
        data.projects.push(p);
        data.project_order.push(id.to_string());
    }
    let map = FleetMap {
        topics: vec![MapTopic {
            id: "spec-x".into(),
            area: "a".into(),
            title: "Spec X".into(),
            summary: "Two agents on one change".into(),
            state: TopicState::InProgress,
            next: None,
            sessions: vec!["older".into(), "sibling".into()],
            links: Vec::new(),
        }],
        ..Default::default()
    };
    cx.update(|cx| cx.set_global(super::GlobalFleetMap(Some(std::sync::Arc::new(map)))));
    let (_sidebar, _actions, vcx) = draw(cx, data, SidebarList::Agents);
    let recent = center(vcx, "agent-card-recent").y;
    let heading = center(vcx, "agent-topic-spec-x").y;
    let older = center(vcx, "agent-card-older").y;
    let sibling = center(vcx, "agent-card-sibling").y;
    let middle = center(vcx, "agent-card-middle").y;
    assert!(recent < heading, "the topic sits where its first agent does");
    assert!(heading < older && older < sibling, "its agents under it, in order");
    assert!(sibling < middle, "pulled together ahead of a more recent agent");

    // Opening one of its agents brings the whole topic to the top.
    press(vcx, "agent-card-sibling");
    let open = center(vcx, "active-agents-tier-Open").y;
    let heading = center(vcx, "agent-topic-spec-x").y;
    let older = center(vcx, "agent-card-older").y;
    let rest = center(vcx, "active-agents-tier-Recent").y;
    let recent = center(vcx, "agent-card-recent").y;
    assert!(open < heading && heading < older, "the topic under Open");
    assert!(older < rest && rest < recent, "its other agent with it, not in the rest");
}

/// Every window request the sidebar queued to delete a session.
fn delete_requests(sidebar: &Entity<Sidebar>, vcx: &mut VisualTestContext) -> Vec<(String, bool)> {
    use okena_workspace::requests::OverlayRequest;
    vcx.update(|_, cx| {
        let broker = sidebar.read(cx).request_broker.clone();
        broker.update(cx, |broker, _| broker.drain_overlay_requests())
    })
    .into_iter()
    .filter_map(|request| match request {
        OverlayRequest::DeleteAgentSession { project_id, ask } => Some((project_id, ask)),
        _ => None,
    })
    .collect()
}

/// `id` on `task`, with one pull request in `state`.
fn with_pr(id: &str, task: &str, state: &str) -> ProjectData {
    let mut session = on_task(id, task, None);
    session.agent = Some(
        serde_json::from_value(serde_json::json!({ "tracked_prs": [{
            "project": "api", "repo_path": "/a", "branch": id,
            "number": 7, "url": format!("https://x/{id}/7"), "state": state,
        }] }))
        .unwrap(),
    );
    session
}

#[gpui::test]
fn an_agents_menu_asks_the_window_to_delete_it(cx: &mut TestAppContext) {
    let (sidebar, actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    right_click(vcx, "agent-card-u1");
    press(vcx, "agent-menu-delete");
    assert!(vcx.debug_bounds("agent-menu-delete").is_none(), "the menu closed");
    assert_eq!(delete_requests(&sidebar, vcx), [("u1".to_string(), true)]);
    assert_eq!(dispatched(&actions), Vec::<String>::new(), "nothing goes unasked");
}

#[gpui::test]
fn archiving_from_the_menu_closes_the_agent(cx: &mut TestAppContext) {
    let (_sidebar, actions, vcx) = draw(cx, agents_data(), SidebarList::Agents);
    right_click(vcx, "agent-card-u1");
    press(vcx, "agent-menu-archive");
    assert!(vcx.debug_bounds("agent-menu-archive").is_none(), "the menu closed");
    assert!(matches!(
        actions.borrow().as_slice(),
        [ActionRequest::AgentClose { project_id }] if project_id == "u1"
    ));
}

#[gpui::test]
fn the_menu_has_the_items_chosen_in_the_order_chosen(cx: &mut TestAppContext) {
    use okena_workspace::settings::{AgentListSettings, AgentMenuItem};
    let mut settings = AgentListSettings::default();
    settings.menu.move_to(AgentMenuItem::Delete, AgentMenuItem::MoveToTop);
    settings.menu.move_to(AgentMenuItem::Archive, AgentMenuItem::MoveToTop);
    settings.menu.set_shown(AgentMenuItem::Pin, false);
    let (_sidebar, _actions, vcx) = draw_with_list_settings(cx, agents_data(), settings);
    right_click(vcx, "agent-card-u1");
    assert!(vcx.debug_bounds("agent-menu-pin").is_none(), "turned off");
    let delete = center(vcx, "agent-menu-delete").y;
    let archive = center(vcx, "agent-menu-archive").y;
    let view = center(vcx, "agent-menu-view").y;
    assert!(delete < archive && archive < view);
}

#[gpui::test]
fn a_menu_with_every_item_off_says_where_to_choose(cx: &mut TestAppContext) {
    use okena_workspace::settings::{AgentListSettings, AgentMenuItem};
    let mut settings = AgentListSettings::default();
    for item in AgentMenuItem::ALL {
        settings.menu.set_shown(item, false);
    }
    let (_sidebar, _actions, vcx) = draw_with_list_settings(cx, agents_data(), settings);
    right_click(vcx, "agent-card-u1");
    assert!(vcx.debug_bounds("agent-menu-empty").is_some());
}

#[gpui::test]
fn only_a_merged_session_alone_on_its_task_deletes_in_one_click(cx: &mut TestAppContext) {
    let mut data = agents_data();
    for session in [
        with_pr("landed", "T-1", "Merged"),
        with_pr("open", "T-2", "Open"),
        with_pr("shared", "T-3", "Merged"),
        on_task("other", "T-3", None),
    ] {
        data.project_order.push(session.id.clone());
        data.projects.push(session);
    }
    let (sidebar, _actions, vcx) = draw(cx, data, SidebarList::Agents);
    for chip in ["agent-pr-landed", "agent-pr-open", "agent-pr-shared"] {
        assert!(vcx.debug_bounds(chip).is_some(), "{chip}");
    }
    assert!(vcx.debug_bounds("agent-pr-u1").is_none(), "no pull request, no mark");
    assert!(vcx.debug_bounds("agent-landed-delete-open").is_none());
    assert!(
        vcx.debug_bounds("agent-landed-delete-shared").is_none(),
        "deleting it would take the other session on its task"
    );
    press(vcx, "agent-landed-delete-landed");
    assert_eq!(delete_requests(&sidebar, vcx), [("landed".to_string(), false)]);
    let opened = vcx.update(|_, cx| {
        sidebar.read(cx).focus_manager.read(cx).focused_project_id().cloned()
    });
    assert_eq!(opened, None, "the click does not open the card under it");
}

/// Draw the Agents list with `settings` for it.
fn draw_with_list_settings(
    cx: &mut TestAppContext,
    data: WorkspaceData,
    settings: okena_workspace::settings::AgentListSettings,
) -> (Entity<Sidebar>, Actions, &mut VisualTestContext) {
    let (sidebar, actions, vcx) = draw(cx, data, SidebarList::Agents);
    vcx.update(|_, cx| {
        sidebar.update(cx, |sidebar, cx| {
            sidebar.set_get_settings(Box::new(move |_| super::SidebarSettings {
                agent_list: settings.clone(),
                ..Default::default()
            }));
            cx.notify();
        })
    });
    vcx.run_until_parked();
    (sidebar, actions, vcx)
}

#[gpui::test]
fn a_project_shows_its_cards_its_own_way(cx: &mut TestAppContext) {
    use okena_workspace::settings::{AgentCardPart, AgentListSettings};
    let mut data = agents_by_project_data();
    for project in &mut data.projects {
        if project.agent_role().is_some() {
            project.agent = with_pr("x", "T", "Open").agent;
        }
    }
    let mut settings = AgentListSettings::default();
    settings.card.set(AgentCardPart::PullRequest, Some(false));
    settings.override_project("web", |own| {
        own.card.set(AgentCardPart::PullRequest, Some(true));
        own.card.set(AgentCardPart::Snooze, Some(true));
    });
    let (sidebar, actions, vcx) = draw_with_list_settings(cx, data, settings);
    assert!(vcx.debug_bounds("agent-pr-web-job").is_some());
    let marks = vcx.update(|_, cx| {
        let sidebar = sidebar.read(cx);
        let ids = sidebar.live_agent_order(sidebar.workspace.read(cx), cx);
        ids.into_iter().map(|a| a.id).filter(|id| id != "web-job").collect::<Vec<_>>()
    });
    assert!(!marks.is_empty());
    for id in marks {
        let selector: &'static str = Box::leak(format!("agent-pr-{id}").into_boxed_str());
        assert!(vcx.debug_bounds(selector).is_none(), "{id} follows the general choice");
    }
    press(vcx, "agent-quick-snooze-web-job");
    assert!(matches!(
        actions.borrow().as_slice(),
        [ActionRequest::AgentSnooze { project_id, until: Some(_) }] if project_id == "web-job"
    ));
}

struct NoTransport;

impl okena_terminal::terminal::TerminalTransport for NoTransport {
    fn send_input(&self, _: &str, _: &[u8]) {}
    fn resize(&self, _: &str, _: u16, _: u16) {}
    fn uses_mouse_backend(&self) -> bool {
        false
    }
}

#[gpui::test]
fn a_card_with_nothing_for_its_second_line_is_one_line(cx: &mut TestAppContext) {
    use okena_workspace::settings::{AgentCardPart, AgentListSettings};
    let mut data = agents_data();
    let mut asks = agent("asks", false);
    asks.agent = Some(
        serde_json::from_value(serde_json::json!({
            "loop": { "goal": "merged", "phase": "failed", "question": "which one?" },
        }))
        .unwrap(),
    );
    asks.layout = Some(
        serde_json::from_value(serde_json::json!({ "type": "terminal", "terminal_id": "t" }))
            .unwrap(),
    );
    for session in [asks, with_pr("open", "T-2", "Open")] {
        data.project_order.push(session.id.clone());
        data.projects.push(session);
    }
    let (sidebar, _actions, vcx) =
        draw_with_list_settings(cx, data, AgentListSettings::default());
    // Only a running agent asks for you.
    vcx.update(|_, cx| {
        let terminal = okena_terminal::terminal::Terminal::new(
            "t".to_string(),
            Default::default(),
            std::sync::Arc::new(NoTransport),
            String::new(),
        );
        let terminals = sidebar.read(cx).terminals.clone();
        terminals.lock().insert("t".to_string(), std::sync::Arc::new(terminal));
        sidebar.update(cx, |_, cx| cx.notify());
    });
    vcx.run_until_parked();
    let row = |vcx: &mut VisualTestContext, id: &str| {
        let card: &'static str = Box::leak(format!("agent-card-{id}").into_boxed_str());
        let line: &'static str = Box::leak(format!("agent-details-{id}").into_boxed_str());
        let height = vcx.debug_bounds(card).expect(card).size.height;
        (height, vcx.debug_bounds(line).is_some())
    };
    let show_only = |vcx: &mut VisualTestContext, shown: &[AgentCardPart]| {
        let mut settings = AgentListSettings::default();
        for part in AgentCardPart::FIELDS {
            settings.card.set(part, Some(shown.contains(&part)));
        }
        vcx.update(|_, cx| {
            sidebar.update(cx, |sidebar, cx| {
                sidebar.set_get_settings(Box::new(move |_| super::SidebarSettings {
                    agent_list: settings.clone(),
                    ..Default::default()
                }));
                cx.notify();
            })
        });
        vcx.run_until_parked();
    };
    let (two_lines, has_details) = row(vcx, "u1");
    assert!(has_details);

    show_only(vcx, &[AgentCardPart::PullRequest]);
    assert!(row(vcx, "open").1, "it has a pull request to show");
    assert!(row(vcx, "asks").1, "one that needs you says so");
    assert!(!row(vcx, "u1").1, "nothing to show");

    show_only(vcx, &[]);
    for id in ["u1", "open", "asks"] {
        let (height, has_details) = row(vcx, id);
        assert!(!has_details, "{id}");
        assert!(height < two_lines, "{id} is one line");
    }
}

#[gpui::test]
fn a_project_sorts_its_section_its_own_way(cx: &mut TestAppContext) {
    use okena_workspace::{settings::AgentListSettings, state::AgentSortMode};
    let mut data = agents_by_project_data();
    for (id, at) in [("web-a", 1), ("web-z", 9)] {
        let mut session = agent(id, false);
        session.path = "/w".to_string();
        session.last_activity_at = Some(at);
        data.project_order.push(id.to_string());
        data.projects.push(session);
    }
    let above = |vcx: &mut VisualTestContext| {
        center(vcx, "agent-card-web-a").y < center(vcx, "agent-card-web-z").y
    };
    let (sidebar, _actions, vcx) =
        draw_with_list_settings(cx, data, AgentListSettings::default());
    assert!(!above(vcx), "by activity, like the window");
    let mut settings = AgentListSettings::default();
    settings.override_project("web", |own| own.sort = Some(AgentSortMode::Name));
    vcx.update(|_, cx| {
        sidebar.update(cx, |sidebar, cx| {
            sidebar.set_get_settings(Box::new(move |_| super::SidebarSettings {
                agent_list: settings.clone(),
                ..Default::default()
            }));
            cx.notify();
        })
    });
    vcx.run_until_parked();
    assert!(above(vcx));
}

/// An agent of each part, and one that is just a thread.
fn parts_data() -> WorkspaceData {
    let with = |id: &str, more: serde_json::Value| {
        let mut p = serde_json::json!({
            "id": id, "name": id, "path": "/projects", "custom_session": "goal",
        });
        let fields = p.as_object_mut().expect("an object");
        fields.extend(more.as_object().expect("an object").clone());
        project(p)
    };
    let mut data = WorkspaceData::empty();
    data.projects = vec![
        with("remote:m:spec", serde_json::json!({ "agent_purpose": {
            "kind": "spec_owner", "root": "spec:store:plans", "change": "add-login",
        } })),
        with("remote:m:builder", serde_json::json!({ "agent": { "orchestrator": {
            "on": true, "builds": "change:add-login",
        } } })),
        with("remote:m:worker", serde_json::json!({ "started_by": "remote:m:builder" })),
        with("remote:m:lead", serde_json::json!({ "agent": { "orchestrator": { "on": true } } })),
        with("remote:m:thread", serde_json::json!({})),
        with("remote:m:beside", serde_json::json!({ "started_by": "remote:m:thread" })),
        with("remote:m:adopted", serde_json::json!({})),
        // On a machine with the factory off.
        with("remote:off:lead", serde_json::json!({ "agent": { "orchestrator": { "on": true } } })),
    ];
    let now = okena_ui::ago::now_millis();
    for (i, p) in data.projects.iter_mut().enumerate() {
        p.last_activity_at = Some(now - 1000 * i as u64);
    }
    data.project_order = data.projects.iter().map(|p| p.id.clone()).collect();
    data.main_window.agent_list_view = okena_workspace::state::AgentListView::Active;
    data
}

#[gpui::test]
fn a_row_marks_the_part_its_agent_plays(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let factory = serde_json::from_value(serde_json::json!({ "owners": [
            { "root": "spec:store:plans", "change": "add-x", "session": "adopted" },
        ] }));
        let factory: okena_core::factory::FactoryState = factory.expect("a factory state");
        cx.set_global(super::GlobalFactory([("m".to_string(), factory.into())].into()));
    });
    let (_sidebar, _actions, vcx) = draw(cx, parts_data(), SidebarList::Agents);
    let mut marked = |id: &str| {
        ["agent-card", "agent-line"].iter().any(|place| {
            let key: &'static str = Box::leak(format!("{place}-part-{id}").into_boxed_str());
            vcx.debug_bounds(key).is_some()
        })
    };
    for id in ["spec", "builder", "lead", "worker", "adopted"] {
        assert!(marked(&format!("remote:m:{id}")), "{id} has its mark");
    }
    for id in ["thread", "beside"] {
        assert!(!marked(&format!("remote:m:{id}")), "{id} is a thread of its own");
    }
    assert!(!marked("remote:off:lead"), "nobody has a part there");
}

/// The spec agent and the builder of a spec are on one level, the spec agent
/// first, whichever was active last, and also when the builder is the lead of
/// an older project run.
#[gpui::test]
fn a_specs_agent_and_its_builder_are_side_by_side(cx: &mut TestAppContext) {
    let with = |id: &str, more: serde_json::Value| {
        let mut p = serde_json::json!({
            "id": format!("remote:local-daemon:{id}"), "name": id, "path": "/projects",
            "custom_session": "goal",
            "agent": { "spec": { "change": "add-login" } },
        });
        let fields = p.as_object_mut().expect("an object");
        fields.extend(more.as_object().expect("an object").clone());
        project(p)
    };
    let mut data = WorkspaceData::empty();
    data.projects = vec![
        with(
            "run",
            serde_json::json!({ "agent_purpose": { "kind": "automation", "job": "project-run:r" } }),
        ),
        with(
            "spec",
            serde_json::json!({ "started_by": "remote:local-daemon:run", "agent_purpose": {
                "kind": "spec_owner", "root": "spec:store:plans", "change": "add-login",
            } }),
        ),
        with("qa", serde_json::json!({ "started_by": "remote:local-daemon:run" })),
    ];
    let now = okena_ui::ago::now_millis();
    for (i, p) in data.projects.iter_mut().enumerate() {
        p.last_activity_at = Some(now - 1000 * i as u64);
    }
    // Quiet for days, and still beside its builder.
    data.projects[1].last_activity_at = Some(now - 5 * 24 * 3_600_000);
    data.project_order = data.projects.iter().map(|p| p.id.clone()).collect();
    data.main_window.agent_list_view = okena_workspace::state::AgentListView::Active;
    cx.update(|cx| {
        cx.set_global(super::GlobalFactory(
            [("local-daemon".to_string(), Default::default())].into(),
        ));
    });
    // The curator has them on two topics.
    let topic = |id: &str, session: &str| {
        serde_json::json!({ "id": id, "area": "a", "title": id, "summary": "s",
            "state": "in_progress", "sessions": [format!("remote:local-daemon:{session}")] })
    };
    let map = serde_json::from_value(serde_json::json!({
        "headline": "h", "areas": [{ "id": "a", "title": "A", "summary": "s" }],
        "topics": [topic("one", "run"), topic("two", "spec")],
    }));
    let map: okena_core::fleet_map::FleetMap = map.expect("a map");
    cx.update(|cx| cx.set_global(super::GlobalFleetMap(Some(map.into()))));
    let (sidebar, _actions, vcx) = draw(cx, data, SidebarList::Agents);
    let spec = vcx.debug_bounds("agent-card-part-remote:local-daemon:spec").expect("a spec card");
    let run = vcx.debug_bounds("agent-card-part-remote:local-daemon:run").expect("a builder card");
    assert_eq!(spec.left(), run.left());
    assert!(spec.top() < run.top());
    let outline: Vec<(String, usize)> = sidebar.read_with(vcx, |s, cx| {
        let rows = s.agent_outline(cx).into_iter();
        rows.map(|r| (r.id, r.depth)).collect()
    });
    let want = [("spec", 0), ("run", 0), ("qa", 1)];
    assert_eq!(outline, want.map(|(id, d)| (format!("remote:local-daemon:{id}"), d)));
}

/// A topic's box opens the page of its spec from the heading and folds with
/// the arrow; one with no page folds from the heading too.
#[gpui::test]
fn a_topics_heading_opens_its_page_and_its_arrow_folds_it(cx: &mut TestAppContext) {
    use okena_workspace::requests::OverlayRequest;
    let mut data = active_view_data();
    let now = okena_ui::ago::now_millis();
    for id in ["a1", "a2", "b1", "b2"] {
        let mut p = agent(id, false);
        p.last_activity_at = Some(now - 1000);
        data.projects.push(p);
        data.project_order.push(id.to_string());
    }
    let topic = |id: &str, sessions: [&str; 2], links: serde_json::Value| {
        serde_json::json!({ "id": id, "area": "a", "title": id, "summary": "s",
            "state": "in_progress", "sessions": sessions, "links": links })
    };
    let change = okena_core::fleet_map::TopicLink::Change { id: "add-lab".into() };
    let map = serde_json::json!({ "areas": [], "topics": [
        topic("lab", ["a1", "a2"], serde_json::json!([change])),
        topic("loose", ["b1", "b2"], serde_json::json!([])),
    ]});
    let map: okena_core::fleet_map::FleetMap = serde_json::from_value(map).expect("a map");
    cx.update(|cx| cx.set_global(super::GlobalFleetMap(Some(map.into()))));
    let (sidebar, _actions, vcx) = draw(cx, data, SidebarList::Agents);
    let opened = |vcx: &mut VisualTestContext| -> Vec<Option<String>> {
        let asked = vcx.update(|_, cx| {
            let broker = sidebar.read(cx).request_broker.clone();
            broker.update(cx, |broker, _| broker.drain_overlay_requests())
        });
        let pages = asked.into_iter().filter_map(|request| match request {
            OverlayRequest::ProjectStudio { centre, .. } => Some(centre.change),
            _ => None,
        });
        pages.collect()
    };
    let shown = |vcx: &mut VisualTestContext, id: &str| {
        sidebar.read_with(vcx, |s, cx| {
            s.agent_outline(cx).iter().any(|row| row.id == id && row.shown)
        })
    };

    press(vcx, "agent-topic-lab");
    assert_eq!(opened(vcx), [Some("add-lab".to_string())]);
    assert!(vcx.debug_bounds("agent-card-a1").is_some(), "still open");

    press(vcx, "agent-topic-fold-lab");
    assert_eq!(opened(vcx), [], "the arrow only folds");
    assert!(vcx.debug_bounds("agent-topic-lab").is_some());
    assert!(vcx.debug_bounds("agent-card-a1").is_none());
    assert!(!shown(vcx, "a1") && shown(vcx, "b1"));
    press(vcx, "agent-topic-fold-lab");
    assert!(vcx.debug_bounds("agent-card-a1").is_some());

    press(vcx, "agent-topic-loose");
    assert_eq!(opened(vcx), []);
    assert!(vcx.debug_bounds("agent-card-b1").is_none());
}
