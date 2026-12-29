//! The spec page: a spec being built, drawn as one tree of its owner, its
//! builder and their workers.
//!
//! What stands where is `okena_core::spec_board`; this draws it with
//! `okena_ui::factory`, and reads two things of its own once a minute: the
//! OpenSpec change on the machine's disk (`SpecChangeLocate`), for what the
//! spec asks for, and the Library's origins, for the key the spec owner is
//! opened with. See `docs/reference/agent-studio.md#spec-page`.

use super::collect::{others_on_spec, same_session};
use super::{AgentStudio, AgentStudioEvent, StudioPage};
use crate::ui::tokens::{ui_text, ui_text_ms};
use crate::views::agent_session::{AgentSessionInfo, AgentSessionKind};
use crate::views::canvas_kit::View;
use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_app_core::workspace::actions::execute::{
    ChangeSession, project_change, sessions_on_change,
};
use okena_core::agent_activity::AgentActivity;
use okena_core::agent_loop::LoopGoal;
use okena_core::agent_studio::{NodeKind, StudioAction, StudioNode, node_rect};
use okena_core::api::{ActionRequest, CiStatus, VerificationRun, VerificationStepState};
use okena_core::factory::{
    BuildProject, BuilderAsk, FactoryCall, FactoryState, Revision, RevisionStatus,
};
use okena_core::factory_floor::run_sessions;
use okena_core::fleet::FleetTicket;
use okena_core::harness::{builds_change, builds_project};
use okena_core::library::{LibraryOrigin, LibraryOrigins, OriginType};
use okena_core::lines::place;
use okena_core::project_run::{
    ClosePhase, ProjectRun, QaPhase, RunControl, RunStatus, RunTicket, TicketPhase, TicketRole,
};
use okena_core::project_studio::{ProjectStudioInput, SessionFacts, StudioCentre};
use okena_core::spec_board::{Part, SpecBoard, Stage, Standing, stage_of};
use okena_core::spec_card::{ChipKind, ChipTarget, chips};
use okena_core::spec_work::{SpecChangeStatus, SpecLink};
use okena_core::tasks::TaskGroupDetail;
use okena_core::theme::ThemeColors;
use okena_core::work_facts::{
    RunSource, SessionSource, WorkSource, facts, topic_change, topic_project,
};
use okena_ui::color_utils::tint_color;
use okena_ui::factory::{
    Mark, Segment, Tone, big_number, branch_row, card, card_bg, check_row, icon_tile, inset,
    pill_button, segment_bar, stage_dots, state_pill, tile_bg, title_block, tree_node, wires,
};
use okena_ui::theme::with_alpha;
use okena_workspace::requests::{NewAgentPrefill, OverlayRequest};
use okena_workspace::state::agent_links::session_repos;
use std::time::{Duration, Instant};

/// How long a reading of the change and the origins is trusted.
const SPEC_STALE_AFTER: Duration = Duration::from_secs(60);
/// How long the page waits for a session it just opened to reach the mirror.
/// Later than this, a drawer opening by itself would be a surprise.
const OPEN_WITHIN: Duration = Duration::from_secs(30);
/// Between two cards.
const GAP: f32 = 14.0;
/// Between two parts' columns.
const COLUMN_GAP: f32 = 12.0;
/// The least a part's column can be read at.
const COLUMN_MIN: f32 = 250.0;
const COLUMNS_MAX: usize = 4;
/// The page's edge and the head card's padding, on both sides together.
const PAGE_PAD: f32 = 32.0;
const CARD_PAD: f32 = 21.0;
/// From here the owner and the builder stand beside each other.
const TREE_WIDE: f32 = 1130.0;
/// From here the bar's legend leaves room for the buttons on its line.
const LEGEND_WIDE: f32 = 1000.0;
/// Rows a list shows before it folds.
const ASKS_SHOWN: usize = 6;
const NEXT_SHOWN: usize = 3;

/// The page's own state and what it read. Dropped with the centre.
#[derive(Default)]
pub(super) struct SpecState {
    /// The change the project carries, as a session or its tickets name it.
    /// The run's own word goes before it.
    change: Option<String>,
    /// The root a session on the change names.
    change_root: Option<String>,
    status: Option<SpecChangeStatus>,
    /// The project was read, so having no change means it has no spec.
    looked: bool,
    origins: Option<Vec<LibraryOrigin>>,
    /// The change last read, and when.
    read: Option<(String, Instant)>,
    reading: bool,
    /// The owner's session as `OwnerOpen` answered it, until the machine's
    /// factory state says so too.
    opened: Option<String>,
    /// A session (daemon id) to show in the drawer once the mirror has it.
    show_next: Option<(String, Instant)>,
    /// While a new agent on the spec is being started.
    adding: bool,
    /// Every part at work, not only what fits a row.
    all_parts: bool,
    all_asks: bool,
    all_revisions: bool,
    merged_open: bool,
    plan_open: bool,
    /// The part "Start now" starts, when it is not the first.
    next_pick: Option<String>,
}

/// The spec owner, as the page shows it.
struct Owner {
    /// Its session (client id) while it is open.
    session: Option<String>,
    pill: (&'static str, Tone),
    /// What it asks, else what it last said.
    said: Option<String>,
}

/// The builder, as the page shows it: the orchestrator the spec's agents are
/// nested under.
struct Builder {
    /// Its session (client id) while it is open.
    session: Option<String>,
    pill: (&'static str, Tone),
    said: Option<String>,
}

/// What stands for an orchestrator, here and in the sidebar.
const ORCHESTRATOR_ICON: &str = "icons/network.svg";
const SPEC_AGENT: &str = "Spec agent";

#[derive(Clone, Copy, Debug, PartialEq)]
enum AgentRole {
    Owner,
    Builder,
    /// Anyone else on the spec who is not on a part and not its QA.
    Other,
}

/// One agent to talk to about the spec.
#[derive(Clone)]
struct SpecAgent {
    role: AgentRole,
    icon: &'static str,
    title: String,
    /// What it asks or last said.
    detail: String,
    pill: (&'static str, Tone),
    /// Its session (client id) while it is open.
    session: Option<String>,
}

/// The sessions on the spec's parts and its QA.
fn part_sessions(input: &ProjectStudioInput) -> impl Iterator<Item = &SessionFacts> {
    input
        .run
        .iter()
        .flat_map(|r| r.tickets.iter().map(|t| &t.session).chain([&r.qa.session]))
        .flatten()
        .filter_map(|s| input.sessions.get(s))
}

/// The session a new agent is started beside: the builder, which works in
/// the repository, else the owner, else anyone open on the spec.
fn beside(agents: &[SpecAgent], input: &ProjectStudioInput) -> Option<String> {
    let of = |role| {
        agents
            .iter()
            .filter(move |a| a.role == role)
            .find_map(|a| a.session.clone())
    };
    of(AgentRole::Builder)
        .or_else(|| of(AgentRole::Owner))
        .or_else(|| of(AgentRole::Other))
        .or_else(|| {
            part_sessions(input)
                .find(|s| !s.closed)
                .map(|s| s.project_id.clone())
        })
}

/// One thing the spec asks for.
struct Ask {
    title: String,
    detail: String,
    mark: Mark,
    url: Option<String>,
}

/// How many columns fit `width`, the head card's inside.
fn columns_in(width: f32) -> usize {
    (((width + COLUMN_GAP) / (COLUMN_MIN + COLUMN_GAP)) as usize).clamp(1, COLUMNS_MAX)
}

/// How many of `active` parts a folded page shows beside "Next up".
fn parts_shown(active: usize, next: bool, columns: usize) -> usize {
    active.min(columns.saturating_sub(usize::from(next)).max(1))
}

fn activity_pill(activity: AgentActivity) -> (&'static str, Tone) {
    match activity {
        AgentActivity::Working => ("Working", Tone::Running),
        AgentActivity::NeedsInput | AgentActivity::Blocked => ("Asks you", Tone::NeedsYou),
        AgentActivity::ReadyForReview => ("Ready for you", Tone::NeedsYou),
        AgentActivity::Waiting | AgentActivity::Done => ("Ready", Tone::Done),
        AgentActivity::Stopped => ("Stopped", Tone::Quiet),
        AgentActivity::Unknown => ("Unknown", Tone::Quiet),
    }
}

fn mark_of(standing: Standing) -> Mark {
    match standing {
        Standing::Done => Mark::Done,
        Standing::NeedsYou => Mark::NeedsYou,
        Standing::Building => Mark::Running,
        Standing::Next | Standing::Held => Mark::Open,
    }
}

/// What the spec asks for: the change's task groups, each ticked by the part
/// its ticket is, else the parts themselves.
fn asks(status: Option<&SpecChangeStatus>, board: &SpecBoard) -> Vec<Ask> {
    let of_part = |title: String, p: &Part| Ask {
        title,
        detail: match &p.line {
            Some(line) if p.standing == Standing::Held => format!("{}, {line}", p.key),
            _ => p.key.clone(),
        },
        mark: mark_of(p.standing),
        url: Some(p.url.clone()).filter(|u| !u.is_empty()),
    };
    let groups: Vec<Ask> = status
        .iter()
        .flat_map(|s| &s.groups)
        .filter(|g| g.cancelled.is_none())
        .map(|g| {
            let part = g
                .ticket
                .as_ref()
                .and_then(|k| board.parts.iter().find(|p| p.key.eq_ignore_ascii_case(k)));
            match part {
                Some(p) => of_part(g.title.clone(), p),
                None => Ask {
                    title: g.title.clone(),
                    detail: g
                        .ticket
                        .clone()
                        .unwrap_or_else(|| "No ticket yet".to_string()),
                    mark: if g.complete() { Mark::Done } else { Mark::Open },
                    url: None,
                },
            }
        })
        .collect();
    if !groups.is_empty() {
        return groups;
    }
    let mut parts: Vec<&Part> = board.parts.iter().filter(|p| !p.from_qa).collect();
    parts.sort_by_key(|p| {
        p.key
            .rsplit('-')
            .next()
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(u64::MAX)
    });
    parts
        .into_iter()
        .map(|p| of_part(p.title.clone(), p))
        .collect()
}

/// Which of `asks` a folded list shows: what is not done first, in the
/// spec's order.
fn asks_shown(asks: &[Ask]) -> Vec<usize> {
    let open = asks
        .iter()
        .enumerate()
        .filter(|(_, a)| a.mark != Mark::Done);
    let done = asks
        .iter()
        .enumerate()
        .filter(|(_, a)| a.mark == Mark::Done);
    let mut shown: Vec<usize> = open.chain(done).map(|(i, _)| i).take(ASKS_SHOWN).collect();
    shown.sort_unstable();
    shown
}

fn count_of(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The Library key of the spec origin at one of `paths`, the likeliest first.
fn origin_at(origins: &[LibraryOrigin], paths: &[String]) -> Option<String> {
    paths.iter().find_map(|path| {
        let path = path.trim_end_matches('/');
        origins
            .iter()
            .find(|o| o.origin_type == OriginType::Spec && o.path.trim_end_matches('/') == path)
            .map(|o| o.key.clone())
    })
}

fn rule(t: &ThemeColors) -> Hsla {
    with_alpha(t.text_primary, 0.10)
}

fn quiet(text: impl Into<SharedString>, t: &ThemeColors, cx: &App) -> Div {
    div()
        .min_w_0()
        .text_size(ui_text(12.0, cx))
        .text_color(rgb(t.text_muted))
        .child(text.into())
}

/// A card's title over its detail, with `right` at the end.
fn card_head(
    title: &'static str,
    detail: impl Into<SharedString>,
    right: Option<AnyElement>,
    t: &ThemeColors,
    cx: &App,
) -> Div {
    div()
        .flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap(px(12.0))
        .child(title_block(title, detail, 15.0, t, cx))
        .children(right)
}

/// The last line of a column: what it is on the left, what to do on the
/// right.
fn foot(left: impl IntoElement, right: Option<AnyElement>, t: &ThemeColors) -> Div {
    h_flex()
        .mt_auto()
        .pt(px(12.0))
        .min_h(px(43.0))
        .border_t_1()
        .border_color(rule(t))
        .flex_wrap()
        .justify_between()
        .gap(px(8.0))
        .child(left)
        .children(right)
}

/// A pill button that cannot be pressed now.
fn off_button(id: &'static str, label: &'static str, t: &ThemeColors, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex_none()
        .h(px(30.0))
        .px(px(14.0))
        .flex()
        .items_center()
        .rounded(px(15.0))
        .bg(rgb(tile_bg(t)))
        .text_size(ui_text(12.5, cx))
        .text_color(rgb(t.text_muted))
        .child(label)
}

fn tip<E: StatefulInteractiveElement>(el: E, text: impl Into<SharedString>) -> E {
    let text: SharedString = text.into();
    el.tooltip(move |window, cx| {
        gpui_component::tooltip::Tooltip::new(text.clone()).build(window, cx)
    })
}

/// The notes the agents shared that the page shows, newest first.
const NOTES_SHOWN: usize = 4;

// ─── Reading ────────────────────────────────────────────────────────────────

impl AgentStudio {
    /// The change the studio's project carries, once known.
    fn change(&self) -> Option<String> {
        self.run
            .run
            .as_ref()
            .and_then(|r| r.change())
            .map(str::to_string)
            .or_else(|| self.spec.change.clone())
    }

    /// Work with tickets and agents that no spec describes.
    fn no_spec(&self) -> bool {
        self.spec.looked && self.change().is_none()
    }

    /// Find the project's change and read it from the machine's disk, at most
    /// once a minute. `detail` is the project when it was just read.
    pub(super) fn refresh_spec(
        &mut self,
        detail: Option<&TaskGroupDetail>,
        cx: &mut Context<Self>,
    ) {
        let Some(centre) = self.project.clone() else {
            return;
        };
        self.spec.looked |= detail.is_some();
        if let Some(change) = &centre.change {
            let on = sessions_on_change(self.ctx.workspace.read(cx).projects(), change);
            self.spec.change = Some(change.clone());
            self.spec.change_root = on.into_iter().find_map(|s| s.link.root);
        } else if let Some(found) = project_change(
            self.ctx.workspace.read(cx).projects(),
            &centre.title,
            centre.url.as_deref(),
            detail.and_then(|d| d.description.as_deref()),
            detail.map(|d| d.tasks.as_slice()).unwrap_or_default(),
        ) {
            self.spec.change = Some(found.change);
            self.spec.change_root = found.root;
        }
        let Some(change) = self.change() else {
            return;
        };
        let fresh = self
            .spec
            .read
            .as_ref()
            .is_some_and(|(c, at)| *c == change && at.elapsed() < SPEC_STALE_AFTER);
        if fresh || self.spec.reading {
            return;
        }
        self.spec.reading = true;
        let client = self.ctx.client.clone();
        cx.spawn(async move |this, cx| {
            let wanted = change.clone();
            let (status, origins) = crate::blocking::unblock(move || {
                let status = client
                    .post_action(ActionRequest::SpecChangeLocate { change: wanted })
                    .and_then(|v| v.ok_or_else(|| "no change came back".to_string()))
                    .and_then(|v| {
                        serde_json::from_value::<SpecChangeStatus>(v)
                            .map_err(|e| format!("unexpected change: {e}"))
                    });
                let origins = client
                    .post_action(ActionRequest::LibraryOrigins)
                    .and_then(|v| v.ok_or_else(|| "no origins came back".to_string()))
                    .and_then(|v| {
                        serde_json::from_value::<LibraryOrigins>(v)
                            .map_err(|e| format!("unexpected origins: {e}"))
                    });
                (status, origins)
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    // The studio moved on: its state is another spec's.
                    if this.project.as_ref() != Some(&centre) {
                        return;
                    }
                    this.spec.reading = false;
                    this.spec.read = Some((change, Instant::now()));
                    match status {
                        Ok(status) => this.spec.status = Some(status),
                        Err(e) => log::debug!("[studio] the change could not be read: {e}"),
                    }
                    match origins {
                        Ok(o) => this.spec.origins = Some(o.origins),
                        Err(e) => log::debug!("[studio] the origins could not be read: {e}"),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// The Library key of the origin the change is in, or why it is not
    /// known.
    fn spec_root(&self, factory: Option<&FactoryState>, cx: &App) -> Result<String, &'static str> {
        let Some(change) = self.change() else {
            return Err("No spec is linked to this project yet");
        };
        if let Some(owner) = factory.and_then(|f| f.owner(&change)) {
            return Ok(owner.root.clone());
        }
        if let Some(origin) = self.spec.status.as_ref().and_then(|s| s.origin.clone()) {
            return Ok(origin);
        }
        let mut paths: Vec<String> = Vec::new();
        paths.extend(
            self.spec
                .status
                .as_ref()
                .and_then(|s| s.source.as_deref())
                .and_then(|dir| dir.split_once("/openspec/changes/"))
                .map(|(root, _)| root.to_string()),
        );
        paths.extend(self.spec.change_root.clone());
        paths.extend(
            sessions_on_change(self.ctx.workspace.read(cx).projects(), &change)
                .into_iter()
                .filter_map(|s| s.link.root),
        );
        let origins = self.spec.origins.as_deref();
        origin_at(origins.unwrap_or_default(), &paths).ok_or(if self.spec.read.is_none() {
            "Looking for the spec's repository"
        } else {
            "The spec's repository is not in this machine's Library"
        })
    }

    /// Where the change's proposal opens in the Library.
    fn spec_doc(&self) -> Option<(String, String)> {
        let change = self.change()?;
        let root = self.spec.change_root.clone();
        let link = SpecLink {
            root: root.clone(),
            ..SpecLink::to_change(change)
        };
        chips(
            &link,
            self.spec.status.as_ref(),
            root.as_deref().unwrap_or_default(),
            &[],
        )
        .into_iter()
        .find(|c| c.kind == ChipKind::Change)
        .and_then(|c| match c.target {
            ChipTarget::LibraryDoc { root_key, path } => Some((root_key, path)),
            _ => None,
        })
    }

    /// A session of the studio's machine as this client names it.
    pub(super) fn client_session(&self, daemon_id: &str, cx: &App) -> Option<String> {
        let ws = self.ctx.workspace.read(cx);
        let prefixed =
            okena_transport::client::make_prefixed_id(self.ctx.client.connection_id(), daemon_id);
        ws.project(&prefixed)
            .or_else(|| ws.project(daemon_id))
            .map(|p| p.id.clone())
    }

    fn owner(&self, factory: Option<&FactoryState>, cx: &App) -> Owner {
        let kept = self
            .change()
            .and_then(|c| factory.and_then(|f| f.owner(&c)).map(|o| o.session.clone()));
        // As the factory has it: until the spec has an owner, the agent that
        // writes it speaks for it.
        let shaper = match (&kept, &self.spec.opened) {
            (None, None) => self.shaper(cx),
            _ => None,
        };
        // The newest answer first: a closed owner was just started again.
        let found = [self.spec.opened.clone(), kept]
            .into_iter()
            .flatten()
            .filter_map(|s| self.client_session(&s, cx))
            .chain(shaper)
            .filter_map(|id| {
                AgentSessionInfo::collect(self.ctx.workspace.read(cx), &self.ctx.terminals, &id)
            })
            .find(|info| !info.closed());
        let Some(info) = found else {
            return Owner {
                session: None,
                pill: ("Not started", Tone::Quiet),
                said: None,
            };
        };
        Owner {
            pill: self.pill_of(&info.project_id, cx),
            said: info
                .question
                .or(info.status)
                .filter(|s| !s.trim().is_empty()),
            session: Some(info.project_id),
        }
    }

    /// What the page's builder builds, as its session says it.
    fn builds_key(&self) -> Option<String> {
        self.change().map(|c| builds_change(&c)).or_else(|| {
            let centre = self.project.as_ref().filter(|c| c.has_project())?;
            Some(builds_project(&centre.group_id))
        })
    }

    /// The open builder: the one the build names, else the session that says
    /// it builds this.
    fn builder(&self, input: &ProjectStudioInput, cx: &App) -> Builder {
        let ws = self.ctx.workspace.read(cx);
        let machine = self.ctx.client.connection_id();
        let named = input
            .run
            .as_ref()
            .and_then(|r| r.lead.as_ref())
            .and_then(|l| input.sessions.get(l))
            .filter(|s| !s.closed)
            .map(|s| s.project_id.clone());
        let session = named.or_else(|| {
            let key = self.builds_key()?;
            ws.projects()
                .iter()
                .filter(|p| !p.is_closed())
                .filter(|p| p.connection_id.as_deref().is_none_or(|c| c == machine))
                .find(|p| p.agent.as_ref().and_then(|a| a.builds()) == Some(key.as_str()))
                .map(|p| p.id.clone())
        });
        let info = session
            .as_ref()
            .and_then(|id| AgentSessionInfo::collect(ws, &self.ctx.terminals, id));
        Builder {
            pill: match &session {
                Some(id) => self.pill_of(id, cx),
                None => ("Not started", Tone::Quiet),
            },
            said: info
                .and_then(|i| i.question.or(i.status))
                .filter(|s| !s.trim().is_empty()),
            session,
        }
    }

    /// The open session that writes the change: on it as a whole, not on a
    /// part and not started by another agent on it. Nobody once a build runs:
    /// the spec has an owner then, or needs one.
    fn shaper(&self, cx: &App) -> Option<String> {
        if self.run.run.is_some() {
            return None;
        }
        let projects = self.ctx.workspace.read(cx).projects();
        let on = sessions_on_change(projects, &self.change()?);
        let machine = self.ctx.client.connection_id();
        let writes = |s: &&ChangeSession| {
            let project = projects.iter().find(|p| p.id == s.project_id);
            let started_on_it = project
                .and_then(|p| p.started_by.as_deref())
                .is_some_and(|by| on.iter().any(|o| same_session(by, &o.project_id)));
            s.link.group.is_none()
                && s.link.ticket.is_none()
                && !started_on_it
                && project
                    .and_then(|p| p.connection_id.as_deref())
                    .is_none_or(|c| c == machine)
        };
        on.iter().find(writes).map(|s| s.project_id.clone())
    }

    /// What session `id` (client id) is doing.
    fn pill_of(&self, id: &str, cx: &App) -> (&'static str, Tone) {
        let ws = self.ctx.workspace.read(cx);
        let activity = ws
            .project(id)
            .and_then(|p| crate::views::window::session_activity(ws, &self.ctx.terminals, p))
            .unwrap_or(AgentActivity::Stopped);
        activity_pill(activity)
    }

    /// Who there is to talk to: the owner, the builder, then every other open
    /// agent on the spec that is not on a part and not its QA.
    fn agents(&self, input: &ProjectStudioInput, owner: &Owner, cx: &App) -> Vec<SpecAgent> {
        let ws = self.ctx.workspace.read(cx);
        let lead = self.builder(input, cx);
        let mut agents = Vec::new();
        if !self.no_spec() {
            agents.push(SpecAgent {
                role: AgentRole::Owner,
                icon: "icons/edit.svg",
                title: SPEC_AGENT.into(),
                detail: owner.said.clone().unwrap_or_default(),
                pill: owner.pill,
                session: owner.session.clone(),
            });
        }
        agents.push(SpecAgent {
            role: AgentRole::Builder,
            icon: ORCHESTRATOR_ICON,
            title: "Builder".into(),
            detail: lead.said.unwrap_or_else(|| "Orchestrator".into()),
            pill: lead.pill,
            session: lead.session,
        });
        let starters: Vec<&str> = agents.iter().filter_map(|a| a.session.as_deref()).collect();
        let mut except = starters.clone();
        except.extend(part_sessions(input).map(|s| s.project_id.as_str()));
        let others = others_on_spec(ws, self.change().as_deref(), &starters, &except);
        let close = input.run.as_ref().and_then(|r| r.close.session.as_ref());
        let close = close.and_then(|s| input.sessions.get(s));
        agents.extend(others.into_iter().filter_map(|id| {
            let info = AgentSessionInfo::collect(ws, &self.ctx.terminals, &id)?;
            let role = match &info.kind {
                _ if close.is_some_and(|c| c.project_id == id) => "Closes the spec".to_string(),
                AgentSessionKind::Task(task) => format!("On {}", task.display_key),
                AgentSessionKind::Spec { .. } => "Drafts the spec".to_string(),
                _ => "Agent".to_string(),
            };
            let said = info.question.or(info.status);
            Some(SpecAgent {
                role: AgentRole::Other,
                icon: match ws.project(&id) {
                    Some(p) if p.is_orchestrator() => ORCHESTRATOR_ICON,
                    _ => "icons/terminal.svg",
                },
                title: info.name,
                detail: match said.filter(|s| !s.trim().is_empty()) {
                    Some(said) => format!("{role}: {said}"),
                    None => role,
                },
                pill: self.pill_of(&id, cx),
                session: Some(id),
            })
        }));
        agents
    }

    /// The person's line the spec is on, by the factory's rules.
    fn line_title(&self, cx: &App) -> Option<String> {
        let centre = self.project.as_ref()?;
        let book = cx
            .try_global::<okena_views_sidebar::GlobalFactory>()?
            .book()?;
        let projects = self.ctx.workspace.read(cx).projects();
        let change = self.change();
        let run = self.run.run.as_ref();
        let factory = self.factory(cx);
        let owner = change
            .as_ref()
            .and_then(|c| factory.as_ref()?.owner(c))
            .and_then(|o| self.client_session(&o.session, cx));
        let on_run: Vec<String> = run
            .into_iter()
            .flat_map(run_sessions)
            .filter_map(|id| self.client_session(id, cx))
            .collect();
        let on_change = change
            .as_ref()
            .map(|c| sessions_on_change(projects, c))
            .unwrap_or_default();
        // Each open session on it, with its tickets, its link and its repository.
        let on: Vec<_> = projects
            .iter()
            .filter(|p| !p.is_closed())
            .filter_map(|p| {
                let link = on_change.iter().find(|s| s.project_id == p.id);
                if link.is_none() && owner.as_ref() != Some(&p.id) && !on_run.contains(&p.id) {
                    return None;
                }
                let tickets: Vec<FleetTicket> = p
                    .linked_tasks()
                    .map(|t| FleetTicket {
                        key: t.display_key.clone(),
                        title: t.title.clone(),
                        project: None,
                    })
                    .collect();
                let repo = session_repos(p, projects)
                    .first()
                    .and_then(|id| projects.iter().find(|r| r.id == *id))
                    .map(|r| r.name.as_str());
                Some((p, tickets, link.map(|s| &s.link), repo))
            })
            .collect();
        let project = (centre.provider.as_str(), centre.group_id.as_str());
        let work = WorkSource {
            key: None,
            change: change.as_deref(),
            runs: match run {
                Some(run) => vec![RunSource::from(run)],
                None if centre.has_project() => vec![RunSource {
                    provider: project.0,
                    group: project.1,
                    name: &centre.title,
                    ..Default::default()
                }],
                None => Vec::new(),
            },
            topics: cx
                .try_global::<okena_views_sidebar::GlobalFleetMap>()
                .and_then(|m| m.0.as_deref())
                .into_iter()
                .flat_map(|m| &m.topics)
                .filter(|t| match topic_change(t) {
                    Some(c) => change.as_deref() == Some(c),
                    None => topic_project(t).is_some_and(|p| (p.0, p.1) == project),
                })
                .collect(),
            sessions: on
                .iter()
                .map(|(p, tickets, link, repo)| SessionSource {
                    id: &p.id,
                    name: &p.name,
                    started_by: p.started_by.as_deref(),
                    owner: owner.as_ref() == Some(&p.id),
                    on_run: on_run.contains(&p.id),
                    tickets,
                    link: *link,
                    repo: *repo,
                })
                .collect(),
        };
        let (line, _) = place(book, &facts(&work, &crate::views::known_tasks::labels(cx)))?;
        Some(line.title.clone())
    }

    /// The stage the factory shows the spec at. With no run and nobody on the
    /// change it knows nothing of it, and the project's tickets say.
    fn stage(&self, board: &SpecBoard, cx: &App) -> Stage {
        let on = self
            .change()
            .map(|c| sessions_on_change(self.ctx.workspace.read(cx).projects(), &c))
            .unwrap_or_default();
        let links: Vec<&SpecLink> = on.iter().map(|s| &s.link).collect();
        let run = self.run.run.is_some() || links.is_empty();
        stage_of(run.then_some(board.stage), &links)
    }
}

// ─── Acting ─────────────────────────────────────────────────────────────────

impl AgentStudio {
    /// Show the spec owner's terminal, starting the owner when none is open.
    fn open_owner(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        let factory = self.factory(cx);
        if let Some(session) = self.owner(factory.as_deref(), cx).session {
            self.act(StudioAction::FocusSession(session), window, cx);
            return;
        }
        let (Some(change), Ok(root)) = (self.change(), self.spec_root(factory.as_deref(), cx))
        else {
            return;
        };
        let centre = self.project.clone();
        self.factory_call(
            FactoryCall::OwnerOpen {
                root,
                change,
                message: None,
            },
            move |this, reply, _| {
                if this.project == centre {
                    this.owner_opened(&reply);
                }
            },
            cx,
        );
    }

    /// Show the builder's terminal, starting one when none is open. With
    /// `make`, that session (client id) becomes the builder instead.
    fn open_builder(&mut self, make: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        if make.is_none()
            && let Some(input) = self.project_input(cx)
            && let Some(session) = self.builder(&input, cx).session
        {
            self.act(StudioAction::FocusSession(session), window, cx);
            return;
        }
        let Some(centre) = self.project.clone() else {
            return;
        };
        let factory = self.factory(cx);
        let ask = BuilderAsk {
            change: self.change(),
            root: self.spec_root(factory.as_deref(), cx).ok(),
            project: centre.has_project().then(|| BuildProject {
                provider: centre.provider.clone(),
                id: centre.group_id.clone(),
                name: centre.title.clone(),
                url: centre.url.clone(),
            }),
            repo: None,
            session: make.map(|id| self.daemon_id(&id)),
        };
        self.factory_call(
            FactoryCall::BuilderOpen { ask },
            move |this, reply, cx| {
                if this.project.as_ref() != Some(&centre) {
                    return;
                }
                if let Some(id) = reply["project_id"].as_str() {
                    this.spec.show_next = Some((id.to_string(), Instant::now()));
                }
                if let Some(note) = reply["note"].as_str() {
                    crate::views::panels::toast::ToastManager::warning(
                        format!("The builder is open, without tickets: {note}"),
                        cx,
                    );
                }
            },
            cx,
        );
    }

    fn owner_opened(&mut self, reply: &serde_json::Value) {
        if let Some(id) = reply["project_id"].as_str() {
            self.spec.opened = Some(id.to_string());
            self.spec.show_next = Some((id.to_string(), Instant::now()));
        }
    }

    /// Start an agent beside `beside`, a session on the spec, and show its
    /// terminal; with none the New agent dialog asks where it works.
    fn new_agent(&mut self, beside: Option<String>, cx: &mut Context<Self>) {
        if self.spec.adding {
            return;
        }
        let Some(session) = beside else {
            return self.new_agent_dialog(cx);
        };
        self.spec.adding = true;
        // Dropped without a word when the start failed, which said so itself.
        let (started, answer) = smol::channel::bounded::<String>(1);
        crate::views::agent_beside::start_beside(
            self.ctx.client.clone(),
            &session,
            self.change().as_deref(),
            move |id, _| {
                let _ = started.try_send(id);
            },
            cx,
        );
        let centre = self.project.clone();
        cx.spawn(async move |this, cx| {
            let id = answer.recv().await.ok();
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.project != centre {
                        return;
                    }
                    this.spec.adding = false;
                    if let Some(id) = id {
                        this.spec.show_next = Some((id, Instant::now()));
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    fn new_agent_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(centre) = &self.project else {
            return;
        };
        let run = self.run.run.as_ref();
        let prefill = NewAgentPrefill {
            heading: Some(format!("New agent on {}", centre.title)),
            goal: self
                .change()
                .map(|c| format!("Work on the OpenSpec change `{c}`. Read it first."))
                .unwrap_or_default(),
            root: run.map(|r| r.repo_path.clone()).unwrap_or_default(),
            project_ids: run
                .map(|r| r.repo_id.clone())
                .filter(|id| !id.is_empty())
                .into_iter()
                .collect(),
            connection_id: Some(self.ctx.client.connection_id().to_string()),
            ..Default::default()
        };
        self.ctx.request_broker.update(cx, |broker, cx| {
            broker.push_overlay_request(OverlayRequest::NewAgentDialog(Box::new(prefill)), cx);
        });
    }

    /// Show the wireframe the build waits for, on the canvas: its card has
    /// the review.
    fn show_wireframe(&mut self, cx: &mut Context<Self>) {
        self.hidden.retain(|k| *k != NodeKind::Wireframe);
        let (w, h) = self.size();
        if let Some(graph) = self.graph(cx)
            && w > 0.0
        {
            let at = self.origins(&graph, cx);
            let waits = |n: &&StudioNode| n.kind == NodeKind::Wireframe && n.attention.is_some();
            if let Some(node) = graph.nodes.iter().find(waits)
                && let Some(&origin) = at.get(&node.id)
            {
                let card = node_rect(node, origin);
                self.view = Some(View {
                    x: w / 2.0 - (card.x + card.w / 2.0),
                    y: h / 2.0 - (card.y + card.h / 2.0),
                    zoom: 1.0,
                });
            }
        }
        self.show_page(StudioPage::Map, cx);
    }

    /// Open the drawer on a session the page started, once the mirror has its
    /// terminal.
    fn show_opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, at)) = self.spec.show_next.clone() else {
            return;
        };
        if at.elapsed() > OPEN_WITHIN {
            self.spec.show_next = None;
            return;
        }
        let ready = self.client_session(&id, cx).filter(|id| {
            self.ctx
                .workspace
                .read(cx)
                .project(id)
                .and_then(|p| p.layout.as_ref())
                .is_some_and(|l| !l.collect_terminal_ids().is_empty())
        });
        if let Some(session) = ready {
            self.spec.show_next = None;
            // Not while drawing: the drawer takes the focus.
            cx.defer_in(window, move |this, window, cx| {
                this.open_drawer(&session, window, cx);
            });
        }
    }

    /// The canvas: the project's own, else that of the agent that speaks for
    /// the spec, with the way back here.
    fn show_map(&mut self, cx: &mut Context<Self>) {
        if self.project.as_ref().is_none_or(StudioCentre::has_project) {
            self.show_page(StudioPage::Map, cx);
        } else if let Some(id) = self.speaks(cx) {
            self.center_on(id, cx);
        }
    }

    /// The open session that speaks for the spec: its owner, its writer, else
    /// anyone on it.
    fn speaks(&self, cx: &App) -> Option<String> {
        let factory = self.factory(cx);
        self.owner(factory.as_deref(), cx).session.or_else(|| {
            let on = sessions_on_change(self.ctx.workspace.read(cx).projects(), &self.change()?);
            on.into_iter().next().map(|s| s.project_id)
        })
    }

    /// Hand `request` to the window and close the studio, which covers what
    /// it opens.
    fn leave_for(
        &mut self,
        request: okena_workspace::requests::WorkbenchRequest,
        cx: &mut Context<Self>,
    ) {
        self.ctx.request_broker.update(cx, |broker, cx| {
            broker.push_workbench_request(request, cx);
        });
        cx.emit(AgentStudioEvent::Left);
    }

    /// A pill button that does `action`.
    #[allow(clippy::too_many_arguments)]
    fn act_button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        primary: bool,
        action: StudioAction,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id: SharedString = id.into();
        let selector = id.to_string();
        pill_button(id, label, primary, t, cx)
            .debug_selector(move || selector.clone())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.act(action.clone(), window, cx);
            }))
    }

    /// A pill button that changes the page's own state.
    fn page_button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        primary: bool,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id: SharedString = id.into();
        let selector = id.to_string();
        pill_button(id, label, primary, t, cx)
            .debug_selector(move || selector.clone())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                on_click(this, window, cx);
                cx.notify();
            }))
    }
}

// ─── Drawing ────────────────────────────────────────────────────────────────

impl AgentStudio {
    pub(super) fn render_spec_page(
        &mut self,
        input: &ProjectStudioInput,
        board: &SpecBoard,
        t: &ThemeColors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let board = &SpecBoard {
            stage: self.stage(board, cx),
            ..board.clone()
        };
        self.show_opened(window, cx);
        // Painted once to learn the width; the window's until then.
        let mut width = self.size().0;
        if width <= 0.0 {
            width = f32::from(window.viewport_size().width);
        }
        let factory = self.factory(cx);
        let factory = factory.as_deref();
        let owner = self.owner(factory, cx);
        let revisions: Vec<Revision> = match (self.change(), factory) {
            (Some(change), Some(f)) => f.revisions_of(&change).cloned().collect(),
            _ => Vec::new(),
        };

        let cards = [
            self.render_agents_card(input, &owner, &revisions, factory, t, cx),
            self.render_asks_card(board, t, cx),
            self.render_verify_card(input, board, t, cx),
        ];
        let per_row = match width {
            w if w >= 1060.0 => 3,
            w if w >= 700.0 => 2,
            _ => 1,
        };
        let mut lower = v_flex().w_full().gap(px(GAP));
        let mut row = div().flex().w_full().gap(px(GAP));
        for (i, c) in cards.into_iter().enumerate() {
            row = row.child(c.flex_1());
            if (i + 1) % per_row == 0 {
                lower = lower.child(row);
                row = div().flex().w_full().gap(px(GAP));
            }
        }
        if 3 % per_row != 0 {
            lower = lower.child(row);
        }

        v_flex()
            .debug_selector(|| "spec-page".into())
            .w_full()
            .px(px(PAGE_PAD))
            .pt(px(24.0))
            .pb(px(32.0))
            .gap(px(GAP))
            .child(self.render_crumbs(input, t, cx))
            .child(self.render_head(input, board, &owner, &revisions, width, t, cx))
            .child(lower)
            .when(self.spec.merged_open, |d| {
                d.child(self.render_merged(input, board, t, cx))
            })
            .into_any_element()
    }

    /// Where the page is, and the way out.
    fn render_crumbs(
        &self,
        input: &ProjectStudioInput,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let step = |id: &'static str, label: String, cx: &App| {
            div()
                .id(id)
                .flex_none()
                .cursor_pointer()
                .text_color(rgb(t.text_muted))
                .hover(|s| s.text_color(rgb(t.text_primary)))
                .text_size(ui_text(12.0, cx))
                .child(label)
        };
        let slash = || div().flex_none().text_color(rgb(t.text_muted)).child("/");
        h_flex()
            .w_full()
            .min_w_0()
            .gap(px(8.0))
            .text_size(ui_text(12.0, cx))
            .when(!self.history.is_empty(), |d| {
                d.child(
                    step("spec-back", "Back".into(), cx)
                        .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                )
                .child(slash())
            })
            .child(
                step("spec-close", self.close_label(cx), cx)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AgentStudioEvent::Close))),
            )
            .children(self.line_title(cx).map(|line| {
                h_flex()
                    .flex_none()
                    .gap(px(8.0))
                    .child(slash())
                    .child(quiet(line, t, cx))
            }))
            .child(slash())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(t.text_primary))
                    .child(input.title.clone()),
            )
            .child(div().flex_1())
            .children(self.error.clone().map(|e| {
                div()
                    .min_w_0()
                    .max_w(px(420.0))
                    .truncate()
                    .text_color(rgb(t.warning))
                    .child(e)
            }))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_head(
        &self,
        input: &ProjectStudioInput,
        board: &SpecBoard,
        owner: &Owner,
        revisions: &[Revision],
        width: f32,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let run = input.run.as_ref();
        let inner = (width - 2.0 * (PAGE_PAD + CARD_PAD)).max(COLUMN_MIN);
        let change = self.change();
        let no_spec = self.no_spec();
        let detail = change.unwrap_or_default();
        let (done, all) = board.progress();
        let word = done_word(run);

        let title = div()
            .flex()
            .flex_wrap()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(12.0))
                    .child(icon_tile(
                        if no_spec {
                            "icons/kanban.svg"
                        } else {
                            "icons/file-text.svg"
                        },
                        t.text_primary,
                        36.0,
                        t,
                    ))
                    .child(div().min_w_0().max_w(px(480.0)).child(title_block(
                        input.title.clone(),
                        detail,
                        15.0,
                        t,
                        cx,
                    )))
                    .child(div().flex_none().ml(px(16.0)).map(|d| {
                        if no_spec {
                            // The stages are a spec's.
                            d.debug_selector(|| "spec-none".into()).child(state_pill(
                                "No spec",
                                Tone::Quiet,
                                t,
                                cx,
                            ))
                        } else {
                            d.child(stage_dots(board.stage as usize, board.stage.label(), t, cx))
                        }
                    })),
            )
            .when(all > 0, |d| {
                d.child(big_number(format!("parts {word}"), done, Some(all), t, cx))
            });

        let problem = run.and_then(|r| r.last_error.clone());
        card(t)
            .child(title)
            .child(self.render_tree(input, board, owner, revisions, inner, t, cx))
            .children(problem.map(|e| {
                div()
                    .w_full()
                    .truncate()
                    .text_size(ui_text(12.0, cx))
                    .text_color(rgb(t.warning))
                    .child(format!("The build hit a problem: {e}"))
            }))
            .when(
                run.is_some_and(ProjectRun::waits_for_wireframe_review),
                |d| {
                    d.child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .flex_wrap()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(ui_text(13.0, cx))
                                    .text_color(rgb(t.warning))
                                    .child("The build waits for you to approve the wireframe"),
                            )
                            .child(self.page_button(
                                "spec-wireframe",
                                "Review the wireframe",
                                true,
                                |this, _, cx| this.show_wireframe(cx),
                                t,
                                cx,
                            )),
                    )
                },
            )
            .child(self.render_whole(input, board, inner, t, cx))
            .into_any_element()
    }

    /// Owner, builder, and a column for every part someone is on.
    #[allow(clippy::too_many_arguments)]
    fn render_tree(
        &self,
        input: &ProjectStudioInput,
        board: &SpecBoard,
        owner: &Owner,
        revisions: &[Revision],
        inner: f32,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let run = input.run.as_ref();
        let factory = self.factory(cx);
        let why = self.spec_root(factory.as_deref(), cx).err();
        let owner_node = div()
            .id("spec-owner-node")
            .debug_selector(|| "spec-owner-node".into())
            .flex_none()
            .max_w_full()
            .child(
                tree_node(
                    "icons/edit.svg",
                    SPEC_AGENT,
                    owner.said.clone().unwrap_or_default(),
                    owner.pill.1,
                    match owner.session {
                        Some(_) => state_pill(owner.pill.0, owner.pill.1, t, cx).into_any_element(),
                        None => self.start_owner_button("spec-tree-start-owner", why, t, cx),
                    },
                    t,
                    cx,
                )
                .w(px(312.0))
                .max_w_full(),
            )
            .when_some(owner.session.clone(), |d, id| {
                tip(d, "Open its terminal")
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.88))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act(StudioAction::FocusSession(id.clone()), window, cx)
                    }))
            });

        let lead = self.builder(input, cx);
        let busy = run.map_or(0, |r| {
            r.tickets.iter().filter(|t| t.phase.is_working()).count()
        });
        let (state, tone): (String, Tone) = match run.map(|r| r.status) {
            Some(RunStatus::Paused) => ("Paused".into(), Tone::Quiet),
            Some(RunStatus::Stopped) => ("Stopped".into(), Tone::Quiet),
            Some(RunStatus::Done) => ("Done".into(), Tone::Done),
            Some(RunStatus::Failed) => ("Failed".into(), Tone::Failed),
            _ if lead.pill.1 != Tone::NeedsYou && busy > 0 => {
                (count_of(busy, "agent", "agents"), Tone::Running)
            }
            _ => (lead.pill.0.into(), lead.pill.1),
        };
        // Always one click away, unless the build is over.
        let offer = lead.session.is_none() && !run.is_some_and(|r| r.status == RunStatus::Done);
        let builder_right = if offer {
            self.start_builder_button("spec-start-builder", t, cx)
        } else {
            state_pill(state, tone, t, cx).into_any_element()
        };
        let builder_node = div()
            .id("spec-builder-node")
            .debug_selector(|| "spec-builder-node".into())
            .flex_none()
            .max_w_full()
            .child(
                tree_node(
                    ORCHESTRATOR_ICON,
                    "Builder",
                    lead.said.clone().unwrap_or_else(|| "Orchestrator".into()),
                    tone,
                    builder_right,
                    t,
                    cx,
                )
                .w(px(300.0))
                .max_w_full(),
            )
            .when_some(lead.session.clone(), |d, id| {
                tip(d, "Open its terminal")
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.88))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act(StudioAction::FocusSession(id.clone()), window, cx)
                    }))
            });

        let line = with_alpha(t.text_primary, 0.30);
        let top = if self.no_spec() {
            h_flex().w_full().justify_center().child(builder_node)
        } else if inner >= TREE_WIDE {
            // The builder in the middle, where the wires start.
            let wire = || div().flex_1().border_t_1().border_color(line);
            div()
                .flex()
                .w_full()
                .items_center()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .justify_end()
                        .child(owner_node)
                        .child(h_flex().flex_none().w(px(32.0)).child(wire())),
                )
                .child(builder_node)
                .child(div().flex_1())
        } else {
            v_flex()
                .w_full()
                .items_center()
                .child(owner_node)
                .child(div().h(px(14.0)).border_l_1().border_color(line))
                .child(builder_node)
        };

        // ── The columns ──
        let of = |s: Standing| board.parts.iter().filter(move |p| p.standing == s);
        let active: Vec<&Part> = of(Standing::NeedsYou)
            .chain(of(Standing::Building))
            .collect();
        let next: Vec<&Part> = of(Standing::Next).collect();
        let columns = columns_in(inner);
        let fits = parts_shown(active.len(), !next.is_empty(), columns);
        let shown = if self.spec.all_parts {
            active.len()
        } else {
            fits
        };
        let mut cols: Vec<(Tone, Div)> = active[..shown]
            .iter()
            .map(|p| self.render_part(p, input, revisions, t, cx))
            .collect();
        if !next.is_empty() {
            cols.push((Tone::Quiet, self.render_next(&next, run, t, cx)));
        }
        if cols.is_empty() {
            return v_flex()
                .w_full()
                .child(top)
                .child(wires("spec-wires", &[Tone::Quiet], COLUMN_GAP, false, t))
                .child(
                    inset(t).w_full().child(
                        quiet(self.nothing_at_work(run, board), t, cx)
                            .debug_selector(|| "spec-nothing".into())
                            .text_center(),
                    ),
                )
                .into_any_element();
        }
        let per_row = cols.len().min(columns);
        let tones: Vec<Tone> = cols.iter().take(per_row).map(|(tone, _)| *tone).collect();
        let mut rows: Vec<Div> = Vec::new();
        let mut in_row = per_row;
        for (_, col) in cols {
            if in_row == per_row {
                rows.push(div().flex().w_full().gap(px(COLUMN_GAP)));
                in_row = 0;
            }
            if let Some(row) = rows.pop() {
                rows.push(row.child(col.flex_1()));
            }
            in_row += 1;
        }
        // A short last row keeps its columns as wide as the ones above.
        if let Some(mut row) = rows.pop() {
            for _ in in_row..per_row {
                row = row.child(div().flex_1().min_w_0().px(px(14.0)));
            }
            rows.push(row);
        }
        let more = active.len() - fits;
        v_flex()
            .w_full()
            .child(top)
            .child(wires("spec-wires", &tones, COLUMN_GAP, busy > 0, t))
            .child(v_flex().w_full().gap(px(COLUMN_GAP)).children(rows))
            .when(more > 0, |d| {
                let label = if self.spec.all_parts {
                    "Show fewer".to_string()
                } else {
                    format!("Show {} at work", count_of(more, "more part", "more parts"))
                };
                d.child(
                    h_flex()
                        .w_full()
                        .justify_center()
                        .pt(px(12.0))
                        .child(self.page_button(
                            "spec-more-parts",
                            label,
                            false,
                            |this, _, _| this.spec.all_parts = !this.spec.all_parts,
                            t,
                            cx,
                        )),
                )
            })
            .into_any_element()
    }

    /// What to say under the builder when no part is at work or ready.
    fn nothing_at_work(&self, run: Option<&ProjectRun>, board: &SpecBoard) -> String {
        if !self.run.loaded && self.error.is_none() {
            return "Reading the project".into();
        }
        if self.project.as_ref().is_some_and(|c| !c.has_project()) {
            return "No tickets yet".into();
        }
        if board.parts.is_empty() {
            return "No tickets yet".into();
        }
        let held = board.count(Standing::Held);
        if held > 0 {
            return format!(
                "{} on others to finish",
                count_of(held, "part waits", "parts wait")
            );
        }
        match run.map(|r| r.qa.phase) {
            Some(QaPhase::Passed) => "Every part is done and QA passed".into(),
            Some(QaPhase::Testing) => "Every part is done, QA is testing".into(),
            _ => "Every part is done".into(),
        }
    }

    /// One part someone is on: its pull request, checks and what is said of
    /// it, with the one thing to do.
    fn render_part(
        &self,
        p: &Part,
        input: &ProjectStudioInput,
        revisions: &[Revision],
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> (Tone, Div) {
        let run = input.run.as_ref();
        let ticket = run.and_then(|r| r.ticket(&p.key));
        let phase = ticket.map(|t| t.phase).unwrap_or_default();
        let session = ticket
            .and_then(|t| t.session.as_ref())
            .and_then(|s| input.sessions.get(s));
        let question = session.and_then(|s| s.question.as_ref()).is_some();
        let failed = phase == TicketPhase::Failed && p.standing == Standing::NeedsYou;
        let (state, tone) = match p.standing {
            Standing::NeedsYou if failed => ("Failed", Tone::Failed),
            Standing::NeedsYou => ("Asks you", Tone::NeedsYou),
            _ => match phase {
                TicketPhase::InReview => ("In review", Tone::Running),
                TicketPhase::External => ("Elsewhere", Tone::Quiet),
                TicketPhase::Starting => ("Starting", Tone::Running),
                _ if run.is_none() => ("In progress", Tone::Running),
                _ => ("Building", Tone::Running),
            },
        };

        // ── The rows: only what is known ──
        type Row = (&'static str, String, String, String, Tone, Option<String>);
        let mut rows: Vec<Row> = Vec::new();
        if let Some(pr) = &p.pr {
            rows.push((
                "icons/git-pull-request.svg",
                pr.number
                    .map_or_else(|| "Pull request".to_string(), |n| format!("#{n}")),
                String::new(),
                match phase {
                    _ if pr.merged => "Merged",
                    TicketPhase::InReview => "Open",
                    _ => "",
                }
                .into(),
                Tone::Quiet,
                Some(pr.url.clone()),
            ));
            if let Some(ci) = &pr.ci {
                let (right, tone) = match ci.status {
                    CiStatus::Failure => (format!("{} failed", ci.failed), Tone::Failed),
                    CiStatus::Success => (format!("{} of {}", ci.passed, ci.total), Tone::Done),
                    CiStatus::Pending => (format!("{} of {}", ci.passed, ci.total), Tone::Quiet),
                };
                rows.push((
                    "icons/check.svg",
                    "Checks".into(),
                    String::new(),
                    right,
                    tone,
                    None,
                ));
            }
        } else if let Some(branch) = ticket.map(|t| &t.branch).filter(|b| !b.is_empty()) {
            rows.push((
                "icons/git-branch.svg",
                branch.clone(),
                String::new(),
                String::new(),
                Tone::Quiet,
                None,
            ));
        }
        if revisions
            .iter()
            .any(|r| r.holds_merge(&p.key, p.worker.is_some()))
        {
            rows.push((
                "icons/history.svg",
                "Spec change".into(),
                "holds the merge".into(),
                String::new(),
                Tone::Quiet,
                None,
            ));
        }
        match (&p.line, p.standing) {
            (Some(line), Standing::NeedsYou) => rows.push((
                "icons/bell.svg",
                line.clone(),
                String::new(),
                String::new(),
                Tone::Quiet,
                None,
            )),
            (Some(line), _) if phase == TicketPhase::InReview => rows.push((
                "icons/eye.svg",
                "Review".into(),
                line.clone(),
                String::new(),
                Tone::Quiet,
                None,
            )),
            (Some(line), _) => rows.push((
                "icons/info.svg",
                line.clone(),
                String::new(),
                String::new(),
                Tone::Quiet,
                None,
            )),
            (None, _) if rows.is_empty() => rows.push((
                "icons/info.svg",
                sentence(p.step),
                String::new(),
                String::new(),
                Tone::Quiet,
                None,
            )),
            (None, _) => {}
        }

        let steer = run.is_some_and(|r| r.status.is_active() || r.status == RunStatus::Failed);
        let button = if failed && steer {
            Some(self.act_button(
                format!("spec-part-retry-{}", p.key),
                "Retry",
                true,
                StudioAction::Run(RunControl::Retry {
                    ticket: p.key.clone(),
                }),
                t,
                cx,
            ))
        } else if let Some(worker) = &p.worker {
            let label = if p.standing == Standing::NeedsYou && question {
                "Answer"
            } else {
                "Terminal"
            };
            Some(self.act_button(
                format!("spec-part-terminal-{}", p.key),
                label,
                p.standing == Standing::NeedsYou,
                StudioAction::FocusSession(worker.clone()),
                t,
                cx,
            ))
        } else if !p.url.is_empty() {
            Some(self.act_button(
                format!("spec-part-ticket-{}", p.key),
                "Ticket",
                false,
                StudioAction::OpenUrl(p.url.clone()),
                t,
                cx,
            ))
        } else {
            None
        };

        let detail = if p.from_qa {
            format!("{}, from QA", p.key)
        } else {
            p.key.clone()
        };
        let head = h_flex()
            .id(SharedString::from(format!("spec-part-{}", p.key)))
            .min_w_0()
            .gap(px(12.0))
            .child(icon_tile("icons/bot.svg", t.text_primary, 36.0, t))
            .child(title_block(p.title.clone(), detail, 14.0, t, cx));
        // The head opens the terminal too, for a part whose button is not it.
        let head = match &p.worker {
            Some(worker) => {
                let worker = worker.clone();
                tip(head, format!("{}\nOpen its terminal", p.title))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act(StudioAction::FocusSession(worker.clone()), window, cx)
                    }))
            }
            None => tip(head, p.title.clone()),
        };
        let last = rows.len().saturating_sub(1);
        let kids = v_flex()
            .w_full()
            .mt(px(-6.0))
            .children(rows.into_iter().enumerate().map(
                |(i, (icon, label, detail, right, tone, url))| {
                    let whole = if detail.is_empty() {
                        label.clone()
                    } else {
                        format!("{label}: {detail}")
                    };
                    let row = div()
                        .id(SharedString::from(format!("spec-part-{}-{i}", p.key)))
                        .w_full()
                        .child(branch_row(
                            icon,
                            label,
                            detail,
                            right,
                            tone,
                            i == last,
                            t,
                            cx,
                        ));
                    match url {
                        Some(url) => tip(row, "Open the pull request")
                            .cursor_pointer()
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                        None => tip(row, whole),
                    }
                },
            ));
        let wire = match tone {
            Tone::NeedsYou | Tone::Failed => tone,
            _ => Tone::Quiet,
        };
        (
            wire,
            inset(t).child(head).child(kids).child(foot(
                state_pill(state, tone, t, cx),
                button.map(|b| b.into_any_element()),
                t,
            )),
        )
    }

    /// The parts that are ready, and starting one ahead of its turn.
    fn render_next(
        &self,
        next: &[&Part],
        run: Option<&ProjectRun>,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Div {
        let steer = run.is_some_and(|r| r.status.is_active());
        let picked = self
            .spec
            .next_pick
            .as_ref()
            .filter(|k| next.iter().any(|p| p.key == **k))
            .cloned()
            .or_else(|| next.first().map(|p| p.key.clone()));
        let detail = match run {
            None => String::new(),
            Some(r) => match (&r.wireframe_gate, r.status) {
                (Some(why), _) => sentence(why),
                (None, RunStatus::Running) => String::new(),
                (None, s) => sentence(s.label()),
            },
        };
        let mut shown: Vec<&Part> = next.iter().take(NEXT_SHOWN).copied().collect();
        // The picked one stays in sight when the order changes.
        if let Some(p) = next.iter().find(|p| Some(&p.key) == picked.as_ref())
            && !shown.iter().any(|s| s.key == p.key)
            && let Some(last) = shown.last_mut()
        {
            *last = p;
        }
        let rest = next.len() - shown.len();
        let last = shown.len().saturating_sub(1);
        let choose = steer && next.len() > 1;
        let rows = shown.into_iter().enumerate().map(|(i, p)| {
            let key = p.key.clone();
            let on = Some(&p.key) == picked.as_ref();
            let row = div()
                .id(SharedString::from(format!("spec-next-{}", p.key)))
                .debug_selector(|| format!("spec-next-{}", p.key))
                .w_full()
                .child(branch_row(
                    "icons/kanban.svg",
                    p.title.clone(),
                    "",
                    p.key.clone(),
                    Tone::Quiet,
                    i == last && rest == 0,
                    t,
                    cx,
                ));
            if !choose {
                return tip(row, p.title.clone());
            }
            tip(row, format!("{}\nPick it to start now", p.title))
                .cursor_pointer()
                .when(!on, |d| d.opacity(0.75))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.spec.next_pick = Some(key.clone());
                    cx.notify();
                }))
        });
        let kids = v_flex()
            .w_full()
            .mt(px(-6.0))
            .children(rows.collect::<Vec<_>>())
            .when(rest > 0, |d| {
                d.child(branch_row(
                    "icons/more-horizontal.svg",
                    format!("{rest} more"),
                    "",
                    "",
                    Tone::Quiet,
                    true,
                    t,
                    cx,
                ))
            });
        let button = picked.filter(|_| steer).map(|key| {
            let label = if next.len() > 1 {
                format!("Start {key}")
            } else {
                "Start now".to_string()
            };
            tip(
                self.act_button(
                    "spec-start-now",
                    label,
                    false,
                    StudioAction::Run(RunControl::StartNow { ticket: key }),
                    t,
                    cx,
                ),
                "Start an agent on it",
            )
            .into_any_element()
        });
        inset(t)
            .debug_selector(|| "spec-next-up".into())
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(12.0))
                    .child(icon_tile("icons/clock.svg", t.text_primary, 36.0, t))
                    .child(title_block("Next up", detail, 14.0, t, cx)),
            )
            .child(kids)
            .child(foot(
                state_pill(
                    count_of(next.len(), "part waits", "parts wait"),
                    Tone::Quiet,
                    t,
                    cx,
                ),
                button,
                t,
            ))
    }

    /// The whole as one bar, with what steers it.
    fn render_whole(
        &self,
        input: &ProjectStudioInput,
        board: &SpecBoard,
        inner: f32,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let run = input.run.as_ref();
        let in_review = board
            .parts
            .iter()
            .filter(|p| p.standing == Standing::Building)
            .filter(|p| {
                run.and_then(|r| r.ticket(&p.key))
                    .is_some_and(|t| t.phase == TicketPhase::InReview)
            })
            .count();
        let segments = [
            (
                sentence(done_word(run)),
                board.count(Standing::Done),
                t.text_primary,
            ),
            ("In review".into(), in_review, Tone::Running.color(t)),
            (
                "Building".into(),
                board.count(Standing::Building) - in_review,
                tint_color(card_bg(t), Tone::Running.color(t), 0.55),
            ),
            (
                "Needs you".into(),
                board.count(Standing::NeedsYou),
                t.warning,
            ),
            ("Next up".into(), board.count(Standing::Next), t.text_muted),
            (
                "Held".into(),
                board.count(Standing::Held),
                tint_color(card_bg(t), t.text_muted, 0.45),
            ),
        ]
        .into_iter()
        .map(|(label, count, color): (String, usize, u32)| Segment {
            label: label.into(),
            count,
            color,
        })
        .collect();

        let steer = match run.map(|r| r.status) {
            Some(RunStatus::Running) => Some(("Pause", RunControl::Pause)),
            Some(RunStatus::Paused | RunStatus::Stopped | RunStatus::Failed) => {
                Some(("Resume", RunControl::Resume))
            }
            _ => None,
        };
        let has_project = self.project.as_ref().is_some_and(StudioCentre::has_project);
        let buttons = h_flex()
            .flex_wrap()
            .justify_end()
            .gap(px(8.0))
            .when(has_project || self.speaks(cx).is_some(), |d| {
                d.child(self.page_button(
                    "spec-map",
                    "Map",
                    false,
                    |this, _, cx| this.show_map(cx),
                    t,
                    cx,
                ))
            })
            .children(steer.map(|(label, control)| {
                self.act_button(
                    "spec-steer",
                    label,
                    false,
                    StudioAction::Run(control),
                    t,
                    cx,
                )
            }))
            .children(self.spec_doc().map(|(root_key, path)| {
                self.page_button(
                    "spec-read",
                    "Read the spec",
                    false,
                    move |this, _, cx| {
                        this.leave_for(
                            okena_workspace::requests::WorkbenchRequest::OpenLibraryDoc {
                                root_key: root_key.clone(),
                                path: path.clone(),
                            },
                            cx,
                        )
                    },
                    t,
                    cx,
                )
            }));
        v_flex()
            .w_full()
            .gap(px(12.0))
            .when(!board.parts.is_empty(), |d| {
                d.child(segment_bar(segments, t, cx))
            })
            // Beside the bar's legend where both fit.
            .child(
                buttons.when(inner >= LEGEND_WIDE && !board.parts.is_empty(), |d| {
                    d.mt(px(-34.0))
                }),
            )
            .into_any_element()
    }

    /// Everyone to talk to about the spec, and what its owner changed in it.
    fn render_agents_card(
        &self,
        input: &ProjectStudioInput,
        owner: &Owner,
        revisions: &[Revision],
        factory: Option<&FactoryState>,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Div {
        let agents = self.agents(input, owner, cx);
        // A new one starts on this machine, so beside one that is here.
        let here: Vec<SpecAgent> = {
            let ws = self.ctx.workspace.read(cx);
            let machine = self.ctx.client.connection_id();
            let is_here = |a: &&SpecAgent| {
                let on = a.session.as_ref().and_then(|s| ws.project(s));
                on.and_then(|p| p.connection_id.as_deref())
                    .is_none_or(|c| c == machine)
            };
            agents.iter().filter(is_here).cloned().collect()
        };
        let beside = beside(&here, input);
        let add = if self.spec.adding {
            off_button("spec-new-agent-off", "Starting", t, cx).into_any_element()
        } else {
            tip(
                self.page_button(
                    "spec-new-agent",
                    "New agent",
                    false,
                    move |this, _, cx| this.new_agent(beside.clone(), cx),
                    t,
                    cx,
                ),
                "Start another agent here and talk to it in its terminal",
            )
            .into_any_element()
        };
        let why = self.spec_root(factory, cx).err();
        let no_builder = !agents
            .iter()
            .any(|a| a.role == AgentRole::Builder && a.session.is_some());
        let rows: Vec<AnyElement> = agents
            .iter()
            .enumerate()
            .map(|(i, a)| {
                self.render_agent_row(
                    i,
                    a,
                    here.iter().any(|h| h.session == a.session),
                    no_builder,
                    why,
                    t,
                    cx,
                )
            })
            .collect();

        let (waiting, past): (Vec<&Revision>, Vec<&Revision>) =
            revisions.iter().partition(|r| r.needs_you());
        // One that waits is news; the rest is history, on request.
        let folded = !self.spec.all_revisions;
        let shown = if folded { 0 } else { past.len() };
        let list: Vec<AnyElement> = waiting
            .iter()
            .chain(&past[..shown])
            .enumerate()
            .map(|(i, r)| self.render_revision_row(r, i == 0, t, cx))
            .collect();

        card(t)
            .child(card_head(
                if self.no_spec() {
                    "Agents"
                } else {
                    "Agents on this spec"
                },
                "",
                Some(add),
                t,
                cx,
            ))
            .child(v_flex().w_full().mt(px(-6.0)).children(rows))
            .when(!list.is_empty(), |d| {
                d.child(
                    v_flex()
                        .w_full()
                        .pt(px(14.0))
                        .border_t_1()
                        .border_color(rule(t))
                        .child(
                            quiet("Changes to the spec, by the spec agent", t, cx)
                                .debug_selector(|| "spec-revisions".into())
                                .font_weight(FontWeight::MEDIUM),
                        )
                        .children(list),
                )
            })
            .children(self.render_notes(factory, t, cx))
            .when(!past.is_empty(), |d| {
                let label = if folded {
                    count_of(past.len(), "earlier spec change", "earlier spec changes")
                } else {
                    "Show fewer".to_string()
                };
                d.child(h_flex().child(self.page_button(
                    "spec-all-revisions",
                    label,
                    false,
                    |this, _, _| this.spec.all_revisions = !this.spec.all_revisions,
                    t,
                    cx,
                )))
            })
    }

    /// What the agents on the spec shared with each other last.
    fn render_notes(
        &self,
        factory: Option<&FactoryState>,
        t: &ThemeColors,
        cx: &App,
    ) -> Option<Div> {
        let work = format!("change:{}", self.change()?);
        let now = okena_ui::ago::now_millis();
        let rows: Vec<Div> = factory?
            .notes_of(&work)
            .take(NOTES_SHOWN)
            .map(|n| {
                let ago = okena_ui::ago::format_ago(n.at.max(0) as u64 * 1000, now);
                v_flex()
                    .w_full()
                    .min_w_0()
                    .pt(px(8.0))
                    .child(quiet(format!("{}, {ago}", n.name), t, cx))
                    .child(
                        div()
                            .text_size(ui_text(13.0, cx))
                            .text_color(rgb(t.text_primary))
                            .line_clamp(4)
                            .child(n.text.clone()),
                    )
            })
            .collect();
        (!rows.is_empty()).then(|| {
            v_flex()
                .w_full()
                .pt(px(14.0))
                .border_t_1()
                .border_color(rule(t))
                .child(
                    quiet("What they told each other", t, cx)
                        .debug_selector(|| "spec-notes".into())
                        .font_weight(FontWeight::MEDIUM),
                )
                .children(rows)
        })
    }

    /// One agent: a click anywhere on it opens its terminal. `why` is what
    /// keeps an owner from being started.
    #[allow(clippy::too_many_arguments)]
    fn render_agent_row(
        &self,
        i: usize,
        a: &SpecAgent,
        here: bool,
        no_builder: bool,
        why: Option<&'static str>,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = match a.role {
            AgentRole::Owner => "owner".to_string(),
            AgentRole::Builder => "builder".to_string(),
            // After the builder, and the spec's agent where there is a spec.
            AgentRole::Other => format!("other-{}", i - if self.no_spec() { 1 } else { 2 }),
        };
        let button = match (&a.session, a.role) {
            (Some(session), _) => Some(
                self.act_button(
                    format!("spec-open-{key}"),
                    "Open",
                    a.pill.1 == Tone::NeedsYou,
                    StudioAction::FocusSession(session.clone()),
                    t,
                    cx,
                )
                .into_any_element(),
            ),
            (None, AgentRole::Owner) => {
                Some(self.start_owner_button("spec-start-owner", why, t, cx))
            }
            (None, AgentRole::Builder) => {
                Some(self.start_builder_button("spec-row-start-builder", t, cx))
            }
            (None, _) => None,
        };
        // While there is no builder, an agent that is there can be it.
        let make = a
            .session
            .clone()
            .filter(|_| no_builder && here && a.role == AgentRole::Other && !self.sending)
            .map(|id| {
                tip(
                    self.page_button(
                        format!("spec-make-builder-{key}"),
                        "Make builder",
                        false,
                        move |this, window, cx| this.open_builder(Some(id.clone()), window, cx),
                        t,
                        cx,
                    ),
                    "Make it the orchestrator of this work",
                )
            });
        let row = h_flex()
            .id(SharedString::from(format!("spec-agent-{key}")))
            .debug_selector(move || format!("spec-agent-{key}"))
            .w_full()
            .min_w_0()
            .gap(px(12.0))
            .py(px(10.0))
            .when(i > 0, |d| d.border_t_1().border_color(rule(t)))
            .child(icon_tile(a.icon, a.pill.1.color(t), 36.0, t))
            .child(title_block(a.title.clone(), a.detail.clone(), 13.5, t, cx))
            .when(a.session.is_some(), |d| {
                d.child(state_pill(a.pill.0, a.pill.1, t, cx))
            })
            .children(make)
            .children(button);
        match a.session.clone() {
            Some(id) => tip(row, format!("{}\n{}\nOpen its terminal", a.title, a.detail))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(StudioAction::FocusSession(id.clone()), window, cx)
                }))
                .into_any_element(),
            None => row.into_any_element(),
        }
    }

    /// Starts the spec's agent; `why` is what keeps it from being started.
    fn start_owner_button(
        &self,
        id: &'static str,
        why: Option<&'static str>,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.sending {
            return off_button("spec-start-owner-off", "Starting", t, cx).into_any_element();
        }
        if let Some(why) = why {
            return tip(off_button("spec-start-owner-off", "Start", t, cx), why).into_any_element();
        }
        self.page_button(
            id,
            "Start",
            false,
            |this, window, cx| this.open_owner(window, cx),
            t,
            cx,
        )
        .into_any_element()
    }

    fn start_builder_button(
        &self,
        id: &'static str,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.sending {
            return off_button("spec-start-builder-off", "Starting", t, cx).into_any_element();
        }
        self.page_button(
            id,
            "Start",
            true,
            |this, window, cx| this.open_builder(None, window, cx),
            t,
            cx,
        )
        .into_any_element()
    }

    fn render_revision_row(
        &self,
        r: &Revision,
        first: bool,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (done, all) = r.progress();
        let through = format!("{done} of {} confirmed", count_of(all, "part", "parts"));
        let (mark, state) = match r.status {
            RevisionStatus::Proposed => (Mark::NeedsYou, "waits for your yes".to_string()),
            RevisionStatus::Agreed if r.needs_you() => (Mark::NeedsYou, "a part needs you".into()),
            RevisionStatus::Agreed if r.outstanding() => (Mark::Running, through),
            RevisionStatus::Agreed => (Mark::Done, "agreed".into()),
            RevisionStatus::Rejected => (Mark::Open, "rejected".into()),
            RevisionStatus::Withdrawn => (Mark::Open, "taken back".into()),
            RevisionStatus::Unknown => (Mark::Open, "unknown".into()),
        };
        let yours = mark == Mark::NeedsYou;
        let id = r.id.clone();
        let button = self.page_button(
            format!("spec-revision-{}", r.number),
            if yours { "Review" } else { "View" },
            yours,
            move |this, _, cx| this.show_page(StudioPage::Revision(id.clone()), cx),
            t,
            cx,
        );
        check_row(
            mark,
            r.summary.clone(),
            sentence(&state),
            Some(button.into_any_element()),
            first,
            t,
            cx,
        )
        .into_any_element()
    }

    fn render_asks_card(&self, board: &SpecBoard, t: &ThemeColors, cx: &mut Context<Self>) -> Div {
        let asks = asks(self.spec.status.as_ref(), board);
        let done = asks.iter().filter(|a| a.mark == Mark::Done).count();
        let shown: Vec<usize> = if self.spec.all_asks {
            (0..asks.len()).collect()
        } else {
            asks_shown(&asks)
        };
        let rows: Vec<AnyElement> = shown
            .into_iter()
            .enumerate()
            .filter_map(|(n, i)| asks.get(i).map(|a| (n, i, a)))
            .map(|(n, i, a)| {
                let row = div()
                    .id(SharedString::from(format!("spec-ask-{i}")))
                    .w_full()
                    .child(check_row(
                        a.mark,
                        a.title.clone(),
                        a.detail.clone(),
                        None,
                        n == 0,
                        t,
                        cx,
                    ));
                match a.url.clone() {
                    Some(url) => tip(row, format!("{}\nOpen the ticket", a.title))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                    None => tip(row, a.title.clone()),
                }
                .into_any_element()
            })
            .collect();
        card(t)
            .child(card_head(
                if self.no_spec() {
                    "Tickets"
                } else {
                    "What the spec asks for"
                },
                "",
                (!asks.is_empty()).then(|| {
                    state_pill(format!("{done} of {}", asks.len()), Tone::Quiet, t, cx)
                        .into_any_element()
                }),
                t,
                cx,
            ))
            .child(if rows.is_empty() {
                quiet(
                    if self.no_spec() {
                        "No tickets yet"
                    } else {
                        "Nothing is written down yet"
                    },
                    t,
                    cx,
                )
            } else {
                v_flex().w_full().mt(px(-6.0)).children(rows)
            })
            .when(asks.len() > ASKS_SHOWN, |d| {
                let label = if self.spec.all_asks {
                    "Show fewer".to_string()
                } else {
                    format!("Show all {}", asks.len())
                };
                d.child(h_flex().mt_auto().child(self.page_button(
                    "spec-all-asks",
                    label,
                    false,
                    |this, _, _| this.spec.all_asks = !this.spec.all_asks,
                    t,
                    cx,
                )))
            })
    }

    /// QA, what it found, and the person's yes at the end.
    fn render_verify_card(
        &self,
        input: &ProjectStudioInput,
        board: &SpecBoard,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Div {
        let run = input.run.as_ref();
        let tickets: &[RunTicket] = run.map_or(&input.tickets, |r| &r.tickets);
        let verify = tickets.iter().find(|t| t.role == TicketRole::Verify);
        let session = run
            .and_then(|r| r.qa.session.as_ref())
            .and_then(|s| input.sessions.get(s));
        let plan: Option<&VerificationRun> =
            session.and_then(|s| s.runs.iter().max_by_key(|r| r.created_at));
        let mut rows: Vec<AnyElement> = Vec::new();

        // ── QA ──
        let (mark, state) = match run {
            None => (Mark::Open, "after the last part".to_string()),
            Some(r) => {
                let round = format!("round {} of {}", r.qa.rounds, r.spec.max_qa_rounds);
                match r.qa.phase {
                    QaPhase::Waiting if r.qa.rounds == 0 => {
                        (Mark::Open, "after the last part".to_string())
                    }
                    QaPhase::Waiting => (Mark::Open, "again after the fixes".to_string()),
                    QaPhase::Testing => (Mark::Running, round),
                    QaPhase::Passed => (Mark::Done, format!("passed in round {}", r.qa.rounds)),
                    QaPhase::Failed => (Mark::Running, format!("{round} failed, being fixed")),
                    QaPhase::Abandoned => (Mark::NeedsYou, "stopped without a verdict".into()),
                    QaPhase::GaveUp => (
                        Mark::NeedsYou,
                        format!("failed {}", count_of(r.qa.rounds as usize, "time", "times")),
                    ),
                    QaPhase::Unknown => (Mark::Open, "unknown".into()),
                }
            }
        };
        let built = run.is_some_and(|r| {
            r.status == RunStatus::Running
                && r.verify().is_some()
                && r.tickets
                    .iter()
                    .all(|t| t.role == TicketRole::Verify || t.phase.unblocks())
        });
        // What the builder does by itself, for whoever does not wait for it.
        let start_qa = verify
            .filter(|_| built && run.is_some_and(|r| r.qa.phase == QaPhase::Waiting && !r.qa.asked))
            .map(|v| {
                self.act_button(
                    "spec-run-qa",
                    "Run QA",
                    true,
                    StudioAction::Run(RunControl::StartNow {
                        ticket: v.key.clone(),
                    }),
                    t,
                    cx,
                )
                .into_any_element()
            });
        let retry = run
            .is_some_and(|r| matches!(r.qa.phase, QaPhase::Abandoned | QaPhase::GaveUp))
            .then(|| {
                self.act_button(
                    "spec-retry-qa",
                    "Retry QA",
                    true,
                    StudioAction::Run(RunControl::RetryQa),
                    t,
                    cx,
                )
                .into_any_element()
            });
        let watch = session.filter(|s| !s.closed).map(|s| {
            self.act_button(
                "spec-qa-terminal",
                "Terminal",
                false,
                StudioAction::FocusSession(s.project_id.clone()),
                t,
                cx,
            )
            .into_any_element()
        });
        let no_qa = run.is_some() && verify.is_none();
        rows.push(
            if no_qa {
                check_row(
                    Mark::Open,
                    "No QA at the end",
                    "The project has no Verify ticket",
                    None,
                    true,
                    t,
                    cx,
                )
            } else {
                let detail = match verify {
                    Some(v) => format!("{}, {state}", v.key),
                    None => sentence(&state),
                };
                check_row(
                    mark,
                    if self.no_spec() {
                        "QA tests the work"
                    } else {
                        "QA tests every step in the spec"
                    },
                    detail,
                    retry.or(start_qa).or(watch),
                    true,
                    t,
                    cx,
                )
            }
            .into_any_element(),
        );

        // ── The plan's steps, when opened ──
        if let Some(plan) = plan.filter(|_| self.spec.plan_open) {
            rows.extend(plan.steps.iter().map(|s| {
                let (right, tone) = match s.state {
                    VerificationStepState::Passed => ("Passed", Tone::Done),
                    VerificationStepState::Failed => ("Failed", Tone::Failed),
                    VerificationStepState::Running => ("Running", Tone::Running),
                    VerificationStepState::Pending => ("", Tone::Quiet),
                    VerificationStepState::Skipped => ("Not run", Tone::Quiet),
                };
                step_row(s.title.clone(), right, tone, t, cx)
            }));
        } else if let Some(r) = run.filter(|r| {
            matches!(
                r.qa.phase,
                QaPhase::Failed | QaPhase::GaveUp | QaPhase::Waiting
            )
        }) {
            rows.extend(
                r.qa.failed_steps
                    .iter()
                    .map(|s| step_row(s.clone(), "Failed", Tone::Failed, t, cx)),
            );
        }

        // ── What it found ──
        let fixes: Vec<&Part> = board.parts.iter().filter(|p| p.from_qa).collect();
        if !no_qa && !fixes.is_empty() {
            let fixed = fixes
                .iter()
                .filter(|p| p.standing == Standing::Done)
                .count();
            let (mark, detail) = match fixes.len() {
                n if fixed == n => (
                    Mark::Done,
                    format!("{} fixed", count_of(n, "part", "parts")),
                ),
                n => (Mark::Running, format!("{fixed} of {n} fixed")),
            };
            rows.push(
                check_row(mark, "What QA found", detail, None, false, t, cx).into_any_element(),
            );
        }

        // ── The person ──
        let archived = self.spec.status.as_ref().is_some_and(|s| s.archived);
        let close = run.and_then(|r| r.close.session.as_ref().and_then(|s| input.sessions.get(s)));
        let (mark, detail) = if archived {
            (Mark::Done, "The spec is archived".to_string())
        } else if board.stage == Stage::Accept {
            (
                Mark::NeedsYou,
                run.and_then(|r| r.close_line())
                    .unwrap_or_else(|| "Every part is done and tested".into()),
            )
        } else {
            (Mark::Open, String::new())
        };
        let close_out = close.filter(|s| !s.closed && !archived).map(|s| {
            self.act_button(
                "spec-close-terminal",
                "Terminal",
                true,
                StudioAction::FocusSession(s.project_id.clone()),
                t,
                cx,
            )
            .into_any_element()
        });
        let close_now = run
            .is_some_and(|r| {
                r.status == RunStatus::Running
                    && r.change().is_some()
                    && r.qa.phase == QaPhase::Passed
                    && r.close.phase == ClosePhase::Waiting
                    && !r.close.asked
            })
            .then(|| {
                self.act_button(
                    "spec-close-out",
                    "Close the spec",
                    true,
                    StudioAction::Run(RunControl::Close),
                    t,
                    cx,
                )
                .into_any_element()
            });
        rows.push(
            check_row(
                mark,
                "You accept",
                detail,
                close_out.or(close_now),
                false,
                t,
                cx,
            )
            .into_any_element(),
        );

        let steps = plan.map(|p| {
            let through = p.steps.iter().filter(|s| s.state.is_finished()).count();
            format!("{through} of {} steps tested", p.steps.len())
        });
        let right = if plan.is_some() {
            Some(
                self.page_button(
                    "spec-test-plan",
                    if self.spec.plan_open {
                        "Hide plan"
                    } else {
                        "Test plan"
                    },
                    false,
                    |this, _, _| this.spec.plan_open = !this.spec.plan_open,
                    t,
                    cx,
                )
                .into_any_element(),
            )
        } else {
            verify.filter(|v| !v.url.is_empty()).map(|v| {
                self.act_button(
                    "spec-verify-ticket",
                    "Verify ticket",
                    false,
                    StudioAction::OpenUrl(v.url.clone()),
                    t,
                    cx,
                )
                .into_any_element()
            })
        };
        let done = board.count(Standing::Done);
        let word = done_word(run);
        card(t)
            .child(card_head("Verify", steps.unwrap_or_default(), right, t, cx))
            .child(v_flex().w_full().mt(px(-6.0)).children(rows))
            .when(done > 0, |d| {
                let label = if self.spec.merged_open {
                    "Hide"
                } else {
                    "Show"
                };
                d.child(
                    h_flex()
                        .mt_auto()
                        .w_full()
                        .justify_between()
                        .child(quiet(
                            count_of(done, &format!("{word} part"), &format!("{word} parts")),
                            t,
                            cx,
                        ))
                        .child(self.page_button(
                            "spec-merged",
                            label,
                            false,
                            |this, _, _| this.spec.merged_open = !this.spec.merged_open,
                            t,
                            cx,
                        )),
                )
            })
    }

    /// The finished parts, a line each.
    fn render_merged(
        &self,
        input: &ProjectStudioInput,
        board: &SpecBoard,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let word = done_word(input.run.as_ref());
        let rows = board
            .parts
            .iter()
            .filter(|p| p.standing == Standing::Done)
            .enumerate()
            .map(|(i, p)| {
                let pr = p.pr.as_ref().map(|pr| {
                    self.act_button(
                        format!("spec-merged-pr-{}", p.key),
                        pr.number
                            .map_or_else(|| "Pull request".to_string(), |n| format!("#{n}")),
                        false,
                        StudioAction::OpenUrl(pr.url.clone()),
                        t,
                        cx,
                    )
                    .into_any_element()
                });
                let mut detail = p.key.clone();
                if p.step == "skipped" {
                    detail.push_str(", skipped");
                }
                if let Some(line) = &p.line {
                    detail.push_str(&format!(", {line}"));
                }
                div()
                    .debug_selector(|| format!("spec-merged-{}", p.key))
                    .w_full()
                    .child(check_row(
                        Mark::Done,
                        p.title.clone(),
                        detail,
                        pr,
                        i == 0,
                        t,
                        cx,
                    ))
            })
            .collect::<Vec<_>>();
        card(t)
            .child(card_head(
                "Finished parts",
                sentence(&count_of(
                    rows.len(),
                    &format!("part {word}"),
                    &format!("parts {word}"),
                )),
                None,
                t,
                cx,
            ))
            .child(v_flex().w_full().mt(px(-6.0)).children(rows))
            .into_any_element()
    }
}

/// What a finished part is: merged only when the run carries its pull
/// requests that far, and none was left out.
fn done_word(run: Option<&ProjectRun>) -> &'static str {
    match run {
        Some(r)
            if r.spec.goal == LoopGoal::Merged
                && !r.tickets.iter().any(|t| t.phase == TicketPhase::Skipped) =>
        {
            "merged"
        }
        _ => "done",
    }
}

/// `text` with a capital first letter.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A step of the test plan, under QA's line.
fn step_row(
    title: String,
    right: &'static str,
    tone: Tone,
    t: &ThemeColors,
    cx: &App,
) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .gap(px(10.0))
        .pl(px(30.0))
        .pb(px(8.0))
        .text_size(ui_text_ms(cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(rgb(t.text_primary))
                .child(title),
        )
        .child(
            div()
                .flex_none()
                .text_color(rgb(tone.color(t)))
                .child(right),
        )
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    // Not `use super::*`: the gpui glob would shadow `#[test]` with
    // `gpui::test`, which expands into itself forever.
    use super::super::{AgentStudio, AgentStudioEvent, StudioPage};
    use super::{asks, asks_shown, columns_in, done_word, origin_at, parts_shown};
    use crate::settings::{GlobalSettings, SettingsState};
    use crate::theme::{AppTheme, GlobalTheme, ThemeMode};
    use crate::views::agent_session::InfoPanelContext;
    use crate::workspace::focus::FocusManager;
    use crate::workspace::state::{WindowId, Workspace, WorkspaceData};
    use gpui::{
        App, AppContext as _, Context, Entity, Modifiers, TestAppContext, VisualTestContext, px,
        size,
    };
    use okena_core::factory::{FactoryState, Revision, RevisionStatus};
    use okena_core::project_run::{
        ProjectRun, ProjectRunSpec, RunStatus, RunTicket, TicketPhase, TicketRole,
    };
    use okena_core::project_studio::StudioCentre;
    use okena_core::spec_board::{self, Stage};
    use okena_core::spec_work::{SpecChangeStatus, SpecGroup};
    use okena_workspace::request_broker::RequestBroker;
    use okena_workspace::requests::OverlayRequest;
    use serde_json::json;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    const LOCAL: &str = okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;

    fn ticket(key: &str, phase: TicketPhase) -> RunTicket {
        let mut t = RunTicket::new(format!("id-{key}"), key);
        t.title = format!("Part {key}, with a title much too long for the column it is drawn in");
        t.phase = phase;
        t
    }

    fn run() -> ProjectRun {
        let mut spec = ProjectRunSpec::new("linear", "p1");
        spec.change = Some("add-login".into());
        let mut run = ProjectRun::new("r1", spec, 0);
        let mut working = ticket("ENG-1", TicketPhase::InReview);
        working.session = Some("w1".into());
        working.pr_url = Some("https://github.com/acme/web/pull/42".into());
        let mut failed = ticket("ENG-2", TicketPhase::Failed);
        failed.reason = "its PR was closed".into();
        run.tickets = vec![
            working,
            failed,
            ticket("ENG-3", TicketPhase::Queued),
            ticket("ENG-4", TicketPhase::Queued),
            ticket("ENG-5", TicketPhase::Done),
        ];
        run
    }

    struct Page<'a> {
        studio: Entity<AgentStudio>,
        broker: Entity<RequestBroker>,
        /// How often the studio asked the window to leave it.
        left: Rc<RefCell<usize>>,
        cx: &'a mut VisualTestContext,
    }

    impl Page<'_> {
        fn shows(&mut self, selector: &'static str) -> bool {
            self.cx.debug_bounds(selector).is_some()
        }

        fn click(&mut self, selector: &'static str) {
            let at = self
                .cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} was painted"))
                .center();
            self.cx.simulate_click(at, Modifiers::default());
            self.cx.run_until_parked();
        }

        fn page(&mut self) -> StudioPage {
            self.studio.read_with(self.cx, |s, _| s.page.clone())
        }

        fn change(&mut self, f: impl FnOnce(&mut AgentStudio)) {
            self.studio.update(self.cx, |s, cx| {
                f(s);
                cx.notify();
            });
            self.cx.run_until_parked();
        }
    }

    /// A project studio in a window `width` wide, on `run`, over a worker's
    /// session `w1`. Its daemon does not answer.
    fn open(run: Option<ProjectRun>, width: f32, cx: &mut TestAppContext) -> Page<'_> {
        cx.update(init);
        let broker = cx.update(|cx| cx.new(|_| RequestBroker::new()));
        let left = Rc::new(RefCell::new(0));
        let (for_page, count) = (broker.clone(), left.clone());
        let (studio, vcx) = cx.add_window_view(|_, cx| {
            cx.subscribe(&cx.entity(), move |_, _, event: &AgentStudioEvent, _| {
                if matches!(event, AgentStudioEvent::Left) {
                    *count.borrow_mut() += 1;
                }
            })
            .detach();
            studio(run, for_page, cx)
        });
        vcx.simulate_resize(size(px(width), px(2400.0)));
        vcx.run_until_parked();
        let mut page = Page {
            studio,
            broker,
            left,
            cx: vcx,
        };
        // The frame after a resize, which a test does not get by itself: the
        // columns follow the width last painted.
        page.change(|_| {});
        page
    }

    fn init(cx: &mut App) {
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
        // The software factory is on.
        cx.set_global(okena_views_sidebar::GlobalFactory(
            [(LOCAL.to_string(), Default::default())].into(),
        ));
    }

    fn config(port: u16) -> okena_transport::RemoteConnectionConfig {
        serde_json::from_value(json!({
            "id": LOCAL, "name": "test", "host": "127.0.0.1", "port": port,
        }))
        .unwrap()
    }

    fn client(port: u16) -> okena_transport::remote_action::RemoteActionClient {
        okena_transport::remote_action::RemoteActionClient::new(config(port), "t".into())
    }

    fn studio(
        run: Option<ProjectRun>,
        request_broker: Entity<RequestBroker>,
        cx: &mut Context<AgentStudio>,
    ) -> AgentStudio {
        let mut data = WorkspaceData::empty();
        data.projects = vec![
            serde_json::from_value(json!({
                "id": format!("remote:{LOCAL}:w1"), "name": "ENG-1", "path": "/w/eng-1",
                "connection_id": LOCAL, "is_remote": true, "agent": {},
                "layout": { "type": "terminal", "terminal_id": "t1" },
            }))
            .unwrap(),
        ];
        let terminals: okena_terminal::TerminalsRegistry = Default::default();
        let manager = cx.new(|cx| {
            let mut m = okena_remote_client::RemoteConnectionManager::new(terminals.clone(), cx);
            m.add_connection(config(1), cx).unwrap();
            m
        });
        let ctx = InfoPanelContext {
            client: client(1),
            request_broker,
            workspace: cx.new(|_| Workspace::new(data)),
            focus_manager: cx.new(|_| FocusManager::new()),
            window_id: WindowId::Main,
            terminals,
            remote_manager: Some(manager),
        };
        let centre = StudioCentre {
            provider: "linear".into(),
            group_id: "p1".into(),
            title: "Login".into(),
            url: None,
            change: None,
        };
        let mut studio = AgentStudio::for_project(centre, ctx, false, cx);
        studio.run.run = run;
        studio.run.loaded = true;
        studio
    }

    fn revision(status: RevisionStatus) -> Revision {
        serde_json::from_value(json!({
            "id": "add-login/2", "root": "spec:store:plans", "change": "add-login",
            "number": 2, "summary": "Keep the source currency",
            "status": status, "proposed_at": 0,
        }))
        .unwrap()
    }

    fn set_factory(page: &mut Page, revisions: Vec<Revision>) {
        page.cx.update(|_, cx| {
            let state = FactoryState {
                revisions,
                ..Default::default()
            };
            cx.set_global(okena_views_sidebar::GlobalFactory(
                [(LOCAL.to_string(), Arc::new(state))].into(),
            ));
        });
        page.change(|_| {});
    }

    #[gpui::test]
    fn without_the_factory_a_project_opens_on_its_canvas(cx: &mut TestAppContext) {
        let mut p = open(Some(run()), 1440.0, cx);
        assert!(p.shows("spec-page"));
        p.cx.update(|_, cx| cx.set_global(okena_views_sidebar::GlobalFactory::default()));
        p.change(|_| {});
        assert!(!p.shows("spec-page") && !p.shows("studio-spec"));
    }

    #[gpui::test]
    fn a_project_opens_on_the_spec_page_and_the_map_is_a_click_away(cx: &mut TestAppContext) {
        let mut p = open(Some(run()), 1440.0, cx);
        assert!(p.shows("spec-page") && p.shows("spec-builder-node"));
        p.click("spec-map");
        assert_eq!(p.page(), StudioPage::Map);
        assert!(!p.shows("spec-page"));
        p.click("studio-spec");
        assert!(p.shows("spec-page"));
    }

    #[gpui::test]
    fn a_parts_terminal_opens_its_worker_beside_the_page(cx: &mut TestAppContext) {
        let mut p = open(Some(run()), 1440.0, cx);
        p.click("spec-part-terminal-ENG-1");
        let open = p.studio.read_with(p.cx, |s, cx| {
            s.drawer
                .as_ref()
                .map(|d| d.read(cx).project_id().to_string())
        });
        assert_eq!(open, Some(format!("remote:{LOCAL}:w1")));
        assert!(p.shows("spec-page"), "the page stays");
        // Esc shuts the drawer and leaves the page.
        p.studio
            .update_in(p.cx, |s, window, cx| s.escape(window, cx));
        assert!(p.studio.read_with(p.cx, |s, _| s.drawer.is_none()));
        assert_eq!(p.page(), StudioPage::Spec);
    }

    #[gpui::test]
    fn work_without_a_spec_says_so_and_offers_no_spec_agent(cx: &mut TestAppContext) {
        let mut p = open(None, 1440.0, cx);
        // Until the project was read nobody knows.
        assert!(!p.shows("spec-none") && p.shows("spec-owner-node"));
        p.change(|s| s.spec.looked = true);
        assert!(p.shows("spec-none"));
        assert!(!p.shows("spec-owner-node") && !p.shows("spec-agent-owner"));
        assert!(p.shows("spec-start-builder"), "it can still be built");
        // It gets a spec.
        p.change(|s| s.spec.change = Some("add-login".into()));
        assert!(!p.shows("spec-none") && p.shows("spec-owner-node"));
    }

    #[gpui::test]
    fn the_spec_agent_starts_where_the_machine_says_the_change_belongs(cx: &mut TestAppContext) {
        let mut p = open(None, 1440.0, cx);
        p.change(|s| {
            s.spec.change = Some("add-login".into());
            // Read in a worktree, which is no origin itself.
            s.spec.status = Some(SpecChangeStatus {
                source: Some("/wt/x/openspec/changes/add-login".into()),
                origin: Some("spec:store:plans".into()),
                ..Default::default()
            });
        });
        let root = p.studio.read_with(p.cx, |s, cx| s.spec_root(None, cx));
        assert_eq!(root.as_deref(), Ok("spec:store:plans"));
    }

    #[gpui::test]
    fn a_spec_without_a_project_has_the_same_page(cx: &mut TestAppContext) {
        let mut p = open(None, 1440.0, cx);
        let on = |id: &str, by: Option<&str>| {
            serde_json::from_value(json!({
                "id": on_page(id), "name": id, "path": "/w", "spec_change": "add-lab",
                "connection_id": LOCAL, "is_remote": true, "agent": {}, "started_by": by,
                "layout": { "type": "terminal", "terminal_id": id },
            }))
            .unwrap()
        };
        p.studio.update(p.cx, |s, cx| {
            s.ctx.workspace.update(cx, |ws, cx| {
                // The helper is listed first and still does not speak for it.
                let helper = on("helper", Some(&on_page("shape")));
                let data = WorkspaceData {
                    projects: vec![helper, on("shape", None)],
                    ..WorkspaceData::empty()
                };
                *ws = Workspace::new(data);
                cx.notify();
            });
            s.project = Some(StudioCentre::of_change("add-lab", "Add lab"));
            s.reset(cx);
        });
        p.cx.run_until_parked();
        assert!(p.shows("spec-page") && p.shows("spec-nothing"));
        assert!(p.shows("spec-start-builder"), "one can always be opened");
        let owner = p.studio.read_with(p.cx, |s, cx| {
            let o = s.owner(None, cx);
            o.session
        });
        assert_eq!(owner, Some(on_page("shape")));
        assert!(p.shows("spec-agent-other-0"), "the helper is listed too");
        // Its map is its writer's, and Back returns here.
        p.click("spec-map");
        assert!(!p.shows("spec-page"));
        assert_eq!(
            p.studio.read_with(p.cx, |s, _| s.project_id.clone()),
            on_page("shape")
        );
        p.studio.update(p.cx, |s, cx| s.back(cx));
        p.cx.run_until_parked();
        assert!(p.shows("spec-page"));
    }

    /// The client id of the test daemon's session `id`.
    fn on_page(id: &str) -> String {
        format!("remote:{LOCAL}:{id}")
    }

    /// Put another agent session in the mirror; `more` says what it is.
    fn add_session(p: &mut Page, id: &str, name: &str, more: serde_json::Value) {
        let mut session = json!({
            "id": on_page(id), "name": name, "path": "/w", "custom_session": "goal",
            "connection_id": LOCAL, "is_remote": true, "agent": {},
            "layout": { "type": "terminal", "terminal_id": format!("t-{id}") },
        });
        let fields = session.as_object_mut().unwrap();
        fields.extend(more.as_object().unwrap().clone());
        let session = serde_json::from_value(session).unwrap();
        let ws = p.studio.read_with(p.cx, |s, _| s.ctx.workspace.clone());
        ws.update(p.cx, |ws, cx| {
            ws.data.projects.push(session);
            cx.notify();
        });
        p.cx.run_until_parked();
    }

    /// The session in the drawer, when the keyboard is in its terminal.
    fn typing_to(p: &mut Page) -> Option<String> {
        p.studio.update_in(p.cx, |s, window, cx| {
            let in_page = s.focus_handle.is_focused(window);
            let drawer = s.drawer.as_ref().filter(|_| !in_page)?;
            Some(drawer.read(cx).project_id().to_string())
        })
    }

    #[gpui::test]
    fn a_question_is_answered_in_the_terminal_and_a_failed_part_tried_again(
        cx: &mut TestAppContext,
    ) {
        let mut p = open(Some(run()), 1440.0, cx);
        assert!(p.shows("spec-part-retry-ENG-2"));
        let ws = p.studio.read_with(p.cx, |s, _| s.ctx.workspace.clone());
        ws.update(p.cx, |ws, cx| {
            let session = ws.data.projects.iter_mut().find(|p| p.id == on_page("w1"));
            session.unwrap().agent.as_mut().unwrap().question = Some("Which button?".into());
            cx.notify();
        });
        p.cx.run_until_parked();
        p.click("spec-part-terminal-ENG-1");
        assert_eq!(typing_to(&mut p), Some(on_page("w1")));
    }

    /// The titles of the agents card, with what each row is for.
    fn rows(p: &Page) -> Vec<(String, String, Option<String>)> {
        p.studio.read_with(p.cx, |s, cx| {
            let input = s.project_input(cx).unwrap();
            let owner = s.owner(s.factory(cx).as_deref(), cx);
            let row = |a: super::SpecAgent| (a.title, a.detail, a.session);
            s.agents(&input, &owner, cx).into_iter().map(row).collect()
        })
    }

    #[gpui::test]
    fn agents_that_only_name_the_project_are_on_its_spec_and_their_notes_show(
        cx: &mut TestAppContext,
    ) {
        let mut p = open(Some(run()), 1440.0, cx);
        let page = "https://linear.app/n/project/login-82ea91a03892";
        let on = |spec: serde_json::Value| json!({ "agent": { "spec": spec } });
        let writes = on(json!({ "change": "add-login", "linear_project": page }));
        add_session(&mut p, "writes", "Write the spec", writes);
        add_session(
            &mut p,
            "new",
            "Import results",
            on(json!({ "linear_project": page })),
        );
        let names: Vec<String> = rows(&p).into_iter().map(|r| r.0).collect();
        assert!(names.contains(&"Import results".to_string()), "{names:?}");

        assert!(!p.shows("spec-notes"));
        p.cx.update(|_, cx| {
            let mut state = FactoryState::default();
            state.add_note(okena_core::factory::TeamNote {
                work: "change:add-login".into(),
                name: "Import results".into(),
                text: "The API is /runs.".into(),
                ..Default::default()
            });
            cx.set_global(okena_views_sidebar::GlobalFactory(
                [(LOCAL.to_string(), Arc::new(state))].into(),
            ));
        });
        p.change(|_| {});
        assert!(p.shows("spec-notes"));
    }

    #[gpui::test]
    fn the_agents_on_a_spec_are_listed_without_its_workers(cx: &mut TestAppContext) {
        let mut r = run();
        r.lead = Some("lead".into());
        r.qa.session = Some("qa".into());
        let mut p = open(Some(r), 1440.0, cx);
        let on_change = |more: serde_json::Value| {
            let mut v = json!({ "agent": { "spec": { "change": "add-login" } } });
            v.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            v
        };
        add_session(&mut p, "lead", "Login build", json!({}));
        add_session(&mut p, "qa", "QA", on_change(json!({})));
        add_session(&mut p, "peer", "Login build #2", on_change(json!({})));
        add_session(&mut p, "old", "Gone", on_change(json!({ "closed_at": 5 })));
        add_session(
            &mut p,
            "helper",
            "Look at logs",
            json!({ "started_by": "lead" }),
        );
        add_session(&mut p, "stranger", "Other work", json!({}));
        let row = |title: &str, detail: &str, id: Option<&str>| {
            (title.to_string(), detail.to_string(), id.map(on_page))
        };
        let builder = row("Builder", "Orchestrator", Some("lead"));
        assert_eq!(
            rows(&p),
            [
                row("Spec agent", "", None),
                builder.clone(),
                row("Login build #2", "Agent", Some("peer")),
                row("Look at logs", "Agent", Some("helper")),
            ]
        );

        // An owner once it is open, and what it asks.
        let asks = json!({ "agent": { "question": "Keep EUR?" } });
        add_session(&mut p, "own", "Owner", asks);
        p.change(|s| s.spec.opened = Some("own".into()));
        assert_eq!(
            rows(&p)[..2],
            [row("Spec agent", "Keep EUR?", Some("own")), builder]
        );

        // Each opens its terminal, from the card and from the tree.
        for (selector, id) in [
            ("spec-open-owner", "own"),
            ("spec-agent-builder", "lead"),
            ("spec-open-other-0", "peer"),
            ("spec-owner-node", "own"),
            ("spec-builder-node", "lead"),
        ] {
            p.click(selector);
            assert_eq!(typing_to(&mut p), Some(on_page(id)), "{selector}");
            // The frame the narrower page asks for beside the drawer.
            p.change(|_| {});
        }
    }

    /// A daemon that answers one action with `reply`; joined, the action.
    fn answer_once(
        p: &mut Page,
        reply: serde_json::Value,
    ) -> std::thread::JoinHandle<serde_json::Value> {
        use std::io::{BufRead as _, Read as _, Write as _};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        p.change(|s| s.ctx.client = client(port));
        std::thread::spawn(move || {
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
            let reply = reply.to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
            serde_json::from_slice(&body).unwrap()
        })
    }

    #[gpui::test]
    fn a_new_agent_starts_beside_the_builder_and_its_terminal_opens(cx: &mut TestAppContext) {
        let mut r = run();
        r.lead = Some("lead".into());
        let mut p = open(Some(r), 1440.0, cx);
        add_session(&mut p, "lead", "Login build", json!({}));
        let asked = answer_once(&mut p, json!({ "project_id": "new" }));
        p.click("spec-new-agent");
        let asked = asked.join().unwrap();
        assert_eq!(asked["action"], "agent_start_in_group");
        assert_eq!(asked["project_id"], "lead");
        assert!(asked["goal"].as_str().unwrap().contains("`add-login`"));
        assert_eq!(typing_to(&mut p), None, "it is not in the mirror yet");
        add_session(
            &mut p,
            "new",
            "Login build #2",
            json!({ "started_by": "lead" }),
        );
        assert_eq!(typing_to(&mut p), Some(on_page("new")));
        assert!(p.shows("spec-new-agent") && p.shows("spec-open-other-0"));
    }

    #[gpui::test]
    fn a_new_agent_that_does_not_start_can_be_tried_again(cx: &mut TestAppContext) {
        // With no builder and no owner it goes beside the part's worker, and
        // the machine does not answer.
        let mut p = open(Some(run()), 1440.0, cx);
        p.click("spec-new-agent");
        assert!(p.shows("spec-new-agent"));
        assert!(p.studio.read_with(p.cx, |s, _| !s.spec.adding));
        assert!(
            p.broker
                .update(p.cx, |b, _| b.drain_overlay_requests())
                .is_empty()
        );
    }

    #[gpui::test]
    fn with_nobody_on_the_spec_a_new_agent_is_configured_first(cx: &mut TestAppContext) {
        let mut r = run();
        r.tickets[0].session = None;
        r.repo_id = "web".into();
        r.repo_path = "/w/web".into();
        let mut p = open(Some(r), 1440.0, cx);
        p.click("spec-new-agent");
        let asked = p.broker.update(p.cx, |b, _| b.drain_overlay_requests());
        let [OverlayRequest::NewAgentDialog(prefill)] = asked.as_slice() else {
            panic!("the New agent dialog, not {asked:?}");
        };
        assert_eq!(prefill.heading.as_deref(), Some("New agent on Login"));
        assert!(prefill.goal.contains("OpenSpec change `add-login`"));
        assert_eq!(prefill.root, "/w/web");
        assert_eq!(prefill.project_ids, ["web"]);
        assert_eq!(prefill.connection_id.as_deref(), Some(LOCAL));
    }

    #[gpui::test]
    fn the_map_has_terminals_where_it_had_boxes(cx: &mut TestAppContext) {
        use okena_core::agent_studio::StudioAction;
        let mut p = open(Some(run()), 1440.0, cx);
        let ws = p.studio.read_with(p.cx, |s, _| s.ctx.workspace.clone());
        ws.update(p.cx, |ws, cx| {
            let session = ws.data.projects.iter_mut().find(|p| p.id == on_page("w1"));
            session.unwrap().agent = serde_json::from_value(json!({
                "state": "needs_input", "question": "Which button?",
            }))
            .unwrap();
            cx.notify();
        });
        let buttons: Vec<(String, StudioAction)> = p.studio.read_with(p.cx, |s, cx| {
            let (full, _) = s.graphs(cx).unwrap();
            full.nodes.into_iter().flat_map(|n| n.buttons).collect()
        });
        let asks_for_text = |a: &StudioAction| {
            matches!(
                a,
                StudioAction::Answer | StudioAction::RunNote | StudioAction::RunMessage(_)
            )
        };
        assert!(
            !buttons.iter().any(|(_, a)| asks_for_text(a)),
            "{buttons:?}"
        );
        let terminal = StudioAction::FocusSession(on_page("w1"));
        assert!(buttons.contains(&("Terminal".into(), terminal)));
        // And for whoever still sends one.
        p.studio.update_in(p.cx, |s, window, cx| {
            s.act(StudioAction::RunMessage("ENG-1".into()), window, cx)
        });
        assert_eq!(typing_to(&mut p), Some(on_page("w1")));
    }

    #[gpui::test]
    fn a_proposed_revision_waits_with_review(cx: &mut TestAppContext) {
        let mut p = open(Some(run()), 1440.0, cx);
        assert!(!p.shows("spec-revision-2"));
        set_factory(&mut p, vec![revision(RevisionStatus::Proposed)]);
        p.click("spec-revision-2");
        assert_eq!(p.page(), StudioPage::Revision("add-login/2".into()));
        assert!(!p.shows("spec-page"));
        // Gone from the machine: back on the spec.
        set_factory(&mut p, vec![]);
        assert!(p.shows("spec-page"));
        assert_eq!(p.page(), StudioPage::Spec);
    }

    #[gpui::test]
    fn the_line_and_the_stage_are_the_factorys(cx: &mut TestAppContext) {
        let mut p = open(None, 1440.0, cx);
        p.change(|s| s.spec.change = Some("add-login".into()));
        set_factory(&mut p, vec![]);
        p.cx.update(|_, cx| {
            let all = &mut cx.global_mut::<okena_views_sidebar::GlobalFactory>().0;
            Arc::make_mut(all.get_mut(LOCAL).unwrap()).book = serde_json::from_value(json!({
                "lines": [
                    { "id": "auth", "title": "Auth" }, { "id": "web", "title": "Web" },
                ],
                "pins": { "change:add-login": "auth", "project:linear:p1": "web",
                          "ticket:ENG-9": "web" },
            }))
            .unwrap();
        });
        let mut board = spec_board::build(&Default::default());
        board.stage = Stage::Verify;
        let shown = |p: &Page| {
            p.studio
                .read_with(p.cx, |s, cx| (s.line_title(cx), s.stage(&board, cx)))
        };
        // The change before the project, as the factory has it. Nobody is on
        // it: the stage is what the tickets say.
        assert_eq!(shown(&p), (Some("Auth".into()), Stage::Verify));

        let id = format!("remote:{LOCAL}:w1");
        let ws = p.studio.read_with(p.cx, |s, _| s.ctx.workspace.clone());
        ws.update(p.cx, |ws, cx| {
            let session = ws.data.projects.iter_mut().find(|p| p.id == id).unwrap();
            session.custom_session = Some("goal".into());
            let link = json!({ "change": "add-login", "phase": "building" });
            session.agent.as_mut().unwrap().spec = serde_json::from_value(link).unwrap();
            cx.notify();
        });
        assert_eq!(shown(&p), (Some("Auth".into()), Stage::Build));

        // With no pin a rule places it, here by the label of its agent's ticket.
        let task: okena_core::tasks::Task = serde_json::from_value(json!({
            "id": { "provider": "linear", "external_id": "u9" }, "display_key": "ENG-9",
            "title": "Form", "state": "in_progress", "state_name": "", "url": "",
            "branch_name": "", "updated_at": "", "labels": ["frontend"],
        }))
        .unwrap();
        ws.update(p.cx, |ws, cx| {
            let session = ws.data.projects.iter_mut().find(|p| p.id == id).unwrap();
            session.task_ref = Some(okena_core::tasks::TaskRef::from(&task));
            cx.notify();
        });
        p.cx.update(|_, cx| {
            let all = &mut cx.global_mut::<okena_views_sidebar::GlobalFactory>().0;
            let book = &mut Arc::make_mut(all.get_mut(LOCAL).unwrap()).book;
            book.pins.clear();
            book.lines[1].rules.labels = vec!["frontend".into()];
        });
        assert_eq!(shown(&p).0, None, "nobody has read the ticket yet");
        p.cx.update(|_, cx| crate::views::known_tasks::remember([&task], cx));
        assert_eq!(shown(&p).0, Some("Web".into()));
    }

    /// The change is found on the machine's disk, in an origin it knows.
    fn found(s: &mut AgentStudio) {
        s.spec.origins = Some(vec![origin("spec:store:plans", "/plans")]);
        s.spec.status = Some(SpecChangeStatus {
            source: Some("/plans/openspec/changes/add-login".into()),
            ..Default::default()
        });
    }

    #[gpui::test]
    fn the_owner_is_offered_only_where_the_spec_was_found(cx: &mut TestAppContext) {
        let mut p = open(Some(run()), 1440.0, cx);
        assert!(p.shows("spec-start-owner-off"));
        p.change(found);
        assert!(p.shows("spec-start-owner"));
        p.studio.read_with(p.cx, |s, cx| {
            assert_eq!(s.spec_root(None, cx), Ok("spec:store:plans".into()));
        });
    }

    #[gpui::test]
    fn finished_parts_are_folded_and_the_page_holds_at_900(cx: &mut TestAppContext) {
        let mut p = open(Some(run()), 900.0, cx);
        assert!(!p.shows("spec-merged-ENG-5"));
        for selector in [
            "spec-builder-node",
            "spec-part-terminal-ENG-1",
            "spec-next-up",
            "spec-merged",
            "spec-map",
        ] {
            let b = p.cx.debug_bounds(selector).unwrap();
            assert!(
                b.left() >= px(0.0) && b.right() <= px(900.0),
                "{selector} at {b:?}"
            );
        }
        p.click("spec-merged");
        assert!(p.shows("spec-merged-ENG-5"));
    }

    #[gpui::test]
    fn the_builder_is_started_on_the_page_and_shown(cx: &mut TestAppContext) {
        let mut p = open(None, 1440.0, cx);
        p.change(|s| s.run.tickets = vec![ticket("ENG-1", TicketPhase::Waiting)]);
        assert!(p.shows("spec-next-up") && !p.shows("spec-start-now"));
        let asked = answer_once(&mut p, json!({ "project_id": "lead", "started": true }));
        p.click("spec-start-builder");
        let asked = asked.join().unwrap();
        assert_eq!(asked["call"]["call"], "builder_open");
        assert_eq!(asked["call"]["ask"]["project"]["id"], "p1");
        assert_eq!(*p.left.borrow(), 0, "the page stays");
        // It says itself what it builds, before there is a build.
        let builds = json!({ "agent": { "orchestrator": { "on": true, "builds": "project:p1" } } });
        add_session(&mut p, "lead", "Builder: Login", builds);
        assert_eq!(typing_to(&mut p), Some(on_page("lead")));
        assert!(p.shows("spec-open-builder") && !p.shows("spec-start-builder"));
    }

    #[gpui::test]
    fn an_agent_on_the_spec_can_be_made_its_builder(cx: &mut TestAppContext) {
        let mut p = open(Some(run()), 1440.0, cx);
        let on = json!({ "agent": { "spec": { "change": "add-login" } } });
        add_session(&mut p, "peer", "Login build", on);
        let asked = answer_once(&mut p, json!({ "project_id": "peer", "started": false }));
        p.click("spec-make-builder-other-0");
        assert_eq!(asked.join().unwrap()["call"]["ask"]["session"], "peer");
    }

    #[gpui::test]
    fn qa_and_closing_are_offered_once_they_can_start(cx: &mut TestAppContext) {
        let mut r = run();
        let mut verify = ticket("ENG-9", TicketPhase::Waiting);
        verify.role = TicketRole::Verify;
        r.tickets = vec![ticket("ENG-5", TicketPhase::Done), verify];
        let mut p = open(Some(r), 1440.0, cx);
        assert!(p.shows("spec-run-qa") && !p.shows("spec-close-out"));
        p.change(|s| {
            let run = s.run.run.as_mut().unwrap();
            run.qa.phase = okena_core::project_run::QaPhase::Passed;
        });
        assert!(!p.shows("spec-run-qa") && p.shows("spec-close-out"));
    }

    #[gpui::test]
    fn a_wireframe_the_build_waits_for_is_one_click_from_the_spec(cx: &mut TestAppContext) {
        let mut waiting = run();
        waiting.wireframe_gate = Some("waiting on a wireframe (none yet)".into());
        let mut p = open(Some(waiting), 1440.0, cx);
        assert!(!p.shows("spec-wireframe"), "there is none to review yet");
        p.change(|s| {
            let run = s.run.run.as_mut().unwrap();
            run.wireframe_gate = Some("waiting on wireframe review".into());
            s.hidden = vec![okena_core::agent_studio::NodeKind::Wireframe];
        });
        p.click("spec-wireframe");
        assert_eq!(p.page(), StudioPage::Map);
        p.studio.read_with(p.cx, |s, _| {
            assert!(s.hidden.is_empty(), "its card is not filtered away")
        });
    }

    #[gpui::test]
    fn an_owner_is_started_without_a_message_and_shown(cx: &mut TestAppContext) {
        let mut p = open(Some(run()), 1440.0, cx);
        p.change(found);
        let asked = answer_once(&mut p, json!({ "project_id": "own" }));
        p.click("spec-start-owner");
        let asked = asked.join().unwrap();
        assert_eq!(
            asked,
            json!({ "action": "factory", "call": {
                "call": "owner_open", "root": "spec:store:plans", "change": "add-login",
                "message": null,
            } })
        );
        add_session(&mut p, "own", "Owner", json!({}));
        assert_eq!(typing_to(&mut p), Some(on_page("own")));
        assert!(p.shows("spec-open-owner") && !p.shows("spec-start-owner"));
    }

    #[gpui::test]
    fn a_running_build_does_not_draw_the_studio_every_frame(cx: &mut TestAppContext) {
        let p = open(Some(run()), 1440.0, cx);
        // The frame the page asks for itself, once its width changed.
        p.cx.update(|window, cx| window.simulate_next_frame(cx));
        p.cx.run_until_parked();
        let told = Rc::new(RefCell::new(0));
        let count = told.clone();
        let _told =
            p.cx.update(|_, cx| cx.observe(&p.studio, move |_, _| *count.borrow_mut() += 1));
        for _ in 0..10 {
            let moving = p.cx.update(|window, cx| window.simulate_next_frame(cx));
            assert!(moving > 0, "the wires move");
            p.cx.run_until_parked();
        }
        assert_eq!(*told.borrow(), 0);
    }

    fn origin(key: &str, path: &str) -> okena_core::library::LibraryOrigin {
        serde_json::from_value(json!({
            "key": key, "type": "spec", "kind": "store", "name": "plans",
            "path": path, "healthy": true,
        }))
        .unwrap()
    }

    #[test]
    fn a_change_is_found_in_the_origin_that_holds_it() {
        let origins = [origin("spec:path:/a", "/a"), origin("spec:store:b", "/b/")];
        assert_eq!(
            origin_at(&origins, &["/x".into(), "/b".into(), "/a".into()]).as_deref(),
            Some("spec:store:b")
        );
        assert_eq!(origin_at(&origins, &["/x".into()]), None);
    }

    #[test]
    fn columns_follow_the_width_and_leave_room_for_next_up() {
        assert_eq!(columns_in(1334.0), 4);
        assert_eq!(columns_in(794.0), 3);
        assert_eq!(columns_in(200.0), 1);
        assert_eq!(parts_shown(9, true, 4), 3);
        assert_eq!(parts_shown(9, false, 4), 4);
        assert_eq!(parts_shown(2, true, 4), 2);
        assert_eq!(parts_shown(5, true, 1), 1, "a part is never folded to none");
    }

    #[test]
    fn a_task_group_is_ticked_by_the_part_its_ticket_is() {
        let input = okena_core::project_studio::ProjectStudioInput {
            run: Some(run()),
            ..Default::default()
        };
        let board = spec_board::build(&input);
        let group = |title: &str, ticket: Option<&str>, done| SpecGroup {
            title: title.into(),
            ticket: ticket.map(str::to_string),
            done,
            total: 2,
            ..Default::default()
        };
        let mut dropped = group("Dropped", None, 0);
        dropped.cancelled = Some("not needed".into());
        let status = SpecChangeStatus {
            groups: vec![
                group("Sessions", Some("eng-5"), 0),
                group("Form", Some("ENG-2"), 0),
                group("Docs", None, 2),
                dropped,
            ],
            ..Default::default()
        };
        let list = asks(Some(&status), &board);
        let rows: Vec<_> = list.iter().map(|a| (a.title.as_str(), a.mark)).collect();
        use okena_ui::factory::Mark;
        assert_eq!(
            rows,
            [
                ("Sessions", Mark::Done),
                ("Form", Mark::NeedsYou),
                ("Docs", Mark::Done)
            ]
        );
        // Nothing read of the change: the parts, by number.
        let list = asks(None, &board);
        assert_eq!(list.len(), 5);
        assert!(list[0].title.starts_with("Part ENG-1"));
    }

    #[test]
    fn a_folded_list_keeps_what_is_not_done() {
        let mut r = run();
        r.tickets = (1..=9)
            .map(|n| {
                let done = n <= 5;
                ticket(
                    &format!("ENG-{n}"),
                    if done {
                        TicketPhase::Done
                    } else {
                        TicketPhase::Queued
                    },
                )
            })
            .collect();
        let input = okena_core::project_studio::ProjectStudioInput {
            run: Some(r),
            ..Default::default()
        };
        let list = asks(None, &spec_board::build(&input));
        assert_eq!(asks_shown(&list), [0, 1, 5, 6, 7, 8]);
    }

    #[test]
    fn parts_are_merged_only_when_the_run_merges_them() {
        let mut r = run();
        assert_eq!(done_word(Some(&r)), "done");
        r.spec.goal = okena_core::agent_loop::LoopGoal::Merged;
        assert_eq!(done_word(Some(&r)), "merged");
        r.tickets[0].phase = TicketPhase::Skipped;
        assert_eq!(done_word(Some(&r)), "done");
    }

    #[gpui::test]
    fn qa_that_gave_up_is_offered_again(cx: &mut TestAppContext) {
        let mut r = run();
        let mut verify = ticket("ENG-9", TicketPhase::Failed);
        verify.role = TicketRole::Verify;
        r.tickets.push(verify);
        r.status = RunStatus::Failed;
        r.qa.rounds = 3;
        r.qa.phase = okena_core::project_run::QaPhase::GaveUp;
        let mut p = open(Some(r), 1440.0, cx);
        assert!(p.shows("spec-retry-qa"));
    }
}
