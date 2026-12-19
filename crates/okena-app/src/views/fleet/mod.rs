//! The Fleet harness view: every piece of work in the active space as a
//! topic card with its agents. The fleet curator, a standing agent, sorts it
//! into topics and areas; live session state is drawn over its map. See
//! `docs/reference/fleet.md`.
//!
//! The model is `okena_core::fleet`; this builds its input from the mirror
//! (`collect`), reads what the mirror lacks — each machine's project runs,
//! and the projects of the sessions' tickets — and draws it (`render`).

mod collect;
mod render;

use crate::views::canvas_kit::{self, Drag as CanvasDrag, View};
use crate::workspace::focus::FocusManager;
use crate::workspace::state::{WindowId, Workspace};
use collect::Fetched;
use gpui::*;
use okena_core::api::ActionRequest;
use okena_core::fleet::{FleetGraph, LaneBy, Step, TopicKey};
use okena_core::harness::HarnessSection;
use okena_core::project_run::ProjectRun;
use okena_core::tasks::Task;
use okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
use okena_transport::remote_action::RemoteActionClient;
use okena_ui::simple_input::{InputChangedEvent, SimpleInputState};
use okena_workspace::harness_state::ReturnTo;
use okena_workspace::request_broker::RequestBroker;
use okena_workspace::requests::OverlayRequest;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How often the runs are read again while the view is on screen.
const POLL: Duration = Duration::from_secs(3);
/// How long the tickets' projects are trusted before they are read again.
const TICKETS_STALE_AFTER: Duration = Duration::from_secs(60);
/// A view not drawn for this long is not on screen: it reads nothing.
const OFF_SCREEN_AFTER: Duration = Duration::from_secs(5);
/// Below this zoom a card shows only its title and a dot per agent.
pub(crate) const DOTS_BELOW_ZOOM: f32 = 0.5;

type Drag = CanvasDrag<TopicKey>;

pub struct FleetView {
    /// The local daemon's client.
    client: RemoteActionClient,
    workspace: Entity<Workspace>,
    focus_manager: Entity<FocusManager>,
    request_broker: Entity<RequestBroker>,
    window_id: WindowId,
    terminals: okena_terminal::TerminalsRegistry,
    fetched: Fetched,
    tickets_at: Option<Instant>,
    reading: bool,
    /// When the view was last drawn: it reads only while on screen.
    drawn_at: Option<Instant>,
    /// The lanes picked by hand; else by area once there is a map, by heat
    /// before.
    lane_choice: Option<LaneBy>,
    /// Show the topics the curator called done.
    show_done: bool,
    /// A sort ask is on its way to the daemon.
    asking: bool,
    /// The pan and zoom. `None` until fitted.
    view: Option<View>,
    /// Where the canvas is on screen, captured as it paints.
    bounds: Rc<RefCell<Bounds<Pixels>>>,
    drag: Drag,
    /// Cards placed by hand while the view is open; **Auto layout** clears it.
    placed: HashMap<TopicKey, (f32, f32)>,
    focus_handle: FocusHandle,
    /// Take the keyboard on the next draw: the view was just shown.
    focus_pending: bool,
    /// The topic the keyboard is on.
    selected: Option<TopicKey>,
    /// What the fleet is narrowed to.
    filter: Entity<SimpleInputState>,
    /// The answer box, open for one session.
    answering: Option<(String, Entity<SimpleInputState>)>,
    sending: bool,
    remote_manager: Option<Entity<okena_remote_client::RemoteConnectionManager>>,
    /// The live terminal of the agent last clicked, beside the canvas.
    pub(super) drawer: Option<Entity<crate::views::terminal_drawer::TerminalDrawer>>,
    _drawer_events: Option<Subscription>,
    pub(super) drawer_width: f32,
    pub(super) drawer_resizing: bool,
}

impl FleetView {
    // A view constructor: each parameter is a separate dependency the
    // window hands over.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: RemoteActionClient,
        workspace: Entity<Workspace>,
        focus_manager: Entity<FocusManager>,
        request_broker: Entity<RequestBroker>,
        window_id: WindowId,
        terminals: okena_terminal::TerminalsRegistry,
        remote_manager: Option<Entity<okena_remote_client::RemoteConnectionManager>>,
        cx: &mut Context<Self>,
    ) -> Self {
        // The sessions are the mirror's: draw again whenever it changes.
        cx.observe(&workspace, |_, _, cx| cx.notify()).detach();
        // Coming back takes the keyboard: the view shown again, or a studio
        // opened from it closed (the way back is spent while it still shows).
        if let Some(harness) = okena_workspace::harness_state::harness_state_entity(cx) {
            let mut was = (false, false);
            cx.observe(&harness, move |this, harness, cx| {
                let state = harness.read(cx);
                let now = (
                    state.active(window_id) == Some(HarnessSection::Fleet),
                    state.return_to(window_id).is_some(),
                );
                let back = now.0 && (!was.0 || (was.1 && !now.1));
                was = now;
                if back {
                    this.take_focus(cx);
                }
            })
            .detach();
        }
        let filter = cx
            .new(|cx| SimpleInputState::new(cx).placeholder("Filter: name, ticket, what it does"));
        cx.subscribe(&filter, |_, _, _: &InputChangedEvent, cx| cx.notify())
            .detach();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            loop {
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break; // The view was dropped.
                }
                smol::Timer::after(POLL).await;
            }
        })
        .detach();
        Self {
            client,
            workspace,
            focus_manager,
            request_broker,
            window_id,
            terminals,
            fetched: Fetched::default(),
            tickets_at: None,
            reading: false,
            drawn_at: None,
            lane_choice: None,
            show_done: false,
            asking: false,
            view: None,
            bounds: Rc::new(RefCell::new(Bounds::default())),
            drag: Drag::None,
            placed: HashMap::new(),
            focus_handle: cx.focus_handle(),
            focus_pending: true,
            selected: None,
            filter,
            answering: None,
            sending: false,
            remote_manager,
            drawer: None,
            _drawer_events: None,
            drawer_width: crate::views::terminal_drawer::DEFAULT_WIDTH,
            drawer_resizing: false,
        }
    }

    /// Show `project_id`'s live terminal beside the canvas. False when it
    /// has none to show; the caller then leaves for its column.
    pub(super) fn open_drawer(
        &mut self,
        project_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::views::terminal_drawer::{TerminalDrawer, TerminalDrawerEvent};
        if let Some(drawer) = self.drawer.clone()
            && drawer.read(cx).project_id() == project_id
        {
            drawer.update(cx, |d, cx| d.focus(window, cx));
            return true;
        }
        let ctx = crate::views::agent_session::InfoPanelContext {
            client: self.client.clone(),
            request_broker: self.request_broker.clone(),
            workspace: self.workspace.clone(),
            focus_manager: self.focus_manager.clone(),
            window_id: self.window_id,
            terminals: self.terminals.clone(),
            remote_manager: self.remote_manager.clone(),
        };
        let Some(drawer) = TerminalDrawer::open(project_id, &ctx, true, window, cx) else {
            return false;
        };
        self._drawer_events = Some(cx.subscribe_in(
            &drawer,
            window,
            |this, _, event: &TerminalDrawerEvent, window, cx| match event {
                TerminalDrawerEvent::Close => this.close_drawer(window, cx),
                TerminalDrawerEvent::OpenColumn(id) => {
                    let id = id.clone();
                    this.close_drawer(window, cx);
                    this.open_session(&id, cx);
                }
                TerminalDrawerEvent::OpenStudio(id) => {
                    let id = id.clone();
                    this.close_drawer(window, cx);
                    this.open_studio(&id, false, cx);
                }
            },
        ));
        self.drawer = Some(drawer);
        cx.notify();
        true
    }

    pub(super) fn close_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drawer = None;
        self._drawer_events = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Take the keyboard on the next draw. The window calls this when the
    /// view is shown again, and when a studio opened from it closes.
    pub fn take_focus(&mut self, cx: &mut Context<Self>) {
        self.focus_pending = true;
        cx.notify();
    }

    /// The client of the daemon on `machine`, if it is connected.
    fn client_for(&self, machine: &str, cx: &App) -> Option<RemoteActionClient> {
        if machine == LOCAL_DAEMON_CONNECTION_ID {
            return Some(self.client.clone());
        }
        okena_workspace::extensions_state::extensions_entity(cx)
            .and_then(|e| e.read(cx).client(machine))
    }

    /// Read every machine's project runs, and once a minute the tickets'
    /// projects. Nothing while the view is off screen.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let on_screen = self
            .drawn_at
            .is_some_and(|at| at.elapsed() < OFF_SCREEN_AFTER);
        if self.reading || !on_screen {
            return;
        }
        self.reading = true;
        let ws = self.workspace.read(cx);
        let machines: Vec<(String, RemoteActionClient)> = collect::machines(ws)
            .into_iter()
            .filter_map(|m| self.client_for(&m, cx).map(|c| (m, c)))
            .collect();
        let tickets_due = self
            .tickets_at
            .is_none_or(|at| at.elapsed() >= TICKETS_STALE_AFTER);
        let asks: Vec<(RemoteActionClient, String, Vec<String>)> = if tickets_due {
            collect::ticket_asks(ws)
                .into_iter()
                .filter_map(|((machine, provider), ids)| {
                    self.client_for(&machine, cx).map(|c| (c, provider, ids))
                })
                .collect()
        } else {
            Vec::new()
        };

        let local = self.client.clone();
        cx.spawn(async move |this, cx| {
            let (runs, tasks, curator) = crate::blocking::unblock(move || {
                let curator = local
                    .post_action(ActionRequest::FleetMapGet)
                    .and_then(|v| {
                        serde_json::from_value::<collect::CuratorStatus>(v.unwrap_or_default())
                            .map_err(|e| e.to_string())
                    })
                    .map_err(|e| log::debug!("[fleet] no map from the curator: {e}"))
                    .ok();
                let mut runs = Vec::new();
                for (machine, client) in machines {
                    // A machine without project runs, or not answering, has
                    // none to show; the sessions still come from the mirror.
                    match client
                        .post_action(ActionRequest::ProjectRunStatus { group_id: None })
                        .and_then(|v| {
                            serde_json::from_value::<Vec<ProjectRun>>(
                                v.unwrap_or_default()["runs"].clone(),
                            )
                            .map_err(|e| e.to_string())
                        }) {
                        Ok(found) => runs.extend(found.into_iter().map(|r| (machine.clone(), r))),
                        Err(e) => log::debug!("[fleet] no project runs from {machine}: {e}"),
                    }
                }
                let tasks = tickets_due.then(|| {
                    let mut found: Vec<Task> = Vec::new();
                    for (client, provider, task_external_ids) in asks {
                        match client
                            .post_action(ActionRequest::TaskGetMany {
                                provider,
                                task_external_ids,
                            })
                            .and_then(|v| v.ok_or_else(|| "no tasks came back".to_string()))
                            .and_then(|v| {
                                serde_json::from_value::<Vec<Task>>(v["tasks"].clone())
                                    .map_err(|e| e.to_string())
                            }) {
                            Ok(tasks) => found.extend(tasks),
                            Err(e) => log::debug!("[fleet] tickets could not be read: {e}"),
                        }
                    }
                    found
                });
                (runs, tasks, curator)
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.reading = false;
                    if this.fetched.curator != curator {
                        let first_map = this
                            .fetched
                            .curator
                            .as_ref()
                            .is_none_or(|c| c.map.is_none())
                            && curator.as_ref().is_some_and(|c| c.map.is_some());
                        this.fetched.curator = curator;
                        if first_map {
                            // Lanes by area from now on: refit to them.
                            this.view = None;
                            this.placed.clear();
                        }
                        cx.notify();
                    }
                    if this.fetched.runs != runs {
                        this.fetched.runs = runs;
                        cx.notify();
                    }
                    if let Some(tasks) = tasks {
                        this.tickets_at = Some(Instant::now());
                        crate::views::known_tasks::remember(&tasks, cx);
                        this.fetched.tasks = tasks
                            .into_iter()
                            .map(|t| (t.id.external_id.clone(), t))
                            .collect();
                        cx.notify();
                    }
                    this.sort_if_changed(false, cx);
                });
            });
        })
        .detach();
    }

    // ─── The curator ────────────────────────────────────────────────────────

    /// The space showing, by name, for the curator.
    fn space_name(&self, cx: &App) -> String {
        let active = self.workspace.read(cx).active_space().to_string();
        okena_workspace::spaces_state::spaces(cx)
            .into_iter()
            .find(|s| s.id == active)
            .map_or(active, |s| s.name)
    }

    /// Ask the curator to sort the fleet: when `force` (**Re-sort**), now;
    /// otherwise when what the sessions are on changed since the last ask,
    /// no sort is under way, and the last ask is `min_minutes` old.
    pub(super) fn sort_if_changed(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(status) = self.fetched.curator.clone() else {
            if force {
                crate::views::panels::toast::ToastManager::error(
                    "The fleet curator has not answered yet",
                    cx,
                );
            }
            return;
        };
        if !status.enabled || self.asking {
            return;
        }
        // The first sort waits for the tickets' projects: they are most of
        // what places a session.
        if !force && self.tickets_at.is_none() {
            return;
        }
        let collected = collect::collect(self.workspace.read(cx), &self.terminals, &self.fetched);
        if collected.input.sessions.is_empty() && status.map.is_none() {
            return;
        }
        let space = self.space_name(cx);
        let snapshot = collect::snapshot(&collected, &space, |m| {
            crate::views::host_route::host_name(m, cx)
        });
        if !force {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let recent = status
                .asked_at
                .is_some_and(|at| now - at < i64::from(status.min_minutes.max(1)) * 60);
            if status.sorting
                || recent
                || status.fingerprint.as_deref() == Some(snapshot.fingerprint().as_str())
            {
                return;
            }
        }
        self.asking = true;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                client.post_action(ActionRequest::FleetSort { snapshot })
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.asking = false;
                    match result {
                        Ok(_) => {
                            if let Some(status) = this.fetched.curator.as_mut() {
                                status.sorting = true;
                            }
                        }
                        Err(e) if force => crate::views::panels::toast::ToastManager::error(
                            format!("Could not ask the fleet curator: {e}"),
                            cx,
                        ),
                        Err(e) => log::warn!("[fleet] could not ask the curator: {e}"),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// The curator's session, by the id this window knows it by.
    pub(super) fn curator_session(&self) -> Option<String> {
        let id = &self.fetched.curator.as_ref()?.curator.as_ref()?.id;
        Some(crate::views::components::project_nav::client_project_id(
            self.client.connection_id(),
            id,
        ))
    }

    /// Open the curator's session, to see it work or tell it how to sort.
    pub(super) fn open_curator(&self, cx: &mut Context<Self>) {
        if let Some(id) = self.curator_session() {
            self.open_session(&id, cx);
        }
    }

    pub(super) fn toggle_done(&mut self, cx: &mut Context<Self>) {
        self.show_done = !self.show_done;
        self.placed.clear();
        self.view = None;
        cx.notify();
    }

    // ─── Model ──────────────────────────────────────────────────────────────

    /// The graph, the topics' extras, and where each card is.
    fn model(
        &self,
        cx: &App,
    ) -> (
        FleetGraph,
        collect::Collected,
        HashMap<TopicKey, (f32, f32)>,
    ) {
        let collected = collect::collect(self.workspace.read(cx), &self.terminals, &self.fetched);
        let graph = match self.map() {
            Some(map) => okena_core::fleet::with_map(&collected.input, map, self.show_done),
            None => okena_core::fleet::assemble(&collected.input),
        };
        let graph = okena_core::fleet::filter(&graph, self.filter.read(cx).value());
        let mut at = okena_core::fleet::layout(&graph, self.lanes());
        for (key, origin) in &self.placed {
            if let Some(slot) = at.get_mut(key) {
                *slot = *origin;
            }
        }
        if let Some((key, origin)) = self.drag.dragged() {
            at.insert(key.clone(), origin);
        }
        (graph, collected, at)
    }

    // ─── Viewport ───────────────────────────────────────────────────────────

    fn local(&self, position: Point<Pixels>) -> (f32, f32) {
        let bounds = self.bounds.borrow();
        (
            f32::from(position.x - bounds.origin.x),
            f32::from(position.y - bounds.origin.y),
        )
    }

    fn size(&self) -> (f32, f32) {
        let bounds = self.bounds.borrow();
        (f32::from(bounds.size.width), f32::from(bounds.size.height))
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let view = self.view.unwrap_or_default();
        self.view = Some(canvas_kit::scrolled(
            view,
            event,
            self.local(event.position),
        ));
        cx.notify();
    }

    /// Fit every card on screen, never past 100 %.
    fn fit(&mut self, cx: &mut Context<Self>) {
        let (graph, _, at) = self.model(cx);
        if let Some(view) = fitted(&graph, &at, self.size()) {
            self.view = Some(view);
            cx.notify();
        }
    }

    /// Hand every card back to the automatic layout, and fit it.
    fn auto_layout(&mut self, cx: &mut Context<Self>) {
        self.placed.clear();
        self.fit(cx);
    }

    /// The curator's map, when it has published one and is on.
    pub(super) fn map(&self) -> Option<&okena_core::fleet_map::FleetMap> {
        self.fetched
            .curator
            .as_ref()
            .filter(|c| c.enabled)
            .and_then(|c| c.map.as_ref())
    }

    /// The lanes showing.
    pub(super) fn lanes(&self) -> LaneBy {
        match (self.lane_choice, self.map()) {
            (Some(LaneBy::Area), None) => LaneBy::Heat,
            (Some(choice), _) => choice,
            (None, Some(_)) => LaneBy::Area,
            (None, None) => LaneBy::Heat,
        }
    }

    fn set_lanes(&mut self, lanes: LaneBy, cx: &mut Context<Self>) {
        if self.lanes() != lanes {
            self.lane_choice = Some(lanes);
            self.placed.clear();
            self.fit(cx);
        }
    }

    // ─── Pointer ────────────────────────────────────────────────────────────

    fn background_down(&mut self, position: Point<Pixels>) {
        self.drag = Drag::pan(self.local(position), self.view.unwrap_or_default());
    }

    fn card_down(&mut self, key: TopicKey, origin: (f32, f32), position: Point<Pixels>) {
        self.drag = Drag::card(key, self.local(position), origin, false);
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let now = self.local(position);
        if self.drag.move_to(now, &mut self.view) {
            cx.notify();
        }
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        use canvas_kit::DragEnd;
        match self.drag.end() {
            DragEnd::Nothing | DragEnd::Panned => {}
            DragEnd::Moved { key, at } => {
                self.placed.insert(key, at);
            }
            DragEnd::Clicked { key, .. } => self.open_topic(&key, cx),
        }
        cx.notify();
    }

    // ─── Opening things ─────────────────────────────────────────────────────

    /// Remember that the window goes from the fleet to `project_id` (empty
    /// for a studio about no session), so the way back is offered.
    fn leave_for(&self, project_id: &str, cx: &mut Context<Self>) {
        okena_workspace::harness_state::set_return_to(
            self.window_id,
            Some(ReturnTo {
                section: HarnessSection::Fleet,
                project_id: project_id.to_string(),
            }),
            cx,
        );
    }

    /// Focus a session's terminal, leaving the fleet.
    fn open_session(&self, project_id: &str, cx: &mut Context<Self>) {
        crate::views::components::project_nav::focus_project(
            &self.workspace,
            &self.focus_manager,
            self.window_id,
            project_id,
            cx,
        );
        self.leave_for(project_id, cx);
    }

    /// Open the agent studio on a session; on its change's driver with
    /// `for_change`.
    fn open_studio(&self, project_id: &str, for_change: bool, cx: &mut Context<Self>) {
        self.leave_for(project_id, cx);
        let project_id = project_id.to_string();
        self.request_broker.update(cx, |broker, cx| {
            broker.push_overlay_request(
                OverlayRequest::AgentStudio {
                    project_id,
                    for_change,
                },
                cx,
            );
        });
    }

    /// Open a task manager project's studio, on the machine its run is on.
    fn open_project_studio(
        &self,
        provider: &str,
        group: &str,
        title: &str,
        collected: &collect::Collected,
        cx: &mut Context<Self>,
    ) {
        let machine = collected.run_machines.get(group).cloned();
        let centre = okena_core::project_studio::StudioCentre {
            provider: provider.to_string(),
            group_id: group.to_string(),
            title: title.to_string(),
            url: None,
        };
        let connection_id = machine.filter(|m| m != LOCAL_DAEMON_CONNECTION_ID);
        self.leave_for("", cx);
        self.request_broker.update(cx, |broker, cx| {
            broker.push_overlay_request(
                OverlayRequest::ProjectStudio {
                    connection_id,
                    centre,
                },
                cx,
            );
        });
    }

    /// Open what a topic is about: a project's studio, a change's studio, the
    /// agent studio of a ticket's agent, a repository's main checkout. A
    /// curated topic: its project's studio, else its first agent's studio,
    /// else its first link in the browser.
    fn open_topic(&self, key: &TopicKey, cx: &mut Context<Self>) {
        let (graph, collected, _) = self.model(cx);
        let Some(topic) = graph.topics.iter().find(|t| &t.key == key) else {
            return;
        };
        let first = topic.rows.first().map(|r| r.session_id.clone());
        match key {
            TopicKey::Project { provider, group } => {
                self.open_project_studio(provider, group, &topic.title, &collected, cx);
            }
            TopicKey::Curated { .. } => {
                let links = topic
                    .curated
                    .as_ref()
                    .map(|c| c.links.clone())
                    .unwrap_or_default();
                let project = links.iter().find_map(|l| match l {
                    okena_core::fleet_map::TopicLink::Project { provider, id, name } => {
                        Some((provider.clone(), id.clone(), name.clone()))
                    }
                    _ => None,
                });
                let on_change = links
                    .iter()
                    .any(|l| matches!(l, okena_core::fleet_map::TopicLink::Change { .. }));
                if let Some((provider, id, name)) = project {
                    let title = if name.is_empty() {
                        topic.title.clone()
                    } else {
                        name
                    };
                    self.open_project_studio(&provider, &id, &title, &collected, cx);
                } else if let Some(id) = first {
                    self.open_studio(&id, on_change, cx);
                } else if let Some(url) = links.iter().find_map(|l| l.url()) {
                    cx.open_url(url);
                }
            }
            TopicKey::Change { .. } => {
                if let Some(id) = first {
                    self.open_studio(&id, true, cx);
                }
            }
            TopicKey::Ticket { .. } => {
                if let Some(id) = first {
                    self.open_studio(&id, false, cx);
                }
            }
            TopicKey::Repo { name } => {
                if let Some(id) = collected.repos.get(name).cloned().or(first) {
                    self.open_session(&id, cx);
                }
            }
            TopicKey::Loose => {
                if let Some(id) = first {
                    self.open_session(&id, cx);
                }
            }
        }
    }
}

impl FleetView {
    // ─── Keyboard ───────────────────────────────────────────────────────────

    /// The keys of the canvas, while neither the filter nor an answer box has
    /// the keyboard: arrows move between topics, Enter opens one, `/` goes to
    /// the filter, `1`–`9` open what needs you, Esc drops the selection.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let m = &keystroke.modifiers;
        if m.platform || m.control || m.alt || m.function {
            return;
        }
        let step = match keystroke.key.as_str() {
            "up" => Some(Step::Up),
            "down" => Some(Step::Down),
            "left" => Some(Step::Left),
            "right" => Some(Step::Right),
            _ => None,
        };
        if let Some(step) = step {
            cx.stop_propagation();
            self.move_selection(step, cx);
            return;
        }
        match keystroke.key.as_str() {
            "enter" => {
                if let Some(key) = self.selected.clone() {
                    cx.stop_propagation();
                    self.open_topic(&key, cx);
                }
            }
            "escape" if self.drawer.is_some() => {
                cx.stop_propagation();
                self.close_drawer(window, cx);
            }
            "escape" if self.selected.is_some() => {
                cx.stop_propagation();
                self.selected = None;
                cx.notify();
            }
            "/" => {
                cx.stop_propagation();
                self.filter.update(cx, |f, cx| f.focus(window, cx));
            }
            digit if digit.len() == 1 && ("1"..="9").contains(&digit) => {
                let i = digit.parse::<usize>().unwrap_or(1) - 1;
                let (graph, _, _) = self.model(cx);
                if let Some(need) = graph.needs.get(i) {
                    cx.stop_propagation();
                    let id = need.session_id.clone();
                    self.open_session(&id, cx);
                }
            }
            _ => {}
        }
    }

    /// The filter's own keys: Esc empties it, then gives the keyboard back;
    /// Enter or Down gives it back keeping the text, on the first topic.
    fn filter_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => {
                cx.stop_propagation();
                if self.filter.read(cx).value().is_empty() {
                    window.focus(&self.focus_handle, cx);
                } else {
                    self.filter.update(cx, |f, cx| f.set_value("", cx));
                }
            }
            "enter" | "down" => {
                cx.stop_propagation();
                window.focus(&self.focus_handle, cx);
                self.selected = None;
                self.move_selection(Step::Down, cx);
            }
            _ => {}
        }
    }

    /// Move the selection, and bring its card into sight.
    fn move_selection(&mut self, step: Step, cx: &mut Context<Self>) {
        let (graph, _, at) = self.model(cx);
        let Some(next) =
            okena_core::fleet::step(&graph, self.lanes(), self.selected.as_ref(), step)
        else {
            return;
        };
        if let (Some(view), Some(topic), Some(origin)) = (
            self.view,
            graph.topics.iter().find(|t| t.key == next),
            at.get(&next),
        ) {
            let (w, h) = okena_core::fleet::topic_size(topic);
            let rect = canvas_kit::Rect {
                x: origin.0,
                y: origin.1,
                w,
                h,
            };
            self.view = Some(into_sight(view, rect, self.size()));
        }
        self.selected = Some(next);
        cx.notify();
    }

    // ─── Answering ──────────────────────────────────────────────────────────

    /// Open (or shut) the answer box for `session`.
    fn toggle_answer(&mut self, session: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.answering.as_ref().is_some_and(|(s, _)| s == session) {
            self.answering = None;
            window.focus(&self.focus_handle, cx);
        } else {
            let input =
                cx.new(|cx| SimpleInputState::new(cx).placeholder("Type your answer, then Enter"));
            input.update(cx, |i, cx| i.focus(window, cx));
            self.answering = Some((session.to_string(), input));
        }
        cx.notify();
    }

    /// Send what the answer box holds.
    fn submit_answer(&mut self, cx: &mut Context<Self>) {
        let Some((session, input)) = self.answering.clone() else {
            return;
        };
        let text = input.read(cx).value().to_string();
        self.send(&session, text, cx);
    }

    /// Tell the agent in `session` something, as the studio's answer box
    /// does: through the daemon that owns it.
    fn send(&mut self, session: &str, text: String, cx: &mut Context<Self>) {
        let text = text.trim().to_string();
        if text.is_empty() || self.sending {
            return;
        }
        let machine = collect::machine_of(
            self.workspace
                .read(cx)
                .project(session)
                .and_then(|p| p.connection_id.as_deref()),
        );
        let Some(client) = self.client_for(&machine, cx) else {
            crate::views::panels::toast::ToastManager::error(
                format!(
                    "{} is not connected",
                    crate::views::host_route::host_name(&machine, cx)
                ),
                cx,
            );
            return;
        };
        let project_id = okena_transport::client::strip_prefix(session, client.connection_id());
        self.sending = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                client.post_action(ActionRequest::AgentSendInstruction { project_id, text })
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.sending = false;
                    match result {
                        Ok(_) => {
                            this.answering = None;
                            crate::views::panels::toast::ToastManager::success(
                                "Sent to the agent",
                                cx,
                            );
                        }
                        Err(e) => crate::views::panels::toast::ToastManager::error(
                            format!("Could not reach the agent: {e}"),
                            cx,
                        ),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }
}

impl Focusable for FleetView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// `view` moved just enough to show `rect` (canvas units) on a screen of
/// `size`, with a margin; unchanged when it is already in sight. When the
/// card is bigger than the screen its top left wins.
fn into_sight(view: View, rect: canvas_kit::Rect, size: (f32, f32)) -> View {
    const MARGIN: f32 = 24.0;
    // The toolbar floats over the top of the canvas.
    const TOP: f32 = 100.0;
    let on = view.rect_to_screen(rect);
    // Past the far edge: pull it in. Past the near edge (then, or because
    // it is bigger than the screen): push it back, so the near edge wins.
    let shift = |near: f32, far: f32, lo: f32, hi: f32| {
        let pulled = if far > hi { hi - far } else { 0.0 };
        if near + pulled < lo {
            lo - near
        } else {
            pulled
        }
    };
    View {
        x: view.x + shift(on.x, on.right(), MARGIN, size.0 - MARGIN),
        y: view.y + shift(on.y, on.bottom(), TOP, size.1 - MARGIN),
        zoom: view.zoom,
    }
}

/// The furthest the first view zooms out: below it cards stop being readable,
/// so a fleet taller than the window scrolls instead.
const MIN_FIT_ZOOM: f32 = 0.7;

/// The first view: everything at up to 100 %, but never smaller than
/// [`MIN_FIT_ZOOM`]; the lanes' tops in sight, centred when they fit across.
fn fitted(
    graph: &FleetGraph,
    at: &HashMap<TopicKey, (f32, f32)>,
    size: (f32, f32),
) -> Option<View> {
    if size.0 <= 0.0 {
        return None;
    }
    let rects = graph.topics.iter().filter_map(|t| {
        let (x, y) = *at.get(&t.key)?;
        let (w, h) = okena_core::fleet::topic_size(t);
        Some(canvas_kit::Rect { x, y, w, h })
    });
    // The lane headers sit above the first card.
    let content = canvas_kit::content_bounds(rects)?;
    let zoom = View::fit(content, size).zoom.max(MIN_FIT_ZOOM);
    const MARGIN: f32 = 24.0;
    let width = content.w * zoom;
    let x = if width + 2.0 * MARGIN < size.0 {
        (size.0 - width) / 2.0 - content.x * zoom
    } else {
        MARGIN - content.x * zoom
    };
    // Below the toolbar that floats over the canvas's top.
    const TOP: f32 = 100.0;
    Some(View {
        x,
        y: TOP - (content.y - okena_core::fleet::LANE_HEADER_H) * zoom,
        zoom,
    })
}

#[cfg(test)]
mod tests {
    use super::FleetView;
    use crate::settings::{GlobalSettings, SettingsState};
    use crate::theme::{AppTheme, GlobalTheme, ThemeMode};
    use crate::workspace::focus::FocusManager;
    use crate::workspace::request_broker::RequestBroker;
    use crate::workspace::state::{ProjectData, WindowId, Workspace, WorkspaceData};
    use gpui::AppContext as _;
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use okena_core::fleet::TopicKey;
    use okena_core::harness::HarnessSection;
    use okena_core::project_run::ProjectRun;
    use okena_workspace::harness_state::{self, ReturnTo};
    use okena_workspace::requests::OverlayRequest;

    fn session(id: &str, key: &str) -> ProjectData {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": format!("agent {id}"), "path": "/agents",
            "task_ref": {
                "id": { "provider": "linear", "external_id": format!("ext-{id}") },
                "display_key": key, "title": "Fix the widget", "url": "http://x",
            },
        }))
        .unwrap()
    }

    /// A fleet of `projects` drawn in a window, and the broker it asks to
    /// open things through.
    fn fleet(
        projects: Vec<ProjectData>,
        cx: &mut TestAppContext,
    ) -> (
        Entity<FleetView>,
        Entity<RequestBroker>,
        &mut VisualTestContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            let theme = cx.new(|_| AppTheme::new(ThemeMode::Dark, true));
            cx.set_global(GlobalTheme(theme));
            cx.set_global(okena_ui::theme::GlobalThemeProvider(crate::theme::theme));
            let settings = cx.new(|_| SettingsState::new(Default::default()));
            cx.set_global(GlobalSettings(settings));
            let harness = cx.new(|_| harness_state::HarnessState::new());
            cx.set_global(harness_state::GlobalHarnessState(harness));
            harness_state::set_active_harness(WindowId::Main, Some(HarnessSection::Fleet), cx);
        });
        let mut data = WorkspaceData::empty();
        data.project_order = projects.iter().map(|p| p.id.clone()).collect();
        data.projects = projects;
        let broker = cx.new(|_| RequestBroker::new());
        let config = okena_transport::RemoteConnectionConfig {
            id: "test".into(),
            name: "test".into(),
            host: "127.0.0.1".into(),
            port: 1,
            saved_token: None,
            token_obtained_at: None,
            tls: false,
            pinned_cert_sha256: None,
            local_endpoint: None,
            ssh: None,
            share_through: false,
        };
        let b = broker.clone();
        let (view, cx) = cx.add_window_view(move |_, cx| {
            FleetView::new(
                okena_transport::remote_action::RemoteActionClient::new(config, "t".into()),
                cx.new(|_| Workspace::new(data)),
                cx.new(|_| FocusManager::new()),
                b,
                WindowId::Main,
                Default::default(),
                None,
                cx,
            )
        });
        cx.run_until_parked();
        (view, broker, cx)
    }

    #[gpui::test]
    fn a_drawn_fleet_shows_each_topic_with_its_agents(cx: &mut TestAppContext) {
        let mut child = session("s2", "NAN-2");
        child.started_by = Some("s1".into());
        let (view, _, cx) = fleet(
            vec![session("s1", "NAN-1"), child, session("s3", "NAN-3")],
            cx,
        );
        view.update(cx, |view, cx| {
            assert!(
                view.drawn_at.is_some(),
                "drawn, so it reads while on screen"
            );
            let (graph, _, at) = view.model(cx);
            let topics: Vec<_> = graph
                .topics
                .iter()
                .map(|t| (t.title.as_str(), t.rows.len()))
                .collect();
            assert_eq!(topics.len(), 2);
            assert!(topics.contains(&("NAN-1 Fix the widget", 2)), "{topics:?}");
            assert!(topics.contains(&("NAN-3 Fix the widget", 1)), "{topics:?}");
            assert_eq!(at.len(), 2, "every topic has a place");
        });
    }

    #[gpui::test]
    fn a_topic_opens_its_studio_on_the_machine_its_run_is_on(cx: &mut TestAppContext) {
        let (view, broker, cx) = fleet(vec![session("s1", "NAN-1"), session("s2", "NAN-2")], cx);
        let run: ProjectRun = serde_json::from_value(serde_json::json!({
            "id": "run1", "created_at": 0,
            "spec": { "provider": "linear", "group_id": "p9", "group_name": "Fleet" },
            "tickets": [{ "issue_id": "i1", "key": "NAN-1", "session": "s1" }],
        }))
        .unwrap();
        view.update(cx, |view, cx| {
            view.fetched.runs = vec![("devbox".into(), run)];
            view.open_topic(
                &TopicKey::Project {
                    provider: "linear".into(),
                    group: "p9".into(),
                },
                cx,
            );
            view.open_topic(
                &TopicKey::Ticket {
                    key: "NAN-2".into(),
                },
                cx,
            );
        });
        let requests = broker.update(cx, |b, _| b.drain_overlay_requests());
        match &requests[..] {
            [
                OverlayRequest::ProjectStudio {
                    connection_id,
                    centre,
                },
                OverlayRequest::AgentStudio {
                    project_id,
                    for_change: false,
                },
            ] => {
                assert_eq!(connection_id.as_deref(), Some("devbox"));
                assert_eq!(centre.group_id, "p9");
                assert_eq!(centre.title, "Fleet");
                assert_eq!(project_id, "s2");
            }
            other => panic!("unexpected requests: {other:?}"),
        }
    }

    #[gpui::test]
    fn leaving_the_fleet_remembers_the_way_back_until_it_shows_again(cx: &mut TestAppContext) {
        let (view, _, cx) = fleet(vec![session("s1", "NAN-1")], cx);
        let state = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                (
                    harness_state::active_harness(WindowId::Main, cx),
                    harness_state::return_to(WindowId::Main, cx),
                )
            })
        };
        let back = |id: &str| {
            Some(ReturnTo {
                section: HarnessSection::Fleet,
                project_id: id.into(),
            })
        };

        // A studio covers the fleet, which stays the view under it.
        view.update(cx, |view, cx| view.open_studio("s1", false, cx));
        assert_eq!(state(cx), (Some(HarnessSection::Fleet), back("s1")));

        // A terminal replaces it.
        view.update(cx, |view, cx| view.open_session("s1", cx));
        assert_eq!(state(cx), (None, back("s1")));

        // Showing the fleet again spends the way back, and takes the keyboard.
        cx.update(|_, cx| {
            harness_state::set_active_harness(WindowId::Main, Some(HarnessSection::Fleet), cx)
        });
        cx.run_until_parked();
        assert_eq!(state(cx), (Some(HarnessSection::Fleet), None));
        view.update_in(cx, |view, window, _| {
            assert!(view.focus_handle.is_focused(window))
        });
    }

    #[gpui::test]
    fn the_keyboard_moves_between_topics_and_the_filter_narrows_them(cx: &mut TestAppContext) {
        let (view, broker, cx) = fleet(vec![session("s1", "NAN-1"), session("s3", "NAN-3")], cx);
        let titles = |view: &Entity<FleetView>, cx: &mut VisualTestContext| {
            view.update(cx, |view, cx| {
                view.model(cx)
                    .0
                    .topics
                    .into_iter()
                    .map(|t| t.title)
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(titles(&view, cx).len(), 2);

        // The first arrow selects the first topic, Enter opens it.
        cx.simulate_keystrokes("down enter");
        let opened = broker.update(cx, |b, _| b.drain_overlay_requests());
        let first = view
            .update(cx, |view, _| view.selected.clone())
            .expect("a topic is selected");
        match (&opened[..], &first) {
            ([OverlayRequest::AgentStudio { project_id, .. }], TopicKey::Ticket { key }) => {
                assert_eq!(key, &format!("NAN-{}", &project_id[1..]));
            }
            other => panic!("unexpected: {other:?}"),
        }

        // `/` goes to the filter; what is typed narrows the fleet.
        cx.simulate_keystrokes("/ n a n - 3");
        assert_eq!(titles(&view, cx), vec!["NAN-3 Fix the widget".to_string()]);
        // Esc empties it, a second Esc gives the keyboard back to the canvas.
        cx.simulate_keystrokes("escape");
        assert_eq!(titles(&view, cx).len(), 2);
        cx.simulate_keystrokes("escape");
        view.update_in(cx, |view, window, _| {
            assert!(view.focus_handle.is_focused(window))
        });
    }

    #[test]
    fn a_selected_card_is_brought_into_sight_and_no_further() {
        use super::into_sight;
        use crate::views::canvas_kit::{Rect, View};
        let view = View {
            x: 0.0,
            y: 0.0,
            zoom: 1.0,
        };
        let screen = (800.0, 600.0);
        let card = |x, y| Rect {
            x,
            y,
            w: 320.0,
            h: 200.0,
        };
        assert_eq!(
            into_sight(view, card(100.0, 100.0), screen),
            view,
            "in sight: unchanged"
        );
        let right = into_sight(view, card(900.0, 100.0), screen);
        assert_eq!(
            right.x,
            800.0 - 24.0 - 1220.0,
            "its right edge at the margin"
        );
        let below = into_sight(view, card(100.0, 900.0), screen);
        assert_eq!(below.y, 600.0 - 24.0 - 1100.0);
        let above = into_sight(view, card(100.0, 0.0), screen);
        assert_eq!(above.y, 100.0, "under the toolbar");
        let wide = into_sight(
            view,
            Rect {
                x: 0.0,
                y: 100.0,
                w: 2000.0,
                h: 100.0,
            },
            screen,
        );
        assert_eq!(wide.x, 24.0, "too wide to fit: its left edge wins");
    }
}
