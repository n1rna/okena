//! The agent launcher: a quick-pick for starting an agent, like the command
//! palette is for commands.
//!
//! Two steps, each one searchable list:
//!
//! 1. **Where.** One machine's projects at a time, and the machine with no
//!    project. Machines are tabs: Cmd/Ctrl+1..9 picks the Nth, Tab cycles
//!    them, and `@name` in the search jumps to the first machine it names.
//! 2. **What.** Each agent okena can start, a plain terminal, work on a task
//!    (a third list, of the space's open tasks) or the New agent dialog for a
//!    goal, context and the rest.
//!
//! Shortcuts skip the second step: Cmd/Ctrl+Enter on a place opens the dialog,
//! Alt+Enter lists its tasks.
//!
//! Opened for a resident (`docs/reference/residents.md`), it asks the same
//! where and which agent, then who it is: name, face and instructions
//! (`resident_identity`).

use super::resident_dialog::{ProjectChoice, project_value};
use super::resident_identity::{
    ResidentIdentity, ResidentIdentityEvent, TOO_OLD, forget_resident, is_unknown_action,
    labelled_field, read_residents, write_residents,
};
use crate::keybindings::{
    Cancel, SwitchToSpace1, SwitchToSpace2, SwitchToSpace3, SwitchToSpace4, SwitchToSpace5,
    SwitchToSpace6, SwitchToSpace7, SwitchToSpace8, SwitchToSpace9,
};
use crate::theme::{theme, with_alpha};
use crate::ui::tokens::{ui_text, ui_text_ms};
use crate::views::components::list_overlay::FilterResult;
use crate::views::components::{
    ListOverlayConfig, ListOverlayState, badge, keyboard_hints_footer, modal_backdrop,
    modal_content,
};
use crate::views::host_route;
use crate::workspace::focus::FocusManager;
use crate::workspace::state::{WindowId, Workspace};
use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_automations::residents::{ResidentConfig, save_resident};
use okena_core::api::ActionRequest;
use okena_core::tasks::{Task, TaskState};
use okena_transport::remote_action::RemoteActionClient;
use okena_ui::empty_state::empty_state;
use okena_ui::selectable_list::selectable_list_item;
use okena_ui::simple_input::SimpleInputState;
use okena_workspace::requests::NewAgentPrefill;

/// How many places the launcher remembers to list first.
const RECENT_LIMIT: usize = 20;

/// What the last launches were, so the next one starts there.
#[derive(Default, Clone)]
struct AgentLauncherMemory {
    /// Places, most recent first, by [`Target::key`].
    recent: Vec<String>,
    /// The machine last launched on.
    host: Option<String>,
    /// The command last started: an agent, or empty for a plain terminal.
    command: Option<String>,
}

impl Global for AgentLauncherMemory {}

fn memory(cx: &App) -> AgentLauncherMemory {
    cx.try_global::<AgentLauncherMemory>()
        .cloned()
        .unwrap_or_default()
}

pub enum AgentLauncherEvent {
    Close,
    /// Close, and open the New agent dialog filled in with this.
    Configure(Box<NewAgentPrefill>),
}

/// A machine agents can run on.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Host {
    id: String,
    name: String,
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
        format!(
            "{}\u{0}{}",
            self.host,
            self.project_id.as_deref().unwrap_or("")
        )
    }
}

/// What to start in a place.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    /// An agent, or with an empty command a plain terminal.
    Start {
        command: String,
        label: String,
        icon: String,
        accent: u32,
    },
    Task,
    Configure,
}

impl Kind {
    fn label(&self) -> &str {
        match self {
            Kind::Start { label, .. } => label,
            Kind::Task => "Work on a task…",
            Kind::Configure => "Goal & options…",
        }
    }

    fn description(&self) -> &'static str {
        match self {
            Kind::Start { command, .. } if command.is_empty() => "A plain shell, no agent",
            Kind::Start { .. } => "With okena's MCP, waiting for you — no opening prompt",
            Kind::Task => "Pick one of the space's tasks; work starts on its branch",
            Kind::Configure => "The full dialog: a goal, context, model, name",
        }
    }
}

#[derive(Clone)]
enum Row {
    Place(Target),
    Kind(Kind),
    Task(Task),
}

/// Which list is showing.
#[derive(Clone)]
enum Step {
    Places,
    Kinds {
        target: Target,
    },
    Tasks {
        target: Target,
        loading: bool,
    },
    /// Who the resident being added is.
    Identity {
        target: Target,
        command: String,
    },
}

/// A resident being added. Kept across the steps, so going back to change
/// the project loses nothing typed.
struct ResidentDraft {
    identity: Entity<ResidentIdentity>,
    model: Entity<SimpleInputState>,
}

/// How adding a resident ended.
#[derive(Debug, PartialEq, Eq)]
enum Added {
    /// It runs: its session's id on its machine.
    Started(String),
    /// It is on the list, but its session did not start, and why.
    Asleep(String),
}

/// Put `resident` on its machine's list and start it.
fn add_and_open(client: &RemoteActionClient, resident: ResidentConfig) -> Result<Added, String> {
    let mut list = read_residents(client)?;
    save_resident(&mut list, resident, None)?;
    write_residents(client, &list)?;
    let id = list.last().map(|r| r.id.clone()).unwrap_or_default();
    let opened = client.post_action(ActionRequest::ResidentOpen {
        resident: id.clone(),
    });
    match opened {
        Ok(reply) => Ok(
            match reply.as_ref().and_then(|v| v["project_id"].as_str()) {
                Some(session) => Added::Started(session.to_string()),
                None => Added::Asleep("the machine sent no session".into()),
            },
        ),
        Err(e) if is_unknown_action(&e) => {
            // Nothing there could ever start it.
            forget_resident(client, &id)?;
            Err(TOO_OLD.to_string())
        }
        // Its session may have started all the same (a slow reply), and only
        // its face leads there: it is kept.
        Err(e) => Ok(Added::Asleep(e)),
    }
}

/// Every term of `query` is in some field, in any order.
fn matches(fields: &[&str], terms: &[&str]) -> bool {
    terms.iter().all(|term| {
        let term = term.to_lowercase();
        fields.iter().any(|f| f.to_lowercase().contains(&term))
    })
}

/// A query split into the machine it names with `@`, if any, and the rest.
fn parse_query(query: &str) -> (Option<&str>, Vec<&str>) {
    let mut machine = None;
    let mut terms = Vec::new();
    for word in query.split_whitespace() {
        match word.strip_prefix('@') {
            Some(name) => machine = Some(name),
            None => terms.push(word),
        }
    }
    (machine, terms)
}

/// The first machine whose name starts with `name`, else contains it.
fn find_host(hosts: &[Host], name: &str) -> Option<usize> {
    let name = name.to_lowercase();
    if name.is_empty() {
        return None;
    }
    hosts
        .iter()
        .position(|h| h.name.to_lowercase().starts_with(&name))
        .or_else(|| {
            hosts
                .iter()
                .position(|h| h.name.to_lowercase().contains(&name))
        })
}

/// Recently used first, in the order they were used; the rest keep theirs.
fn order_by_recent(targets: &mut [Target], recent: &[String]) {
    let rank = |t: &Target| {
        recent
            .iter()
            .position(|k| *k == t.key())
            .unwrap_or(usize::MAX)
    };
    targets.sort_by_key(rank);
}

/// The kinds offered in a place: the agents, the last one used first, then a
/// plain terminal, then the two that go further.
fn kinds(agents: Vec<Kind>, has_project: bool, last: Option<&str>) -> Vec<Kind> {
    let mut starts = agents;
    if let Some(last) = last
        && let Some(at) = starts
            .iter()
            .position(|k| matches!(k, Kind::Start { command, .. } if command == last))
    {
        let kind = starts.remove(at);
        starts.insert(0, kind);
    }
    if has_project {
        starts.push(Kind::Task);
    }
    starts.push(Kind::Configure);
    starts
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
    hosts: Vec<Host>,
    /// Index into `hosts` of the machine whose places show.
    host: usize,
    /// Every place on every machine, recent first.
    targets: Vec<Target>,
    step: Step,
    starting: bool,
    error: Option<String>,
    /// The task whose start is being sent, by provider id.
    pending_task: Option<String>,
    /// A task refused for its claim (`okena_core::claims`): choosing it again
    /// starts it anyway.
    claimed: Option<String>,
    /// Set when what is being started is a new resident.
    resident: Option<ResidentDraft>,
}

impl AgentLauncher {
    /// The launcher that adds a resident, starting on this machine.
    pub fn for_resident(
        client: RemoteActionClient,
        workspace: Entity<Workspace>,
        focus_manager: Entity<FocusManager>,
        window_id: WindowId,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(client, workspace, focus_manager, window_id, cx);
        let identity = cx.new(|cx| ResidentIdentity::new(None, cx));
        cx.subscribe(&identity, |this, _, event, cx| match event {
            ResidentIdentityEvent::Submit => this.add_resident(cx),
        })
        .detach();
        let model = cx.new(|cx| SimpleInputState::new(cx).placeholder("The agent's default"));
        this.resident = Some(ResidentDraft { identity, model });
        this.host = 0;
        this.refresh(cx);
        this
    }

    pub fn new(
        client: RemoteActionClient,
        workspace: Entity<Workspace>,
        focus_manager: Entity<FocusManager>,
        window_id: WindowId,
        cx: &mut Context<Self>,
    ) -> Self {
        let (hosts, targets) = Self::collect(&client, &workspace, cx);
        let host = memory(cx)
            .host
            .and_then(|last| hosts.iter().position(|h| h.id == last))
            .unwrap_or(0);
        let config = ListOverlayConfig::new("Start an agent")
            .searchable(SEARCH_PLACES)
            .size(620.0, 480.0)
            .key_context("AgentLauncher");
        let state = ListOverlayState::new(Vec::new(), config, cx);
        let focus_handle = state.focus_handle.clone();
        state.on_search_changed(cx, |this: &mut Self, cx| this.refresh(cx));
        let mut this = Self {
            client,
            workspace,
            focus_manager,
            window_id,
            focus_handle,
            state,
            hosts,
            host,
            targets,
            step: Step::Places,
            starting: false,
            error: None,
            pending_task: None,
            claimed: None,
            resident: None,
        };
        this.refresh(cx);
        this
    }

    /// The machines, this one first, and every place on them.
    fn collect(
        client: &RemoteActionClient,
        workspace: &Entity<Workspace>,
        cx: &App,
    ) -> (Vec<Host>, Vec<Target>) {
        let local = client.connection_id().to_string();
        let mut hosts = vec![Host {
            id: local.clone(),
            name: host_route::host_name(&local, cx),
        }];
        for (id, name) in host_route::connected_remotes(cx) {
            hosts.push(Host { id, name });
        }

        let mut targets: Vec<Target> = Vec::new();
        for p in workspace.read(cx).projects() {
            // Repositories: a worktree belongs to work in flight and a session
            // is an agent, so neither is somewhere to start one — the same
            // rule the New agent dialog's project picker follows.
            if p.worktree_info.is_some() || p.is_any_agent_session() {
                continue;
            }
            let host = host_route::connection_of(&p.id)
                .unwrap_or(&local)
                .to_string();
            if !hosts.iter().any(|h| h.id == host) {
                hosts.push(Host {
                    id: host.clone(),
                    name: host_route::host_name(&host, cx),
                });
            }
            targets.push(Target {
                project_id: Some(p.id.clone()),
                name: p.name.clone(),
                path: p.path.clone(),
                host_name: host_route::host_name(&host, cx),
                host,
            });
        }
        order_by_recent(&mut targets, &memory(cx).recent);
        (hosts, targets)
    }

    /// The places on the machine showing: its projects, then no project.
    fn places(&self) -> Vec<Target> {
        let Some(host) = self.hosts.get(self.host) else {
            return Vec::new();
        };
        let mut places: Vec<Target> = self
            .targets
            .iter()
            .filter(|t| t.host == host.id)
            .cloned()
            .collect();
        let (name, path) = if self.resident.is_some() {
            ("Any project", "The first git project on this machine")
        } else {
            ("No project", "The projects root")
        };
        places.push(Target {
            project_id: None,
            name: name.to_string(),
            path: path.to_string(),
            host: host.id.clone(),
            host_name: host.name.clone(),
        });
        places
    }

    /// The agents okena offers, the configured one first, and a terminal.
    fn agent_kinds(cx: &App) -> Vec<Kind> {
        let t = theme(cx);
        let configured = crate::settings::settings(cx).harness.agent_command.clone();
        let mut options = crate::views::agent_session::launch_options(configured.as_deref(), &t);
        options.push(crate::views::agent_session::no_agent_option("Terminal", &t));
        options
            .into_iter()
            .map(|o| Kind::Start {
                command: o.command.to_string(),
                label: o.label.to_string(),
                icon: o.icon.to_string(),
                accent: o.accent,
            })
            .collect()
    }

    /// The agent a start with no kind picked runs: the last one used, else
    /// the first offered. Never the daemon's fallback, which with no agent
    /// configured is a plain shell.
    fn default_command(cx: &App) -> String {
        let configured = crate::settings::settings(cx).harness.agent_command.clone();
        memory(cx)
            .command
            .filter(|c| !c.is_empty())
            .or_else(|| {
                crate::views::agent_session::offered_commands(configured.as_deref())
                    .into_iter()
                    .next()
            })
            .unwrap_or_else(|| "claude".to_string())
    }

    fn remember(target: &Target, command: Option<&str>, cx: &mut App) {
        let mut memory = memory(cx);
        let key = target.key();
        memory.recent.retain(|k| *k != key);
        memory.recent.insert(0, key);
        memory.recent.truncate(RECENT_LIMIT);
        memory.host = Some(target.host.clone());
        if let Some(command) = command {
            memory.command = Some(command.to_string());
        }
        cx.set_global(memory);
    }

    /// Rebuild the list for the step and the query.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.state.search_query(cx);
        let (machine, terms) = parse_query(&query);
        if matches!(self.step, Step::Places)
            && let Some(at) = machine.and_then(|m| find_host(&self.hosts, m))
        {
            self.host = at;
        }
        let rows: Vec<Row> = match &self.step {
            Step::Places => self.places().into_iter().map(Row::Place).collect(),
            Step::Kinds { target } => kinds(
                Self::agent_kinds(cx),
                target.project_id.is_some(),
                memory(cx).command.as_deref(),
            )
            .into_iter()
            // A resident is an agent, and has no other work.
            .filter(|kind| {
                self.resident.is_none()
                    || matches!(kind, Kind::Start { command, .. } if !command.is_empty())
            })
            .map(Row::Kind)
            .collect(),
            Step::Identity { .. } => Vec::new(),
            // Tasks arrive from the daemon; filtering keeps what came.
            Step::Tasks { .. } => std::mem::take(&mut self.state.items),
        };
        let filtered = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| match row {
                Row::Place(t) => matches(&[&t.name, &t.path], &terms),
                Row::Kind(k) => matches(&[k.label()], &terms),
                Row::Task(t) => matches(&[&t.display_key, &t.title, &t.state_name], &terms),
            })
            .map(|(i, _)| FilterResult::new(i))
            .collect();
        self.state.items = rows;
        self.state.set_filtered(filtered);
        cx.notify();
    }

    /// Move to `step`, with an empty query.
    fn go(&mut self, step: Step, cx: &mut Context<Self>) {
        self.step = step;
        self.error = None;
        if let (Step::Identity { .. }, Some(draft)) = (&self.step, &self.resident) {
            draft.identity.update(cx, |i, cx| i.focus_name(cx));
        }
        let placeholder = match &self.step {
            Step::Places => SEARCH_PLACES,
            Step::Kinds { .. } => "Start…",
            Step::Tasks { .. } => "Search tasks",
            Step::Identity { .. } => "",
        };
        if let Some(input) = self.state.search_input.clone() {
            input.update(cx, |input, cx| {
                input.set_placeholder(placeholder);
                // Refilters through the input's change event when it changes.
                input.set_value("", cx);
            });
        }
        self.refresh(cx);
    }

    /// Go straight to what to start in `project_id`; one the launcher does not
    /// list leaves it on the places.
    pub fn pick_project(&mut self, project_id: &str, cx: &mut Context<Self>) {
        let listed = |t: &&Target| t.project_id.as_deref() == Some(project_id);
        let Some(target) = self.targets.iter().find(listed).cloned() else {
            return;
        };
        if let Some(host) = self.hosts.iter().position(|h| h.id == target.host) {
            self.host = host;
        }
        self.go(Step::Kinds { target }, cx);
    }

    fn set_host(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.hosts.len() {
            return;
        }
        if !matches!(self.step, Step::Places) {
            self.go(Step::Places, cx);
        }
        self.host = index;
        self.error = None;
        // A typed `@machine` would pull it straight back.
        let query = self.state.search_query(cx);
        if query.contains('@')
            && let Some(input) = self.state.search_input.clone()
        {
            let kept = parse_query(&query).1.join(" ");
            input.update(cx, |input, cx| input.set_value(&kept, cx));
        }
        self.refresh(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(AgentLauncherEvent::Close);
    }

    /// Esc: one step back, closing from the first.
    fn back(&mut self, cx: &mut Context<Self>) {
        match self.step.clone() {
            Step::Places => self.close(cx),
            Step::Kinds { target } => {
                self.go(Step::Places, cx);
                self.select_place(&target);
            }
            Step::Tasks { target, .. } | Step::Identity { target, .. } => {
                self.go(Step::Kinds { target }, cx)
            }
        }
    }

    /// Put the highlight back on `target`, coming back to the places.
    fn select_place(&mut self, target: &Target) {
        if let Some(at) = self
            .state
            .filtered
            .iter()
            .position(|f| matches!(&self.state.items[f.index], Row::Place(t) if t == target))
        {
            self.state.selected_index = at;
            self.state.scroll_to_selected();
        }
    }

    /// The client of the daemon `target` runs on, and its project ids as that
    /// daemon knows them.
    fn route(
        &self,
        target: &Target,
        cx: &App,
    ) -> Result<(RemoteActionClient, Vec<String>), String> {
        match &target.project_id {
            Some(id) => host_route::route(&self.client, std::slice::from_ref(id), cx),
            None => host_route::client_for_host(&self.client, &target.host, cx)
                .map(|client| (client, Vec::new())),
        }
    }

    fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.starting = false;
        let pending = self.pending_task.take();
        let error = match pending {
            Some(id) if okena_core::claims::is_refusal(&error) => {
                self.claimed = Some(id);
                let said = error
                    .split_once(okena_core::claims::REFUSED)
                    .map(|(_, rest)| rest.to_string())
                    .unwrap_or(error);
                format!("{said}. Choose it again to start anyway.")
            }
            _ => error,
        };
        self.error = Some(error);
        cx.notify();
    }

    /// Start `command` in `target`: an agent with no opening prompt, or with
    /// an empty command a plain terminal.
    fn start(&mut self, target: Target, command: String, cx: &mut Context<Self>) {
        if self.starting {
            return;
        }
        let (client, project_ids) = match self.route(&target, cx) {
            Ok(routed) => routed,
            Err(e) => return self.fail(e, cx),
        };
        Self::remember(&target, Some(&command), cx);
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
            // Always named: left to the daemon, an unconfigured agent is a
            // plain shell.
            agent_command: Some(command),
            model: None,
            task_draft: None,
            task: None,
            purpose: None,
            context: Vec::new(),
            launch: None,
        };
        self.post(client, request, true, cx);
    }

    /// Add the resident the draft describes to the machine picked, start it
    /// and land in its session.
    fn add_resident(&mut self, cx: &mut Context<Self>) {
        let (Step::Identity { target, command }, Some(draft)) = (&self.step, &self.resident) else {
            return;
        };
        if self.starting {
            return;
        }
        let model = draft.model.read(cx).value().trim().to_string();
        let resident = draft
            .identity
            .read(cx)
            .resident(cx)
            .map(|r| ResidentConfig {
                project: self.resident_project(target),
                model: (!model.is_empty()).then_some(model),
                agent_command: Some(command.clone()),
                ..r
            });
        let target = target.clone();
        let command = command.clone();
        let (resident, client) =
            match resident.and_then(|resident| Ok((resident, self.route(&target, cx)?.0))) {
                Ok(ready) => ready,
                Err(e) => return self.fail(e, cx),
            };
        Self::remember(&target, Some(&command), cx);
        self.starting = true;
        self.error = None;
        cx.notify();
        let workspace = self.workspace.clone();
        let focus_manager = self.focus_manager.clone();
        let window_id = self.window_id;
        let connection_id = client.connection_id().to_string();
        let name = resident.name.clone();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || add_and_open(&client, resident)).await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| match result {
                    Ok(added) => {
                        match added {
                            Added::Started(id) => {
                                crate::views::components::project_nav::focus_started(
                                    &workspace,
                                    &focus_manager,
                                    window_id,
                                    &connection_id,
                                    &id,
                                    cx,
                                );
                            }
                            Added::Asleep(e) => crate::workspace::toast::ToastManager::error(
                                format!(
                                    "{name} was added but did not start: {e}. \
                                     Click its face to try again."
                                ),
                                cx,
                            ),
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

    /// How a resident's entry names the project `target` is: its name, its
    /// path when another project there has the same name, nothing for none.
    fn resident_project(&self, target: &Target) -> String {
        if target.project_id.is_none() {
            return String::new();
        }
        let choice = |t: &Target| ProjectChoice {
            name: t.name.clone(),
            path: t.path.clone(),
        };
        let there: Vec<ProjectChoice> = self
            .targets
            .iter()
            .filter(|t| t.host == target.host)
            .map(choice)
            .collect();
        project_value(&there, &choice(target))
    }

    /// List the space's open tasks, to start work on one in `target`.
    fn pick_task(&mut self, target: Target, cx: &mut Context<Self>) {
        if target.project_id.is_none() {
            self.error = Some("Work on a task starts in a project: pick one first.".into());
            cx.notify();
            return;
        }
        self.state.items = Vec::new();
        self.go(
            Step::Tasks {
                target,
                loading: true,
            },
            cx,
        );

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
                    let Step::Tasks { loading, .. } = &mut this.step else {
                        return;
                    };
                    *loading = false;
                    match result {
                        Ok(tasks) => {
                            this.state.items =
                                tasks.into_iter().filter(is_open).map(Row::Task).collect();
                            this.refresh(cx);
                        }
                        Err(e) => this.fail(e, cx),
                    }
                });
            });
        })
        .detach();
    }

    /// Start work on `task` in the place picked.
    fn start_task(&mut self, task: Task, cx: &mut Context<Self>) {
        let Step::Tasks { target, .. } = &self.step else {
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
        let command = Self::default_command(cx);
        // Chosen again after a refusal for its claim: start anyway.
        let claim = if self.claimed.as_deref() == Some(task.id.external_id.as_str()) {
            okena_core::claims::StartClaim::Override
        } else {
            okena_core::claims::StartClaim::Check
        };
        self.claimed = None;
        self.pending_task = Some(task.id.external_id.clone());
        // One agent per task: a session this desktop shows already on it.
        if claim == okena_core::claims::StartClaim::Check
            && let Some(busy) = self
                .workspace
                .read(cx)
                .projects()
                .iter()
                .find(|p| p.is_work_on(&task.id.external_id))
        {
            let message = okena_core::claims::refusal_local(&task.display_key, &busy.name);
            return self.fail(message, cx);
        }
        Self::remember(&target, None, cx);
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
            agent_command: Some(command),
            model: None,
            note: None,
            coordinate: false,
            also: Vec::new(),
            siblings: Vec::new(),
            branches: Default::default(),
            hand_picked: false,
            context: Vec::new(),
            started_by: None,
            claim,
            claim_note: None,
            launch: None,
        };
        // Started from the launcher, so there is no place to keep: land in
        // its session, as for a bare agent.
        self.post(client, request, true, cx);
    }

    /// The New agent dialog, filled in with `target`.
    fn configure(&mut self, target: Target, cx: &mut Context<Self>) {
        let (client, project_ids) = match self.route(&target, cx) {
            Ok(routed) => routed,
            Err(e) => return self.fail(e, cx),
        };
        Self::remember(&target, None, cx);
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
        let connection_id = client.connection_id().to_string();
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
                        // A bare agent answers `project_id`; work on a task
                        // answers its session under `agent_session`.
                        let started = value
                            .get("project_id")
                            .or_else(|| {
                                value.get("agent_session").and_then(|s| s.get("project_id"))
                            })
                            .and_then(|v| v.as_str());
                        if let Some(id) = started {
                            crate::views::components::project_nav::add_started_to_view(
                                &workspace,
                                window_id,
                                &connection_id,
                                id,
                                cx,
                            );
                        }
                        if focus && let Some(id) = started {
                            crate::views::components::project_nav::focus_started(
                                &workspace,
                                &focus_manager,
                                window_id,
                                &connection_id,
                                id,
                                cx,
                            );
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
            Some(Row::Place(target)) => {
                if self.resident.is_some() {
                    self.go(Step::Kinds { target }, cx);
                } else if modifiers.platform || modifiers.control {
                    self.configure(target, cx);
                } else if modifiers.alt {
                    self.pick_task(target, cx);
                } else {
                    self.go(Step::Kinds { target }, cx);
                }
            }
            Some(Row::Kind(kind)) => {
                let Step::Kinds { target } = self.step.clone() else {
                    return;
                };
                match kind {
                    Kind::Start { command, .. } if self.resident.is_some() => {
                        self.go(Step::Identity { target, command }, cx)
                    }
                    Kind::Start { command, .. } => self.start(target, command, cx),
                    Kind::Task => self.pick_task(target, cx),
                    Kind::Configure => self.configure(target, cx),
                }
            }
            Some(Row::Task(task)) => self.start_task(task, cx),
            None => {}
        }
    }

    fn render_hosts(&self, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        h_flex()
            .gap(px(4.0))
            .px(px(12.0))
            .pt(px(10.0))
            .children(self.hosts.iter().enumerate().map(|(i, host)| {
                let active = i == self.host;
                h_flex()
                    .id(ElementId::Name(format!("agent-launcher-host-{i}").into()))
                    .gap(px(6.0))
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .when(active, |d| d.bg(rgb(t.bg_selection)))
                    .when(!active, |d| d.hover(|s| s.bg(rgb(t.bg_hover))))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            cx.stop_propagation();
                            this.set_host(i, cx);
                        }),
                    )
                    .child(
                        svg()
                            .path(if i == 0 {
                                "icons/laptop.svg"
                            } else {
                                "icons/server.svg"
                            })
                            .size(px(12.0))
                            .text_color(rgb(if active { t.text_primary } else { t.text_muted })),
                    )
                    .child(
                        div()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(if active {
                                t.text_primary
                            } else {
                                t.text_secondary
                            }))
                            .child(host.name.clone()),
                    )
                    .when(i < 9, |d| {
                        d.child(
                            div()
                                .text_size(ui_text(10.0, cx))
                                .text_color(rgb(t.text_muted))
                                .child(format!("{MOD}{}", i + 1)),
                        )
                    })
            }))
    }

    fn render_place(&self, target: &Target, selected: bool, cx: &App) -> Div {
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
                    .text_color(rgb(if selected {
                        t.text_primary
                    } else {
                        t.text_muted
                    })),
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
    }

    fn render_kind(&self, kind: &Kind, cx: &App) -> Div {
        let t = theme(cx);
        let description = if self.resident.is_some() {
            "Runs the resident, each time it starts"
        } else {
            kind.description()
        };
        let (icon, color) = match kind {
            Kind::Start { icon, accent, .. } => (icon.clone(), *accent),
            Kind::Task => ("icons/kanban.svg".to_string(), t.text_secondary),
            Kind::Configure => ("icons/settings.svg".to_string(), t.text_secondary),
        };
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(10.0))
            .child(
                div()
                    .size(px(22.0))
                    .flex_shrink_0()
                    .rounded(px(4.0))
                    .bg(with_alpha(color, 0.14))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(svg().path(icon).size(px(13.0)).text_color(rgb(color))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(ui_text(13.0, cx))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.text_primary))
                            .child(kind.label().to_string()),
                    )
                    .child(
                        div()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_muted))
                            .child(description),
                    ),
            )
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
            Row::Place(target) => self.render_place(target, selected, cx),
            Row::Kind(kind) => self.render_kind(kind, cx),
            Row::Task(task) => self.render_task(task, cx),
        };
        selectable_list_item(
            ElementId::Name(format!("agent-launcher-{filtered_index}").into()),
            selected,
            &t,
        )
        .debug_selector(move || format!("agent-launcher-{filtered_index}"))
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

    /// The line above the list once a place is picked.
    fn heading(&self) -> Option<String> {
        if self.resident.is_some() {
            return Some(match &self.step {
                Step::Places => "New resident: where it runs".to_string(),
                Step::Kinds { target } | Step::Tasks { target, .. } => {
                    format!(
                        "New resident: its agent · {} · {}",
                        target.name, target.host_name
                    )
                }
                Step::Identity { target, command } => format!(
                    "New resident: who it is · {command} · {} · {}",
                    target.name, target.host_name
                ),
            });
        }
        match &self.step {
            Step::Places | Step::Identity { .. } => None,
            Step::Kinds { target } => Some(format!("{} · {}", target.name, target.host_name)),
            Step::Tasks { target, .. } => Some(format!(
                "Work on a task in {} · {}",
                target.name, target.host_name
            )),
        }
    }

    /// What the footer says the keys do.
    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.starting {
            return vec![("", "Starting…")];
        }
        match &self.step {
            Step::Places if self.resident.is_some() => {
                let mut hints = vec![("↵", "choose")];
                if self.hosts.len() > 1 {
                    hints.push(("Tab", "machine"));
                }
                hints.push(("Esc", "close"));
                hints
            }
            Step::Kinds { .. } if self.resident.is_some() => {
                vec![("↵", "choose"), ("Esc", "back")]
            }
            Step::Identity { .. } => vec![("↵", "add and start"), ("Esc", "back")],
            Step::Places => {
                let mut hints = vec![("↵", "choose"), (MORE_KEY, "goal & options")];
                if !matches!(
                    self.state.selected_item(),
                    Some(Row::Place(Target {
                        project_id: None,
                        ..
                    }))
                ) {
                    hints.push(("⌥↵", "task"));
                }
                if self.hosts.len() > 1 {
                    hints.push(("Tab", "machine"));
                }
                hints.push(("Esc", "close"));
                hints
            }
            Step::Kinds { .. } => vec![("↵", "start"), ("Esc", "back")],
            Step::Tasks { .. } => vec![("↵", "start work"), ("Esc", "back")],
        }
    }
}

impl AgentLauncher {
    /// The last step of adding a resident: who it is, and the button that
    /// adds it.
    fn render_identity(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.resident.as_ref()?;
        let t = theme(cx);
        Some(
            v_flex()
                .id("agent-launcher-identity")
                .debug_selector(|| "agent-launcher-identity".to_string())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .gap(px(14.0))
                .px(px(16.0))
                .py(px(12.0))
                .child(draft.identity.clone())
                .child(
                    h_flex()
                        .gap(px(12.0))
                        .items_end()
                        .child(
                            labelled_field("Model (optional)", &draft.model, cx).on_key_down(
                                cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                                    if event.keystroke.key == "enter" {
                                        cx.stop_propagation();
                                        this.add_resident(cx);
                                    }
                                }),
                            ),
                        )
                        .child(
                            div()
                                .id("agent-launcher-add-resident")
                                .debug_selector(|| "agent-launcher-add-resident".to_string())
                                .flex_shrink_0()
                                .cursor_pointer()
                                .px(px(14.0))
                                .py(px(6.0))
                                .rounded(px(4.0))
                                .bg(rgb(t.button_primary_bg))
                                .when(self.starting, |d| d.opacity(0.5))
                                .text_size(ui_text(13.0, cx))
                                .text_color(rgb(t.button_primary_fg))
                                .child(if self.starting {
                                    "Starting…"
                                } else {
                                    "Add and start"
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _window, cx| {
                                        cx.stop_propagation();
                                        this.add_resident(cx);
                                    }),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

const SEARCH_PLACES: &str = "Search projects, or @machine";

#[cfg(target_os = "macos")]
const MOD: &str = "⌘";
#[cfg(not(target_os = "macos"))]
const MOD: &str = "Ctrl+";
#[cfg(target_os = "macos")]
const MORE_KEY: &str = "⌘↵";
#[cfg(not(target_os = "macos"))]
const MORE_KEY: &str = "Ctrl+↵";

impl EventEmitter<AgentLauncherEvent> for AgentLauncher {}

/// Cmd/Ctrl+N switches spaces everywhere else; in the launcher, whatever
/// those keys are bound to picks the Nth machine instead.
macro_rules! machine_keys {
    ($el:expr, $cx:expr, $($action:ident => $n:expr),* $(,)?) => {
        $el$(.on_action($cx.listener(|this, _: &$action, _window, cx| this.set_host($n, cx))))*
    };
}

impl Render for AgentLauncher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let focus_handle = self.focus_handle.clone();
        let width = self.state.config.width;
        let identity = matches!(self.step, Step::Identity { .. });
        // The form is taller than a list, and its own fields take the typing.
        let max_height = self.state.config.max_height + if identity { 80.0 } else { 0.0 };
        if !identity {
            self.state.focus_search(window, cx);
        }
        let form = identity.then(|| self.render_identity(cx)).flatten();

        let empty = match &self.step {
            Step::Tasks { loading: true, .. } => "Loading tasks…",
            Step::Tasks { .. } => "No open task matches",
            Step::Kinds { .. } => "Nothing matches",
            Step::Places | Step::Identity { .. } => "No project on this machine matches",
        };
        let hints = self.hints();
        let heading = self.heading();
        let show_hosts = matches!(self.step, Step::Places);

        let backdrop = modal_backdrop("agent-launcher-backdrop", &t)
            .track_focus(&focus_handle)
            .key_context("AgentLauncher")
            .items_start()
            .pt(px(80.0))
            .on_action(cx.listener(|this, _: &Cancel, _window, cx| this.back(cx)));
        let backdrop = machine_keys!(backdrop, cx,
            SwitchToSpace1 => 0, SwitchToSpace2 => 1, SwitchToSpace3 => 2,
            SwitchToSpace4 => 3, SwitchToSpace5 => 4, SwitchToSpace6 => 5,
            SwitchToSpace7 => 6, SwitchToSpace8 => 7, SwitchToSpace9 => 8,
        );

        backdrop
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                // Before the search input, which would take Tab.
                if event.keystroke.key == "tab"
                    && matches!(this.step, Step::Places)
                    && this.hosts.len() > 1
                {
                    cx.stop_propagation();
                    let n = this.hosts.len();
                    let next = if event.keystroke.modifiers.shift {
                        (this.host + n - 1) % n
                    } else {
                        (this.host + 1) % n
                    };
                    this.set_host(next, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                if matches!(this.step, Step::Identity { .. }) {
                    return;
                }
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
                    .when(show_hosts, |d| d.child(self.render_hosts(cx)))
                    .children(heading.map(|heading| {
                        div()
                            .px(px(16.0))
                            .pt(px(10.0))
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_secondary))
                            .child(heading)
                    }))
                    .children(form)
                    .when(!identity, |d| {
                        d.children(self.state.search_row(&t, cx)).child(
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
                    })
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
    use super::{Host, Kind, Target, find_host, kinds, matches, order_by_recent, parse_query};

    fn target(name: &str, host: &str, project: Option<&str>) -> Target {
        Target {
            project_id: project.map(str::to_string),
            name: name.into(),
            path: format!("/p/{name}"),
            host: host.into(),
            host_name: host.into(),
        }
    }

    fn agent(command: &str) -> Kind {
        Kind::Start {
            command: command.into(),
            label: command.into(),
            icon: String::new(),
            accent: 0,
        }
    }

    #[test]
    fn every_term_matches_some_field_in_any_order() {
        let fields = ["okena", "/p/okena"];
        assert!(matches(&fields, &[]));
        assert!(matches(&fields, &["oke", "/p"]));
        assert!(matches(&fields, &["OKENA"]));
        assert!(!matches(&fields, &["okena", "nance"]));
    }

    #[test]
    fn an_at_word_names_a_machine_and_the_rest_searches() {
        assert_eq!(parse_query("@dev oke"), (Some("dev"), vec!["oke"]));
        assert_eq!(parse_query("oke"), (None, vec!["oke"]));
        let hosts = vec![
            Host {
                id: "local".into(),
                name: "This machine".into(),
            },
            Host {
                id: "d".into(),
                name: "devbox-nima".into(),
            },
            Host {
                id: "b".into(),
                name: "build-dev".into(),
            },
        ];
        assert_eq!(find_host(&hosts, "dev"), Some(1), "a prefix wins");
        assert_eq!(find_host(&hosts, "-dev"), Some(2));
        assert_eq!(find_host(&hosts, "this"), Some(0));
        assert_eq!(find_host(&hosts, ""), None);
        assert_eq!(find_host(&hosts, "zz"), None);
    }

    #[test]
    fn recent_places_come_first_and_the_rest_keep_their_order() {
        let mut targets = vec![
            target("a", "local", Some("a")),
            target("b", "local", Some("b")),
            target("c", "devbox", Some("c")),
        ];
        let recent = vec![targets[2].key(), targets[1].key()];
        order_by_recent(&mut targets, &recent);
        let names: Vec<_> = targets.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["c", "b", "a"]);
    }

    #[test]
    fn the_last_kind_leads_and_a_task_needs_a_project() {
        let offered = vec![agent("claude"), agent("codex"), agent("")];
        let in_project = kinds(offered.clone(), true, Some("codex"));
        assert_eq!(
            in_project,
            [
                agent("codex"),
                agent("claude"),
                agent(""),
                Kind::Task,
                Kind::Configure
            ]
        );
        let no_project = kinds(offered, false, None);
        assert_eq!(
            no_project,
            [agent("claude"), agent("codex"), agent(""), Kind::Configure]
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod resident_tests {
    use super::{Added, AgentLauncher, Step, TOO_OLD, add_and_open};
    use crate::settings::{GlobalSettings, SettingsState};
    use crate::theme::{AppTheme, GlobalTheme, ThemeMode};
    use crate::workspace::focus::FocusManager;
    use crate::workspace::state::{WindowId, Workspace, WorkspaceData};
    use gpui::{
        AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    };
    use okena_automations::residents::ResidentConfig;
    use okena_transport::remote_action::RemoteActionClient;
    use serde_json::{Value, json};
    use std::io::{BufRead as _, Read as _, Write as _};

    fn client(port: u16) -> RemoteActionClient {
        let config = serde_json::from_value(json!({
            "id": okena_transport::client::LOCAL_DAEMON_CONNECTION_ID,
            "name": "test", "host": "127.0.0.1", "port": port,
        }))
        .unwrap();
        RemoteActionClient::new(config, "t".into())
    }

    /// A daemon with one resident that answers `requests` actions, opening
    /// one with `open`; joined, the actions it was sent.
    fn daemon(
        requests: usize,
        open: (u16, Value),
    ) -> (RemoteActionClient, std::thread::JoinHandle<Vec<Value>>) {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = std::thread::spawn(move || {
            let mut residents = json!([{ "id": "sara", "name": "Sara" }]);
            let mut seen = Vec::new();
            for _ in 0..requests {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let action: Value = serde_json::from_slice(&body).unwrap();
                let (status, reply) = match action["action"].as_str().unwrap() {
                    "get_settings" => (200, json!({ "automations": { "residents": residents } })),
                    "set_settings" => {
                        residents = action["patch"]["automations"]["residents"].clone();
                        (200, json!({}))
                    }
                    _ => open.clone(),
                };
                seen.push(action);
                let reply = reply.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
            seen
        });
        (client(port), served)
    }

    fn jeff() -> ResidentConfig {
        ResidentConfig {
            name: "Jeff".into(),
            ..Default::default()
        }
    }

    fn ids(set: &Value) -> Vec<&str> {
        let list = set["patch"]["automations"]["residents"].as_array().unwrap();
        list.iter().map(|r| r["id"].as_str().unwrap()).collect()
    }

    #[test]
    fn a_new_resident_joins_the_list_and_is_started() {
        let (client, served) = daemon(3, (200, json!({ "project_id": "s1" })));
        assert_eq!(
            add_and_open(&client, jeff()),
            Ok(Added::Started("s1".into()))
        );
        let seen = served.join().unwrap();
        assert_eq!(ids(&seen[1]), ["sara", "jeff"]);
        assert_eq!(
            seen[2],
            json!({ "action": "resident_open", "resident": "jeff" })
        );
    }

    #[test]
    fn a_machine_too_old_for_residents_is_left_as_it_was() {
        let refusal = json!({ "error": "action: unknown variant `resident_open`, expected …" });
        let (client, served) = daemon(5, (422, refusal));
        assert_eq!(add_and_open(&client, jeff()), Err(TOO_OLD.to_string()));
        assert_eq!(ids(&served.join().unwrap()[4]), ["sara"]);
    }

    #[test]
    fn a_resident_that_did_not_start_stays_on_the_list() {
        let (client, served) = daemon(3, (400, json!({ "error": "no project" })));
        assert!(matches!(
            add_and_open(&client, jeff()),
            Ok(Added::Asleep(_))
        ));
        assert_eq!(served.join().unwrap().len(), 3);
    }

    /// The launcher for a resident, in a window, over two projects of the
    /// same name. Its daemon does not answer.
    fn launcher(cx: &mut TestAppContext) -> (Entity<AgentLauncher>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            let theme = cx.new(|_| AppTheme::new(ThemeMode::Dark, true));
            cx.set_global(GlobalTheme(theme));
            cx.set_global(okena_ui::theme::GlobalThemeProvider(crate::theme::theme));
            let settings = cx.new(|_| SettingsState::new(Default::default()));
            cx.set_global(GlobalSettings(settings));
        });
        let mut data = WorkspaceData::empty();
        data.projects = vec![
            serde_json::from_value(json!({ "id": "a", "name": "api", "path": "/a/api" })).unwrap(),
            serde_json::from_value(json!({ "id": "b", "name": "api", "path": "/b/api" })).unwrap(),
        ];
        let (launcher, vcx) = cx.add_window_view(|_, cx| {
            let workspace = cx.new(|_| Workspace::new(data));
            let focus = cx.new(|_| FocusManager::new());
            AgentLauncher::for_resident(client(1), workspace, focus, WindowId::Main, cx)
        });
        vcx.run_until_parked();
        (launcher, vcx)
    }

    fn click(vcx: &mut VisualTestContext, selector: &'static str) {
        let at = vcx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} was painted"))
            .center();
        vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
    }

    #[gpui::test]
    fn adding_a_resident_asks_where_then_which_agent_then_who(cx: &mut TestAppContext) {
        let (launcher, vcx) = launcher(cx);
        vcx.simulate_keystrokes("down enter");
        vcx.run_until_parked();
        launcher.read_with(vcx, |l, _| {
            assert!(matches!(&l.step, Step::Kinds { target } if target.path == "/b/api"));
            // Agents only: no plain terminal, no task, no dialog.
            assert!(!l.state.items.is_empty());
            for row in &l.state.items {
                assert!(matches!(
                    row,
                    super::Row::Kind(super::Kind::Start { command, .. }) if !command.is_empty()
                ));
            }
        });
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("agent-launcher-identity").is_some());

        // The cursor is in the name; Tab goes to the role.
        vcx.simulate_input("Jeff");
        vcx.simulate_keystrokes("tab");
        vcx.simulate_input("Butler");
        click(vcx, "resident-shape-cat");
        click(vcx, "resident-color-#98c379");
        let made = launcher.read_with(vcx, |l, cx| {
            let Step::Identity { target, .. } = &l.step else {
                panic!("on the last step");
            };
            assert_eq!(
                l.resident_project(target),
                "/b/api",
                "its name is not enough"
            );
            l.resident
                .as_ref()
                .unwrap()
                .identity
                .read(cx)
                .resident(cx)
                .unwrap()
        });
        assert_eq!((made.name.as_str(), made.role.as_str()), ("Jeff", "Butler"));
        assert_eq!(made.shape, okena_core::residents::Shape::Cat);
        assert_eq!(made.color.as_deref(), Some("#98c379"));

        // Refused, it stays open, saying why, with what was typed.
        click(vcx, "agent-launcher-add-resident");
        launcher.read_with(vcx, |l, _| {
            assert!(l.error.is_some() && !l.starting);
            assert!(matches!(l.step, Step::Identity { .. }));
        });
    }

    #[gpui::test]
    fn a_resident_without_a_name_is_not_added(cx: &mut TestAppContext) {
        let (launcher, vcx) = launcher(cx);
        vcx.simulate_keystrokes("enter");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        // Enter in the empty name field.
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        launcher.read_with(vcx, |l, _| {
            assert_eq!(l.error.as_deref(), Some("A resident needs a name."));
        });
    }

    #[gpui::test]
    fn a_project_picked_beforehand_asks_only_what_to_start(cx: &mut TestAppContext) {
        let (launcher, vcx) = launcher(cx);
        let id = launcher.read_with(vcx, |l, _| {
            let at = l.targets.iter().find(|t| t.path == "/b/api").unwrap();
            at.project_id.clone().unwrap()
        });
        launcher.update(vcx, |l, cx| l.pick_project("gone", cx));
        launcher.read_with(vcx, |l, _| assert!(matches!(l.step, Step::Places)));
        launcher.update(vcx, |l, cx| l.pick_project(&id, cx));
        launcher.read_with(vcx, |l, _| {
            assert!(matches!(&l.step, Step::Kinds { target } if target.path == "/b/api"));
            assert_eq!(
                l.hosts[l.host].id,
                l.targets.iter().find(|t| t.path == "/b/api").unwrap().host
            );
        });
    }
}
