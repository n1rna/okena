//! The Fleet harness view: every piece of work in the active space as a
//! topic card with its agents, in lanes by how much it wants you, beside a
//! rail of what needs you. See `docs/reference/fleet.md`.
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
use okena_core::fleet::{FleetGraph, LaneBy, TopicKey};
use okena_core::project_run::ProjectRun;
use okena_core::tasks::Task;
use okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
use okena_transport::remote_action::RemoteActionClient;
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
    lanes: LaneBy,
    /// The pan and zoom. `None` until fitted.
    view: Option<View>,
    /// Where the canvas is on screen, captured as it paints.
    bounds: Rc<RefCell<Bounds<Pixels>>>,
    drag: Drag,
    /// Cards placed by hand while the view is open; **Auto layout** clears it.
    placed: HashMap<TopicKey, (f32, f32)>,
}

impl FleetView {
    pub fn new(
        client: RemoteActionClient,
        workspace: Entity<Workspace>,
        focus_manager: Entity<FocusManager>,
        request_broker: Entity<RequestBroker>,
        window_id: WindowId,
        terminals: okena_terminal::TerminalsRegistry,
        cx: &mut Context<Self>,
    ) -> Self {
        // The sessions are the mirror's: draw again whenever it changes.
        cx.observe(&workspace, |_, _, cx| cx.notify()).detach();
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
            lanes: LaneBy::Heat,
            view: None,
            bounds: Rc::new(RefCell::new(Bounds::default())),
            drag: Drag::None,
            placed: HashMap::new(),
        }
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
        let on_screen = self.drawn_at.is_some_and(|at| at.elapsed() < OFF_SCREEN_AFTER);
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

        cx.spawn(async move |this, cx| {
            let (runs, tasks) = crate::blocking::unblock(move || {
                let mut runs = Vec::new();
                for (machine, client) in machines {
                    // A machine without project runs, or not answering, has
                    // none to show; the sessions still come from the mirror.
                    match client
                        .post_action(ActionRequest::ProjectRunStatus { group_id: None })
                        .and_then(|v| {
                            serde_json::from_value::<Vec<ProjectRun>>(v.unwrap_or_default()["runs"].clone())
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
                            .post_action(ActionRequest::TaskGetMany { provider, task_external_ids })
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
                (runs, tasks)
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.reading = false;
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
                });
            });
        })
        .detach();
    }

    // ─── Model ──────────────────────────────────────────────────────────────

    /// The graph, the topics' extras, and where each card is.
    fn model(&self, cx: &App) -> (FleetGraph, collect::Collected, HashMap<TopicKey, (f32, f32)>) {
        let collected = collect::collect(self.workspace.read(cx), &self.terminals, &self.fetched);
        let graph = okena_core::fleet::assemble(&collected.input);
        let mut at = okena_core::fleet::layout(&graph, self.lanes);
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
        self.view = Some(canvas_kit::scrolled(view, event, self.local(event.position)));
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

    fn set_lanes(&mut self, lanes: LaneBy, cx: &mut Context<Self>) {
        if self.lanes != lanes {
            self.lanes = lanes;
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

    /// Focus a session's terminal, leaving the fleet.
    fn open_session(&self, project_id: &str, cx: &mut Context<Self>) {
        crate::views::components::project_nav::focus_project(
            &self.workspace,
            &self.focus_manager,
            self.window_id,
            project_id,
            cx,
        );
    }

    /// Open the agent studio on a session; on its change's driver with
    /// `for_change`.
    fn open_studio(&self, project_id: &str, for_change: bool, cx: &mut Context<Self>) {
        let project_id = project_id.to_string();
        self.request_broker.update(cx, |broker, cx| {
            broker.push_overlay_request(OverlayRequest::AgentStudio { project_id, for_change }, cx);
        });
    }

    /// Open what a topic is about: a project's studio, a change's studio, the
    /// agent studio of a ticket's agent, a repository's main checkout.
    fn open_topic(&self, key: &TopicKey, cx: &mut Context<Self>) {
        let (graph, collected, _) = self.model(cx);
        let Some(topic) = graph.topics.iter().find(|t| &t.key == key) else {
            return;
        };
        let first = topic.rows.first().map(|r| r.session_id.clone());
        match key {
            TopicKey::Project { provider, group } => {
                let machine = collected.run_machines.get(group).cloned();
                let centre = okena_core::project_studio::StudioCentre {
                    provider: provider.clone(),
                    group_id: group.clone(),
                    title: topic.title.clone(),
                    url: None,
                };
                let connection_id = machine.filter(|m| m != LOCAL_DAEMON_CONNECTION_ID);
                self.request_broker.update(cx, |broker, cx| {
                    broker.push_overlay_request(
                        OverlayRequest::ProjectStudio { connection_id, centre },
                        cx,
                    );
                });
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
    const TOP: f32 = 52.0;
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
    use okena_core::project_run::ProjectRun;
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
    ) -> (Entity<FleetView>, Entity<RequestBroker>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            let theme = cx.new(|_| AppTheme::new(ThemeMode::Dark, true));
            cx.set_global(GlobalTheme(theme));
            cx.set_global(okena_ui::theme::GlobalThemeProvider(crate::theme::theme));
            let settings = cx.new(|_| SettingsState::new(Default::default()));
            cx.set_global(GlobalSettings(settings));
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
        let (view, _, cx) = fleet(vec![session("s1", "NAN-1"), child, session("s3", "NAN-3")], cx);
        view.update(cx, |view, cx| {
            assert!(view.drawn_at.is_some(), "drawn, so it reads while on screen");
            let (graph, _, at) = view.model(cx);
            let topics: Vec<_> = graph.topics.iter().map(|t| (t.title.as_str(), t.rows.len())).collect();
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
            view.open_topic(&TopicKey::Project { provider: "linear".into(), group: "p9".into() }, cx);
            view.open_topic(&TopicKey::Ticket { key: "NAN-2".into() }, cx);
        });
        let requests = broker.update(cx, |b, _| b.drain_overlay_requests());
        match &requests[..] {
            [
                OverlayRequest::ProjectStudio { connection_id, centre },
                OverlayRequest::AgentStudio { project_id, for_change: false },
            ] => {
                assert_eq!(connection_id.as_deref(), Some("devbox"));
                assert_eq!(centre.group_id, "p9");
                assert_eq!(centre.title, "Fleet");
                assert_eq!(project_id, "s2");
            }
            other => panic!("unexpected requests: {other:?}"),
        }
    }
}
