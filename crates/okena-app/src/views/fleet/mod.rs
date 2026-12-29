//! The Factory harness view: every piece of work in the active space. It
//! opens on the factory, the person's lines with their specs (`factory`,
//! `lines`), or the agents that are on none (`threads`); **All agents** is the
//! canvas behind it, a card per topic with its agents (`render`). The fleet curator, a standing agent, sorts work into
//! topics; live session state is drawn over its map. See
//! `docs/reference/fleet.md`.
//!
//! The models are `okena_core::factory_floor` and `okena_core::fleet`; this
//! builds their input from the mirror (`collect`), and reads what the mirror
//! lacks: each machine's project runs, and the projects of the sessions'
//! tickets.

mod collect;
mod factory;
mod lines;
mod render;
mod threads;

use crate::views::canvas_kit::{self, Drag as CanvasDrag, View};
use crate::workspace::focus::FocusManager;
use crate::workspace::state::{WindowId, Workspace};
use collect::Fetched;
use gpui::*;
use okena_core::api::ActionRequest;
use okena_core::factory_floor::{Floor, FloorInput, NeedAction, RevisionRef, Spec, ThreadsOf};
use okena_core::fleet::{FleetGraph, LaneBy, Step, Topic, TopicKey};
use okena_core::harness::HarnessSection;
use okena_core::project_run::ProjectRun;
use okena_core::project_studio::StudioCentre;
use okena_core::tasks::Task;
use okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
use okena_transport::remote_action::RemoteActionClient;
use okena_ui::simple_input::{InputChangedEvent, SimpleInputState};
use okena_workspace::harness_state::ReturnTo;
use okena_workspace::request_broker::RequestBroker;
use okena_workspace::requests::OverlayRequest;
use std::cell::{Cell, RefCell};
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

/// What the view shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Page {
    /// **Specs**: what needs you, then the lines with their specs.
    Factory,
    /// **Threads**: the agents on no spec.
    Threads(ThreadsOf),
    /// A line's page, by id; `None` is Unsorted.
    Line(Option<String>),
    /// **All agents**: the canvas of topics.
    Canvas,
}

pub struct FleetView {
    /// The local daemon's client.
    client: RemoteActionClient,
    workspace: Entity<Workspace>,
    focus_manager: Entity<FocusManager>,
    request_broker: Entity<RequestBroker>,
    window_id: WindowId,
    terminals: okena_terminal::TerminalsRegistry,
    /// Kept while a studio or a terminal is open, so coming back is to the
    /// page it was opened from.
    page: Page,
    /// The last of **Specs** and **Threads** that was shown: what a line's
    /// page and the canvas go back to.
    home: Page,
    /// Whether the software factory is on: without it the canvas is the view.
    factory: bool,
    /// The thread the keyboard is on, or whose terminal was opened last.
    thread: Option<String>,
    /// How far the page is scrolled, and whether it is to show `thread`.
    scroll: ScrollHandle,
    reveal: Rc<Cell<bool>>,
    /// The spec an agent is being started on, by its work.
    starting: Option<String>,
    /// The session just started, whose terminal opens once it is here.
    awaited: Option<String>,
    /// The form of a line, while one is made or changed.
    form: Option<lines::LineForm>,
    /// **Remove** was pressed on the line's page: it asks once more.
    removing: bool,
    /// What a line is being chosen for: a spec by its work, a thread by its
    /// session.
    placing: Option<String>,
    /// An edit of the lines is on its way to the daemon.
    saving: bool,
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
    remote_manager: Option<Entity<okena_remote_client::RemoteConnectionManager>>,
    /// The live terminal of the agent last clicked, beside the page.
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
            page: Page::Factory,
            home: Page::Factory,
            factory: true,
            thread: None,
            scroll: ScrollHandle::new(),
            reveal: Rc::default(),
            starting: None,
            awaited: None,
            form: None,
            removing: false,
            placing: None,
            saving: false,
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
            remote_manager,
            drawer: None,
            _drawer_events: None,
            drawer_width: crate::views::terminal_drawer::DEFAULT_WIDTH,
            drawer_resizing: false,
        }
    }

    /// Show `project_id`'s live terminal beside the page. False when it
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
                        // One a provider did not answer for this time keeps
                        // what was known of it.
                        this.fetched
                            .tasks
                            .extend(tasks.into_iter().map(|t| (t.id.external_id.clone(), t)));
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
        let labels = crate::views::known_tasks::labels(cx).into_owned();
        let snapshot = collect::snapshot(&collected, &space, &labels, |m| {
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

    /// The factory: the same work as lines and their specs.
    fn floor(&self, cx: &App) -> (Floor, collect::Collected) {
        let ws = self.workspace.read(cx);
        let collected = collect::collect(ws, &self.terminals, &self.fetched);
        let runs = collect::space_runs(ws, &self.fetched.runs);
        let factories = cx
            .try_global::<okena_views_sidebar::GlobalFactory>()
            .map(|all| collect::space_factories(ws, all))
            .unwrap_or_default();
        // What started since the last sort is with its own work already.
        let map = okena_state::spec_index::SpecIndex::new(ws.projects())
            .place_new(self.map(), false)
            .filter(|_| self.map().is_some());
        let mut floor = okena_core::factory_floor::build(&FloorInput {
            fleet: &collect::without_standing_starters(ws, &collected.input),
            map: map.as_ref(),
            book: &self.shown_book(cx),
            runs: &runs,
            factories: &factories,
            links: &collected.links,
            labels: &crate::views::known_tasks::labels(cx),
        });
        // As the sidebar has it: okena's own agents are not yours to follow.
        floor.threads.retain(|t| {
            !ws.project(&t.session)
                .is_some_and(|p| collect::is_standing(ws, p))
        });
        (floor, collected)
    }

    /// Keep to the canvas while the factory is off, and open on the factory
    /// once it is on.
    fn follow_factory(&mut self, cx: &App) {
        let on = okena_views_sidebar::factory_here(cx);
        if self.factory == on {
            return;
        }
        self.factory = on;
        self.page = if on { self.home.clone() } else { Page::Canvas };
        self.form = None;
        self.removing = false;
        self.placing = None;
        // What had the keyboard may be gone.
        self.focus_pending = true;
    }

    /// Go to another page of the view.
    fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        match &page {
            Page::Factory => self.home = Page::Factory,
            Page::Threads(_) => self.home = Page::Threads(ThreadsOf::All),
            Page::Line(_) | Page::Canvas => {}
        }
        if self.page != page {
            self.scroll = ScrollHandle::new();
        }
        self.page = page;
        self.form = None;
        self.removing = false;
        self.placing = None;
        // What had the keyboard (a form, the filter) may be gone.
        self.take_focus(cx);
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

    /// An agent's terminal beside the page; one with none to show leaves for
    /// its column.
    fn open_terminal(&mut self, session: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.awaited = None;
        self.thread = Some(session.to_string());
        if !self.open_drawer(session, window, cx) {
            self.open_session(session, cx);
        }
    }

    /// Open a spec on its page, the same one with a project behind it or not.
    fn open_spec(&self, work: &str, cx: &mut Context<Self>) {
        let (floor, collected) = self.floor(cx);
        let Some(spec) = floor.spec(work) else {
            return;
        };
        let Some(centre) = spec_centre(spec) else {
            return;
        };
        let project = spec.project.as_ref();
        let run_on = project.and_then(|p| collected.run_machines.get(&p.group));
        // With no run, the machine its agents are on.
        let machine = run_on.cloned().or_else(|| {
            let on = &collected.input.sessions;
            on.iter()
                .find(|s| Some(&s.id) == spec.sessions.first())
                .map(|s| s.machine.clone())
        });
        // Nobody on it: the machine that keeps its revision.
        let machine = machine.or_else(|| spec.revision.as_ref().map(|r| r.machine.clone()));
        self.open_studio_on(centre, machine, cx);
    }

    /// Open a revision of a spec, on the machine that keeps it: over the
    /// spec's page, unless its project is built on another machine: then over
    /// the studio of one of its sessions there, else on its own.
    fn open_revision(&self, work: &str, revision: &RevisionRef, cx: &mut Context<Self>) {
        let (floor, collected) = self.floor(cx);
        let Some(spec) = floor.spec(work) else {
            return;
        };
        let elsewhere = spec.project.as_ref().is_some_and(|p| {
            let run_on = collected.run_machines.get(&p.group);
            run_on.is_some_and(|m| *m != revision.machine)
        });
        let project = spec_centre(spec).filter(|_| !elsewhere);
        let session = spec.sessions.iter().find(|id| {
            let mut on = collected.input.sessions.iter();
            on.any(|s| s.id == **id && s.machine == revision.machine)
        });
        let session = session.filter(|_| project.is_none()).cloned();
        self.leave_for(session.as_deref().unwrap_or_default(), cx);
        let request = OverlayRequest::SpecRevision {
            connection_id: Some(revision.machine.clone())
                .filter(|m| m != LOCAL_DAEMON_CONNECTION_ID),
            revision: revision.id.clone(),
            project,
            session,
        };
        self.request_broker.update(cx, |broker, cx| {
            broker.push_overlay_request(request, cx);
        });
    }

    /// Do the one thing a spec asks for.
    fn act_on(&mut self, work: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (floor, _) = self.floor(cx);
        let need = floor.spec(work).and_then(|s| s.need.as_ref());
        match need.map(|n| &n.action) {
            Some(NeedAction::Session(id)) => self.open_terminal(id, window, cx),
            Some(NeedAction::Revision(revision)) => self.open_revision(work, revision, cx),
            Some(NeedAction::Open) => self.open_spec(work, cx),
            None => {}
        }
    }

    /// Open a task manager project's studio, on the machine its run is on.
    fn open_project_studio(
        &self,
        provider: &str,
        group: &str,
        title: &str,
        machine: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let centre = StudioCentre {
            provider: provider.to_string(),
            group_id: group.to_string(),
            title: title.to_string(),
            url: None,
            change: None,
        };
        self.open_studio_on(centre, machine, cx);
    }

    fn open_studio_on(
        &self,
        centre: StudioCentre,
        machine: Option<String>,
        cx: &mut Context<Self>,
    ) {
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
        if let Some(topic) = graph.topics.iter().find(|t| &t.key == key) {
            self.open_known(topic, &collected, cx);
        }
    }

    fn open_known(&self, topic: &Topic, collected: &collect::Collected, cx: &mut Context<Self>) {
        let first = topic.rows.first().map(|r| r.session_id.clone());
        let machine = |group: &str| collected.run_machines.get(group).cloned();
        match &topic.key {
            TopicKey::Project { provider, group } => {
                self.open_project_studio(provider, group, &topic.title, machine(group), cx);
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
                    self.open_project_studio(&provider, &id, &title, machine(&id), cx);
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

    /// The keys of the factory and a line's page: `1`–`9` do what a card that
    /// needs you asks for, up and down go through the threads and Enter opens
    /// one, Esc closes what is open and then goes back a page.
    fn page_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &event.keystroke.modifiers;
        if m.platform || m.control || m.alt || m.function {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" if self.drawer.is_some() => {
                cx.stop_propagation();
                self.close_drawer(window, cx);
            }
            "escape" if self.form.is_some() => {
                cx.stop_propagation();
                self.close_form(window, cx);
            }
            "escape" if self.placing.is_some() || self.removing => {
                cx.stop_propagation();
                self.placing = None;
                self.removing = false;
                cx.notify();
            }
            "escape" if self.page != self.home => {
                cx.stop_propagation();
                self.show(self.home.clone(), cx);
            }
            key @ ("up" | "down") if self.page != Page::Factory => {
                cx.stop_propagation();
                self.step_thread(key == "down", cx);
            }
            "enter" => {
                if let Some(session) = self.thread_at(cx) {
                    cx.stop_propagation();
                    self.open_terminal(&session, window, cx);
                }
            }
            digit if self.page == Page::Factory && digit.len() == 1 => {
                let Some(i) = digit.parse::<usize>().ok().and_then(|d| d.checked_sub(1)) else {
                    return;
                };
                if let Some(work) = self.floor(cx).0.needs.get(i).map(|n| n.work.clone()) {
                    cx.stop_propagation();
                    self.act_on(&work, window, cx);
                }
            }
            _ => {}
        }
    }

    /// The keys of the canvas, while the filter does not have the keyboard: arrows move between topics, Enter opens one, `/` goes to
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
}

impl Focusable for FleetView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// What the studio of `spec`'s project is centred on.
fn spec_centre(spec: &Spec) -> Option<StudioCentre> {
    let Some(project) = &spec.project else {
        let change = spec.change.clone()?;
        return Some(StudioCentre::of_change(change, spec.title.clone()));
    };
    let title = if project.name.is_empty() {
        &spec.title
    } else {
        &project.name
    };
    Some(StudioCentre {
        provider: project.provider.clone(),
        group_id: project.group.clone(),
        title: title.clone(),
        url: None,
        change: None,
    })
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
    use super::{FleetView, LOCAL_DAEMON_CONNECTION_ID, Page, RemoteActionClient, ThreadsOf};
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
    use okena_core::project_studio::StudioCentre;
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

    /// This machine's daemon on `port`; nothing answers on 1.
    fn config(port: u16) -> okena_transport::RemoteConnectionConfig {
        serde_json::from_value(serde_json::json!({
            "id": LOCAL_DAEMON_CONNECTION_ID, "name": "test", "host": "127.0.0.1", "port": port,
        }))
        .unwrap()
    }

    /// `p` as the mirror has it from this machine's daemon, with a terminal.
    fn here(mut p: ProjectData) -> ProjectData {
        p.layout = Some(
            serde_json::from_value(serde_json::json!({
                "type": "terminal", "terminal_id": format!("t-{}", p.id),
            }))
            .unwrap(),
        );
        p.id = here_id(&p.id);
        p.connection_id = Some(LOCAL_DAEMON_CONNECTION_ID.into());
        p.started_by = p.started_by.map(|by| here_id(&by));
        p
    }

    fn here_id(id: &str) -> String {
        format!("remote:{LOCAL_DAEMON_CONNECTION_ID}:{id}")
    }

    /// Whose terminal is beside the page.
    fn drawer(view: &Entity<FleetView>, cx: &mut VisualTestContext) -> Option<String> {
        view.read_with(cx, |v, cx| {
            let drawer = v.drawer.as_ref()?;
            Some(drawer.read(cx).project_id().to_string())
        })
    }

    /// The canvas of `projects`, behind **All agents**.
    fn fleet(
        projects: Vec<ProjectData>,
        cx: &mut TestAppContext,
    ) -> (
        Entity<FleetView>,
        Entity<RequestBroker>,
        &mut VisualTestContext,
    ) {
        let (view, broker, cx) = factory(projects, cx);
        view.update(cx, |view, cx| view.show(Page::Canvas, cx));
        cx.run_until_parked();
        (view, broker, cx)
    }

    /// The view of `projects` drawn in a window, and the broker it asks to
    /// open things through.
    fn factory(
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
            // The terminal pane in the drawer reads its settings from here.
            cx.set_global(okena_extensions::ExtensionSettingsStore::new(
                |_, _| None,
                |_, _, _| {},
            ));
            let harness = cx.new(|_| harness_state::HarnessState::new());
            cx.set_global(harness_state::GlobalHarnessState(harness));
            // The software factory is on.
            cx.set_global(okena_views_sidebar::GlobalFactory(
                [(LOCAL_DAEMON_CONNECTION_ID.to_string(), Default::default())].into(),
            ));
            harness_state::set_active_harness(WindowId::Main, Some(HarnessSection::Fleet), cx);
        });
        let mut data = WorkspaceData::empty();
        data.project_order = projects.iter().map(|p| p.id.clone()).collect();
        data.projects = projects;
        let broker = cx.new(|_| RequestBroker::new());
        let b = broker.clone();
        let (view, cx) = cx.add_window_view(move |_, cx| {
            let terminals: okena_terminal::TerminalsRegistry = Default::default();
            let manager = cx.new(|cx| {
                let mut m =
                    okena_remote_client::RemoteConnectionManager::new(terminals.clone(), cx);
                m.add_connection(config(1), cx).unwrap();
                m
            });
            FleetView::new(
                RemoteActionClient::new(config(1), "t".into()),
                cx.new(|_| Workspace::new(data)),
                cx.new(|_| FocusManager::new()),
                b,
                WindowId::Main,
                terminals,
                Some(manager),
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

    /// Click the element a test finds by `selector`.
    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let at = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is not drawn"))
            .center();
        cx.simulate_click(at, gpui::Modifiers::none());
        cx.run_until_parked();
    }

    /// A line that takes every change with the word `erp`.
    fn erp_line(cx: &mut VisualTestContext) {
        let mut book = okena_core::lines::LineBook::default();
        let mut line = okena_core::lines::Line {
            id: "erp".into(),
            title: "ERP".into(),
            ..Default::default()
        };
        line.rules.changes = vec!["erp".into()];
        book.lines.push(line);
        cx.update(|_, cx| super::lines::show_book(book, cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn without_the_factory_the_canvas_is_the_view(cx: &mut TestAppContext) {
        let (view, _, cx) = factory(vec![session("s1", "NAN-1")], cx);
        assert!(cx.debug_bounds("factory-page").is_some());
        let turn = |on: bool, cx: &mut VisualTestContext| {
            let on = on.then(|| (LOCAL_DAEMON_CONNECTION_ID.to_string(), Default::default()));
            cx.update(|window, cx| {
                cx.set_global(okena_views_sidebar::GlobalFactory(on.into_iter().collect()));
                window.refresh();
            });
            cx.run_until_parked();
        };
        turn(false, cx);
        view.update(cx, |v, _| assert_eq!(v.page, Page::Canvas));
        assert!(cx.debug_bounds("factory-page").is_none());
        assert!(cx.debug_bounds("fleet-factory").is_none());
        turn(true, cx);
        assert!(cx.debug_bounds("factory-page").is_some());
    }

    #[gpui::test]
    fn work_without_a_spec_has_a_tile_that_opens_its_agent(cx: &mut TestAppContext) {
        let (view, _, cx) = factory(vec![here(session("s1", "NAC-840"))], cx);
        let mut line = okena_core::lines::Line {
            id: "bugs".into(),
            title: "Bugs".into(),
            ..Default::default()
        };
        line.rules.tickets = vec!["NAC".into()];
        let mut book = okena_core::lines::LineBook::default();
        book.lines.push(line.clone());
        line.id = "support".into();
        book.ideas.push(okena_core::lines::LineIdea {
            line,
            work: vec![("ticket:NAC-841".into(), "A mail".into())],
        });
        cx.update(|_, cx| super::lines::show_book(book, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("factory-idea-yes-support").is_some());
        assert!(cx.debug_bounds("factory-idea-no-support").is_some());
        assert!(cx.debug_bounds("factory-open-unsorted").is_none());
        click("factory-loose-ticket:NAC-840", cx);
        assert_eq!(drawer(&view, cx), Some(here_id("s1")));
    }

    /// What the curator publishes: one group, with the topic of `change`.
    fn sorted(change: &str, enabled: bool) -> super::collect::CuratorStatus {
        serde_json::from_value(serde_json::json!({
            "enabled": enabled, "min_minutes": 5, "sorting": false,
            "map": {
                "areas": [{ "id": "receivables", "title": "Receivables" }],
                "topics": [{
                    "id": "t", "area": "receivables", "title": "T", "summary": "s",
                    "state": "in_progress", "links": [{ "kind": "change", "id": change }],
                }],
            },
        }))
        .unwrap()
    }

    #[gpui::test]
    fn without_lines_the_specs_are_in_the_curators_groups(cx: &mut TestAppContext) {
        let (view, _, cx) = factory(vec![on_change("a", "debtors"), on_change("b", "lab")], cx);
        let on = |view: &Entity<FleetView>, cx: &mut VisualTestContext| {
            view.read_with(cx, |v, cx| {
                let floor = v.floor(cx).0;
                (floor.lines.len(), floor.unsorted.specs.len())
            })
        };
        assert_eq!(on(&view, cx), (0, 2));
        assert!(cx.debug_bounds("factory-resort").is_none());
        view.update(cx, |v, cx| {
            v.fetched.curator = Some(sorted("debtors", true));
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(on(&view, cx), (1, 1));
        assert!(cx.debug_bounds("factory-resort").is_some());
        // No line yet: nothing on its page to change.
        click("factory-open-receivables", cx);
        assert!(cx.debug_bounds("factory-edit-rules").is_none());
        // The person's own lines come first.
        erp_line(cx);
        view.read_with(cx, |v, cx| {
            let floor = v.floor(cx).0;
            assert_eq!(floor.lines.len(), 1);
            assert!(floor.line(Some("erp")).is_some());
        });
    }

    fn on_change(id: &str, change: &str) -> ProjectData {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": format!("agent {id}"), "path": "/agents",
            "spec_change": change,
        }))
        .unwrap()
    }

    #[gpui::test]
    fn from_the_factory_to_a_line_to_a_spec_and_back(cx: &mut TestAppContext) {
        let (view, broker, cx) = factory(
            vec![on_change("s1", "add-erp-lab"), session("s2", "NAN-2")],
            cx,
        );
        let page = |view: &Entity<FleetView>, cx: &mut VisualTestContext| {
            view.update(cx, |v, _| v.page.clone())
        };
        assert_eq!(page(&view, cx), Page::Factory, "it opens on the factory");
        erp_line(cx);

        click("factory-open-erp", cx);
        let erp = Page::Line(Some("erp".into()));
        assert_eq!(page(&view, cx), erp);
        click("factory-open-spec-change:add-erp-lab", cx);
        match &broker.update(cx, |b, _| b.drain_overlay_requests())[..] {
            [
                OverlayRequest::ProjectStudio {
                    connection_id: None,
                    centre,
                },
            ] => assert_eq!(
                *centre,
                StudioCentre::of_change("add-erp-lab", "Add erp lab"),
                "no project yet, and the same page"
            ),
            other => panic!("unexpected requests: {other:?}"),
        }
        let back = cx.update(|_, cx| harness_state::return_to(WindowId::Main, cx));
        assert_eq!(back.map(|b| b.section), Some(HarnessSection::Fleet));

        // The studio closed: the line it was opened from, with the keyboard.
        cx.update(|_, cx| harness_state::set_return_to(WindowId::Main, None, cx));
        cx.run_until_parked();
        assert_eq!(page(&view, cx), erp);
        cx.simulate_keystrokes("escape");
        assert_eq!(page(&view, cx), Page::Factory);

        // The canvas is behind All agents, and Factory comes back.
        click("factory-all-agents", cx);
        assert_eq!(page(&view, cx), Page::Canvas);
        assert!(cx.debug_bounds("factory-page").is_none());
        click("fleet-factory", cx);
        assert_eq!(page(&view, cx), Page::Factory);
        assert!(cx.debug_bounds("factory-page").is_some());
    }

    #[gpui::test]
    fn a_spec_with_a_run_opens_its_project_studio_on_the_runs_machine(cx: &mut TestAppContext) {
        let (view, broker, cx) = factory(vec![session("s1", "NAN-1")], cx);
        let run: ProjectRun = serde_json::from_value(serde_json::json!({
            "id": "run1", "created_at": 0,
            "spec": { "provider": "linear", "group_id": "p9", "group_name": "Lab",
                      "change": "add-erp-lab" },
            "tickets": [{ "issue_id": "i1", "key": "NAN-1", "session": "s1" }],
        }))
        .unwrap();
        view.update(cx, |view, cx| {
            view.fetched.runs = vec![("devbox".into(), run)];
            cx.notify();
        });
        click("factory-spec-change:add-erp-lab", cx);
        match &broker.update(cx, |b, _| b.drain_overlay_requests())[..] {
            [
                OverlayRequest::ProjectStudio {
                    connection_id,
                    centre,
                },
            ] => {
                assert_eq!(connection_id.as_deref(), Some("devbox"));
                assert_eq!(
                    (centre.group_id.as_str(), centre.title.as_str()),
                    ("p9", "Lab")
                );
            }
            other => panic!("unexpected requests: {other:?}"),
        }
    }

    /// `machine` keeps a proposed revision of `add-erp-lab`, whose owner is
    /// closed.
    fn proposed(machine: &str, cx: &mut VisualTestContext) {
        let revision = serde_json::from_value(serde_json::json!({
            "id": "add-erp-lab/2", "root": "spec:store:plans", "change": "add-erp-lab",
            "number": 2, "summary": "Rows, not cards", "proposed_at": 0,
        }))
        .unwrap();
        cx.update(|_, cx| {
            crate::views::factory_mirror::change(machine, cx, |s| {
                s.revisions = vec![revision];
                s.owners = vec![okena_core::factory::SpecOwner {
                    root: "spec:store:plans".into(),
                    change: "add-erp-lab".into(),
                    session: "gone".into(),
                }];
            })
        });
        cx.run_until_parked();
    }

    /// What a click on `clicked` asks to open the revision with: its machine,
    /// the project, the session.
    fn asked(
        clicked: &'static str,
        broker: &Entity<RequestBroker>,
        cx: &mut VisualTestContext,
    ) -> (Option<String>, Option<String>, Option<String>) {
        click(clicked, cx);
        let mut requests = broker.update(cx, |b, _| b.drain_overlay_requests());
        assert_eq!(requests.len(), 1, "{clicked}: {requests:?}");
        match requests.pop() {
            Some(OverlayRequest::SpecRevision {
                connection_id,
                revision,
                project,
                session,
            }) => {
                assert_eq!(revision, "add-erp-lab/2");
                (
                    connection_id,
                    project.map(|p| p.change.unwrap_or(p.group_id)),
                    session,
                )
            }
            other => panic!("{clicked}: {other:?}"),
        }
    }

    #[gpui::test]
    fn review_opens_the_revision_from_the_floor_and_the_line(cx: &mut TestAppContext) {
        let (_, broker, cx) = factory(vec![on_change("s1", "add-erp-lab")], cx);
        erp_line(cx);
        proposed(okena_transport::client::LOCAL_DAEMON_CONNECTION_ID, cx);
        // No task project: over the spec's page all the same.
        let over_spec = (None, Some("add-erp-lab".to_string()), None);
        for button in ["factory-need-0", "factory-spec-change:add-erp-lab"] {
            assert_eq!(asked(button, &broker, cx), over_spec);
        }
        click("factory-open-erp", cx);
        for button in [
            "factory-review-change:add-erp-lab",
            "factory-Revision-change:add-erp-lab",
        ] {
            assert_eq!(asked(button, &broker, cx), over_spec);
        }
        // The spec itself is still a click away.
        click("factory-open-spec-change:add-erp-lab", cx);
        let requests = broker.update(cx, |b, _| b.drain_overlay_requests());
        assert!(matches!(
            requests[..],
            [OverlayRequest::ProjectStudio { .. }]
        ));
    }

    #[gpui::test]
    fn a_revision_opens_over_its_run_and_with_nothing_open_on_its_own(cx: &mut TestAppContext) {
        let (view, broker, cx) = factory(vec![], cx);
        proposed("devbox", cx);
        let devbox = Some("devbox".to_string());
        for button in ["factory-need-0", "factory-spec-change:add-erp-lab"] {
            let over_spec = (devbox.clone(), Some("add-erp-lab".to_string()), None);
            assert_eq!(asked(button, &broker, cx), over_spec);
        }

        let run: ProjectRun = serde_json::from_value(serde_json::json!({
            "id": "run1", "created_at": 0,
            "spec": { "provider": "linear", "group_id": "p9", "group_name": "Lab",
                      "change": "add-erp-lab" },
        }))
        .unwrap();
        let on = |machine: &str, cx: &mut VisualTestContext| {
            view.update(cx, |view, cx| {
                view.fetched.runs = vec![(machine.into(), run.clone())];
                cx.notify();
            });
        };
        on("devbox", cx);
        let over_run = (devbox.clone(), Some("p9".to_string()), None);
        assert_eq!(asked("factory-need-0", &broker, cx), over_run);
        // The run is elsewhere: that machine does not know the revision.
        on("laptop", cx);
        assert_eq!(asked("factory-need-0", &broker, cx), (devbox, None, None));
    }

    /// The threads the page lists, by session, in order.
    fn rows(view: &Entity<FleetView>, cx: &mut VisualTestContext) -> Vec<String> {
        view.read_with(cx, |v, cx| {
            let of = match &v.page {
                Page::Threads(of) => of.clone(),
                Page::Line(id) => ThreadsOf::Line(id.clone()),
                other => panic!("no threads on {other:?}"),
            };
            let (floor, _) = v.floor(cx);
            let rows = floor.threads_of(&of).into_iter();
            rows.map(|(_, t)| t.session.clone()).collect()
        })
    }

    #[gpui::test]
    fn the_switch_goes_between_specs_and_threads_and_is_remembered(cx: &mut TestAppContext) {
        let mut orchestrator = session("orch", "NAN-9");
        orchestrator.agent_purpose = Some(okena_core::harness::AgentPurpose::Orchestrator);
        let mut its = session("its", "NAN-8");
        its.started_by = Some("orch".into());
        let mut under = session("s4", "NAN-4");
        under.started_by = Some("its".into());
        let (view, _, cx) = factory(
            vec![
                on_change("s1", "add-erp-lab"),
                session("s2", "NAN-2"),
                orchestrator,
                its,
                under,
            ],
            cx,
        );
        erp_line(cx);
        // Work with no spec is on the factory too, on its line's card.
        assert!(cx.debug_bounds("factory-open-erp").is_some());
        assert!(cx.debug_bounds("factory-open-unsorted").is_some());
        assert!(cx.debug_bounds("factory-thread-s2").is_none());

        click("factory-show-threads", cx);
        // Not the one on the spec, nor the orchestrator; what that started is.
        assert_eq!(rows(&view, cx), ["its", "s4", "s2"]);
        assert!(cx.debug_bounds("factory-thread-s2").is_some());
        assert!(cx.debug_bounds("factory-open-erp").is_none());

        // The canvas and the way back: still the threads.
        click("factory-all-agents", cx);
        click("fleet-factory", cx);
        assert!(cx.debug_bounds("factory-threads").is_some());
        click("factory-show-specs", cx);
        assert!(cx.debug_bounds("factory-open-erp").is_some());
    }

    #[gpui::test]
    fn a_lines_card_opens_its_threads_and_esc_shows_all(cx: &mut TestAppContext) {
        let mut in_erp = session("s2", "NAN-2");
        in_erp.started_by = Some("s1".into());
        let (view, _, cx) = factory(
            vec![session("s1", "NAN-1"), in_erp, session("s3", "NAN-3")],
            cx,
        );
        erp_line(cx);
        cx.update(|_, cx| {
            let mut book = cx
                .global::<okena_views_sidebar::GlobalFactory>()
                .book()
                .unwrap()
                .clone();
            book.pins.insert("ticket:NAN-1".into(), "erp".into());
            super::lines::show_book(book, cx)
        });
        click("factory-threads-erp", cx);
        assert_eq!(rows(&view, cx), ["s1", "s2"]);
        click("factory-threads-of-unsorted", cx);
        assert_eq!(rows(&view, cx), ["s3"]);
        cx.simulate_keystrokes("escape");
        assert_eq!(rows(&view, cx).len(), 3);
        // The line's own page lists the same.
        view.update(cx, |v, cx| v.show(Page::Line(Some("erp".into())), cx));
        assert_eq!(rows(&view, cx), ["s1", "s2"]);
        click("factory-thread-s1", cx);
        cx.simulate_keystrokes("escape");
    }

    #[gpui::test]
    fn a_threads_row_opens_its_terminal_beside_the_list(cx: &mut TestAppContext) {
        let (view, _, cx) = factory(
            ["a", "b", "c"]
                .map(|id| here(session(id, &format!("NAN-{id}"))))
                .to_vec(),
            cx,
        );
        cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(900.0)));
        click("factory-show-threads", cx);
        click("factory-thread-remote:local-daemon:b", cx);
        assert_eq!(drawer(&view, cx), Some(here_id("b")));
        let typing = |cx: &mut VisualTestContext| {
            view.update_in(cx, |v, window, _| !v.focus_handle.is_focused(window))
        };
        assert!(typing(cx), "the terminal has the keyboard");
        // On to the next one: the list is still there.
        click("factory-thread-remote:local-daemon:c", cx);
        assert_eq!(drawer(&view, cx), Some(here_id("c")));

        // With the keyboard: from the one that was open, up, and Enter.
        view.update_in(cx, |v, window, cx| v.close_drawer(window, cx));
        cx.run_until_parked();
        assert!(!typing(cx));
        cx.simulate_keystrokes("up up up down enter");
        assert_eq!(drawer(&view, cx), Some(here_id("b")));
        assert!(typing(cx));

        // In full: its own column, and the way back.
        click("factory-thread-full-remote:local-daemon:a", cx);
        cx.update(|_, cx| {
            assert_eq!(harness_state::active_harness(WindowId::Main, cx), None);
            let back = harness_state::return_to(WindowId::Main, cx).unwrap();
            assert_eq!(back.project_id, here_id("a"));
        });
        assert_eq!(drawer(&view, cx), Some(here_id("b")), "not the row's click");
    }

    #[gpui::test]
    fn new_agent_is_the_apps_launcher_and_on_a_line_its_dialog(cx: &mut TestAppContext) {
        let repo = |id: &str, name: &str| -> ProjectData {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": name, "path": format!("/src/{name}"),
            }))
            .unwrap()
        };
        let mut there = repo("remote:dev:r2", "erp");
        there.connection_id = Some("dev".into());
        let (_, broker, cx) = factory(vec![repo("r1", "okena"), there], cx);
        click("factory-show-threads", cx);
        click("factory-new-agent", cx);
        let asked = |cx: &mut VisualTestContext| {
            let mut asked = broker.update(cx, |b, _| b.drain_overlay_requests());
            assert_eq!(asked.len(), 1);
            asked.pop().unwrap()
        };
        assert!(matches!(asked(cx), OverlayRequest::AgentLauncher));

        click("factory-show-specs", cx);
        let with_rules = |repos: &[&str], cx: &mut VisualTestContext| {
            let mut book = okena_core::lines::LineBook::default();
            let mut line = okena_core::lines::Line {
                id: "erp".into(),
                title: "ERP".into(),
                ..Default::default()
            };
            line.rules.repos = repos.iter().map(|r| r.to_string()).collect();
            book.lines.push(line);
            cx.update(|_, cx| super::lines::show_book(book, cx));
            click("factory-open-erp", cx);
            click("factory-new-agent", cx);
            click("factory-crumb", cx);
            match asked(cx) {
                OverlayRequest::NewAgentDialog(p) => (p.connection_id, p.project_ids),
                other => panic!("{other:?}"),
            }
        };
        let picked = |machine: &str, id: &str| (Some(machine.to_string()), vec![id.to_string()]);
        assert_eq!(with_rules(&["Okena"], cx), picked("local-daemon", "r1"));
        assert_eq!(with_rules(&["ERP"], cx), picked("dev", "r2"));
        assert_eq!(with_rules(&["okena", "erp"], cx), (None, vec![]));
        assert_eq!(with_rules(&[], cx), (None, vec![]));
    }

    /// A daemon that answers one action with the session `new`; joined, the
    /// action it was sent.
    fn daemon() -> (u16, std::thread::JoinHandle<serde_json::Value>) {
        use std::io::{BufRead as _, Read as _, Write as _};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = std::thread::spawn(move || {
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
            let reply = r#"{"project_id":"new"}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
            serde_json::from_slice(&body).unwrap()
        });
        (port, served)
    }

    #[gpui::test]
    fn a_new_agent_on_a_spec_starts_beside_its_builder_and_opens(cx: &mut TestAppContext) {
        let (view, broker, cx) = factory(
            vec![
                here(on_change("shape", "add-erp-lab")),
                here(on_change("lead", "add-erp-lab")),
            ],
            cx,
        );
        cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(900.0)));
        let run: ProjectRun = serde_json::from_value(serde_json::json!({
            "id": "run1", "created_at": 0, "lead": "lead",
            "spec": { "provider": "linear", "group_id": "p9", "group_name": "Lab",
                      "change": "add-erp-lab" },
        }))
        .unwrap();
        let (port, served) = daemon();
        view.update(cx, |view, cx| {
            // Its reads must not take the one answer there is.
            view.reading = true;
            view.client = RemoteActionClient::new(config(port), "t".into());
            view.fetched.runs = vec![(LOCAL_DAEMON_CONNECTION_ID.into(), run)];
            cx.notify();
        });
        erp_line(cx);
        click("factory-open-erp", cx);
        click("factory-new-agent-change:add-erp-lab", cx);
        let sent = served.join().unwrap();
        assert_eq!(sent["action"], "agent_start_in_group");
        assert_eq!(sent["project_id"], "lead", "as its daemon knows it");
        assert!(sent["goal"].as_str().unwrap().contains("add-erp-lab"));
        view.read_with(cx, |v, _| {
            assert_eq!(v.awaited, Some(here_id("new")));
            assert_eq!(v.starting, None);
        });
        assert_eq!(drawer(&view, cx), None, "not here yet");

        // The mirror gets it: its terminal opens.
        view.update(cx, |v, cx| {
            v.workspace.update(cx, |ws, cx| {
                let mut data = ws.data().clone();
                data.projects.push(here(on_change("new", "add-erp-lab")));
                *ws = Workspace::new(data);
                cx.notify();
            })
        });
        cx.executor().advance_clock(super::POLL);
        cx.run_until_parked();
        assert_eq!(drawer(&view, cx), Some(here_id("new")));
        assert!(
            broker
                .update(cx, |b, _| b.drain_overlay_requests())
                .is_empty()
        );
    }

    #[gpui::test]
    fn a_new_agent_on_a_spec_nobody_is_on_is_the_dialog(cx: &mut TestAppContext) {
        let (_, broker, cx) = factory(vec![], cx);
        erp_line(cx);
        proposed(LOCAL_DAEMON_CONNECTION_ID, cx);
        click("factory-open-erp", cx);
        click("factory-new-agent-change:add-erp-lab", cx);
        match &broker.update(cx, |b, _| b.drain_overlay_requests())[..] {
            [OverlayRequest::NewAgentDialog(p)] => assert!(p.goal.contains("`add-erp-lab`")),
            other => panic!("unexpected requests: {other:?}"),
        }
    }

    #[gpui::test]
    fn a_thread_offers_the_lines_and_a_line_its_form(cx: &mut TestAppContext) {
        let (view, _, cx) = factory(vec![session("s2", "NAN-2")], cx);
        // No lines yet: the thread is there, and a line can be made.
        click("factory-show-threads", cx);
        assert!(cx.debug_bounds("factory-thread-s2").is_some());
        assert!(cx.debug_bounds("factory-place-s2").is_none());
        click("factory-show-specs", cx);
        click("factory-first-line", cx);
        view.update(cx, |v, _| assert!(v.form.as_ref().unwrap().id.is_none()));
        cx.simulate_keystrokes("escape");
        view.update_in(cx, |v, window, _| {
            assert!(v.form.is_none());
            assert!(v.focus_handle.is_focused(window));
        });

        erp_line(cx);
        click("factory-show-threads", cx);
        click("factory-place-s2", cx);
        assert!(cx.debug_bounds("factory-place-on-erp").is_some());
        assert_eq!(drawer(&view, cx), None, "not the row's click");

        click("factory-show-specs", cx);
        click("factory-open-erp", cx);
        click("factory-edit-rules", cx);
        view.update(cx, |v, cx| {
            let form = v.form.as_ref().unwrap();
            assert_eq!(form.id.as_deref(), Some("erp"));
            assert_eq!(form.changes.read(cx).value(), "erp");
        });

        // Saving a form without a name keeps it open and sends nothing.
        view.update(cx, |v, cx| {
            let name = v.form.as_ref().unwrap().title.clone();
            name.update(cx, |f, cx| f.set_value("  ", cx));
            v.save_form(cx);
            assert!(v.form.is_some() && !v.saving);
        });

        // The line goes away while its page shows: back on the factory.
        cx.update(|_, cx| super::lines::show_book(Default::default(), cx));
        cx.run_until_parked();
        view.update(cx, |v, _| assert_eq!(v.page, Page::Factory));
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
