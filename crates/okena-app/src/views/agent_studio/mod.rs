//! The agent studio: one agent session on a canvas with everything related to
//! it — the agents around it, its project, worktrees, task, spec change and
//! wireframes, PRs with CI and the loop, tests, test environments, resources,
//! and what needs you — as cards joined by edges. Every card acts on a click.
//!
//! The graph is `okena_core::agent_studio::assemble` over the workspace
//! mirror (`collect.rs`) and one daemon read, `AgentStudio`, for what only the
//! daemon's disk has: the change's files and its wireframes. Both through the
//! session's own client, so a devbox session's studio reads the devbox. Read
//! again every few seconds while open, like the projects canvas.
//!
//! Centred on a Linear project instead (`OverlayRequest::ProjectStudio`), it
//! is the project studio: the project's run in the middle, each ticket with
//! its agent and PR, and QA, from `okena_core::project_studio` over the run
//! the machine reports (`ProjectRunStatus`) — or, with no run, the project's
//! tickets (`TaskGroupDetail`). Its controls steer the run
//! (`ProjectRunControl`). It opens on the spec page (`spec_page`), the same
//! work as one tree; the canvas is behind its **Map** button.
//!
//! Hosted by the window over its main area (`OverlayRequest::AgentStudio`);
//! it says when it wants to close with [`AgentStudioEvent::Close`].
//! See `docs/reference/agent-studio.md`.

mod board;
mod collect;
pub(crate) use collect::{wireframe_detection, wireframe_records};
mod render;
mod revision_page;
mod spec_page;

use crate::views::agent_session::InfoPanelContext;
use crate::views::canvas_kit::{Drag, DragEnd, View};
use gpui::*;
use okena_core::agent_studio::{NodeKind, StudioAction, StudioFacts, StudioGraph};
use okena_core::api::ActionRequest;
use okena_core::project_run::{ProjectRun, RunControl, RunTicket};
use okena_core::project_studio::{ProjectStudioInput, StudioCentre};
use okena_core::tasks::Task;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often the studio reads the daemon again while open.
const POLL: Duration = Duration::from_secs(3);
/// How long ticket states are trusted: a provider is asked no harder than the
/// panel asks it.
const TICKETS_STALE_AFTER: Duration = crate::views::known_tasks::STATE_STALE_AFTER;
/// The provider `/build` files a change's tickets in.
const TICKET_PROVIDER: &str = "linear";

pub enum AgentStudioEvent {
    /// The person closed the studio: the window focuses the session it was
    /// centred on.
    Close,
    /// A card focused a session or project itself; close without moving the
    /// focus again.
    Left,
    /// The person turned the empty-state cards on or off: the window keeps
    /// it for the next studio it opens.
    ShowEmpty(bool),
}

impl EventEmitter<AgentStudioEvent> for AgentStudio {}

/// A wireframe's image as last read, keyed on what the daemon said of the
/// file so a changed design is read again.
struct WireframeImage {
    size: u64,
    modified_ms: u64,
    image: Option<Arc<Image>>,
    failed: bool,
}

/// What the studio is centred on.
#[derive(Clone, Debug, PartialEq)]
enum Centre {
    /// An agent session (client project id).
    Session(String),
    /// A Linear project and its run.
    Project(StudioCentre),
}

/// What a studio shows.
#[derive(Clone, Debug, Default, PartialEq)]
enum StudioPage {
    /// The studio's own page: a project's is the spec as one page
    /// (`spec_page`), a session's its board or canvas.
    #[default]
    Spec,
    /// A project's canvas of cards.
    Map,
    /// One revision of the spec, by id (`revision_page`). Any studio can show
    /// one: a spec with no project has only its session's.
    Revision(String),
}

/// A project studio's reading of its run.
#[derive(Default)]
struct RunRead {
    run: Option<ProjectRun>,
    /// The project's tickets when there is no run.
    tickets: Vec<RunTicket>,
    /// Whether the machine answered at all.
    loaded: bool,
}

pub struct AgentStudio {
    ctx: InfoPanelContext,
    /// The session in the middle (client project id); empty while the
    /// studio is on a project.
    project_id: String,
    /// The project in the middle, when it is on one.
    project: Option<StudioCentre>,
    run: RunRead,
    /// What the studio was centred on before, for Back.
    history: Vec<Centre>,
    facts: Option<StudioFacts>,
    reading: bool,
    /// Why the last read failed, shown quietly on the toolbar.
    error: Option<String>,
    /// The tickets of the session and its change, by display key.
    tickets: HashMap<String, Task>,
    tickets_at: Option<Instant>,
    images: HashMap<String, WireframeImage>,
    images_loading: HashSet<String>,
    view: Option<View>,
    /// Where the canvas is on screen, captured as it paints.
    bounds: Rc<RefCell<Bounds<Pixels>>>,
    drag: Drag<String>,
    /// Cards moved by hand, by node id. Forgotten when the studio moves to
    /// another session, or on Auto layout.
    placed: HashMap<String, (f32, f32)>,
    hidden: Vec<NodeKind>,
    /// Whether kinds with nothing in them get a card saying what would
    /// appear. Off by default: the legend greys them out instead.
    show_empty: bool,
    /// Cards showing their folded list, by id: "Earlier PRs" opened.
    open: Vec<String>,
    /// The wireframe shown large, by image key
    /// (`agent_studio::wireframe_image_key`).
    lightbox: Option<String>,
    /// While a call to the machine is under way.
    sending: bool,
    focus_handle: FocusHandle,
    /// The live terminal of the session last clicked, beside the canvas.
    drawer: Option<Entity<crate::views::terminal_drawer::TerminalDrawer>>,
    _drawer_events: Option<Subscription>,
    drawer_width: f32,
    /// While the drawer's edge is being dragged.
    drawer_resizing: bool,
    /// Board or Map, picked by hand; `None` lets the session decide: the
    /// board for one driving several tickets or agents.
    board_choice: Option<bool>,
    /// The board's Done section, opened.
    done_open: bool,
    /// What the studio shows.
    page: StudioPage,
    /// The project studio's spec: what was read of it, and the page's state.
    spec: spec_page::SpecState,
}

/// The project of the run that builds the change `centre` is about, the one
/// a project's page would show.
fn project_building(mut runs: Vec<ProjectRun>, centre: &StudioCentre) -> Option<StudioCentre> {
    let change = centre.change.as_deref()?;
    runs.retain(|r| r.change() == Some(change) && !r.spec.group_id.is_empty());
    let spec = okena_core::project_run::shown(runs)?.spec;
    Some(StudioCentre {
        provider: spec.provider,
        group_id: spec.group_id,
        title: if spec.group_name.is_empty() {
            centre.title.clone()
        } else {
            spec.group_name
        },
        url: spec.group_url,
        change: Some(change.to_string()),
    })
}

impl AgentStudio {
    pub fn new(
        project_id: String,
        ctx: InfoPanelContext,
        show_empty: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&ctx.workspace, |this: &mut Self, _, cx| {
            // A wireframe registered or revised brings new screens to read.
            this.load_images(cx);
            cx.notify();
        })
        .detach();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            loop {
                smol::Timer::after(POLL).await;
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break; // The studio was closed.
                }
            }
        })
        .detach();
        let mut studio = Self {
            ctx,
            project_id,
            project: None,
            run: RunRead::default(),
            history: Vec::new(),
            facts: None,
            reading: false,
            error: None,
            tickets: HashMap::new(),
            tickets_at: None,
            images: HashMap::new(),
            images_loading: HashSet::new(),
            view: None,
            bounds: Rc::new(RefCell::new(Bounds::default())),
            drag: Drag::None,
            placed: HashMap::new(),
            hidden: Vec::new(),
            show_empty,
            open: Vec::new(),
            lightbox: None,
            sending: false,
            focus_handle: cx.focus_handle(),
            drawer: None,
            _drawer_events: None,
            drawer_width: crate::views::terminal_drawer::DEFAULT_WIDTH,
            drawer_resizing: false,
            board_choice: None,
            done_open: false,
            page: StudioPage::default(),
            spec: spec_page::SpecState::default(),
        };
        studio.refresh(cx);
        studio
    }

    /// The project studio on `centre`.
    pub fn for_project(
        centre: StudioCentre,
        ctx: InfoPanelContext,
        show_empty: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut studio = Self::new(String::new(), ctx, show_empty, cx);
        studio.project = Some(centre);
        studio.reset(cx);
        studio
    }

    /// A studio opened on the page of revision `id`: over `project`'s, else
    /// over `session`'s, else on its own, where Back closes it.
    pub fn for_revision(
        id: String,
        project: Option<StudioCentre>,
        session: Option<String>,
        ctx: InfoPanelContext,
        show_empty: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut studio = match project {
            Some(centre) => Self::for_project(centre, ctx, show_empty, cx),
            None => Self::new(session.unwrap_or_default(), ctx, show_empty, cx),
        };
        studio.page = StudioPage::Revision(id);
        studio
    }

    /// Whether the studio is about nothing but the revision it shows.
    fn on_its_own(&self) -> bool {
        self.project.is_none() && self.project_id.is_empty()
    }

    /// Back from a revision's page to what the studio is about.
    fn leave_revision(&mut self, cx: &mut Context<Self>) {
        if self.on_its_own() {
            cx.emit(AgentStudioEvent::Close);
        } else {
            self.show_page(StudioPage::Spec, cx);
        }
    }

    fn centre(&self) -> Centre {
        match &self.project {
            Some(p) => Centre::Project(p.clone()),
            None => Centre::Session(self.project_id.clone()),
        }
    }

    fn set_centre(&mut self, centre: Centre) {
        match centre {
            Centre::Session(id) => {
                self.project_id = id;
                self.project = None;
            }
            Centre::Project(p) => {
                self.project_id = String::new();
                self.project = Some(p);
            }
        }
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    /// What the window keeps this studio's hidden worktrees under: the
    /// session's id, or the project's provider and group.
    fn centre_key(&self) -> String {
        match &self.project {
            Some(p) => match &p.change {
                Some(change) => format!("change:{change}"),
                None => format!("project:{}:{}", p.provider, p.group_id),
            },
            None => self.project_id.clone(),
        }
    }

    fn hidden_worktrees(&self, cx: &App) -> Vec<String> {
        self.ctx
            .workspace
            .read(cx)
            .studio_hidden_worktrees(self.ctx.window_id, &self.centre_key())
    }

    /// Hide or show again worktrees on this studio's worktrees card; the
    /// window remembers it in its layout.
    fn set_worktrees_hidden(&mut self, ids: Vec<String>, hide: bool, cx: &mut Context<Self>) {
        let (window_id, centre) = (self.ctx.window_id, self.centre_key());
        self.ctx.workspace.update(cx, |ws, cx| {
            ws.set_studio_worktrees_hidden(window_id, &centre, &ids, hide, cx)
        });
        cx.notify();
    }

    /// The machine the studio reads from.
    pub fn connection_id(&self) -> &str {
        self.ctx.client.connection_id()
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    /// Centre on `project_id`, the way a spec's studio picks its session.
    pub fn for_change(project_id: &str, ctx: &InfoPanelContext, cx: &App) -> String {
        collect::change_owner(ctx.workspace.read(cx), project_id)
    }

    fn daemon_id(&self, client_id: &str) -> String {
        okena_transport::client::strip_prefix(client_id, self.ctx.client.connection_id())
    }

    /// Follow the sidebar: centre on the session the person selected, keeping
    /// the way back.
    pub fn follow(&mut self, project_id: String, cx: &mut Context<Self>) {
        self.center_on(project_id, cx);
    }

    /// Point the studio at another session, keeping the way back.
    /// Show `project_id`'s terminal in the drawer. False when it has none
    /// to show (no terminal, or its machine is not connected).
    fn open_drawer(
        &mut self,
        project_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::views::terminal_drawer::{TerminalDrawer, TerminalDrawerEvent};
        if let Some(drawer) = &self.drawer
            && drawer.read(cx).project_id() == project_id
        {
            let drawer = drawer.clone();
            drawer.update(cx, |d, cx| d.focus(window, cx));
            return true;
        }
        let offer_studio = project_id != self.project_id;
        let Some(drawer) = TerminalDrawer::open(project_id, &self.ctx, offer_studio, window, cx)
        else {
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
                    this.act(StudioAction::FocusProject(id), window, cx);
                }
                TerminalDrawerEvent::OpenStudio(id) => {
                    let id = id.clone();
                    this.center_on(id, cx);
                }
            },
        ));
        self.drawer = Some(drawer);
        cx.notify();
        true
    }

    fn close_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drawer = None;
        self._drawer_events = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn center_on(&mut self, project_id: String, cx: &mut Context<Self>) {
        if self.project.is_none() && project_id == self.project_id {
            if matches!(self.page, StudioPage::Revision(_)) {
                self.show_page(StudioPage::Spec, cx);
            }
            return;
        }
        if !self.on_its_own() {
            self.history.push(self.centre());
        }
        self.set_centre(Centre::Session(project_id));
        self.reset(cx);
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(previous) = self.history.pop() {
            self.set_centre(previous);
            self.reset(cx);
        }
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.run = RunRead::default();
        self.facts = None;
        self.error = None;
        self.tickets_at = None;
        self.placed.clear();
        self.open.clear();
        self.view = None;
        self.lightbox = None;
        self.page = StudioPage::default();
        self.spec = spec_page::SpecState::default();
        self.refresh(cx);
        cx.notify();
    }

    // ─── Reading ────────────────────────────────────────────────────────────

    /// Read the change, its wireframes and (when stale) the tickets.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.project.as_ref().is_some_and(|c| !c.has_project()) {
            self.refresh_spec(None, cx);
            self.find_project(cx);
            return;
        }
        if self.reading {
            return;
        }
        if let Some(centre) = self.project.clone() {
            self.refresh_run(centre, cx);
            return;
        }
        if self.project_id.is_empty() {
            return;
        }
        self.reading = true;
        let client = self.ctx.client.clone();
        let project_id = self.project_id.clone();
        let daemon_id = self.daemon_id(&project_id);
        let tickets_due = self
            .tickets_at
            .is_none_or(|at| at.elapsed() >= TICKETS_STALE_AFTER);
        // The session's own tickets, by provider.
        let mut own: HashMap<String, Vec<String>> = HashMap::new();
        if let Some(p) = self.ctx.workspace.read(cx).project(&project_id) {
            for t in p.linked_tasks() {
                own.entry(t.id.provider.clone())
                    .or_default()
                    .push(t.id.external_id.clone());
            }
        }
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                let facts = client
                    .post_action(ActionRequest::AgentStudio {
                        project_id: daemon_id,
                    })
                    .and_then(|v| v.ok_or_else(|| "no studio came back".to_string()))
                    .and_then(|v| {
                        serde_json::from_value::<StudioFacts>(v)
                            .map_err(|e| format!("unexpected studio: {e}"))
                    });
                let mut tickets: Option<Vec<Task>> = None;
                if tickets_due {
                    let mut asks = own;
                    if let Ok(f) = &facts {
                        asks.entry(TICKET_PROVIDER.to_string())
                            .or_default()
                            .extend(f.spec.ticket_keys());
                    }
                    let mut found = Vec::new();
                    for (provider, mut ids) in asks {
                        ids.sort();
                        ids.dedup();
                        if ids.is_empty() {
                            continue;
                        }
                        // A provider that is not connected leaves the tickets
                        // without a state; not worth more than the log.
                        match client
                            .post_action(ActionRequest::TaskGetMany {
                                provider,
                                task_external_ids: ids,
                            })
                            .and_then(|v| v.ok_or_else(|| "no tasks came back".to_string()))
                            .and_then(|v| {
                                serde_json::from_value::<Vec<Task>>(v["tasks"].clone())
                                    .map_err(|e| format!("unexpected tasks: {e}"))
                            }) {
                            Ok(tasks) => found.extend(tasks),
                            Err(e) => log::debug!("[studio] tickets could not be read: {e}"),
                        }
                    }
                    tickets = Some(found);
                }
                (facts, tickets)
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.reading = false;
                    // Answers for a session the studio has moved off are dropped.
                    if this.project_id != project_id {
                        return;
                    }
                    let (facts, tickets) = result;
                    match facts {
                        Ok(facts) => {
                            this.error = None;
                            if this.facts.as_ref() != Some(&facts) {
                                this.facts = Some(facts);
                                cx.notify();
                            }
                        }
                        Err(e) => {
                            log::debug!("[studio] could not read the studio: {e}");
                            this.error = Some(if e.contains("unknown variant") {
                                "This machine's okena predates the studio: no change files or wireframes".to_string()
                            } else {
                                e
                            });
                            cx.notify();
                        }
                    }
                    if let Some(tasks) = tickets {
                        this.tickets_at = Some(Instant::now());
                        crate::views::known_tasks::remember(&tasks, cx);
                        this.tickets = tasks
                            .into_iter()
                            .map(|t| (t.display_key.clone(), t))
                            .collect();
                        cx.notify();
                    }
                    this.load_images(cx);
                });
            });
        })
        .detach();
    }

    /// The project a run builds the change in: the page is about that one
    /// once it is known. Until there is a run, the change is all there is.
    fn find_project(&mut self, cx: &mut Context<Self>) {
        let Some(centre) = self.project.clone().filter(|_| !self.reading) else {
            return;
        };
        self.reading = true;
        let client = self.ctx.client.clone();
        cx.spawn(async move |this, cx| {
            let runs = crate::blocking::unblock(move || {
                client.post_action(ActionRequest::ProjectRunStatus { group_id: None })
            })
            .await
            .and_then(|v| {
                serde_json::from_value::<Vec<ProjectRun>>(v.unwrap_or_default()["runs"].clone())
                    .map_err(|e| format!("unexpected runs: {e}"))
            });
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.reading = false;
                    if this.project.as_ref() != Some(&centre) {
                        return;
                    }
                    let runs = runs.unwrap_or_else(|e| {
                        log::debug!("[studio] could not read the runs: {e}");
                        Vec::new()
                    });
                    match project_building(runs, &centre) {
                        Some(project) => {
                            this.project = Some(project);
                            this.refresh(cx);
                        }
                        None => this.run.loaded = true,
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// Read the project's run, or with none its tickets.
    fn refresh_run(&mut self, centre: StudioCentre, cx: &mut Context<Self>) {
        self.reading = true;
        let client = self.ctx.client.clone();
        let tickets_due = self
            .tickets_at
            .is_none_or(|at| at.elapsed() >= TICKETS_STALE_AFTER);
        let want = centre.clone();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                let runs = client
                    .post_action(ActionRequest::ProjectRunStatus {
                        group_id: Some(want.group_id.clone()),
                    })
                    .and_then(|v| {
                        serde_json::from_value::<Vec<ProjectRun>>(
                            v.unwrap_or_default()["runs"].clone(),
                        )
                        .map_err(|e| format!("unexpected runs: {e}"))
                    });
                let run = match runs {
                    Ok(runs) => Ok(okena_core::project_run::shown(runs)),
                    Err(e) => Err(e),
                };
                // With no run, the project's tickets as the tracker has them;
                // with one that names no spec, what the project says of it.
                let tickets = match &run {
                    Ok(run) if tickets_due && run.as_ref().is_none_or(|r| r.change().is_none()) => {
                        client
                            .post_action(ActionRequest::TaskGroupDetail {
                                provider: want.provider.clone(),
                                axis: okena_core::tasks::GroupAxis::Project,
                                group_id: want.group_id.clone(),
                            })
                            .and_then(|v| v.ok_or_else(|| "no project came back".to_string()))
                            .and_then(|v| {
                                serde_json::from_value::<okena_core::tasks::TaskGroupDetail>(v)
                                    .map_err(|e| format!("unexpected project: {e}"))
                            })
                            .map(Some)
                    }
                    _ => Ok(None),
                };
                (run, tickets)
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.reading = false;
                    if this.project.as_ref() != Some(&centre) {
                        return;
                    }
                    let (run, tickets) = result;
                    match run {
                        Ok(run) => {
                            this.error = None;
                            this.run.loaded = true;
                            if this.run.run != run {
                                this.run.run = run;
                                cx.notify();
                            }
                        }
                        Err(e) => {
                            this.error =
                                Some(if crate::views::agent_session::is_older_daemon(&e) {
                                    "This machine's okena is too old for builds".to_string()
                                } else {
                                    e
                                });
                            cx.notify();
                        }
                    }
                    let detail = match tickets {
                        Ok(detail) => detail,
                        Err(e) => {
                            log::debug!("[studio] the project could not be read: {e}");
                            None
                        }
                    };
                    if let Some(detail) = &detail {
                        this.tickets_at = Some(Instant::now());
                        this.run.tickets = collect::plain_tickets(&detail.tasks);
                        cx.notify();
                    }
                    this.refresh_spec(detail.as_ref(), cx);
                });
            });
        })
        .detach();
    }

    /// The project studio's input, as it stands.
    fn project_input(&self, cx: &App) -> Option<ProjectStudioInput> {
        let centre = self.project.as_ref()?;
        let mut input = collect::collect_project(
            self.ctx.workspace.read(cx),
            &self.ctx.terminals,
            self.ctx.client.connection_id(),
            centre,
            self.run.run.as_ref(),
            &self.run.tickets,
            cx,
        );
        input.hidden_worktrees = self.hidden_worktrees(cx);
        Some(input)
    }

    /// The session's wireframes, its change's `design/` screens no record
    /// covers as a draft.
    fn wireframe_records(&self, cx: &App) -> Vec<okena_core::wireframe::WireframeRecord> {
        let ws = self.ctx.workspace.read(cx);
        let records = collect::wireframe_records(ws, &self.project_id);
        let Some(facts) = &self.facts else {
            return records;
        };
        let change = facts.spec.link.as_ref().and_then(|l| l.change.as_deref());
        okena_core::wireframe::with_discovered(
            &records,
            &facts.wireframes,
            facts.design_root.as_deref(),
            change,
        )
    }

    /// Wireframe `id` and the daemon id of the session keeping it. In a
    /// project studio the id names its session (`project_studio::wireframe_ref`).
    fn find_wireframe(
        &self,
        id: &str,
        cx: &App,
    ) -> Option<(String, okena_core::wireframe::WireframeRecord)> {
        if self.project.is_some() {
            let (owner, record_id) = okena_core::project_studio::split_wireframe_ref(id)?;
            let record = collect::wireframe_records(self.ctx.workspace.read(cx), owner)
                .into_iter()
                .find(|r| r.id == record_id)?;
            return Some((self.daemon_id(owner), record));
        }
        let record = self
            .wireframe_records(cx)
            .into_iter()
            .find(|r| r.id == id)?;
        Some((self.daemon_id(&self.project_id), record))
    }

    /// Read every wireframe image not read yet, or changed since.
    fn load_images(&mut self, cx: &mut Context<Self>) {
        if self.project.is_some() {
            return;
        }
        for r in self.wireframe_records(cx) {
            for w in &r.screens {
                let Some(file) = w.image.as_deref() else {
                    continue;
                };
                let Some((root, png)) = crate::views::wireframes::locate(r.root.as_deref(), file)
                else {
                    continue;
                };
                let key = okena_core::agent_studio::wireframe_image_key(&r.id, &w.name);
                // A registered screen has no size of its own: its record's
                // last update stands for it.
                let (size, modified_ms) = if w.size == 0 && w.modified_ms == 0 {
                    (u64::from(r.revision), r.updated_at)
                } else {
                    (w.size, w.modified_ms)
                };
                let current = self
                    .images
                    .get(&key)
                    .is_some_and(|i| i.size == size && i.modified_ms == modified_ms);
                if current || self.images_loading.contains(&key) {
                    continue;
                }
                self.images_loading.insert(key.clone());
                self.load_image(key, root, png, size, modified_ms, cx);
            }
        }
    }

    fn load_image(
        &mut self,
        screen: String,
        root: String,
        png: String,
        size: u64,
        modified_ms: u64,
        cx: &mut Context<Self>,
    ) {
        let client = self.ctx.client.clone();
        cx.spawn(async move |this, cx| {
            let bytes = crate::blocking::unblock(move || {
                use base64::Engine as _;
                let v = client
                    .post_action(ActionRequest::ReadPathFileBytes {
                        root,
                        relative_path: png,
                    })?
                    .ok_or_else(|| "no image came back".to_string())?;
                let encoded = v
                    .get("content_b64")
                    .and_then(|c| c.as_str())
                    .ok_or_else(|| "no image content".to_string())?;
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|e| e.to_string())
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.images_loading.remove(&screen);
                    let (image, failed) = match bytes {
                        Ok(bytes) => (
                            Some(Arc::new(Image::from_bytes(ImageFormat::Png, bytes))),
                            false,
                        ),
                        Err(e) => {
                            log::debug!("[studio] wireframe {screen} could not be read: {e}");
                            (None, true)
                        }
                    };
                    this.images.insert(
                        screen,
                        WireframeImage {
                            size,
                            modified_ms,
                            image,
                            failed,
                        },
                    );
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// The graph as it is now, with the filters applied.
    fn graph(&self, cx: &App) -> Option<StudioGraph> {
        self.graphs(cx).map(|(_, shown)| shown)
    }

    /// The session's input and its board, while the board is the view: a
    /// session studio (not a project's), on the board by choice or because
    /// the session drives several tickets.
    fn board(
        &self,
        cx: &App,
    ) -> Option<(
        okena_core::agent_studio::StudioInput,
        okena_core::studio_board::Board,
    )> {
        if self.project.is_some() {
            return None;
        }
        let input = collect::collect(
            self.ctx.workspace.read(cx),
            &self.ctx.terminals,
            &self.project_id,
            self.facts.as_ref(),
            &self.tickets,
        )?;
        let on = self
            .board_choice
            .unwrap_or_else(|| okena_core::studio_board::suits(&input));
        on.then(|| {
            let board = okena_core::studio_board::build(&input);
            (input, board)
        })
    }

    /// The graph as assembled, for the legend, and as shown: open cards
    /// open, the filters applied.
    fn graphs(&self, cx: &App) -> Option<(StudioGraph, StudioGraph)> {
        if let Some(input) = self.project_input(cx) {
            let mut full = okena_core::project_studio::assemble(&input);
            self.talk_in_terminals(&mut full, cx);
            let shown = full
                .clone()
                .opened(&self.open)
                .filtered(&self.hidden, self.show_empty);
            return Some((full, shown));
        }
        let mut input = collect::collect(
            self.ctx.workspace.read(cx),
            &self.ctx.terminals,
            &self.project_id,
            self.facts.as_ref(),
            &self.tickets,
        )?;
        input.hidden_worktrees = self.hidden_worktrees(cx);
        let mut full = okena_core::agent_studio::assemble(&input);
        self.offer_drawing_here(&mut full);
        self.talk_in_terminals(&mut full, cx);
        let shown = full
            .clone()
            .opened(&self.open)
            .filtered(&self.hidden, self.show_empty);
        Some((full, shown))
    }

    /// The open session (client id) `action` has something to say to: the
    /// person says it in that session's terminal.
    fn talks_to(&self, action: &StudioAction, cx: &App) -> Option<String> {
        let ws = self.ctx.workspace.read(cx);
        let open = |id: &String| ws.project(id).is_some_and(|p| p.closed_at.is_none());
        let run = self.run.run.as_ref();
        match action {
            StudioAction::Answer => Some(self.project_id.clone()),
            StudioAction::RunMessage(key) => run?.ticket(key)?.session.clone(),
            StudioAction::RunNote => run?.lead.clone(),
            StudioAction::ReviewWireframe { id, .. } => {
                let (owner, record) = self.find_wireframe(id, cx)?;
                // The session that draws it, else the one it is for.
                Some(record.made_by.filter(open).unwrap_or(owner))
            }
            _ => None,
        }
        .and_then(|id| self.client_session(&id, cx))
        .filter(open)
    }

    /// A button that has something to say to an agent opens its terminal, and
    /// is left out when no such agent is open or the card has the terminal
    /// already.
    fn talk_in_terminals(&self, graph: &mut StudioGraph, cx: &App) {
        for node in &mut graph.nodes {
            let mut kept: Vec<(String, StudioAction)> = Vec::new();
            for (label, action) in std::mem::take(&mut node.buttons) {
                let (label, action) = match action {
                    // The run's card has its builder's terminal as **Lead**.
                    StudioAction::RunNote => continue,
                    StudioAction::Answer | StudioAction::RunMessage(_) => {
                        let Some(id) = self.talks_to(&action, cx) else {
                            continue;
                        };
                        let label = match label.as_str() {
                            "Message" => "Terminal".to_string(),
                            _ => label,
                        };
                        (label, StudioAction::FocusSession(id))
                    }
                    other => (label, other),
                };
                let repeats_card = label == "Terminal" && node.action.as_ref() == Some(&action);
                if !repeats_card && !kept.iter().any(|(_, a)| *a == action) {
                    kept.push((label, action));
                }
            }
            node.buttons = kept;
        }
    }

    /// A session on another machine can have its wireframe drawn on this
    /// desktop, where OpenPencil is (`docs/reference/wireframes.md#devbox`).
    fn offer_drawing_here(&self, graph: &mut StudioGraph) {
        if self.ctx.client.connection_id() == okena_transport::client::LOCAL_DAEMON_CONNECTION_ID {
            return;
        }
        let create = StudioAction::CreateWireframe(okena_core::wireframe::CreateMode::Agent);
        for node in graph
            .nodes
            .iter_mut()
            .filter(|n| n.kind == NodeKind::Wireframe)
        {
            if node.buttons.iter().any(|(_, a)| *a == create) {
                node.buttons.push((
                    "Draw on this desktop".into(),
                    StudioAction::CreateWireframe(okena_core::wireframe::CreateMode::Elsewhere),
                ));
            }
        }
    }

    /// Every card's origin: dragged, placed by hand, else laid out.
    fn origins(&self, graph: &StudioGraph, cx: &App) -> HashMap<String, (f32, f32)> {
        let mut at = match self.project_input(cx) {
            Some(input) => okena_core::project_studio::layout(&input, graph),
            None => okena_core::agent_studio::layout(graph),
        };
        for (id, origin) in &self.placed {
            if let Some(slot) = at.get_mut(id) {
                *slot = *origin;
            }
        }
        if let Some((id, origin)) = self.drag.dragged()
            && let Some(slot) = at.get_mut(id)
        {
            *slot = origin;
        }
        at
    }

    // ─── Acting ─────────────────────────────────────────────────────────────

    fn act(&mut self, action: StudioAction, window: &mut Window, cx: &mut Context<Self>) {
        match action.clone() {
            // A session opens its terminal in the drawer: the canvas stays.
            // One with no terminal to show leaves for its column, as before.
            StudioAction::FocusSession(id) if self.open_drawer(&id, window, cx) => {}
            StudioAction::FocusSession(id) | StudioAction::FocusProject(id) => {
                crate::views::components::project_nav::focus_project(
                    &self.ctx.workspace,
                    &self.ctx.focus_manager,
                    self.ctx.window_id,
                    &id,
                    cx,
                );
                cx.emit(AgentStudioEvent::Left);
            }
            StudioAction::OpenStudio(id) => self.center_on(id, cx),
            StudioAction::OpenUrl(url) => cx.open_url(&url),
            StudioAction::OpenWireframe(screen) => {
                self.lightbox = Some(screen);
                cx.notify();
            }
            StudioAction::OpenDiff(id) => {
                crate::views::components::project_nav::open_diff(
                    &self.ctx.request_broker,
                    &id,
                    None,
                    cx,
                );
            }
            StudioAction::Run(control) => self.control(control, cx),
            StudioAction::Send(text) => self.send(text, cx),
            StudioAction::ReviewWireframe { id, approve: true } => self.approve_wireframe(&id, cx),
            // What is said to an agent is typed in its terminal.
            StudioAction::Answer
            | StudioAction::RunNote
            | StudioAction::RunMessage(_)
            | StudioAction::ReviewWireframe { approve: false, .. } => {
                self.lightbox = None;
                match self.talks_to(&action, cx) {
                    Some(id) => self.act(StudioAction::FocusSession(id), window, cx),
                    None => crate::views::panels::toast::ToastManager::error(
                        "That agent is not open any more",
                        cx,
                    ),
                }
                cx.notify();
            }
            StudioAction::OpenInPencil { id, screen } => {
                if let Some((owner, record)) = self.find_wireframe(&id, cx) {
                    crate::views::wireframes::open_in_pencil(
                        &self.ctx.client,
                        owner,
                        &record,
                        &screen,
                        cx,
                    );
                }
            }
            StudioAction::ShareWireframe(id) => {
                let owner = self.daemon_id(&self.project_id);
                let this = cx.entity().downgrade();
                crate::views::wireframes::share(
                    &self.ctx.client,
                    owner,
                    id,
                    move |cx| {
                        let _ = this.update(cx, |this, cx| this.refresh(cx));
                    },
                    cx,
                );
            }
            StudioAction::CreateWireframe(mode) => {
                let session = self.daemon_id(&self.project_id);
                let this = cx.entity().downgrade();
                crate::views::wireframes::create(
                    &self.ctx.client,
                    session,
                    mode,
                    move |cx| {
                        let _ = this.update(cx, |this, cx| this.refresh(cx));
                    },
                    cx,
                );
            }
            StudioAction::HideWorktrees(ids) => self.set_worktrees_hidden(ids, true, cx),
            StudioAction::ShowWorktrees(ids) => self.set_worktrees_hidden(ids, false, cx),
            StudioAction::Toggle(id) => {
                if let Some(i) = self.open.iter().position(|o| *o == id) {
                    self.open.remove(i);
                } else {
                    self.open.push(id);
                }
                cx.notify();
            }
        }
    }

    /// Send `control` to the run the studio is on.
    fn control(&mut self, control: RunControl, cx: &mut Context<Self>) {
        let Some(run_id) = self.run.run.as_ref().map(|r| r.id.clone()) else {
            return;
        };
        let client = self.ctx.client.clone();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                client.post_action(ActionRequest::ProjectRunControl { run_id, control })
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    if let Err(e) = result {
                        crate::views::panels::toast::ToastManager::error(e, cx);
                    }
                    this.refresh(cx);
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// This machine's factory state, as the app last read it.
    fn factory(&self, cx: &App) -> Option<Arc<okena_core::factory::FactoryState>> {
        cx.try_global::<okena_views_sidebar::GlobalFactory>()?
            .0
            .get(self.ctx.client.connection_id())
            .cloned()
    }

    /// Ask the studio's machine something about the factory; `done` gets the
    /// reply on this view. An error becomes a toast.
    fn factory_call(
        &mut self,
        call: okena_core::factory::FactoryCall,
        done: impl FnOnce(&mut Self, serde_json::Value, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.sending = true;
        cx.notify();
        let client = self.ctx.client.clone();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                client.post_action(ActionRequest::Factory { call })
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.sending = false;
                    match result {
                        Ok(reply) => done(this, reply.unwrap_or_default(), cx),
                        Err(e) if crate::views::agent_session::is_older_daemon(&e) => {
                            crate::views::panels::toast::ToastManager::error(
                                crate::views::agent_session::OLDER_DAEMON,
                                cx,
                            )
                        }
                        Err(e) => crate::views::panels::toast::ToastManager::error(e, cx),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// Type `text` into the agent and submit it, as the panel does.
    fn send(&mut self, text: String, cx: &mut Context<Self>) {
        let text = text.trim().to_string();
        if text.is_empty() || self.sending {
            return;
        }
        self.sending = true;
        cx.notify();
        let client = self.ctx.client.clone();
        let project_id = self.daemon_id(&self.project_id);
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                client.post_action(ActionRequest::AgentSendInstruction { project_id, text })
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.sending = false;
                    match result {
                        Ok(_) => crate::views::panels::toast::ToastManager::success(
                            "Sent to the agent",
                            cx,
                        ),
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

    /// Approve wireframe `id`.
    fn approve_wireframe(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some((owner, record)) = self.find_wireframe(id, cx) else {
            return;
        };
        if self.sending {
            return;
        }
        self.sending = true;
        cx.notify();
        let this = cx.entity().downgrade();
        crate::views::wireframes::review(
            &self.ctx.client,
            owner,
            &record,
            true,
            "",
            move |cx| {
                let _ = this.update(cx, |this, cx| {
                    this.sending = false;
                    this.refresh(cx);
                    cx.notify();
                });
            },
            cx,
        );
    }

    /// What Close says: where closing goes. Back to the harness view the
    /// studio was opened from while that view is under it, else just Close.
    fn close_label(&self, cx: &App) -> String {
        let window = self.ctx.window_id;
        match okena_workspace::harness_state::return_to(window, cx) {
            Some(back)
                if okena_workspace::harness_state::active_harness(window, cx)
                    == Some(back.section) =>
            {
                format!("← {}", okena_views_sidebar::harness_label(back.section, cx))
            }
            _ => "Close".to_string(),
        }
    }

    fn toggle_empty(&mut self, cx: &mut Context<Self>) {
        self.show_empty = !self.show_empty;
        cx.emit(AgentStudioEvent::ShowEmpty(self.show_empty));
        cx.notify();
    }

    fn toggle_kind(&mut self, kind: NodeKind, cx: &mut Context<Self>) {
        if let Some(i) = self.hidden.iter().position(|k| *k == kind) {
            self.hidden.remove(i);
        } else {
            self.hidden.push(kind);
        }
        cx.notify();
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

    fn fit(&mut self, cx: &mut Context<Self>) {
        if let Some(graph) = self.graph(cx) {
            let at = self.origins(&graph, cx);
            if let Some(view) = okena_core::agent_studio::fit_view(&graph, &at, self.size()) {
                self.view = Some(view);
                cx.notify();
            }
        }
    }

    fn auto_layout(&mut self, cx: &mut Context<Self>) {
        self.placed.clear();
        self.fit(cx);
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let now = self.local(position);
        if self.drag.move_to(now, &mut self.view) {
            cx.notify();
        }
    }

    /// Let go: a moved card stays where it was put; a card pressed without
    /// moving was clicked, which does what the card is for.
    fn end_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.drag.end() {
            DragEnd::Nothing | DragEnd::Panned => {}
            DragEnd::Moved { key, at } => {
                self.placed.insert(key, at);
            }
            DragEnd::Clicked { key, .. } => {
                let action = self
                    .graph(cx)
                    .and_then(|g| g.node(&key).and_then(|n| n.action.clone()));
                if let Some(action) = action {
                    self.act(action, window, cx);
                }
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::project_building;
    use okena_core::project_studio::StudioCentre;

    #[test]
    fn a_change_is_shown_with_the_project_that_builds_it() {
        let run = |id: &str, status: &str, group: &str, change: &str| {
            serde_json::from_value(serde_json::json!({
                "id": id, "created_at": 0, "status": status,
                "spec": { "provider": "linear", "group_id": group, "group_name": group,
                    "change": change },
            }))
            .expect("a run")
        };
        let runs = vec![
            run("r1", "stopped", "old", "add-lab"),
            run("r2", "running", "lab", "add-lab"),
            run("r3", "running", "other", "add-other"),
        ];
        let centre = StudioCentre::of_change("add-lab", "Lab");
        let found = project_building(runs.clone(), &centre).expect("a project");
        assert_eq!((found.group_id.as_str(), found.has_project()), ("lab", true));
        assert_eq!(found.change.as_deref(), Some("add-lab"));
        let none = StudioCentre::of_change("add-none", "None");
        assert_eq!(project_building(runs, &none), None);
    }
}
