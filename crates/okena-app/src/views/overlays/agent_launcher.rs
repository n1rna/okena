//! The agent launcher: a quick-pick for starting an agent, like the command
//! palette is for commands.
//!
//! One searchable list of where an agent can run — each project on each
//! machine that has it, and each machine with no project — and three ways to
//! start from a row:
//!
//! - Enter starts a bare agent there: okena's MCP wired in, no opening prompt.
//! - Cmd/Ctrl+Enter opens the New agent dialog with the row filled in, for a
//!   goal, context or anything else the dialog asks.
//! - Alt+Enter lists the space's tasks, and starts work on the one picked in
//!   that project.

use crate::keybindings::Cancel;
use crate::theme::{theme, with_alpha};
use crate::ui::tokens::{ui_text, ui_text_ms};
use crate::views::components::{
    ListOverlayConfig, ListOverlayState, badge, keyboard_hints_footer, modal_backdrop,
    modal_content,
};
use crate::views::host_route;
use crate::workspace::focus::FocusManager;
use crate::workspace::state::{WindowId, Workspace};
use gpui::prelude::*;
use gpui::*;
use gpui_component::h_flex;
use okena_core::api::ActionRequest;
use okena_core::tasks::{Task, TaskState};
use okena_transport::remote_action::RemoteActionClient;
use okena_ui::empty_state::empty_state;
use okena_ui::selectable_list::selectable_list_item;
use okena_workspace::requests::NewAgentPrefill;

/// How many launches the launcher remembers to list first.
const RECENT_LIMIT: usize = 20;

/// Where the last launches went, most recent first, by [`Target::key`].
#[derive(Default)]
struct AgentLauncherMemory {
    recent: Vec<String>,
}

impl Global for AgentLauncherMemory {}

pub enum AgentLauncherEvent {
    Close,
    /// Close, and open the New agent dialog filled in with this.
    Configure(Box<NewAgentPrefill>),
}

/// Somewhere an agent can run.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    /// The project, by the id this client shows; `None` runs the agent in
    /// the machine's projects root.
    project_id: Option<String>,
    name: String,
    path: String,
    /// The connection the agent runs on.
    host: String,
    host_name: String,
}

impl Target {
    /// What the launcher remembers a launch by.
    fn key(&self) -> String {
        format!("{}\u{0}{}", self.host, self.project_id.as_deref().unwrap_or(""))
    }

    /// The words a query is matched against.
    fn fields(&self) -> [&str; 3] {
        [&self.name, &self.path, &self.host_name]
    }
}

#[derive(Clone)]
enum Row {
    Target(Target),
    Task(Task),
}

/// What the list shows.
enum Mode {
    Targets,
    /// The space's tasks, to start work on one in `target`.
    Tasks {
        target: Target,
        loading: bool,
    },
}

/// Every term of `query` is in some field. Order-free, so "okena dev" finds
/// okena on the devbox.
fn matches(fields: &[&str], query: &str) -> bool {
    query.split_whitespace().all(|term| {
        let term = term.to_lowercase();
        fields.iter().any(|f| f.to_lowercase().contains(&term))
    })
}

/// Recently used first, in the order they were used; the rest keep theirs.
fn order_by_recent(targets: &mut [Target], recent: &[String]) {
    let rank = |t: &Target| recent.iter().position(|k| *k == t.key()).unwrap_or(usize::MAX);
    // Stable: equal ranks keep the order they came in.
    targets.sort_by_key(rank);
}

/// A task someone could still start work on.
fn is_open(task: &Task) -> bool {
    !matches!(task.state, TaskState::Done | TaskState::Canceled)
}

pub struct AgentLauncher {
    client: RemoteActionClient,
    workspace: Entity<Workspace>,
    focus_manager: Entity<FocusManager>,
    window_id: WindowId,
    focus_handle: FocusHandle,
    state: ListOverlayState<Row>,
    targets: Vec<Target>,
    mode: Mode,
    starting: bool,
    error: Option<String>,
}

impl AgentLauncher {
    pub fn new(
        client: RemoteActionClient,
        workspace: Entity<Workspace>,
        focus_manager: Entity<FocusManager>,
        window_id: WindowId,
        cx: &mut Context<Self>,
    ) -> Self {
        let targets = Self::collect_targets(&client, &workspace, cx);
        let config = ListOverlayConfig::new("Start an agent")
            .searchable("Start an agent in… (project, path or machine)")
            .size(600.0, 460.0)
            .empty_message("Nowhere matches")
            .key_context("AgentLauncher");
        let rows = targets.iter().cloned().map(Row::Target).collect();
        let state = ListOverlayState::new(rows, config, cx);
        let focus_handle = state.focus_handle.clone();
        state.on_search_changed(cx, |this: &mut Self, cx| this.filter(cx));
        Self {
            client,
            workspace,
            focus_manager,
            window_id,
            focus_handle,
            state,
            targets,
            mode: Mode::Targets,
            starting: false,
            error: None,
        }
    }

    /// Each project on each machine, then each machine on its own.
    fn collect_targets(
        client: &RemoteActionClient,
        workspace: &Entity<Workspace>,
        cx: &App,
    ) -> Vec<Target> {
        let local = client.connection_id().to_string();
        let mut targets: Vec<Target> = workspace
            .read(cx)
            .projects()
            .iter()
            // Repositories: a worktree belongs to work in flight and a session
            // is an agent, so neither is somewhere to start one — the same
            // rule the New agent dialog's project picker follows.
            .filter(|p| p.worktree_info.is_none() && !p.is_any_agent_session())
            .map(|p| {
                let host = host_route::connection_of(&p.id)
                    .unwrap_or(&local)
                    .to_string();
                Target {
                    project_id: Some(p.id.clone()),
                    name: p.name.clone(),
                    path: p.path.clone(),
                    host_name: host_route::host_name(&host, cx),
                    host,
                }
            })
            .collect();
        // This machine's projects before a remote's, each in sidebar order.
        targets.sort_by_key(|t| t.host != local);

        let mut hosts = vec![(local.clone(), host_route::host_name(&local, cx))];
        hosts.extend(host_route::connected_remotes(cx));
        for (host, host_name) in hosts {
            targets.push(Target {
                project_id: None,
                name: "No project".to_string(),
                path: "In the projects root".to_string(),
                host,
                host_name,
            });
        }

        let recent = cx
            .try_global::<AgentLauncherMemory>()
            .map(|m| m.recent.clone())
            .unwrap_or_default();
        order_by_recent(&mut targets, &recent);
        targets
    }

    fn remember(target: &Target, cx: &mut App) {
        let mut recent = cx
            .try_global::<AgentLauncherMemory>()
            .map(|m| m.recent.clone())
            .unwrap_or_default();
        let key = target.key();
        recent.retain(|k| *k != key);
        recent.insert(0, key);
        recent.truncate(RECENT_LIMIT);
        cx.set_global(AgentLauncherMemory { recent });
    }

    fn filter(&mut self, cx: &App) {
        let query = self.state.search_query(cx);
        let filtered = self
            .state
            .items
            .iter()
            .enumerate()
            .filter(|(_, row)| match row {
                Row::Target(t) => matches(&t.fields(), &query),
                Row::Task(t) => matches(&[&t.display_key, &t.title, &t.state_name], &query),
            })
            .map(|(i, _)| crate::views::components::list_overlay::FilterResult::new(i))
            .collect();
        self.state.set_filtered(filtered);
    }

    /// Show `rows` and clear the query, which was for the rows before.
    fn show_rows(&mut self, rows: Vec<Row>, cx: &mut Context<Self>) {
        self.state.items = rows;
        let empty = self.state.search_query(cx).is_empty();
        if let Some(input) = self.state.search_input.clone()
            && !empty
        {
            // Refilters through the input's change event.
            input.update(cx, |input, cx| input.set_value("", cx));
        }
        self.filter(cx);
        cx.notify();
    }

    fn selected_target(&self) -> Option<Target> {
        match self.state.selected_item() {
            Some(Row::Target(t)) => Some(t.clone()),
            _ => None,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(AgentLauncherEvent::Close);
    }

    /// Esc: from the task list back to the places, else close.
    fn back(&mut self, cx: &mut Context<Self>) {
        if matches!(self.mode, Mode::Tasks { .. }) {
            self.mode = Mode::Targets;
            self.error = None;
            let rows = self.targets.iter().cloned().map(Row::Target).collect();
            self.show_rows(rows, cx);
        } else {
            self.close(cx);
        }
    }

    /// The client of the daemon `target` runs on, and its project ids as that
    /// daemon knows them.
    fn route(&self, target: &Target, cx: &App) -> Result<(RemoteActionClient, Vec<String>), String> {
        match &target.project_id {
            Some(id) => host_route::route(&self.client, std::slice::from_ref(id), cx),
            None => host_route::client_for_host(&self.client, &target.host, cx)
                .map(|client| (client, Vec::new())),
        }
    }

    fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.starting = false;
        self.error = Some(error);
        cx.notify();
    }

    /// Enter on a place: a bare agent there.
    fn start_bare(&mut self, target: Target, cx: &mut Context<Self>) {
        if self.starting {
            return;
        }
        let (client, project_ids) = match self.route(&target, cx) {
            Ok(routed) => routed,
            Err(e) => return self.fail(e, cx),
        };
        Self::remember(&target, cx);
        self.starting = true;
        self.error = None;
        cx.notify();
        let request = ActionRequest::AgentStartSession {
            // No goal and no brief: the daemon starts the agent with no
            // opening prompt.
            goal: String::new(),
            brief: None,
            name: String::new(),
            root: String::new(),
            project_ids,
            // The configured agent.
            agent_command: None,
            model: None,
            task_draft: None,
            task: None,
            purpose: None,
            context: Vec::new(),
        };
        self.post(client, request, true, cx);
    }

    /// Alt+Enter on a place: list the tasks to start work on there.
    fn pick_task(&mut self, target: Target, cx: &mut Context<Self>) {
        if target.project_id.is_none() {
            self.error = Some("Work on a task starts in a project: pick one first.".into());
            cx.notify();
            return;
        }
        self.error = None;
        self.mode = Mode::Tasks {
            target,
            loading: true,
        };
        self.show_rows(Vec::new(), cx);

        let (provider, scope) = {
            let settings = crate::settings::settings_entity(cx).read(cx);
            let space = settings.settings.active_space();
            (space.connection_id().to_string(), space.tasks.clone())
        };
        // Listed by this machine's daemon, which holds the task credential —
        // as the Tasks view lists them.
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                client
                    .post_action(ActionRequest::TasksList { provider, scope })
                    .and_then(|v| v.ok_or_else(|| "Missing task list".to_string()))
                    .and_then(|v| {
                        serde_json::from_value::<Vec<Task>>(v["tasks"].clone())
                            .map_err(|e| format!("Invalid task list: {e}"))
                    })
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    let Mode::Tasks { loading, .. } = &mut this.mode else {
                        return;
                    };
                    *loading = false;
                    match result {
                        Ok(tasks) => {
                            let rows = tasks.into_iter().filter(is_open).map(Row::Task).collect();
                            this.show_rows(rows, cx);
                        }
                        Err(e) => this.fail(e, cx),
                    }
                });
            });
        })
        .detach();
    }

    /// Enter on a task: start work on it in the place picked before.
    fn start_task(&mut self, task: Task, cx: &mut Context<Self>) {
        let Mode::Tasks { target, .. } = &self.mode else {
            return;
        };
        if self.starting {
            return;
        }
        let target = target.clone();
        let (client, project_ids) = match self.route(&target, cx) {
            Ok(routed) => routed,
            Err(e) => return self.fail(e, cx),
        };
        Self::remember(&target, cx);
        self.starting = true;
        self.error = None;
        cx.notify();
        let provider = crate::settings::settings_entity(cx)
            .read(cx)
            .settings
            .active_space()
            .connection_id()
            .to_string();
        let request = ActionRequest::TaskStartWork {
            provider,
            task_external_id: task.id.external_id.clone(),
            project_ids,
            agent_root: None,
            // The provider's branch name for the task.
            branch: None,
            agent_command: None,
            model: None,
            note: None,
            coordinate: false,
            also: Vec::new(),
            siblings: Vec::new(),
            branches: Default::default(),
            hand_picked: false,
            context: Vec::new(),
            started_by: None,
        };
        // Its session shows up under the task; the work is not one session to
        // jump into the way a bare agent is.
        self.post(client, request, false, cx);
    }

    /// Cmd+Enter on a place: the New agent dialog, filled in with it.
    fn configure(&mut self, target: Target, cx: &mut Context<Self>) {
        let (client, project_ids) = match self.route(&target, cx) {
            Ok(routed) => routed,
            Err(e) => return self.fail(e, cx),
        };
        Self::remember(&target, cx);
        cx.emit(AgentLauncherEvent::Configure(Box::new(NewAgentPrefill {
            project_ids,
            connection_id: Some(client.connection_id().to_string()),
            ..Default::default()
        })));
    }

    /// Send a start, then close; with `focus`, land in the new session.
    fn post(
        &mut self,
        client: RemoteActionClient,
        request: ActionRequest,
        focus: bool,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.clone();
        let focus_manager = self.focus_manager.clone();
        let window_id = self.window_id;
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                client
                    .post_action(request)
                    .and_then(|v| v.ok_or_else(|| "The daemon sent no result".to_string()))
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| match result {
                    Ok(value) => {
                        if focus
                            && let Some(id) = value.get("project_id").and_then(|v| v.as_str())
                        {
                            let id = id.to_string();
                            okena_workspace::harness_state::set_active_harness(
                                window_id, None, cx,
                            );
                            focus_manager.update(cx, |fm, cx| {
                                workspace.update(cx, |ws, cx| {
                                    ws.set_focused_project_individual(fm, Some(id), cx);
                                });
                                cx.notify();
                            });
                        }
                        this.starting = false;
                        this.close(cx);
                    }
                    Err(e) => this.fail(e, cx),
                });
            });
        })
        .detach();
    }

    /// Enter with its modifiers, on the selected row.
    fn confirm(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        match self.state.selected_item().cloned() {
            Some(Row::Target(target)) => {
                if modifiers.platform || modifiers.control {
                    self.configure(target, cx);
                } else if modifiers.alt {
                    self.pick_task(target, cx);
                } else {
                    self.start_bare(target, cx);
                }
            }
            Some(Row::Task(task)) => self.start_task(task, cx),
            None => {}
        }
    }

    fn render_target(&self, target: &Target, selected: bool, cx: &App) -> Div {
        let t = theme(cx);
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(10.0))
            .child(
                svg()
                    .path(if target.project_id.is_some() {
                        "icons/folder.svg"
                    } else {
                        "icons/terminal.svg"
                    })
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(rgb(if selected { t.text_primary } else { t.text_muted })),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(ui_text(13.0, cx))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(t.text_primary))
                    .child(target.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child(target.path.clone()),
            )
            .child(badge(target.host_name.clone(), &t))
    }

    fn render_task(&self, task: &Task, cx: &App) -> Div {
        let t = theme(cx);
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(10.0))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(ui_text_ms(cx))
                    .font_family("monospace")
                    .text_color(rgb(t.text_secondary))
                    .child(task.display_key.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(ui_text(13.0, cx))
                    .text_color(rgb(t.text_primary))
                    .child(task.title.clone()),
            )
            .child(badge(task.state_name.clone(), &t))
    }

    fn render_row(
        &self,
        filtered_index: usize,
        item_index: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let selected = filtered_index == self.state.selected_index;
        let content = match &self.state.items[item_index] {
            Row::Target(target) => self.render_target(target, selected, cx),
            Row::Task(task) => self.render_task(task, cx),
        };
        selectable_list_item(
            ElementId::Name(format!("agent-launcher-{filtered_index}").into()),
            selected,
            &t,
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                cx.stop_propagation();
                this.state.selected_index = filtered_index;
                this.confirm(event.modifiers, cx);
            }),
        )
        .child(content)
    }

    /// What the footer says the keys do, for the rows showing.
    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.starting {
            return vec![("", "Starting…")];
        }
        match &self.mode {
            Mode::Targets => {
                let mut hints = vec![("↵", "bare agent"), (MORE_KEY, "goal & options…")];
                if self
                    .selected_target()
                    .is_none_or(|target| target.project_id.is_some())
                {
                    hints.push(("⌥↵", "task…"));
                }
                hints.push(("Esc", "close"));
                hints
            }
            Mode::Tasks { .. } => vec![("↵", "start work"), ("Esc", "back")],
        }
    }
}

#[cfg(target_os = "macos")]
const MORE_KEY: &str = "⌘↵";
#[cfg(not(target_os = "macos"))]
const MORE_KEY: &str = "Ctrl+↵";

impl EventEmitter<AgentLauncherEvent> for AgentLauncher {}

impl Render for AgentLauncher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let focus_handle = self.focus_handle.clone();
        let width = self.state.config.width;
        let max_height = self.state.config.max_height;
        self.state.focus_search(window, cx);

        let heading = match &self.mode {
            Mode::Targets => None,
            Mode::Tasks { target, .. } => Some(format!(
                "Work on a task in {} · {}",
                target.name, target.host_name
            )),
        };
        let empty = match &self.mode {
            Mode::Tasks { loading: true, .. } => "Loading tasks…",
            Mode::Tasks { .. } => "No open task matches",
            Mode::Targets => "Nowhere matches",
        };
        let hints = self.hints();

        modal_backdrop("agent-launcher-backdrop", &t)
            .track_focus(&focus_handle)
            .key_context("AgentLauncher")
            .items_start()
            .pt(px(80.0))
            .on_action(cx.listener(|this, _: &Cancel, _window, cx| this.back(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                match event.keystroke.key.as_str() {
                    "up" => {
                        if this.state.select_prev() {
                            cx.notify();
                        }
                    }
                    "down" => {
                        if this.state.select_next() {
                            cx.notify();
                        }
                    }
                    "enter" => {
                        cx.stop_propagation();
                        this.confirm(event.keystroke.modifiers, cx);
                    }
                    _ => {}
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _window, cx| this.close(cx)),
            )
            .child(
                modal_content("agent-launcher-modal", &t)
                    .w(px(width))
                    .max_h(px(max_height))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(heading.map(|heading| {
                        div()
                            .px(px(16.0))
                            .pt(px(10.0))
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_secondary))
                            .child(heading)
                    }))
                    .children(self.state.search_row(&t, cx))
                    .child(
                        div()
                            .id("agent-launcher-list")
                            .flex_1()
                            .overflow_y_scroll()
                            .track_scroll(&self.state.scroll_handle)
                            .children(
                                self.state
                                    .filtered
                                    .iter()
                                    .enumerate()
                                    .map(|(i, f)| (i, f.index))
                                    .collect::<Vec<_>>()
                                    .into_iter()
                                    .map(|(i, index)| self.render_row(i, index, cx)),
                            )
                            .when(self.state.is_empty(), |d| {
                                d.child(empty_state(empty, &t, cx))
                            }),
                    )
                    .children(self.error.clone().map(|e| {
                        div()
                            .mx(px(12.0))
                            .mb(px(8.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(4.0))
                            .bg(with_alpha(t.error, 0.1))
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.error))
                            .child(e)
                    }))
                    .child(keyboard_hints_footer(&hints, &t)),
            )
    }
}

impl_focusable!(AgentLauncher);

#[cfg(test)]
mod tests {
    // Not a glob: `gpui::*` would bring gpui's own `test` macro in.
    use super::{Target, matches, order_by_recent};

    fn target(name: &str, host: &str, project: Option<&str>) -> Target {
        Target {
            project_id: project.map(str::to_string),
            name: name.into(),
            path: format!("/p/{name}"),
            host: host.into(),
            host_name: if host == "local" { "This machine".into() } else { host.into() },
        }
    }

    #[test]
    fn every_term_matches_some_field_in_any_order() {
        let t = target("okena", "devbox", Some("a"));
        assert!(matches(&t.fields(), ""));
        assert!(matches(&t.fields(), "okena dev"));
        assert!(matches(&t.fields(), "DEV oke"));
        assert!(matches(&t.fields(), "/p/ok"));
        assert!(!matches(&t.fields(), "okena this"));
    }

    #[test]
    fn recent_places_come_first_and_the_rest_keep_their_order() {
        let mut targets = vec![
            target("a", "local", Some("a")),
            target("b", "local", Some("b")),
            target("c", "devbox", Some("c")),
            target("No project", "local", None),
        ];
        let recent = vec![targets[2].key(), targets[3].key()];
        order_by_recent(&mut targets, &recent);
        let names: Vec<_> = targets.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["c", "No project", "a", "b"]);
    }

    #[test]
    fn the_same_project_on_two_machines_is_two_places() {
        let here = target("okena", "local", Some("a"));
        let there = target("okena", "devbox", Some("remote:devbox:a"));
        assert_ne!(here.key(), there.key());
        assert_ne!(
            target("No project", "local", None).key(),
            target("No project", "devbox", None).key()
        );
    }
}
