//! AGENTS section — agent sessions, separated from the repos.
//!
//! An agent session is a project rooted at the configured projects directory
//! rather than a repo, created when a task spans several of them. Listing it
//! among the repos makes it look like one; it isn't, so it gets its own
//! section with the task it belongs to.
//!
//! Both kinds — sessions working a task and sessions writing a spec — share one
//! list, told apart by a coloured kind badge on each row. Separate sections
//! made the list taller than it needed to be and forced a heading onto a group
//! that was often a single row; the badge carries the same information without
//! spending a line on it.

use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_ui::theme::theme;
use okena_ui::tokens::ui_text_ms;

use super::{Sidebar, SidebarProjectInfo};

use crate::agent_card::{AgentTier, CardEmphasis, CardState, card_state};
use okena_workspace::state::agent_groups;
use crate::drag::{AgentDrag, AgentDragView, AgentProjectDrag};
use crate::item_widgets::sidebar_rename_input;
use okena_workspace::settings::{AgentCardPart, AgentMenuItem};
use okena_workspace::state::{AgentProjectSort, AgentSortMode};
use okena_core::pr_stage::{PrProgress, PrStage};
use okena_core::api::ActionRequest;
use okena_ui::rename_state::is_renaming;
use okena_workspace::state::AgentRole;
use okena_workspace::state::agent_order::{self, AgentDrop, OrderedAgent};
use okena_workspace::state::agent_tree::Head;
use std::collections::HashMap;

/// The coding agent a session runs, as its icon in the agent's colour, with
/// its name on hover. An agent okena has no icon for is shown by name.
pub(super) fn render_coding_agent_chip(agent: &str, fallback_color: u32, cx: &App) -> AnyElement {
    let Some(style) = okena_ui::agent_launcher::known_agent_style(agent) else {
        return div()
            .flex_shrink_0()
            .text_size(ui_text_ms(cx))
            .font_family("monospace")
            .text_color(rgb(fallback_color))
            .child(agent.to_string())
            .into_any_element();
    };
    let name: SharedString = agent.to_string().into();
    div()
        .id(SharedString::from(format!("coding-agent-{agent}")))
        .flex_shrink_0()
        .flex()
        .items_center()
        .child(
            svg()
                .path(style.icon)
                .flex_shrink_0()
                .size(px(11.0))
                .text_color(rgb(style.accent)),
        )
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(name.clone()).build(window, cx)
        })
        .into_any_element()
}

/// Colour for a role's badge.
///
/// Distinct hues rather than shades of one, so the kinds are told apart at a
/// glance in a mixed list. Implementing is the primary colour because it is
/// the one that means work is actually happening.
pub(super) fn role_color(role: AgentRole, t: &okena_ui::theme::ThemeColors) -> u32 {
    match role {
        AgentRole::Implement => t.button_primary_bg,
        AgentRole::Task => t.term_cyan,
        AgentRole::Spec => t.success,
        AgentRole::Knowledge => t.term_magenta,
        AgentRole::Scan => t.term_blue,
        AgentRole::Custom => t.warning,
    }
}

/// The entries of `project_order` that belong to the daemon owning `id`, in
/// order: the list a `MoveProject` for `id` indexes into.
///
/// The sidebar's `project_order` is a mirror, with every daemon's entries in
/// it under a `remote:<connection>:` prefix. The action goes to one daemon and
/// is applied to that daemon's own order, so an index counted across all of
/// them would land in the wrong place.
pub(super) fn order_of_owner(project_order: &[String], id: &str) -> Vec<String> {
    let owner = |id: &str| {
        id.strip_prefix("remote:")
            .and_then(|rest| rest.split_once(':'))
            .map(|(connection, _)| connection.to_string())
    };
    let wanted = owner(id);
    project_order
        .iter()
        .filter(|entry| owner(entry) == wanted)
        .cloned()
        .collect()
}

/// Whether `p` is one of okena's own agents (`AgentPurpose::is_system`), or
/// was started by one: listed in the System row, not with your agents.
pub fn is_system(
    workspace: &okena_workspace::state::Workspace,
    p: &okena_workspace::state::ProjectData,
) -> bool {
    let own = |p: &okena_workspace::state::ProjectData| {
        p.purpose().is_some_and(|purpose| purpose.is_system())
    };
    own(p)
        || p
            .started_by
            .as_deref()
            .and_then(|id| workspace.project(id))
            .is_some_and(own)
}

/// What part an agent plays among the others, told by a small mark before its
/// name. A thread on its own has none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgentPart {
    /// Answers for a spec, or is writing one.
    Spec,
    /// The orchestrator that builds a spec or a project.
    Builder,
    /// Runs agents of its own.
    Orchestrator,
    /// Works for an orchestrator, or on a ticket another agent gave it.
    Worker,
}

impl AgentPart {
    fn of(
        p: &okena_workspace::state::ProjectData,
        workspace: &okena_workspace::state::Workspace,
    ) -> Option<Self> {
        use okena_core::harness::AgentPurpose;
        let role = p.agent.as_ref().and_then(|a| a.orchestrator.as_ref());
        // A run's lead is its builder, also one from before builders and one
        // whose run is over.
        let leads_run = matches!(
            p.purpose(),
            Some(AgentPurpose::Automation { job }) if job.starts_with("project-run:")
        ) && role.is_none_or(|r| r.on);
        if leads_run || role.is_some_and(|r| r.on && r.builds.is_some()) {
            return Some(Self::Builder);
        }
        if matches!(
            p.purpose(),
            Some(AgentPurpose::SpecOwner { .. } | AgentPurpose::SpecDraft { .. })
        ) {
            return Some(Self::Spec);
        }
        if p.is_orchestrator() {
            return Some(Self::Orchestrator);
        }
        // One started beside another agent is nested under it too, and is a
        // thread all the same.
        let starter = workspace.project(p.started_by.as_deref()?)?;
        (starter.is_orchestrator() || p.linked_tasks().next().is_some()).then_some(Self::Worker)
    }

    /// What it is to its change, for the two that lead one.
    pub(super) fn head(self) -> Option<Head> {
        match self {
            Self::Spec => Some(Head::Spec),
            Self::Builder => Some(Head::Builder),
            Self::Orchestrator | Self::Worker => None,
        }
    }

    /// Its icon, the one the spec's page has for it, and its name.
    fn look(self) -> (&'static str, &'static str) {
        match self {
            Self::Spec => ("icons/edit.svg", "Spec agent"),
            Self::Builder => ("icons/network.svg", "Builder"),
            Self::Orchestrator => ("icons/network.svg", "Orchestrator"),
            Self::Worker => ("icons/bot.svg", "Worker"),
        }
    }

    fn color(self, t: &okena_ui::theme::ThemeColors) -> u32 {
        match self {
            Self::Spec => t.term_cyan,
            Self::Builder | Self::Orchestrator => t.term_magenta,
            Self::Worker => t.text_muted,
        }
    }
}

/// The part `p` plays, on a machine with the software factory on. The owner of
/// a spec may have started as something else, which only that machine's
/// factory knows.
pub(super) fn part_played(
    p: &okena_workspace::state::ProjectData,
    workspace: &okena_workspace::state::Workspace,
    cx: &App,
) -> Option<AgentPart> {
    if !super::factory_has(&p.id, cx) {
        return None;
    }
    match AgentPart::of(p, workspace) {
        // The machine's own has a face among the residents.
        _ if p.purpose() == Some(okena_core::harness::AgentPurpose::Orchestrator) => None,
        Some(AgentPart::Builder) => Some(AgentPart::Builder),
        _ if super::owns_spec(&p.id, cx) => Some(AgentPart::Spec),
        part => part,
    }
}

/// A session row: the project, its kind, and what it is working on.
pub(super) struct SessionRow {
    pub(super) info: SidebarProjectInfo,
    pub(super) role: AgentRole,
    /// Coding agent running in this session (`claude`, `opencode`, `codex`, …),
    /// if detected.
    pub(super) agent: Option<String>,
    /// How deep the ticket hierarchy puts it. Filled in after sorting.
    pub(super) depth: usize,
    /// Whether it is in the pinned tier: a pinned top-level agent, or a
    /// sub-agent of one. Filled in after sorting, like `depth`.
    pub(super) pinned: bool,
    /// Whether this is the session currently open in the main area.
    pub(super) focused: bool,
    /// Task key for a task session, change name for a spec session.
    pub(super) subtitle: Option<String>,
    /// How it is doing: the terminal's state and the agent's report combined.
    pub(super) card: CardState,
    /// What the agent last said it was doing.
    pub(super) status: Option<String>,
    /// The tokens it has used, pre-formatted; `None` when none are known.
    pub(super) tokens: Option<String>,
    /// The tickets it works on, its own first: key and title.
    pub(super) tickets: Vec<(String, String)>,
    /// The repos it works in, first the one it is most about: id and name.
    /// Filled in by the Agents list, which groups by the first.
    pub(super) repos: Vec<(String, String)>,
    /// Whether it is its machine's orchestrator, which the list keeps on top.
    pub(super) orchestrator: bool,
    /// The part it plays, as the workspace tells; see [`Sidebar::part_of`].
    pub(super) part: Option<AgentPart>,
    /// The spec change it works on.
    pub(super) change: Option<String>,
    /// How long ago it was last active ("5 min ago"); set by the Active view,
    /// which is ordered by it.
    pub(super) last_active: Option<String>,
    /// The OpenSpec change it is linked to, for the spec chip beside the
    /// ticket chip. `None` without one, or when the subtitle names it.
    pub(super) spec: Option<String>,
    /// Agents opened in other panes of its window, each its own agent:
    /// listed under its card as lines.
    pub(super) panes: Vec<PaneRow>,
    /// Nothing left to do (`session_cleanup::finished`): its group lists it
    /// in a "Finished" section, to close.
    pub(super) finished: bool,
    /// Where its pull requests stand; `None` without any.
    pub(super) pr: Option<PrProgress>,
    /// Its pull requests are merged, its agent is not at work and nobody else
    /// is on its tasks: the card offers to delete it in one click.
    pub(super) landed: bool,
}

impl SessionRow {
    /// Its tier as you see it under a parent that takes its members'
    /// reviews or not (`agent_groups::shown_to_you`).
    pub(super) fn tier_for_you(&self, parent_takes: bool) -> AgentTier {
        self.panes
            .iter()
            .map(|pane| pane.card)
            .chain(std::iter::once(self.card))
            .map(|a| AgentTier::of(agent_groups::shown_to_you(a, parent_takes)))
            .min()
            .unwrap_or(AgentTier::Idle)
    }

    /// Whether it, or an agent in one of its panes, wants you.
    pub(super) fn wants_attention(&self) -> bool {
        self.card.wants_attention() || self.panes.iter().any(|pane| pane.card.wants_attention())
    }
}

/// An agent in a pane of a session's window that is not the session's own:
/// someone split the pane and ran `claude`, or opened OpenCode in a tab.
#[derive(Clone)]
pub(super) struct PaneRow {
    pub(super) project_id: String,
    pub(super) terminal_id: String,
    /// The pane's name: the one the user gave it, else its title.
    pub(super) name: String,
    /// Coding agent running in this pane (`claude`, `opencode`, `codex`, …), if
    /// known.
    pub(super) agent: Option<String>,
    pub(super) card: CardState,
    /// What it last reported, if it did.
    pub(super) status: Option<String>,
}

/// A project heading in the Agents list: the repo, and the agent groups
/// under it.
struct ProjectBucket {
    /// The repo's project id; `None` for agents tied to no repo.
    id: Option<String>,
    name: String,
    /// The pinned agent groups, first under the heading, as arranged.
    pinned: Vec<AnyElement>,
    /// The rest, in the section's sort.
    groups: Vec<AnyElement>,
    /// Whether its agents are arranged by hand.
    by_hand: bool,
    /// Top-level agents in it, sub-agents not counted.
    agents: usize,
    /// Whether any agent in it wants you.
    attention: bool,
}

/// A closed session's row: who it was and when it was closed.
pub(super) struct ClosedRow {
    pub(super) info: SidebarProjectInfo,
    pub(super) role: AgentRole,
    /// Coding agent the session launched (`claude`, `opencode`, `codex`, …), if
    /// known.
    pub(super) agent: Option<String>,
    pub(super) subtitle: Option<String>,
    /// "closed 3h ago".
    pub(super) when: String,
    /// Whether this is the session currently open in the main area.
    pub(super) focused: bool,
}

/// The project section the session `id` is listed under: the project it is
/// most about, empty when it is tied to none.
pub(super) fn section_of(workspace: &okena_workspace::state::Workspace, id: &str) -> String {
    workspace
        .project(id)
        .map(|p| okena_workspace::state::agent_links::session_repos(p, workspace.projects()))
        .unwrap_or_default()
        .into_iter()
        .find(|repo| workspace.project(repo).is_some())
        .unwrap_or_default()
}

/// The closed agent sessions, most recently closed first.
fn closed_sessions(
    projects: &[okena_workspace::state::ProjectData],
) -> Vec<&okena_workspace::state::ProjectData> {
    let mut closed: Vec<_> = projects
        .iter()
        .filter(|p| p.is_closed() && p.agent_role().is_some())
        .collect();
    closed.sort_by(|a, b| {
        b.closed_at
            .cmp(&a.closed_at)
            .then_with(|| a.name.cmp(&b.name))
    });
    closed
}

impl Sidebar {
    /// How a session row names itself: its project info with a tidied name,
    /// and what it is working on when that is not already the name.
    ///
    /// One place for both lists, so a closed session reads exactly as it did
    /// while it was live.
    fn session_identity(
        &self,
        p: &okena_workspace::state::ProjectData,
        role: AgentRole,
        workspace: &okena_workspace::state::Workspace,
    ) -> (SidebarProjectInfo, Option<String>) {
        // The subtitle used to repeat the name — a row read "add-login (spec)"
        // over "add-login" — which cost a line to say nothing.
        let subtitle = match role {
            // A session refining a spec document has no change; its goal
            // names the document instead.
            AgentRole::Spec => p.spec_change.clone().or_else(|| p.custom_session.clone()),
            AgentRole::Knowledge => p.custom_session.clone(),
            AgentRole::Task | AgentRole::Implement => {
                p.task_ref.as_ref().map(|t| t.display_key.clone())
            }
            AgentRole::Custom => p.custom_session.clone(),
            // The repository it maps, or the repositories it links.
            AgentRole::Scan => p.project_scan.clone(),
        };
        let mut info = SidebarProjectInfo::from_project(p, workspace, self.window_id);
        // The badge says "spec"; the name saying "(spec)" as well says it
        // twice. Stripped at display rather than left to a migration: the
        // name is the user's to rename, and rewriting it under them would be
        // worse than showing it tidily.
        if let Some(suffix) = role.legacy_name_suffix()
            && let Some(trimmed) = info.name.strip_suffix(suffix)
        {
            info.name = trimmed.to_string();
        }
        let subtitle = subtitle.filter(|s| s != &info.name);
        (info, subtitle)
    }

    /// Colour for a card state: running, waiting and attention states each have
    /// their own signal colour, while finished/stopped sessions recede.
    pub(super) fn card_color(state: CardState, t: &okena_ui::theme::ThemeColors) -> u32 {
        super::look::state_color(state, t)
    }

    /// A live session as its row in the Agents list shows it: identity,
    /// state and last report, read from the workspace and the terminals.
    ///
    /// Shared with the Projects list, so an agent under a worktree carries
    /// the same badge and state as it does here.
    pub(super) fn live_session_row(
        &self,
        p: &okena_workspace::state::ProjectData,
        role: AgentRole,
        workspace: &okena_workspace::state::Workspace,
        focused_id: Option<&str>,
        cx: &App,
    ) -> SessionRow {
        let (info, subtitle) = self.session_identity(p, role, workspace);
        // Whether its agent runs, live from the registry like the project
        // rows; what each agent is doing, from the daemon. The card is the
        // session's own agent's; agents opened in its other panes are lines
        // of their own.
        let (running, activity, agent, panes) = {
            let registry = self.terminals.lock();
            let split = p.pane_split(|tid| {
                registry.contains_key(tid) && workspace.agent_activity(&p.id, tid).is_some()
            });
            let detect_terminal = |tid: &str, title: Option<&str>| -> Option<String> {
                workspace
                    .terminal_agent(&p.id, tid)
                    .map(str::to_string)
                    .or_else(|| p.terminal_agent(tid, title))
                    .or_else(|| {
                        registry
                            .get(tid)
                            .and_then(|t| t.agent_session())
                            .and_then(|s| okena_core::agents::normalize_reported_agent(&s.agent))
                    })
                    .or_else(|| {
                        p.agent_sessions
                            .get(tid)
                            .and_then(|s| okena_core::agents::normalize_reported_agent(&s.agent))
                    })
                    .filter(|name| name != "agent")
            };
            let has_agent_pane = p
                .layout
                .as_ref()
                .is_some_and(|l| l.agent_terminal_path().is_some());
            let running = match &split.lead {
                Some(lead) => registry.contains_key(lead),
                // A session with an agent pane runs only while that does;
                // one without counts any live pane, as it always did.
                None if has_agent_pane => false,
                None => info.terminal_ids.iter().any(|tid| registry.contains_key(tid)),
            };
            let activity = split
                .lead
                .as_deref()
                .and_then(|lead| workspace.agent_activity(&p.id, lead));
            let agent = split
                .lead
                .as_deref()
                .and_then(|lead| {
                    let title = registry.get(lead).and_then(|t| t.title());
                    detect_terminal(lead, title.as_deref())
                })
                .or_else(|| p.session_agent());
            let panes: Vec<PaneRow> = split
                .others
                .iter()
                .map(|tid| {
                    let title = registry.get(tid).and_then(|t| t.title());
                    let pane_agent = detect_terminal(tid, title.as_deref());
                    let report = p.agent.as_ref().and_then(|a| a.panes.get(tid));
                    PaneRow {
                        project_id: p.id.clone(),
                        terminal_id: tid.clone(),
                        name: p.terminal_display_name(tid, title),
                        agent: pane_agent,
                        card: card_state(true, workspace.agent_activity(&p.id, tid)),
                        status: report
                            .and_then(|r| r.status.clone())
                            .filter(|s| !s.trim().is_empty()),
                    }
                })
                .collect();
            (running, activity, agent, panes)
        };
        let status = p
            .agent
            .as_ref()
            .and_then(|a| a.status.clone())
            .filter(|s| !s.trim().is_empty());
        let card = card_state(running, activity).with_loop_question(
            p.agent
                .as_ref()
                .and_then(|a| a.looped.as_ref())
                .is_some_and(|l| l.question.is_some()),
        );
        let finished = okena_workspace::state::session_cleanup::finished(
            p.agent.as_ref().and_then(|a| a.state),
            Some(card),
            p.agent
                .as_ref()
                .map(|a| {
                    a.tracked_prs
                        .iter()
                        .map(|pr| pr.state.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
        )
        .is_some();
        let pr = okena_core::pr_stage::pr_progress(
            &workspace.session_assets(p),
            p.agent.as_ref().and_then(|a| a.looped.as_ref()),
        );
        let landed = pr.as_ref().is_some_and(|pr| pr.stage == PrStage::Merged)
            && matches!(
                card,
                CardState::Waiting
                    | CardState::ReadyForReview
                    | CardState::Done
                    | CardState::Stopped
            )
            && okena_workspace::state::session_cleanup::alone_on_its_tasks(
                workspace.projects(),
                p,
            );
        SessionRow {
            finished,
            pr,
            landed,
            info,
            role,
            agent,
            depth: 0,
            pinned: false,
            focused: focused_id == Some(p.id.as_str()),
            card,
            status,
            tokens: p.agent_usage.as_ref().and_then(|usage| usage.tokens_short()),
            tickets: p
                .linked_tasks()
                .map(|t| (t.display_key.clone(), t.title.clone()))
                .collect(),
            repos: Vec::new(),
            orchestrator: matches!(
                p.purpose(),
                Some(okena_core::harness::AgentPurpose::Orchestrator)
            ),
            part: part_played(p, workspace, cx),
            change: p.spec_key().map(str::to_string),
            last_active: None,
            spec: p
                .agent
                .as_ref()
                .and_then(|a| a.spec.as_ref())
                .and_then(|l| l.change.clone())
                .filter(|c| subtitle.as_deref() != Some(c.as_str())),
            subtitle,
            panes,
        }
    }

    /// A closed session as the history shows it: its identity as it was
    /// while live, and when it was closed.
    pub(super) fn closed_session_row(
        &self,
        p: &okena_workspace::state::ProjectData,
        role: AgentRole,
        workspace: &okena_workspace::state::Workspace,
        focused_id: Option<&str>,
        now: u64,
    ) -> ClosedRow {
        let (info, subtitle) = self.session_identity(p, role, workspace);
        let when = p
            .closed_at
            .map(|at| format!("closed {}", okena_ui::ago::format_ago(at, now)))
            .unwrap_or_default();
        ClosedRow {
            info,
            role,
            agent: p.session_agent(),
            subtitle,
            when,
            focused: focused_id == Some(p.id.as_str()),
        }
    }

    /// Which machine runs the agent: a laptop for this one, a server and the
    /// connection's name for a remote one. Nothing while there is no remote
    /// connection, when every agent is this machine's anyway.
    fn render_agent_machine(&self, id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let local_id = okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
        let connections = self.remote_connection_snapshots(cx);
        if !connections.iter().any(|c| c.config.id != local_id) {
            return None;
        }
        let connection = self
            .workspace
            .read(cx)
            .project(id)
            .and_then(|p| p.connection_id.clone())
            .filter(|c| c != local_id);
        let t = theme(cx);
        // On this machine: nothing to say on a two-line row.
        let conn = connection?;
        let name = connections
            .iter()
            .find(|c| c.config.id == conn)
            .map(|c| c.config.name.clone())
            .unwrap_or(conn);
        let (icon, color, tip) = ("icons/server.svg", t.term_cyan, format!("Runs on {name}"));
        Some(
            h_flex()
                .id(SharedString::from(format!("agent-machine-{id}")))
                .flex_shrink_0()
                .max_w(px(110.0))
                .items_center()
                .gap(px(3.0))
                .text_color(rgb(color))
                // The icon alone: the row's first line is for the name. The
                // machine's name is on hover.
                .child(svg().path(icon).flex_shrink_0().size(px(12.0)).text_color(rgb(color)))
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
                .into_any_element(),
        )
    }

    /// Whether the card's primary badge is already the coding agent itself
    /// (free-form custom session with no ticket shown), so Line 2 should not
    /// repeat it.
    fn badge_is_coding_agent(
        row: &SessionRow,
        shows: &impl Fn(AgentCardPart) -> bool,
    ) -> bool {
        !(row.orchestrator && shows(AgentCardPart::Role))
            && (row.tickets.is_empty() || !shows(AgentCardPart::Ticket))
            && row.role == AgentRole::Custom
            && row.agent.is_some()
            && shows(AgentCardPart::Agent)
    }

    /// Whether the settings turn every field off: the agent is one line, and
    /// only its mark and wash say what state it is in.
    fn is_bare(shows: &impl Fn(AgentCardPart) -> bool) -> bool {
        !AgentCardPart::FIELDS.into_iter().any(shows)
    }

    /// The card's badge: its ticket's key when it works on one, its kind
    /// otherwise. More tickets add a "+N" whose tooltip lists them all; the
    /// key alone shows the ticket's title on hover.
    /// `None` when the settings leave nothing to say.
    fn render_agent_badge(
        &self,
        row: &SessionRow,
        kind_color: u32,
        shows: &impl Fn(AgentCardPart) -> bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = theme(cx);
        // Plain monospaced text in the kind's colour, like a run's number:
        // the row's second line is read, not scanned for pills.
        let chip = |text: String| {
            div()
                .flex_shrink_0()
                .text_size(ui_text_ms(cx))
                .font_family("monospace")
                .text_color(rgb(kind_color))
                .child(text)
        };
        if row.orchestrator && shows(AgentCardPart::Role) {
            return Some(
                div()
                    .flex_shrink_0()
                    .text_size(ui_text_ms(cx))
                    .font_family("monospace")
                    .text_color(rgb(t.term_magenta))
                    .child("orchestrator")
                    .into_any_element(),
            );
        }
        let ticket = row.tickets.first().filter(|_| shows(AgentCardPart::Ticket));
        let Some((key, _)) = ticket else {
            if Self::badge_is_coding_agent(row, shows)
                && let Some(agent) = row.agent.as_deref()
            {
                return Some(render_coding_agent_chip(agent, kind_color, cx));
            }
            return shows(AgentCardPart::Role)
                .then(|| chip(row.role.badge().to_string()).into_any_element());
        };
        let tip: SharedString = row
            .tickets
            .iter()
            .map(|(key, title)| {
                if title.trim().is_empty() {
                    key.clone()
                } else {
                    format!("{key}  {title}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            .into();
        let more = row.tickets.len() - 1;
        Some(
            h_flex()
                .id(SharedString::from(format!("agent-tickets-{}", row.info.id)))
                .debug_selector(|| format!("agent-tickets-{}", row.info.id))
                .flex_shrink_0()
                .gap(px(3.0))
                .items_center()
                .child(chip(key.clone()))
                .when(more > 0, |d| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .px(px(4.0))
                            .rounded(px(3.0))
                            .border_1()
                            .border_color(okena_ui::theme::with_alpha(kind_color, 0.4))
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_secondary))
                            .child(format!("+{more}")),
                    )
                })
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
                .into_any_element(),
        )
    }

    /// What `row`'s card shows, by the settings of the project it is listed
    /// under.
    fn card_shows(&self, row: &SessionRow, cx: &App) -> impl Fn(AgentCardPart) -> bool + use<> {
        let settings = self.sidebar_settings(cx).agent_list;
        let project = (!settings.projects.is_empty())
            .then(|| {
                let workspace = self.workspace.read(cx);
                let session = workspace.project(&row.info.id)?;
                okena_workspace::state::agent_links::session_repos(session, workspace.projects())
                    .into_iter()
                    .next()
            })
            .flatten();
        move |part| settings.shows(part, project.as_deref())
    }

    /// The quick actions the settings put on a card: settle one that asks for
    /// you, snooze, and delete one whose pull requests are merged.
    fn render_quick_actions(
        &self,
        row: &SessionRow,
        shows: &impl Fn(AgentCardPart) -> bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = &row.info.id;
        let mut out = Vec::new();
        if shows(AgentCardPart::Settle) && row.card.wants_attention() {
            let id = id.clone();
            out.push(self.quick_action(
                format!("agent-quick-settle-{id}"),
                "icons/check.svg",
                "Settle until it does something new",
                move |this, cx| this.settle_agent(&id, cx),
                cx,
            ));
        }
        if shows(AgentCardPart::Snooze) {
            let id = id.clone();
            out.push(self.quick_action(
                format!("agent-quick-snooze-{id}"),
                "icons/clock.svg",
                "Snooze 1 hour",
                move |this, cx| {
                    this.snooze_agent(&id, Some(super::snoozed_section::SNOOZE_DEFAULT_MS), cx)
                },
                cx,
            ));
        }
        if shows(AgentCardPart::DeleteMerged) && row.landed {
            let id = id.clone();
            out.push(self.quick_action(
                format!("agent-landed-delete-{id}"),
                "icons/trash.svg",
                "Merged: delete the session and its worktrees",
                move |this, cx| this.request_session_delete(&id, false, cx),
                cx,
            ));
        }
        out
    }

    /// Take an agent out of "Needs you" until it does something new.
    fn settle_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        self.dispatch_action_for_project(
            id,
            ActionRequest::AgentSettle {
                project_id: id.to_string(),
                terminal_id: None,
                settle: true,
            },
            cx,
        );
        cx.notify();
    }

    /// The session's pull requests as a mark coloured by how far they are,
    /// with the number; the stage in words on hover.
    fn render_pr_chip(&self, row: &SessionRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pr = row.pr.as_ref()?;
        let color = super::look::pr_color(pr.stage, &theme(cx));
        let id = row.info.id.clone();
        let numbers: Vec<String> = pr.numbers.iter().map(|n| format!("#{n}")).collect();
        let tip: SharedString = match numbers.as_slice() {
            [] => pr.stage.label().to_string(),
            _ => format!("{} — {}", numbers.join(", "), pr.stage.label()),
        }
        .into();
        let text = match numbers.as_slice() {
            [] => None,
            [only] => Some(only.clone()),
            [first, rest @ ..] => Some(format!("{first} +{}", rest.len())),
        };
        let icon = match pr.stage {
            PrStage::Merged => "icons/check.svg",
            PrStage::Looping => "icons/refresh.svg",
            _ => "icons/git-pull-request.svg",
        };
        Some(
            h_flex()
                .id(SharedString::from(format!("agent-pr-{id}")))
                .debug_selector(move || format!("agent-pr-{id}"))
                .flex_shrink_0()
                .items_center()
                .gap(px(3.0))
                .text_size(ui_text_ms(cx))
                .font_family("monospace")
                .text_color(rgb(color))
                .child(svg().path(icon).flex_shrink_0().size(px(10.0)).text_color(rgb(color)))
                .children(text)
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
                .into_any_element(),
        )
    }

    /// A small button on a card. The click is the button's, not the card's.
    fn quick_action(
        &self,
        id: String,
        icon: &'static str,
        tip: &'static str,
        run: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .flex_shrink_0()
            .cursor_pointer()
            .size(px(16.0))
            .rounded(px(3.0))
            .flex()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(rgb(t.bg_hover)))
            .child(svg().path(icon).size(px(11.0)).text_color(rgb(t.text_secondary)))
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _window, cx| {
                cx.stop_propagation();
                run(this, cx);
            }))
            .into_any_element()
    }

    /// Ask the window to delete a session; `ask` shows its delete card first.
    fn request_session_delete(&mut self, id: &str, ask: bool, cx: &mut Context<Self>) {
        self.request_broker.update(cx, |broker, cx| {
            broker.push_overlay_request(
                okena_workspace::requests::OverlayRequest::DeleteAgentSession {
                    project_id: id.to_string(),
                    ask,
                },
                cx,
            );
        });
    }

    /// Add agent sessions to this window's Agents overview, or take them out.
    pub(super) fn set_agents_in_view(&mut self, ids: &[String], shown: bool, cx: &mut Context<Self>) {
        let window_id = self.window_id;
        let workspace = self.workspace.clone();
        self.focus_manager.update(cx, |fm, cx| {
            workspace.update(cx, |ws, cx| {
                for id in ids {
                    ws.set_agent_in_view(fm, window_id, id, shown, cx);
                }
            });
        });
        cx.notify();
    }

    /// The mark of `part`; `place` keeps it apart where an agent is drawn
    /// twice.
    fn render_part(
        part: Option<AgentPart>,
        place: &str,
        id: &str,
        cx: &App,
    ) -> Option<AnyElement> {
        let part = part?;
        let t = theme(cx);
        let (icon, name) = part.look();
        let key = format!("{place}-part-{id}");
        Some(
            div()
                .id(SharedString::from(key.clone()))
                .debug_selector(move || key)
                .flex_shrink_0()
                .child(
                    svg()
                        .path(icon)
                        .size(px(11.0))
                        .text_color(rgb(part.color(&t))),
                )
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(name).build(window, cx)
                })
                .into_any_element(),
        )
    }

    /// A session as one line: its state dot, ticket, title and state. A
    /// click opens it. `selector` names it for tests: `agent-card` under its
    /// group, `needs-you` in the Active view's strip.
    pub(super) fn render_agent_line(
        &self,
        row: &SessionRow,
        selector: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let id = row.info.id.clone();
        let renaming = is_renaming(&self.project_rename, &id);
        let name = row.info.name.clone();
        let state_color = Self::card_color(row.card, &t);
        let attention = row.card.wants_attention();
        let focused = row.focused;
        let shows = self.card_shows(row, cx);
        let says_state = shows(AgentCardPart::Status) || (attention && !Self::is_bare(&shows));
        let key = row
            .tickets
            .first()
            .filter(|_| shows(AgentCardPart::Ticket))
            .map(|(key, _)| key.clone());
        let title = match row.tickets.first() {
            Some((key, title)) if &row.info.name == key && !title.trim().is_empty() => {
                title.clone()
            }
            _ => row.info.name.clone(),
        };
        // What it last said, on hover: the line has no room for it.
        let tip: Option<SharedString> = row
            .status
            .clone()
            .filter(|s| !s.trim().is_empty())
            .map(|s| format!("{title}\n{s}").into());
        let hover_fill = okena_ui::theme::with_alpha(t.bg_hover, 1.0);
        // The same three tiers as a card, on a line: the dot's strength, and
        // an idle line dimmed until pointed at.
        let emphasis = CardEmphasis::of_state(row.card);
        let dim = (!focused && emphasis.opacity < 1.0).then_some(emphasis.opacity);

        // The id is the selector's, not the card's `agent-session-{id}`: an
        // agent that needs you is drawn twice, in the strip and in the list,
        // and GPUI keeps a click's state by element id. Two elements with one
        // id share it, and a click on either never fires.
        h_flex()
            .id(SharedString::from(format!("{selector}-{id}")))
            .debug_selector(|| format!("{selector}-{}", row.info.id))
            .cursor_pointer()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(6.0))
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(5.0))
            .when(focused, |d| {
                d.bg(okena_ui::theme::with_alpha(t.button_primary_bg, 0.08))
            })
            .when_some(dim, |d, dim| d.opacity(dim))
            .when(!focused, |d| d.hover(move |s| s.bg(hover_fill).opacity(1.0)))
            .child(super::look::state_indicator(&id, row.card, state_color))
            .children(Self::render_part(row.part, selector, &id, cx))
            .children(key.map(|key| {
                div()
                    .flex_shrink_0()
                    .text_size(ui_text_ms(cx))
                    .font_family("monospace")
                    .text_color(rgb(t.text_muted))
                    .child(key)
            }))
            .child(if renaming {
                sidebar_rename_input(
                    ElementId::Name(format!("agent-rename-{id}").into()),
                    &self.project_rename,
                    &t,
                    cx,
                )
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| div().flex_1().into_any_element())
            } else {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(okena_ui::tokens::ui_text(12.0, cx))
                    .text_color(rgb(if focused || attention {
                        t.text_primary
                    } else {
                        t.text_secondary
                    }))
                    .child(title)
                    .into_any_element()
            })
            .children(
                row.agent
                    .as_deref()
                    .filter(|_| shows(AgentCardPart::Agent))
                    .map(|agent| render_coding_agent_chip(agent, t.text_muted, cx)),
            )
            .children(
                shows(AgentCardPart::PullRequest)
                    .then(|| self.render_pr_chip(row, cx))
                    .flatten(),
            )
            .children(self.render_quick_actions(row, &shows, cx))
            .children(says_state.then(|| {
                div()
                    .flex_shrink_0()
                    .px(px(4.0))
                    .rounded(px(3.0))
                    .when(attention, |d| {
                        d.bg(okena_ui::theme::with_alpha(state_color, 0.2))
                    })
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(if attention { state_color } else { t.text_muted }))
                    .child(row.card.label())
            }))
            .when_some(tip, |d, tip| {
                d.tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let id = id.clone();
                    move |this, event: &MouseDownEvent, _window, cx| {
                        this.agent_menu = Some((id.clone(), event.position));
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.check_project_double_click(&id) {
                    this.start_project_rename(id.clone(), name.clone(), window, cx);
                } else {
                    this.focus_project_from_sidebar(id.clone(), true, cx);
                }
            }))
            .into_any_element()
    }

    /// A pane agent as a line under its session's card: the same state dot
    /// and tiers as a sub-agent's line, the pane's name, and its state. A
    /// click focuses its pane.
    pub(super) fn render_pane_agent_line(
        &self,
        pane: &PaneRow,
        selector: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let state_color = Self::card_color(pane.card, &t);
        let attention = pane.card.wants_attention();
        let emphasis = CardEmphasis::of_state(pane.card);
        let dim = (emphasis.opacity < 1.0).then_some(emphasis.opacity);
        let hover_fill = okena_ui::theme::with_alpha(t.bg_hover, 1.0);
        let tip: SharedString = match &pane.status {
            Some(status) => format!("{} — in a pane of this session\n{status}", pane.name),
            None => format!("{} — in a pane of this session", pane.name),
        }
        .into();
        let project_id = pane.project_id.clone();
        let terminal_id = pane.terminal_id.clone();
        let pane_style = pane
            .agent
            .as_deref()
            .and_then(okena_ui::agent_launcher::known_agent_style);
        let pane_agent_chip = pane.agent.as_deref().and_then(|agent| {
            let matches_name = pane.name.eq_ignore_ascii_case(agent)
                || pane
                    .name
                    .eq_ignore_ascii_case(&okena_core::agents::display_name(agent));
            (!matches_name).then(|| {
                let color = pane_style.map(|s| s.accent).unwrap_or(t.text_muted);
                div()
                    .flex_shrink_0()
                    .text_size(ui_text_ms(cx))
                    .font_family("monospace")
                    .text_color(rgb(color))
                    .child(agent.to_string())
            })
        });
        h_flex()
            // By the selector, like an agent line: one pane agent can be in
            // the strip and under its card at once.
            .id(SharedString::from(format!(
                "{selector}-{}-{}",
                pane.project_id, pane.terminal_id
            )))
            .debug_selector({
                let id = pane.terminal_id.clone();
                move || format!("{selector}-{id}")
            })
            .cursor_pointer()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(6.0))
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(5.0))
            .when_some(dim, |d, dim| d.opacity(dim))
            .hover(move |s| s.bg(hover_fill).opacity(1.0))
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(6.0))
                    .rounded_full()
                    .bg(okena_ui::theme::with_alpha(state_color, emphasis.bar_alpha)),
            )
            .child(
                svg()
                    .path(pane_style.map_or("icons/terminal.svg", |s| s.icon))
                    .flex_shrink_0()
                    .size(px(10.5))
                    .text_color(rgb(pane_style.map_or(t.text_muted, |s| s.accent))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(okena_ui::tokens::ui_text(12.0, cx))
                    .text_color(rgb(if attention {
                        t.text_primary
                    } else {
                        t.text_secondary
                    }))
                    .child(pane.name.clone()),
            )
            .children(pane_agent_chip)
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(4.0))
                    .rounded(px(3.0))
                    .when(attention, |d| {
                        d.bg(okena_ui::theme::with_alpha(state_color, 0.2))
                    })
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(if attention { state_color } else { t.text_muted }))
                    .child(pane.card.label()),
            )
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _window, cx| {
                this.cursor_index = None;
                let workspace = this.workspace.clone();
                let window_id = this.window_id;
                let (project_id, terminal_id) = (project_id.clone(), terminal_id.clone());
                this.focus_manager.update(cx, |fm, cx| {
                    workspace.update(cx, |ws, cx| {
                        ws.focus_terminal_by_id(fm, window_id, &project_id, &terminal_id, cx);
                    });
                    cx.notify();
                });
            }))
            .into_any_element()
    }

    /// A card's second line: ticket or kind, coding agent, pull requests,
    /// change, state, and what it said. Empty when the settings leave nothing
    /// of it, and the card is one line.
    fn render_card_details(
        &self,
        row: &SessionRow,
        body: Option<String>,
        shows: &impl Fn(AgentCardPart) -> bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = theme(cx);
        let attention = row.card.wants_attention();
        let mut out: Vec<AnyElement> = Vec::new();
        // A dot goes between two parts, never before the first.
        let dot = |out: &mut Vec<AnyElement>| {
            if !out.is_empty() {
                out.push(
                    div()
                        .flex_shrink_0()
                        .text_color(rgb(t.text_muted))
                        .child("·")
                        .into_any_element(),
                );
            }
        };
        out.extend(self.render_agent_badge(row, role_color(row.role, &t), shows, cx));
        if shows(AgentCardPart::Agent)
            && !Self::badge_is_coding_agent(row, shows)
            && let Some(agent) = row.agent.as_deref()
        {
            dot(&mut out);
            out.push(render_coding_agent_chip(agent, t.text_muted, cx));
        }
        if shows(AgentCardPart::PullRequest)
            && let Some(chip) = self.render_pr_chip(row, cx)
        {
            dot(&mut out);
            out.push(chip);
        }
        if shows(AgentCardPart::Role)
            && let Some(change) = &row.spec
        {
            out.push(
                div()
                    .flex_shrink_1()
                    .min_w(px(30.0))
                    .max_w(px(110.0))
                    .truncate()
                    .font_family("monospace")
                    .text_color(rgb(t.term_cyan))
                    .child(change.clone())
                    .into_any_element(),
            );
        }
        if shows(AgentCardPart::Status) || (attention && !Self::is_bare(shows)) {
            dot(&mut out);
            out.push(
                div()
                    .flex_shrink_0()
                    .when(attention, |d| d.font_weight(FontWeight::MEDIUM))
                    .text_color(rgb(if attention {
                        Self::card_color(row.card, &t)
                    } else {
                        t.text_muted
                    }))
                    .child(row.card.label())
                    .into_any_element(),
            );
        }
        if shows(AgentCardPart::Status)
            && let Some(text) = body
        {
            dot(&mut out);
            out.push(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(t.text_secondary))
                    .child(text)
                    .into_any_element(),
            );
        }
        out
    }

    /// One agent as a two-line row: a mark for what it is doing, its name, a
    /// server icon when it runs on another machine, and how long ago it was
    /// active; then its ticket or kind, its OpenSpec change, its state and
    /// what it last said. Repositories, memory and tokens are on hover.
    ///
    /// An agent that wants you gets a coloured mark, state and a faint wash,
    /// so a list of ten reads as "these two".
    /// With nothing for its second line it is one line.
    pub(super) fn render_agent_card(
        &self,
        row: &SessionRow,
        nested: bool,
        group_repo: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let id = row.info.id.clone();
        let renaming = is_renaming(&self.project_rename, &id);
        let name = row.info.name.clone();
        let state_color = Self::card_color(row.card, &t);
        let attention = row.card.wants_attention();
        let focused = row.focused;
        let shows = self.card_shows(row, cx);
        let ticket = row.tickets.first();
        // A ticket session is usually named after its ticket, which the badge
        // now shows; the ticket's title says more than its key twice.
        let title = match ticket {
            Some((key, title)) if &row.info.name == key && !title.trim().is_empty() => {
                title.clone()
            }
            _ => row.info.name.clone(),
        };
        // The subtitle of a ticket session is the ticket's key, already the badge.
        let subtitle = row
            .subtitle
            .clone()
            .filter(|s| !row.tickets.iter().any(|(key, _)| key == s));
        let body = row.status.clone().or(subtitle);
        // The project, where the heading above it does not already say it:
        // a pinned card, or one working in more repos than its heading's.
        let project = (row.repos.len() > 1
            || row.repos.first().map(|(id, _)| id.as_str()) != group_repo)
            .then(|| {
                row.repos
                    .iter()
                    .map(|(_, name)| name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|names| !names.is_empty());
        // What its terminals hold, split and tab shells included; nothing
        // while no process runs in it.
        let memory = okena_workspace::process_memory::project_memory(&row.info.id, cx)
            .map(okena_workspace::process_memory::format_memory);
        let machine = self.render_agent_machine(&id, cx);
        // Flat and neutral, so a list of ten is calm. The thin bar on the left
        // edge carries the agent's status colour (working, waiting, needs input,
        // blocked, stopped) so state is readable at a glance without arbitrary
        // per-card rainbow hues. The selected card stands out by a primary
        // border over a faint primary wash, and stays exactly that under the
        // pointer: hovering what is already selected should not look like a
        // second, different state.
        //
        // How strongly the card is drawn follows its tier (needs you, working,
        // idle): an agent that wants you carries a strong bar, a wash and a
        // status edge; a working one a clear bar and a light wash; an idle
        // one is dimmed until pointed at. See `CardEmphasis`.
        let emphasis = CardEmphasis::of_state(row.card);
        // A pinned card is one you chose to keep in view; its pin says so.
        let pinned = row.pinned && !nested;
        // Two lines, like a run in a list of runs: what it is doing as a
        // mark, its name and how long ago; then its ticket, its state and
        // what it last said. Everything else is on hover, so a list of ten
        // fits on a screen. The open one sits on a primary wash; one that
        // wants you on a faint wash of its state's colour; an idle one is
        // dimmed until pointed at.
        let fill = if focused {
            okena_ui::theme::with_alpha(t.button_primary_bg, 0.12)
        } else if attention {
            okena_ui::theme::with_alpha(state_color, 0.08)
        } else {
            okena_ui::theme::with_alpha(t.bg_secondary, 0.0)
        };
        let border = if focused {
            okena_ui::theme::with_alpha(t.button_primary_bg, 0.45)
        } else {
            okena_ui::theme::with_alpha(t.border, 0.0)
        };
        let dim = (!focused && emphasis.opacity < 1.0).then_some(emphasis.opacity);
        let last_active = row.last_active.clone();
        let hover_fill = okena_ui::theme::with_alpha(t.bg_hover, 1.0);
        // Everything the two lines leave out, for the pointer.
        let tip: SharedString = {
            let mut lines = vec![title.clone()];
            if let Some(text) = &body {
                lines.push(text.clone());
            }
            let mut facts: Vec<String> = Vec::new();
            if Self::is_bare(&shows) {
                facts.push(row.card.label().to_string());
            }
            if let Some(agent) = &row.agent {
                facts.push(okena_core::agents::display_name(agent));
            }
            if let Some(change) = &row.spec {
                facts.push(format!("spec {change}"));
            }
            if let Some(names) = &project {
                facts.push(names.clone());
            }
            if let Some(memory) = &memory {
                facts.push(memory.clone());
            }
            if let Some(tokens) = &row.tokens {
                facts.push(format!("{tokens} tokens"));
            }
            if !facts.is_empty() {
                lines.push(facts.join(" · "));
            }
            lines.join("\n").into()
        };
        let details = self.render_card_details(row, body, &shows, cx);
        h_flex()
            .id(SharedString::from(format!("agent-session-{id}")))
            .relative()
            .cursor_pointer()
            .w_full()
            .min_w_0()
            .items_start()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(7.0))
            .border_1()
            .border_color(border)
            .bg(fill)
            .when_some(dim, |d, dim| d.opacity(dim))
            .when(!focused, |d| d.hover(move |s| s.bg(hover_fill).opacity(1.0)))
            .child(
                div()
                    .pt(px(2.0))
                    .child(super::look::state_indicator(&id, row.card, state_color)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.0))
                    // Line 1: the name, and how long ago.
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.0))
                            .children(Self::render_part(row.part, "agent-card", &id, cx))
                            .child(if renaming {
                                sidebar_rename_input(
                                    ElementId::Name(format!("agent-rename-{id}").into()),
                                    &self.project_rename,
                                    &t,
                                    cx,
                                )
                                .map(IntoElement::into_any_element)
                                .unwrap_or_else(|| div().flex_1().into_any_element())
                            } else {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(okena_ui::tokens::ui_text(13.0, cx))
                                    .when(emphasis.bold_title || attention, |d| {
                                        d.font_weight(FontWeight::MEDIUM)
                                    })
                                    .text_color(rgb(t.text_primary))
                                    .child(title.clone())
                                    .into_any_element()
                            })
                            .when(pinned, |d| {
                                d.child(
                                    svg()
                                        .path("icons/bookmark.svg")
                                        .flex_shrink_0()
                                        .size(px(11.0))
                                        .text_color(rgb(t.button_primary_bg)),
                                )
                            })
                            .children(machine)
                            .children(self.render_quick_actions(row, &shows, cx))
                            .children(last_active.map(|ago| {
                                div()
                                    .flex_shrink_0()
                                    .text_size(okena_ui::tokens::ui_text(10.5, cx))
                                    .font_family("monospace")
                                    .text_color(rgb(t.text_muted))
                                    .child(ago)
                            })),
                    )
                    // Line 2, unless there is nothing to put on it.
                    .when(!details.is_empty(), |d| {
                        d.child(
                            h_flex()
                                .debug_selector(|| format!("agent-details-{}", row.info.id))
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(ui_text_ms(cx))
                                .children(details),
                        )
                    }),
            )
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            })
            .debug_selector(|| format!("agent-card-{}", row.info.id))
            .relative()
            .children(focused.then(|| self.reveal_probe(&row.info.id, cx)))
            // Picked up to be placed among the pinned agents, or back out of
            // them. A sub-agent is not: it goes where its parent goes.
            .when(!nested, |d| {
                d.on_drag(
                    AgentDrag {
                        project_id: row.info.id.clone(),
                        name: row.info.name.clone(),
                        pinned: row.pinned,
                    },
                    |drag, _position, _window, cx| {
                        cx.new(|_| AgentDragView {
                            name: drag.name.clone(),
                        })
                    },
                )
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let id = id.clone();
                    move |this, event: &MouseDownEvent, _window, cx| {
                        this.agent_menu = Some((id.clone(), event.position));
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                // Second click on the card the user is already on: rename it,
                // the same gesture a project row takes.
                if this.check_project_double_click(&id) {
                    this.start_project_rename(id.clone(), name.clone(), window, cx);
                } else {
                    this.focus_project_from_sidebar(id.clone(), true, cx);
                }
            }))
            .into_any_element()
    }

    /// An agent and its group's other members as lines under it: the agents
    /// opened in other panes of its window, then the sessions listed under
    /// it (started beside it or by it, on its task's sub-tasks, on the same
    /// task or the same OpenSpec change).
    ///
    /// The card is the top session's; every member is one line, so a group
    /// reads as one piece of work without a card per agent. While the top
    /// session's agent runs it takes its members' reviews
    /// (`agent_groups::shown_to_you`): a member ready for review does not
    /// ask you, only one blocked or asking does. The fold row counts what is
    /// in the group. Folded, only the members that need you stay in view;
    /// open, finished members go to a "Finished" section of their own, shut
    /// until opened, with a button to close them all
    /// (`agent_groups::place_members`).
    ///
    /// `rows` is in `agent_tree` order, so a node's descendants follow it with
    /// a greater depth; this consumes them and returns how many rows it used.
    pub(super) fn render_agent_group(
        &self,
        rows: &[SessionRow],
        group_repo: Option<&str>,
        cx: &mut Context<Self>,
    ) -> (AnyElement, usize) {
        let parent_takes = agent_groups::parent_takes_reports(rows[0].card);
        self.render_agent_subgroup(rows, group_repo, parent_takes, cx)
    }

    fn render_agent_subgroup(
        &self,
        rows: &[SessionRow],
        group_repo: Option<&str>,
        parent_takes: bool,
        cx: &mut Context<Self>,
    ) -> (AnyElement, usize) {
        let root = &rows[0];
        let mut used = 1;
        // Each member under the card, with what its fold needs: the
        // strongest tier in it for you (its own and its pane agents', and
        // its sub-agents' for a nested group), whether it waits on its
        // parent's review, and whether it is finished.
        let mut children: Vec<(AnyElement, agent_groups::Member, Option<String>)> = Vec::new();
        for pane in &root.panes {
            let tier = AgentTier::of(agent_groups::shown_to_you(pane.card, parent_takes));
            children.push((
                self.render_pane_agent_line(pane, "agent-pane", cx),
                agent_groups::Member {
                    tier,
                    with_parent: false,
                    finished: false,
                },
                None,
            ));
        }
        while used < rows.len() && rows[used].depth > root.depth {
            let member = &rows[used];
            let (child, consumed) =
                self.render_agent_subgroup(&rows[used..], group_repo, parent_takes, cx);
            let consumed = consumed.max(1);
            let tier = rows[used..used + consumed]
                .iter()
                .map(|r| r.tier_for_you(parent_takes))
                .min()
                .unwrap_or(AgentTier::Idle);
            let info = agent_groups::Member {
                tier,
                with_parent: parent_takes && member.card == CardState::ReadyForReview,
                // A member with members of its own that are not finished is
                // not done with.
                finished: rows[used..used + consumed].iter().all(|r| r.finished),
            };
            children.push((child, info, Some(member.info.id.clone())));
            used += consumed;
        }
        let nested = root.depth > 0;
        let card = if nested {
            self.render_agent_line(root, "agent-card", cx)
        } else {
            self.render_agent_card(root, false, group_repo, cx)
        };
        if children.is_empty() {
            return (card, used);
        }

        let t = theme(cx);
        let members: Vec<agent_groups::Member> = children.iter().map(|(_, m, _)| *m).collect();
        let attention = members.iter().any(|m| m.tier == AgentTier::NeedsYou);
        let folded = self
            .sidebar_tree(cx)
            .is_some_and(|tree| tree.collapsed_agent_groups.contains(&root.info.id));
        let fold_id = root.info.id.clone();
        let finished_open = self.finished_open.contains(&fold_id);
        let places = agent_groups::place_members(&members, folded, finished_open);
        let summary = agent_groups::fold_summary(&members);
        // The finished members, to close in one go; the section shows when
        // the group is open and has any.
        let finished_ids: Vec<String> = children
            .iter()
            .filter(|(_, m, _)| m.finished && m.tier != AgentTier::NeedsYou)
            .filter_map(|(_, _, id)| id.clone())
            .collect();
        // No frame: the members hang off a thin guide under the card, one
        // line each, so a group of five reads as one card and a short list
        // rather than six cards.
        let guide = if attention {
            okena_ui::theme::with_alpha(t.warning, 0.6)
        } else {
            okena_ui::theme::with_alpha(t.border, 0.9)
        };
        let mut listed: Vec<AnyElement> = Vec::new();
        let mut finished: Vec<AnyElement> = Vec::new();
        for ((child, _, _), place) in children.into_iter().zip(places) {
            match place {
                agent_groups::Place::Listed => listed.push(child),
                agent_groups::Place::Finished => finished.push(child),
                agent_groups::Place::Hidden => {}
            }
        }
        let finished_section = (!folded && !finished_ids.is_empty()).then(|| {
            self.render_finished_section(&fold_id, finished_ids, finished_open, finished, cx)
        });
        let group = v_flex().w_full().min_w_0().gap(px(1.0)).child(card).child(
            v_flex()
                .w_full()
                .min_w_0()
                .ml(px(if nested { 6.0 } else { 9.0 }))
                .pl(px(4.0))
                .border_l_1()
                .border_color(guide)
                .child(
                    h_flex()
                        .id(SharedString::from(format!("agent-group-fold-{fold_id}")))
                        .debug_selector(|| format!("agent-fold-{fold_id}"))
                        .px(px(4.0))
                        .py(px(1.0))
                        .gap(px(3.0))
                        .items_center()
                        .cursor_pointer()
                        .rounded(px(3.0))
                        .hover(|s| s.bg(rgb(t.bg_hover)))
                        .child(
                            svg()
                                .path(if folded {
                                    "icons/chevron-right.svg"
                                } else {
                                    "icons/chevron-down.svg"
                                })
                                .flex_shrink_0()
                                .size(px(9.0))
                                .text_color(rgb(t.text_muted)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(ui_text_ms(cx))
                                .text_color(rgb(if attention { t.warning } else { t.text_muted }))
                                .child(summary),
                        )
                        .on_click(cx.listener({
                            let fold_id = fold_id.clone();
                            move |this, _, _window, cx| {
                                this.toggle_agent_group(&fold_id, cx);
                                cx.stop_propagation();
                                cx.notify();
                            }
                        })),
                )
                .children(listed)
                .children(finished_section),
        );
        (group.into_any_element(), used)
    }

    /// A group's "Finished" section: a row that opens and shuts it, with a
    /// button that closes every finished member (`AgentCloseSessions`: into
    /// the Agents history, worktrees removed when that loses nothing), and
    /// the members under it while open.
    fn render_finished_section(
        &self,
        fold_id: &str,
        ids: Vec<String>,
        open: bool,
        members: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let count = ids.len();
        let header = h_flex()
            .id(SharedString::from(format!(
                "agent-group-finished-{fold_id}"
            )))
            .debug_selector(|| format!("agent-finished-{fold_id}"))
            .w_full()
            .px(px(4.0))
            .py(px(1.0))
            .gap(px(3.0))
            .items_center()
            .cursor_pointer()
            .rounded(px(3.0))
            .hover(|s| s.bg(rgb(t.bg_hover)))
            .child(
                svg()
                    .path(if open {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    })
                    .flex_shrink_0()
                    .size(px(9.0))
                    .text_color(rgb(t.text_muted)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child(format!("Finished ({count})")),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "agent-group-close-finished-{fold_id}"
                    )))
                    .debug_selector(|| format!("agent-close-finished-{fold_id}"))
                    .flex_shrink_0()
                    .px(px(5.0))
                    .rounded(px(3.0))
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_secondary))
                    .hover(|s| s.bg(rgb(t.bg_hover)).text_color(rgb(t.text_primary)))
                    .child(if count == 1 {
                        "Close".to_string()
                    } else {
                        format!("Close {count}")
                    })
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        cx.stop_propagation();
                        this.close_sessions(ids.clone(), cx);
                    })),
            )
            .on_click(cx.listener({
                let fold_id = fold_id.to_string();
                move |this, _, _window, cx| {
                    if !this.finished_open.remove(&fold_id) {
                        this.finished_open.insert(fold_id.clone());
                    }
                    cx.notify();
                }
            }));
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(1.0))
            .child(header)
            .children(members)
            .into_any_element()
    }

    /// Close these sessions into the Agents history, removing the worktrees
    /// only they worked in when that loses nothing. One request per
    /// connection: a group can mix local and remote sessions.
    pub(super) fn close_sessions(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let mut by_owner: Vec<(String, Vec<String>)> = Vec::new();
        {
            let workspace = self.workspace.read(cx);
            for id in ids {
                let owner = workspace
                    .project(&id)
                    .and_then(|p| p.connection_id.clone())
                    .unwrap_or_default();
                match by_owner.iter_mut().find(|(o, _)| *o == owner) {
                    Some((_, list)) => list.push(id),
                    None => by_owner.push((owner, vec![id])),
                }
            }
        }
        for (_, ids) in by_owner {
            let Some(first) = ids.first().cloned() else {
                continue;
            };
            self.dispatch_action_for_project(
                &first,
                ActionRequest::AgentCloseSessions {
                    project_ids: ids,
                    remove_worktrees: true,
                },
                cx,
            );
        }
        cx.notify();
    }

    /// The live agent sessions of the space showing, in the order both lists
    /// draw them: pinned groups first, then the header's sort.
    pub(super) fn live_agent_order(
        &self,
        workspace: &okena_workspace::state::Workspace,
        cx: &App,
    ) -> Vec<OrderedAgent> {
        let settings = self.sidebar_settings(cx).agent_list;
        let now = okena_ui::ago::now_millis();
        let live: Vec<&okena_workspace::state::ProjectData> = workspace
            .projects_in_active_space()
            // Closed sessions are the history's, behind the header's button;
            // okena's own agents are the System row's; residents are faces
            // above the list; snoozed ones wait in the Snoozed section below.
            .filter(|p| {
                p.agent_role().is_some()
                    && !p.is_closed()
                    && !is_system(workspace, p)
                    && !super::is_resident(p)
                    && !p.is_snoozed(now)
            })
            .collect();
        let project_order = &workspace.data().project_order;
        let heads: agent_order::Heads = live
            .iter()
            .filter_map(|p| Some((p.id.clone(), part_played(p, workspace, cx)?.head()?)))
            .collect();
        match workspace.data().window(self.window_id) {
            Some(w) if w.agent_list_view.is_custom() => {
                agent_order::order_custom(&live, project_order, &w.agents_custom_order, &heads)
            }
            window => {
                let sort = window.map(|w| w.agent_sort_mode).unwrap_or_default();
                // Always a live sort to start from: only the sections arranged
                // by hand leave the pins out.
                let start = match sort {
                    AgentSortMode::Custom => AgentSortMode::Activity,
                    live => live,
                };
                let base = agent_order::order_live_led(&live, project_order, start, &heads);
                // A project's own sort is for its section, so only where the
                // list has sections.
                if window.is_some_and(|w| w.agent_list_view.is_active()) {
                    return base;
                }
                let own = &settings.projects;
                [AgentSortMode::Activity, AgentSortMode::Name, AgentSortMode::Custom]
                    .into_iter()
                    .filter(|mode| {
                        *mode != start
                            && (*mode == sort || own.values().any(|o| o.sort == Some(*mode)))
                    })
                    .fold(base, |base, mode| {
                        let other = match (mode, window) {
                            (AgentSortMode::Custom, Some(w)) => agent_order::order_custom(
                                &live,
                                project_order,
                                &w.agents_custom_order,
                                &heads,
                            ),
                            _ => agent_order::order_live_led(&live, project_order, mode, &heads),
                        };
                        agent_order::resort_projects(base, other, |id| {
                            let section = section_of(workspace, id);
                            (settings.sort_in(&section, sort) == mode).then_some(section)
                        })
                    })
            }
        }
    }

    /// How the agents of the project section `section` are sorted: the
    /// project's own choice, else the window's.
    pub(super) fn section_sort(&self, section: &str, cx: &App) -> AgentSortMode {
        let sort = self
            .workspace
            .read(cx)
            .data()
            .window(self.window_id)
            .map(|w| w.agent_sort_mode)
            .unwrap_or_default();
        self.sidebar_settings(cx).agent_list.sort_in(section, sort)
    }

    /// The top-level agents the agent `id` is arranged among by hand, top to
    /// bottom: the whole list in the Custom view, its project's section where
    /// that is sorted by hand. `None` where a sort or the pins place it.
    pub(super) fn arranged_among(&self, id: &str, cx: &App) -> Option<Vec<String>> {
        let view = self.agent_list_view(cx);
        if view.is_custom() {
            return Some(self.listed_roots(cx));
        }
        let workspace = self.workspace.read(cx);
        let section = section_of(workspace, id);
        if view.is_active() || self.section_sort(&section, cx) != AgentSortMode::Custom {
            return None;
        }
        let mut roots = self.listed_roots(cx);
        roots.retain(|root| section_of(workspace, root) == section);
        Some(roots)
    }

    /// Put project sections in the order the window has them in. `heading` is
    /// a section's project id, `None` for the agents tied to none, and name.
    pub(super) fn sort_sections<T>(
        &self,
        sections: &mut [T],
        heading: impl Fn(&T) -> (Option<&str>, &str),
        cx: &App,
    ) {
        let workspace = self.workspace.read(cx);
        let window = workspace.data().window(self.window_id);
        let sort = window.map(|w| w.agent_project_sort).unwrap_or_default();
        let custom = window.map(|w| w.agent_projects_order.as_slice()).unwrap_or_default();
        // The open agent counts for its project though it is drawn above.
        let mut active: HashMap<String, u64> = HashMap::new();
        if sort == AgentProjectSort::Activity {
            let mut section = String::new();
            for agent in self.live_agent_order(workspace, cx) {
                if agent.depth == 0 {
                    section = section_of(workspace, &agent.id);
                }
                let at = workspace.project(&agent.id).and_then(|p| p.last_activity_at);
                let latest = active.entry(section.clone()).or_default();
                *latest = (*latest).max(at.unwrap_or(0));
            }
        }
        let place = |section: &T| {
            let (id, name) = heading(section);
            (id.map(str::to_string), name.to_string())
        };
        sections.sort_by(|a, b| {
            let (a, b) = (place(a), place(b));
            let section = |s: &(Option<String>, String)| active.get(s.0.as_deref()?).copied();
            agent_order::compare_sections(
                agent_order::ProjectSection {
                    id: a.0.as_deref(),
                    name: &a.1,
                    active_at: section(&a),
                },
                agent_order::ProjectSection {
                    id: b.0.as_deref(),
                    name: &b.1,
                    active_at: section(&b),
                },
                sort,
                custom,
            )
        });
    }

    /// The projects with agents, in the order their headings are listed.
    fn listed_projects(&self, cx: &App) -> Vec<String> {
        let workspace = self.workspace.read(cx);
        let mut sections: Vec<(String, String)> = Vec::new();
        for root in self.listed_roots(cx) {
            let id = section_of(workspace, &root);
            let Some(project) = workspace.project(&id) else { continue };
            if !sections.iter().any(|(known, _)| *known == id) {
                sections.push((id, project.name.clone()));
            }
        }
        self.sort_sections(&mut sections, |(id, name)| (Some(id), name), cx);
        sections.into_iter().map(|(id, _)| id).collect()
    }

    /// Sort this window's project headings by `sort`. The first time, the
    /// Custom order starts from the list on screen.
    pub(super) fn set_project_sort(&mut self, sort: AgentProjectSort, cx: &mut Context<Self>) {
        let window_id = self.window_id;
        let unset = self
            .workspace
            .read(cx)
            .data()
            .window(window_id)
            .is_some_and(|w| w.agent_projects_order.is_empty());
        let order =
            (sort == AgentProjectSort::Custom && unset).then(|| self.listed_projects(cx));
        self.workspace.update(cx, |ws, cx| {
            ws.set_agent_project_sort(window_id, sort, order, cx);
        });
        cx.notify();
    }

    /// Sort the agents under each project of this window by `sort`. The first
    /// time, the Custom order starts from the list on screen.
    pub(super) fn set_section_sort(&mut self, sort: AgentSortMode, cx: &mut Context<Self>) {
        let window_id = self.window_id;
        let unset = self
            .workspace
            .read(cx)
            .data()
            .window(window_id)
            .is_some_and(|w| w.agents_custom_order.is_empty());
        let seed = (sort == AgentSortMode::Custom && unset).then(|| self.listed_roots(cx));
        self.workspace.update(cx, |ws, cx| {
            if let Some(order) = seed {
                ws.set_agents_custom_order(window_id, order, cx);
            }
            ws.set_agent_sort_mode(window_id, sort, cx);
        });
        cx.notify();
    }

    /// Put the project `dragged` just above `before`, or last. Under a sort,
    /// that makes the list on screen the Custom order, with this one moved.
    fn arrange_project(&mut self, dragged: &str, before: Option<&str>, cx: &mut Context<Self>) {
        let shown = self.listed_projects(cx);
        let window_id = self.window_id;
        self.workspace.update(cx, |ws, cx| {
            let Some(window) = ws.data().window(window_id) else { return };
            let kept = &window.agent_projects_order;
            let (first, then) = match window.agent_project_sort {
                // One not arranged yet is listed last, and stays there.
                AgentProjectSort::Custom => (kept, &shown),
                _ => (&shown, kept),
            };
            let mut order = first.clone();
            order.extend(then.iter().filter(|id| !first.contains(id)).cloned());
            if let Some(order) = agent_order::arrange_custom(&order, &shown, dragged, before) {
                ws.set_agent_project_sort(window_id, AgentProjectSort::Custom, Some(order), cx);
            }
        });
        cx.notify();
    }

    /// The top-level agents as listed now, top to bottom.
    pub(super) fn listed_roots(&self, cx: &App) -> Vec<String> {
        self.live_agent_order(self.workspace.read(cx), cx)
            .into_iter()
            .filter(|agent| agent.depth == 0)
            .map(|agent| agent.id)
            .collect()
    }

    /// Put the agent `dragged` just above `before` in the Custom order, or
    /// last among the ones it is arranged with. This window's own order: nothing is sent to a daemon.
    pub(super) fn arrange_agent(
        &mut self,
        dragged: &str,
        before: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = self.arranged_among(dragged, cx) else { return };
        if before.is_some_and(|id| !shown.iter().any(|root| root == id)) {
            return;
        }
        let window_id = self.window_id;
        self.workspace.update(cx, |ws, cx| {
            let Some(order) = ws.data().window(window_id).and_then(|w| {
                agent_order::arrange_custom(&w.agents_custom_order, &shown, dragged, before)
            }) else {
                return;
            };
            ws.set_agents_custom_order(window_id, order, cx);
        });
        cx.notify();
    }

    /// The live system agents of the space showing (`AgentPurpose::is_system`,
    /// and what they started), most recently active first: listed apart, in
    /// the System row at the foot of the Agents list.
    pub(super) fn live_system_agents(&self, cx: &App) -> Vec<SessionRow> {
        let workspace = self.workspace.read(cx);
        let focused_id = self.focus_manager.read(cx).focused_project_id().cloned();
        let mut system: Vec<&okena_workspace::state::ProjectData> = workspace
            .projects_in_active_space()
            .filter(|p| p.agent_role().is_some() && !p.is_closed() && is_system(workspace, p))
            .collect();
        system.sort_by(|a, b| {
            b.last_activity_at
                .cmp(&a.last_activity_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        system
            .into_iter()
            .filter_map(|p| {
                let role = p.agent_role()?;
                Some(self.live_session_row(p, role, workspace, focused_id.as_deref(), cx))
            })
            .collect()
    }

    /// The System row: how many of okena's own agents run, folded to one line
    /// by default, each agent a line when open. Says when one needs you.
    /// Nothing when none runs.
    pub(super) fn render_system_agents(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rows = self.live_system_agents(cx);
        if rows.is_empty() {
            return None;
        }
        let t = theme(cx);
        let open = self.system_agents_open;
        let asking = rows.iter().filter(|row| row.wants_attention()).count();
        let working = rows
            .iter()
            .filter(|row| matches!(row.card, CardState::Working))
            .count();
        let mut summary = vec![rows.len().to_string()];
        if asking > 0 {
            summary.push(format!("{asking} need{} you", if asking == 1 { "s" } else { "" }));
        }
        if working > 0 {
            summary.push(format!("{working} working"));
        }
        let header = h_flex()
            .id("system-agents")
            .debug_selector(|| "system-agents".to_string())
            .w_full()
            .px(px(4.0))
            .py(px(2.0))
            .gap(px(5.0))
            .items_center()
            .cursor_pointer()
            .rounded(px(3.0))
            .hover(|s| s.bg(rgb(t.bg_hover)))
            .child(
                svg()
                    .path(if open {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    })
                    .flex_shrink_0()
                    .size(px(9.0))
                    .text_color(rgb(t.text_muted)),
            )
            .child(super::look::section_label("System", cx))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(if asking > 0 { t.warning } else { t.text_muted }))
                    .child(summary.join(" · ")),
            )
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new(
                    "Agents okena runs for itself: the fleet curator, test environment detection",
                )
                .build(window, cx)
            })
            .on_click(cx.listener(|this, _, _window, cx| {
                this.system_agents_open = !this.system_agents_open;
                cx.notify();
            }));
        let lines = open.then(|| {
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(1.0))
                .children(
                    rows.iter()
                        .map(|row| self.render_agent_line(row, "system-agent", cx)),
                )
        });
        Some(
            v_flex()
                .w_full()
                .min_w_0()
                .pt(px(4.0))
                .gap(px(1.0))
                .border_t_1()
                .border_color(rgb(t.border))
                .child(header)
                .children(lines)
                .into_any_element(),
        )
    }

    /// The agent to move to from `current` by `delta` steps through `order`,
    /// wrapping at the ends. With nothing current, a step forward starts at
    /// the top and a step back at the bottom.
    pub(super) fn step_through(order: &[String], current: Option<&str>, delta: isize) -> Option<String> {
        if order.is_empty() {
            return None;
        }
        let len = order.len() as isize;
        let at = current.and_then(|id| order.iter().position(|o| o == id));
        let next = match at {
            Some(at) => (at as isize + delta).rem_euclid(len),
            None if delta >= 0 => 0,
            None => len - 1,
        };
        Some(order[next as usize].clone())
    }

    /// The live agents in the order the Agents list draws them, the ones it
    /// shows; with `waiting_only`, just the ones that wait on you, folded
    /// away or not (a folded group still shows them).
    pub(super) fn agent_step_order(&self, waiting_only: bool, cx: &App) -> Vec<String> {
        self.agent_outline(cx)
            .into_iter()
            .filter(|row| if waiting_only { row.needs_you } else { row.shown })
            .map(|row| row.id)
            .collect()
    }

    /// The session on screen: the focused project, else the focused
    /// terminal's.
    pub(super) fn current_session(&self, cx: &App) -> Option<String> {
        let fm = self.focus_manager.read(cx);
        fm.focused_project_id()
            .cloned()
            .or_else(|| fm.focused_terminal_state().map(|state| state.project_id))
    }

    /// The order a step from `current` walks: the list's, or while a run of
    /// steps continues from where the last one landed, that run's — less what
    /// has left it, plus what has joined at the end. The session on screen
    /// stays in, so the step knows where it is even once it no longer waits.
    pub(super) fn run_order(
        &self,
        waiting_only: bool,
        current: Option<&str>,
        cx: &App,
    ) -> Vec<String> {
        let fresh = self.agent_step_order(waiting_only, cx);
        let Some(run) = self
            .step_run
            .as_ref()
            .filter(|run| run.waiting_only == waiting_only && Some(run.at.as_str()) == current)
        else {
            return fresh;
        };
        let mut order: Vec<String> = run
            .order
            .iter()
            .filter(|id| fresh.contains(id) || Some(id.as_str()) == current)
            .cloned()
            .collect();
        order.extend(fresh.into_iter().filter(|id| !run.order.contains(id)));
        order
    }

    /// Remember a step's run: it walked `order` and landed on `at`.
    pub(super) fn remember_step(&mut self, waiting_only: bool, order: Vec<String>, at: String) {
        self.step_run = Some(super::StepRun {
            waiting_only,
            order,
            at,
        });
    }

    /// Go to the next (`delta` 1) or previous (-1) agent session in the
    /// order the Agents list draws them, from the project on screen. With
    /// `waiting_only`, only agents waiting on you are stops. Returns whether
    /// there was one to go to.
    pub fn step_agent(&mut self, delta: isize, waiting_only: bool, cx: &mut Context<Self>) -> bool {
        let current = self.current_session(cx);
        let order = self.run_order(waiting_only, current.as_deref(), cx);
        let Some(next) = Self::step_through(&order, current.as_deref(), delta) else {
            return false;
        };
        self.remember_step(waiting_only, order, next.clone());
        self.focus_project_from_sidebar(next, true, cx);
        true
    }

    /// Settle the agent session on screen — take it out of Needs you, you
    /// have seen it — and go to the next one waiting on you after it in the
    /// list. Returns `(settled, moved)`: whether there was a session to
    /// settle, and whether there was another to go to.
    pub fn settle_and_step(&mut self, cx: &mut Context<Self>) -> (bool, bool) {
        let current = self.current_session(cx);
        // Before the settle: it mirrors back from the daemon later, and the
        // session on screen is where the step starts from either way.
        let order = self.run_order(true, current.as_deref(), cx);
        let next = Self::step_through(&order, current.as_deref(), 1)
            .filter(|next| Some(next) != current.as_ref());
        let settled = current
            .as_ref()
            .filter(|id| {
                self.workspace
                    .read(cx)
                    .project(id)
                    .is_some_and(|p| p.agent_role().is_some())
            })
            .cloned();
        if let Some(id) = &settled {
            self.dispatch_action_for_project(
                id,
                ActionRequest::AgentSettle {
                    project_id: id.clone(),
                    terminal_id: None,
                    settle: true,
                },
                cx,
            );
        }
        let moved = next.is_some();
        if let Some(next) = next {
            self.remember_step(true, order, next.clone());
            self.focus_project_from_sidebar(next, true, cx);
        }
        (settled.is_some(), moved)
    }

    /// Fold or unfold the sub-agents under the agent `id`. Kept in the
    /// window's sidebar tree, so a fold outlasts a restart like the rest of it.
    pub(super) fn toggle_agent_group(&mut self, id: &str, cx: &mut Context<Self>) {
        self.workspace.update(cx, |ws, cx| {
            ws.update_sidebar_tree(
                self.window_id,
                |tree| {
                    if !tree.collapsed_agent_groups.remove(id) {
                        tree.collapsed_agent_groups.insert(id.to_owned());
                    }
                },
                cx,
            );
        });
    }

    /// Place the agent `dragged` at `drop`: pin it there, move it within the
    /// pinned agents, or unpin it. Used by a drop and by the menu's pin item,
    /// which is a drop at the end of the pinned tier.
    ///
    /// Daemon-owned: the move and the pin are dispatched and mirror back, the
    /// move first so the agent is already in its place when it becomes pinned.
    pub(super) fn drop_agent(&mut self, dragged: &str, drop: AgentDrop, cx: &mut Context<Self>) {
        let plan = {
            let workspace = self.workspace.read(cx);
            let roots: Vec<(String, bool)> = self
                .live_agent_order(workspace, cx)
                .into_iter()
                .filter(|agent| agent.depth == 0)
                .map(|agent| (agent.id, agent.pinned))
                .collect();
            let order = order_of_owner(&workspace.data().project_order, dragged);
            agent_order::plan_drop(dragged, &drop, &roots, &order)
        };
        let Some(plan) = plan else { return };
        if let Some(new_index) = plan.move_to {
            self.dispatch_action_for_project(
                dragged,
                ActionRequest::MoveProject {
                    project_id: dragged.to_string(),
                    new_index,
                },
                cx,
            );
        }
        if plan.toggle_pinned {
            self.dispatch_action_for_project(
                dragged,
                ActionRequest::ToggleProjectPinned {
                    project_id: dragged.to_string(),
                },
                cx,
            );
        }
    }

    /// A strip of the Agents list an agent can be dropped on to pin it: above
    /// the first pinned agent, or below the last.
    fn render_pin_zone(
        &self,
        id: impl Into<SharedString>,
        drop: AgentDrop,
        invite: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let active = t.border_active;
        let id: SharedString = id.into();
        let selector = id.to_string();
        div()
            .id(id)
            .debug_selector(move || selector.clone())
            .w_full()
            .h(px(6.0))
            // With nothing pinned yet there is no tier to aim at, so while an
            // agent is being carried the strip opens up and says what it is.
            .when(invite, |d| {
                d.h(px(26.0))
                    .mb(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.0))
                    .border_1()
                    .border_dashed()
                    .border_color(okena_ui::theme::with_alpha(t.border, 0.9))
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child("Drop here to pin")
            })
            .drag_over::<AgentDrag>(move |style, _, _, _| {
                style
                    .border_color(rgb(active))
                    .bg(okena_ui::theme::with_alpha(active, 0.25))
            })
            .on_drop(cx.listener(move |this, drag: &AgentDrag, _window, cx| {
                this.drop_agent(&drag.project_id, drop.clone(), cx);
            }))
            .into_any_element()
    }

    /// The agent sessions in this workspace, under the project each works in:
    /// the pinned ones as arranged, then the rest ordered by the header's sort.
    /// In the Custom view, one flat list in the user's own order instead, where
    /// opening an agent does not move it.
    pub(super) fn render_agents_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let custom = self.agent_list_view(cx).is_custom();
        let workspace = self.workspace.read(cx);

        let focused_id = self.focus_manager.read(cx).focused_project_id().cloned();

        let by_id: HashMap<&str, &okena_workspace::state::ProjectData> = workspace
            .projects_in_active_space()
            .map(|p| (p.id.as_str(), p))
            .collect();
        let projects = &workspace.data().projects;
        let sessions: Vec<SessionRow> = self
            .live_agent_order(workspace, cx)
            .into_iter()
            .filter_map(|placed| {
                let p = by_id.get(placed.id.as_str())?;
                let mut row =
                    self.live_session_row(p, p.agent_role()?, workspace, focused_id.as_deref(), cx);
                row.depth = placed.depth;
                row.pinned = placed.pinned;
                row.repos = okena_workspace::state::agent_links::session_repos(p, projects)
                    .into_iter()
                    .filter_map(|id| {
                        let name = workspace.project(&id)?.name.clone();
                        Some((id, name))
                    })
                    .collect();
                Some(row)
            })
            .collect();

        // Each top-level agent with its sub-agents is one group, and the unit
        // that is pinned and arranged. Every group sits under the project it
        // works in, the pinned ones first under the heading.
        let mut buckets: Vec<ProjectBucket> = Vec::new();
        let mut first_pinned: Option<String> = None;
        let mut open: Option<AnyElement> = None;
        let mut arranged: Vec<AnyElement> = Vec::new();
        let active = t.border_active;
        let mut i = 0;
        while i < sessions.len() {
            let root = &sessions[i];
            let repo = root.repos.first().cloned();
            if custom {
                let (group, used) = self.render_agent_group(&sessions[i..], None, cx);
                i += used.max(1);
                arranged.push(self.render_arranged_agent(&root.info.id, group, cx));
                continue;
            }
            let by_hand = self.section_sort(repo.as_ref().map_or("", |(id, _)| id), cx)
                == AgentSortMode::Custom;
            let (group, used) = self.render_agent_group(
                &sessions[i..],
                repo.as_ref().map(|(id, _)| id.as_str()),
                cx,
            );
            // The group of the session open in the main area goes on top, out
            // of its project, unless its place there was chosen by hand.
            if !by_hand && sessions[i..i + used.max(1)].iter().any(|row| row.focused) {
                open = Some(group);
                i += used.max(1);
                continue;
            }
            let attention = sessions[i..i + used.max(1)]
                .iter()
                .any(SessionRow::wants_attention);
            i += used.max(1);
            let id = repo.as_ref().map(|(id, _)| id.clone());
            let at = match buckets.iter().position(|b| b.id == id) {
                Some(at) => at,
                None => {
                    buckets.push(ProjectBucket {
                        id,
                        name: repo.map_or_else(|| "No project".to_string(), |(_, name)| name),
                        pinned: Vec::new(),
                        groups: Vec::new(),
                        by_hand,
                        agents: 0,
                        attention: false,
                    });
                    buckets.len() - 1
                }
            };
            let bucket = &mut buckets[at];
            bucket.agents += 1;
            bucket.attention |= attention;
            if by_hand {
                bucket.groups.push(self.render_arranged_agent(&root.info.id, group, cx));
                continue;
            }
            if !root.pinned {
                bucket.groups.push(group);
                continue;
            }
            // Dropped on a pinned agent, another lands just above it.
            let target = root.info.id.clone();
            first_pinned.get_or_insert_with(|| target.clone());
            bucket.pinned.push(
                div()
                    .id(SharedString::from(format!("agent-pinned-{target}")))
                    .w_full()
                    .drag_over::<AgentDrag>(move |style, _, _, _| {
                        style.border_t_2().border_color(rgb(active))
                    })
                    .on_drop(cx.listener(move |this, drag: &AgentDrag, _window, cx| {
                        this.drop_agent(
                            &drag.project_id,
                            AgentDrop::BeforePinned(target.clone()),
                            cx,
                        );
                    }))
                    .child(group)
                    .into_any_element(),
            );
        }

        let has_pinned = first_pinned.is_some();
        // Where agents are arranged by hand a pin means nothing.
        let any_pinnable = buckets.iter().any(|b| !b.by_hand) || buckets.is_empty();
        let head = self.render_pin_zone(
            "agent-pin-head",
            match first_pinned {
                Some(first) => AgentDrop::BeforePinned(first),
                None => AgentDrop::EndOfPinned,
            },
            !has_pinned && cx.has_active_drag(),
            cx,
        );
        // The tab header already says AGENTS, so an empty list says why it is
        // empty rather than showing nothing at all.
        let empty = sessions.is_empty().then(|| {
            div()
                .px(px(4.0))
                .py(px(10.0))
                .text_size(ui_text_ms(cx))
                .text_color(rgb(t.text_muted))
                .child(
                    "No agent sessions. Start work on a task, draft a change \
                     in the Library, or use + above.",
                )
        });
        v_flex()
            .w_full()
            .px(px(8.0))
            .pb(px(4.0))
            .children(open.map(|group| {
                v_flex()
                    .w_full()
                    .gap(px(6.0))
                    .pt(px(4.0))
                    .child(self.render_agents_heading("Open", None, t.text_secondary, cx))
                    .child(group)
            }))
            .when(!custom && any_pinnable, |d| d.child(head))
            .children(empty)
            .when(custom, |d| {
                d.child(
                    v_flex()
                        .w_full()
                        .gap(px(6.0))
                        .pt(px(6.0))
                        .children(arranged)
                        .child(self.render_arranged_tail("agent-custom-tail".into(), None, cx)),
                )
            })
            .child(
                v_flex()
                    .w_full()
                    .gap(px(6.0))
                    .children(self.render_project_buckets(buckets, cx)),
            )
            .children(
                self.render_system_agents(cx)
                    .map(|row| div().w_full().pt(px(8.0)).child(row)),
            )
            .into_any_element()
    }

    /// An agent's group where the user arranges them: another dropped on it
    /// lands just above it.
    fn render_arranged_agent(
        &self,
        id: &str,
        group: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = theme(cx).border_active;
        let target = id.to_string();
        let anywhere = self.agent_list_view(cx).is_custom();
        let (workspace, neighbour) = (self.workspace.clone(), target.clone());
        div()
            .id(SharedString::from(format!("agent-arranged-{target}")))
            .w_full()
            // An agent of another project has no place in this one.
            .can_drop(move |drag, _, cx| {
                drag.downcast_ref::<AgentDrag>().is_some_and(|drag| {
                    let workspace = workspace.read(cx);
                    anywhere
                        || section_of(workspace, &drag.project_id)
                            == section_of(workspace, &neighbour)
                })
            })
            .drag_over::<AgentDrag>(move |style, _, _, _| {
                style.border_t_2().border_color(rgb(active))
            })
            .on_drop(cx.listener(move |this, drag: &AgentDrag, _window, cx| {
                this.arrange_agent(&drag.project_id, Some(&target), cx);
            }))
            .child(group)
            .into_any_element()
    }

    /// The strip below the last arranged agent: dropped on it, one goes last.
    /// With `section`, only for the agents of that project.
    fn render_arranged_tail(
        &self,
        id: String,
        section: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = theme(cx).border_active;
        let selector = id.clone();
        let workspace = self.workspace.clone();
        div()
            .id(SharedString::from(id))
            .debug_selector(move || selector.clone())
            .w_full()
            .h(px(if section.is_some() { 6.0 } else { 16.0 }))
            .can_drop(move |drag, _, cx| {
                drag.downcast_ref::<AgentDrag>().is_some_and(|drag| {
                    section
                        .as_ref()
                        .is_none_or(|s| section_of(workspace.read(cx), &drag.project_id) == *s)
                })
            })
            .drag_over::<AgentDrag>(move |style, _, _, _| {
                style.border_t_2().border_color(rgb(active))
            })
            .on_drop(cx.listener(|this, drag: &AgentDrag, _window, cx| {
                this.arrange_agent(&drag.project_id, None, cx);
            }))
            .into_any_element()
    }

    /// The unpinned agents under a heading per project: the project's name,
    /// its machine, and how many agents work in it. Projects in the window's
    /// order for them, or dragged into one by their headings, agents tied to
    /// no repo last. A heading folds its agents away like a group's
    /// header does, kept in the same fold set under a `project:` key.
    fn render_project_buckets(
        &self,
        mut buckets: Vec<ProjectBucket>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.sort_sections(&mut buckets, |b| (b.id.as_deref(), &b.name), cx);
        let t = theme(cx);
        let active = t.border_active;
        let folds = self
            .sidebar_tree(cx)
            .map(|tree| tree.collapsed_agent_groups.clone())
            .unwrap_or_default();
        // Below the last project, where nothing else is there to drop on.
        let tail = buckets.last().is_some_and(|b| b.id.is_some()).then(|| {
            div()
                .id("agent-projects-tail")
                .debug_selector(|| "agent-projects-tail".to_string())
                .w_full()
                .h(px(16.0))
                .drag_over::<AgentProjectDrag>(move |style, _, _, _| {
                    style.border_t_2().border_color(rgb(active))
                })
                .on_drop(cx.listener(|this, drag: &AgentProjectDrag, _window, cx| {
                    this.arrange_project(&drag.project_id, None, cx);
                }))
                .into_any_element()
        });
        buckets
            .into_iter()
            .map(|bucket| {
                let fold_id = format!("project:{}", bucket.id.as_deref().unwrap_or(""));
                let folded = folds.contains(&fold_id);
                let machine = bucket
                    .id
                    .as_deref()
                    .and_then(|id| self.render_agent_machine(id, cx));
                let count = if bucket.agents == 1 {
                    "1 agent".to_string()
                } else {
                    format!("{} agents", bucket.agents)
                };
                let dragged = bucket.id.clone().map(|id| AgentProjectDrag {
                    project_id: id,
                    name: bucket.name.clone(),
                });
                let target = bucket.id.clone();
                v_flex()
                    .id(SharedString::from(format!("agent-section-{fold_id}")))
                    .w_full()
                    .min_w_0()
                    .gap(px(6.0))
                    // Dropped anywhere on a project, another lands above it;
                    // on the agents tied to none, last.
                    .drag_over::<AgentProjectDrag>(move |style, _, _, _| {
                        style.border_t_2().border_color(rgb(active))
                    })
                    .on_drop(cx.listener(move |this, drag: &AgentProjectDrag, _window, cx| {
                        this.arrange_project(&drag.project_id, target.as_deref(), cx);
                    }))
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("agent-project-{fold_id}")))
                            .debug_selector(|| format!("agent-project-{fold_id}"))
                            .w_full()
                            .min_w_0()
                            .px(px(4.0))
                            .pt(px(8.0))
                            .pb(px(2.0))
                            .gap(px(5.0))
                            .items_center()
                            .cursor_pointer()
                            .rounded(px(3.0))
                            .hover(|s| s.bg(rgb(t.bg_hover)))
                            .child(
                                svg()
                                    .path(if folded {
                                        "icons/chevron-right.svg"
                                    } else {
                                        "icons/chevron-down.svg"
                                    })
                                    .flex_shrink_0()
                                    .size(px(9.0))
                                    .text_color(rgb(t.text_muted)),
                            )
                            .child(
                                super::look::section_label(&bucket.name, cx)
                                    .min_w_0()
                                    .truncate(),
                            )
                            .children(machine)
                            .child(div().flex_1())
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(ui_text_ms(cx))
                                    // Folded, the heading is all that shows of
                                    // its agents, so it says when one wants you.
                                    .text_color(rgb(if folded && bucket.attention {
                                        t.warning
                                    } else {
                                        t.text_muted
                                    }))
                                    .child(count),
                            )
                            .when_some(dragged, |d, drag| {
                                d.on_drag(drag, |drag, _position, _window, cx| {
                                    cx.new(|_| AgentDragView { name: drag.name.clone() })
                                })
                            })
                            .on_click(cx.listener({
                                let fold_id = fold_id.clone();
                                move |this, _, _window, cx| {
                                    this.toggle_agent_group(&fold_id, cx);
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            })),
                    )
                    .when(!folded, |d| {
                        let key = bucket.id.clone().unwrap_or_default();
                        let has_pinned = !bucket.pinned.is_empty();
                        d.children(bucket.pinned)
                            // Below its last pinned agent: still pinned, after
                            // every pinned one.
                            .when(has_pinned, |d| {
                                d.child(self.render_pin_zone(
                                    format!("agent-pin-tail-{key}"),
                                    AgentDrop::EndOfPinned,
                                    false,
                                    cx,
                                ))
                            })
                            // Let go anywhere among the rest, a pinned agent
                            // is unpinned and the sort places it; an unpinned
                            // one has nowhere new to go.
                            .child(
                                v_flex()
                                    .id(SharedString::from(format!("agent-unpinned-{key}")))
                                    .w_full()
                                    .gap(px(6.0))
                                    .rounded(px(8.0))
                                    .can_drop(|drag, _, _| {
                                        drag.downcast_ref::<AgentDrag>()
                                            .is_some_and(|drag| drag.pinned)
                                    })
                                    .drag_over::<AgentDrag>(move |style, _, _, _| {
                                        style.bg(okena_ui::theme::with_alpha(t.border_active, 0.12))
                                    })
                                    .on_drop(cx.listener(|this, drag: &AgentDrag, _window, cx| {
                                        this.drop_agent(&drag.project_id, AgentDrop::Unpinned, cx);
                                    }))
                                    .children(bucket.groups),
                            )
                            .when(bucket.by_hand, |d| {
                                let id = format!("agent-arranged-tail-{key}");
                                d.child(self.render_arranged_tail(id, Some(key), cx))
                            })
                    })
                    .into_any_element()
            })
            .chain(tail)
            .collect()
    }

    /// The menu a right-click on an agent opens. Each item that applies to the
    /// agent is built below; which of them show, and in which order, is chosen
    /// in Settings → Agent List.
    pub(super) fn render_agent_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let Some((id, at)) = self.agent_menu.clone() else {
            return div().into_any_element();
        };
        let (name, placed) = {
            let workspace = self.workspace.read(cx);
            (
                workspace.project(&id).map(|p| p.name.clone()),
                self.live_agent_order(workspace, cx)
                    .into_iter()
                    .find(|agent| agent.id == id),
            )
        };
        let Some(name) = name else {
            return div().into_any_element();
        };
        // The other spaces it can go to: none for an agent on a remote
        // connection, whose spaces are that machine's.
        let destinations: Vec<(String, String)> = {
            let workspace = self.workspace.read(cx);
            match workspace.project(&id) {
                Some(project) => okena_workspace::spaces_state::spaces(cx)
                    .into_iter()
                    .filter(|space| super::space_selector::movable_to(project, &space.id))
                    .map(|space| (space.id, space.name))
                    .collect(),
                None => Vec::new(),
            }
        };
        let mut items: Vec<(AgentMenuItem, AnyElement)> = Vec::new();
        // Only a live, top-level agent has a place of its own to pin: a
        // sub-agent goes where its parent goes, and a closed one is history.
        if let Some(placed) = placed.filter(|agent| agent.depth == 0) {
            // The Custom order has no pinned tier: its top and foot are
            // places like any other.
            if let Some(among) = self.arranged_among(&id, cx) {
                let first = among.first().cloned();
                for (item, selector, icon, label) in [
                    (
                        AgentMenuItem::MoveToTop,
                        "agent-menu-to-top",
                        "icons/chevron-up.svg",
                        "Move to top",
                    ),
                    (
                        AgentMenuItem::MoveToBottom,
                        "agent-menu-to-bottom",
                        "icons/chevron-down.svg",
                        "Move to bottom",
                    ),
                ] {
                    let id = id.clone();
                    let before = first.clone().filter(|_| item == AgentMenuItem::MoveToTop);
                    items.push((
                        item,
                        okena_ui::menu::menu_item(selector, icon, label, &t)
                            .debug_selector(move || selector.to_string())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _window, cx| {
                                    this.agent_menu = None;
                                    this.arrange_agent(&id, before.as_deref(), cx);
                                    cx.notify();
                                }),
                            )
                            .into_any_element(),
                    ));
                }
            } else {
                let for_pin = id.clone();
                let (label, drop) = if placed.pinned {
                    ("Unpin", AgentDrop::Unpinned)
                } else {
                    ("Pin to top", AgentDrop::EndOfPinned)
                };
                items.push((
                    AgentMenuItem::Pin,
                    okena_ui::menu::menu_item("agent-menu-pin", "icons/bookmark.svg", label, &t)
                        .debug_selector(|| "agent-menu-pin".to_string())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _window, cx| {
                                this.agent_menu = None;
                                this.drop_agent(&for_pin, drop.clone(), cx);
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                ));
            }
        }
        // In this window's Agents overview or not: the overview shows only
        // the agents added to it.
        let in_view = self
            .workspace
            .read(cx)
            .data()
            .agent_in_view(self.window_id, &id);
        let for_view = id.clone();
        items.push((
            AgentMenuItem::View,
            okena_ui::menu::menu_item(
                "agent-menu-view",
                if in_view {
                    "icons/eye-off.svg"
                } else {
                    "icons/eye.svg"
                },
                if in_view {
                    "Remove from Agents view"
                } else {
                    "Add to Agents view"
                },
                &t,
            )
            .debug_selector(|| "agent-menu-view".to_string())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _window, cx| {
                    this.agent_menu = None;
                    this.set_agents_in_view(std::slice::from_ref(&for_view), !in_view, cx);
                }),
            )
            .into_any_element(),
        ));
        // Out of "Needs you" without answering it, until the agent does
        // something new: only for one asking something.
        let asks = {
            let workspace = self.workspace.read(cx);
            workspace
                .project(&id)
                .and_then(|p| Some((p, p.agent_role()?)))
                .is_some_and(|(p, role)| {
                    self.live_session_row(p, role, workspace, None, cx)
                        .card
                        .wants_attention()
                })
        };
        if asks {
            let for_settle = id.clone();
            items.push((
                AgentMenuItem::Settle,
                okena_ui::menu::menu_item("agent-menu-settle", "icons/check.svg", "Settle", &t)
                    .debug_selector(|| "agent-menu-settle".to_string())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            this.agent_menu = None;
                            this.settle_agent(&for_settle, cx);
                        }),
                    )
                    .into_any_element(),
            ));
        }
        // Out of the way for a while, or back now.
        let snoozed = self
            .workspace
            .read(cx)
            .project(&id)
            .is_some_and(|p| p.is_snoozed(okena_ui::ago::now_millis()));
        if snoozed {
            let for_wake = id.clone();
            items.push((
                AgentMenuItem::Wake,
                okena_ui::menu::menu_item("agent-menu-wake", "icons/play.svg", "Wake now", &t)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            this.agent_menu = None;
                            this.snooze_agent(&for_wake, None, cx);
                        }),
                    )
                    .into_any_element(),
            ));
        } else {
            for (item, label, ms) in super::snoozed_section::SNOOZE_CHOICES {
                let for_snooze = id.clone();
                items.push((
                    item,
                    okena_ui::menu::menu_item(
                        SharedString::from(format!("agent-menu-snooze-{ms}")),
                        "icons/clock.svg",
                        label,
                        &t,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            this.agent_menu = None;
                            this.snooze_agent(&for_snooze, Some(ms), cx);
                        }),
                    )
                    .into_any_element(),
                ));
            }
        }
        // The orchestrator role, given or taken away. The machine's own
        // orchestrator is one by its job.
        let leads = self
            .workspace
            .read(cx)
            .project(&id)
            .filter(|p| !p.is_closed())
            .filter(|p| p.purpose() != Some(okena_core::harness::AgentPurpose::Orchestrator))
            .filter(|_| super::factory_has(&id, cx))
            .map(|p| p.is_orchestrator());
        if let Some(leads) = leads {
            let for_role = id.clone();
            items.push((
                AgentMenuItem::Orchestrator,
                okena_ui::menu::menu_item(
                    "agent-menu-orchestrator",
                    "icons/network.svg",
                    if leads {
                        "Make a plain agent"
                    } else {
                        "Make orchestrator"
                    },
                    &t,
                )
                .debug_selector(|| "agent-menu-orchestrator".to_string())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        this.agent_menu = None;
                        this.dispatch_action_for_project(
                            &for_role,
                            ActionRequest::AgentSetOrchestrator {
                                project_id: for_role.clone(),
                                on: !leads,
                            },
                            cx,
                        );
                        cx.notify();
                    }),
                )
                .into_any_element(),
            ));
        }
        // Another agent on the same work, grouped with this one.
        let start_label = {
            let workspace = self.workspace.read(cx);
            workspace
                .project(&id)
                .map(|p| agent_groups::start_label(p.spec_key().is_some(), p.task_ref.is_some()))
        };
        if let Some(label) = start_label {
            let for_start = id.clone();
            items.push((
                AgentMenuItem::NewAgent,
                okena_ui::menu::menu_item("agent-menu-start-in-group", "icons/plus.svg", label, &t)
                    .debug_selector(|| "agent-menu-start-in-group".to_string())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            this.agent_menu = None;
                            this.dispatch_action_for_project(
                                &for_start,
                                ActionRequest::AgentStartInGroup {
                                    project_id: for_start.clone(),
                                    agent_command: None,
                                    goal: String::new(),
                                },
                                cx,
                            );
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            ));
        }
        // A free-form agent can be kept as a resident; one on a task or a
        // document ends with it.
        let resident_on = self
            .workspace
            .read(cx)
            .project(&id)
            .filter(|p| p.can_be_resident())
            .map(|p| {
                p.connection_id.clone().unwrap_or_else(|| {
                    okena_transport::client::LOCAL_DAEMON_CONNECTION_ID.to_string()
                })
            });
        if let Some(connection_id) = resident_on {
            let form = okena_workspace::requests::ResidentForm::Adopt {
                project_id: id.clone(),
                name: name.clone(),
            };
            items.push((
                AgentMenuItem::Resident,
                okena_ui::menu::menu_item(
                    "agent-menu-resident",
                    "icons/bot.svg",
                    "Make resident…",
                    &t,
                )
                .debug_selector(|| "agent-menu-resident".to_string())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        this.agent_menu = None;
                        this.request_resident_form(connection_id.clone(), form.clone(), cx);
                        cx.notify();
                    }),
                )
                .into_any_element(),
            ));
        }
        let rename_id = id.clone();
        items.push((
            AgentMenuItem::Rename,
            okena_ui::menu::menu_item("agent-menu-rename", "icons/edit.svg", "Rename", &t)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.agent_menu = None;
                        this.start_project_rename(rename_id.clone(), name.clone(), window, cx);
                    }),
                )
                .into_any_element(),
        ));
        let mut space_rows: Vec<AnyElement> = Vec::new();
        if !destinations.is_empty() {
            space_rows.push(okena_ui::menu::menu_section("Move to space", &t).into_any_element());
        }
        for (space_id, space_name) in destinations {
            let project_id = id.clone();
            space_rows.push(
                okena_ui::menu::menu_item(
                    SharedString::from(format!("agent-menu-move-{space_id}")),
                    "icons/folder.svg",
                    SharedString::from(space_name),
                    &t,
                )
                .debug_selector({
                    let space_id = space_id.clone();
                    move || format!("agent-menu-move-{space_id}")
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        this.agent_menu = None;
                        this.move_agent_to_space(project_id.clone(), space_id.clone(), cx);
                        cx.notify();
                    }),
                )
                .into_any_element(),
            );
        }
        if !space_rows.is_empty() {
            items.push((
                AgentMenuItem::Space,
                v_flex().children(space_rows).into_any_element(),
            ));
        }
        // Stopped and moved to the closed agents, as Close on its session panel
        // does. No confirmation: nothing is lost, and it can be resumed there.
        let live = self
            .workspace
            .read(cx)
            .project(&id)
            .is_some_and(|p| !p.is_closed());
        if live {
            let for_archive = id.clone();
            items.push((
                AgentMenuItem::Archive,
                okena_ui::menu::menu_item("agent-menu-archive", "icons/history.svg", "Archive", &t)
                    .debug_selector(|| "agent-menu-archive".to_string())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            this.agent_menu = None;
                            this.dispatch_action_for_project(
                                &for_archive,
                                ActionRequest::AgentClose {
                                    project_id: for_archive.clone(),
                                },
                                cx,
                            );
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            ));
        }
        items.push((
            AgentMenuItem::Delete,
            okena_ui::menu::menu_item("agent-menu-delete", "icons/trash.svg", "Delete…", &t)
                .debug_selector(|| "agent-menu-delete".to_string())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        this.agent_menu = None;
                        this.request_session_delete(&id, true, cx);
                        cx.notify();
                    }),
                )
                .into_any_element(),
        ));
        let chosen = self.sidebar_settings(cx).agent_list.menu;
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut after_spaces = false;
        for item in chosen
            .arranged()
            .into_iter()
            .filter(|item| chosen.shows(*item))
        {
            let Some(at) = items.iter().position(|(kind, _)| *kind == item) else {
                continue;
            };
            // What follows the spaces is not one of them.
            if after_spaces {
                rows.push(okena_ui::menu::menu_separator(&t).into_any_element());
            }
            after_spaces = item == AgentMenuItem::Space;
            rows.push(items.swap_remove(at).1);
        }
        if rows.is_empty() {
            rows.push(
                div()
                    .debug_selector(|| "agent-menu-empty".to_string())
                    .px(px(12.0))
                    .py(px(4.0))
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child("Nothing to show. Choose items in Settings → Agent List.")
                    .into_any_element(),
            );
        }
        let panel = okena_ui::menu::context_menu_panel("agent-menu", &t)
            .min_w(px(180.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.agent_menu = None;
                cx.notify();
            }))
            .children(rows);
        // Deferred so it paints over the cards it was opened from, which come
        // later in the sidebar than this does.
        deferred(anchored().position(at).snap_to_window().child(panel))
            .with_priority(1)
            .into_any_element()
    }

    /// The closed agents: the history the header's button swaps in.
    ///
    /// Newest closed first, each row named as it was while live and saying
    /// when it was closed. A row opens the session like a live one does,
    /// where it can be resumed.
    pub(super) fn render_closed_agents_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let workspace = self.workspace.read(cx);
        let focused_id = self.focus_manager.read(cx).focused_project_id().cloned();
        let now = okena_ui::ago::now_millis();

        // A space's closed-agent history is its own, like its live agents'.
        let in_space: Vec<_> = workspace.projects_in_active_space().cloned().collect();
        let closed: Vec<ClosedRow> = closed_sessions(&in_space)
            .into_iter()
            .filter_map(|p| {
                let role = p.agent_role()?;
                Some(self.closed_session_row(p, role, workspace, focused_id.as_deref(), now))
            })
            .collect();
        let rows: Vec<AnyElement> = closed
            .iter()
            .map(|row| self.render_closed_row(row, cx))
            .collect();

        // What this list is, at its top. Not a button: the history toggle in
        // the header is the one way back to the live agents.
        let heading = h_flex()
            .mx(px(8.0))
            .px(px(6.0))
            .py(px(4.0))
            .gap(px(6.0))
            .items_center()
            .child(
                div()
                    .flex_1()
                    .text_size(ui_text_ms(cx))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(t.text_secondary))
                    .child("Closed agents"),
            )
            .child(
                div()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child(format!("{}", rows.len())),
            );

        let body = if rows.is_empty() {
            div()
                .px(px(12.0))
                .py(px(10.0))
                .text_size(ui_text_ms(cx))
                .text_color(rgb(t.text_muted))
                .child(
                    "No closed agents. Close one with Close on its session panel; \
                     it stays here, ready to resume, until you delete it.",
                )
                .into_any_element()
        } else {
            v_flex()
                .w_full()
                .gap(px(6.0))
                .px(px(8.0))
                .children(rows)
                .into_any_element()
        };
        v_flex()
            .w_full()
            .gap(px(4.0))
            .py(px(4.0))
            .child(heading)
            .child(body)
            .into_any_element()
    }

    /// One closed session: kind, name and when it was closed, then what it
    /// worked on.
    fn render_closed_row(&self, row: &ClosedRow, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let ClosedRow {
            info,
            role,
            agent,
            subtitle,
            when: closed,
            focused,
        } = row;
        let (role, focused) = (*role, *focused);
        let id = info.id.clone();
        let renaming = is_renaming(&self.project_rename, &id);
        let name = info.name.clone();
        let kind_color = role_color(role, &t);
        let (badge_label, badge_color, badge_icon, extra_agent) = match (role, agent.as_deref()) {
            (AgentRole::Custom, Some(cmd)) => {
                let style = okena_ui::agent_launcher::known_agent_style(cmd);
                (
                    cmd.to_string(),
                    style.map(|s| s.accent).unwrap_or(kind_color),
                    style.map(|s| s.icon),
                    None,
                )
            }
            (_, other) => (role.badge().to_string(), kind_color, None, other),
        };
        v_flex()
            .id(SharedString::from(format!("closed-agent-{id}")))
            .cursor_pointer()
            .w_full()
            .min_w_0()
            .gap(px(3.0))
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(7.0))
            .border_1()
            .border_color(if focused {
                okena_ui::theme::with_alpha(t.button_primary_bg, 0.7)
            } else {
                okena_ui::theme::with_alpha(t.border, 0.7)
            })
            .bg(if focused {
                okena_ui::theme::with_alpha(t.button_primary_bg, 0.06)
            } else {
                okena_ui::theme::with_alpha(t.bg_secondary, 1.0)
            })
            .when(!focused, |d| {
                d.hover(|s| s.bg(okena_ui::theme::with_alpha(t.bg_hover, 1.0)))
            })
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(3.0))
                            .px(px(5.0))
                            .rounded(px(3.0))
                            .bg(okena_ui::theme::with_alpha(badge_color, 0.15))
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(badge_color))
                            .children(badge_icon.map(|icon| {
                                svg()
                                    .path(icon)
                                    .flex_shrink_0()
                                    .size(px(10.0))
                                    .text_color(rgb(badge_color))
                            }))
                            .child(badge_label),
                    )
                    .children(
                        extra_agent.map(|cmd| render_coding_agent_chip(cmd, t.text_muted, cx)),
                    )
                    .child(if renaming {
                        sidebar_rename_input(
                            ElementId::Name(format!("closed-agent-rename-{id}").into()),
                            &self.project_rename,
                            &t,
                            cx,
                        )
                        .map(IntoElement::into_any_element)
                        .unwrap_or_else(|| div().flex_1().into_any_element())
                    } else {
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(okena_ui::tokens::ui_text(13.0, cx))
                            .text_color(rgb(t.text_secondary))
                            .child(info.name.clone())
                            .into_any_element()
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_muted))
                            .child(closed.clone()),
                    ),
            )
            .children(subtitle.clone().map(|text| {
                div()
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child(text)
                    .into_any_element()
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.check_project_double_click(&id) {
                    this.start_project_rename(id.clone(), name.clone(), window, cx);
                } else {
                    this.focus_project_from_sidebar(id.clone(), true, cx);
                }
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod closed_tests {
    use super::{closed_sessions, order_of_owner};
    use okena_workspace::state::agent_order::{AgentDrop, plan_drop};

    #[test]
    fn a_move_is_indexed_in_the_owning_daemons_own_order() {
        // The mirror holds two daemons' entries. The local daemon's order is
        // repo, a, b; the index sent to it must count only those.
        let mirror: Vec<String> = [
            "remote:far:x",
            "remote:local:repo",
            "remote:far:y",
            "remote:local:a",
            "remote:local:b",
        ]
        .map(String::from)
        .to_vec();
        let local = order_of_owner(&mirror, "remote:local:b");
        assert_eq!(
            local,
            ["remote:local:repo", "remote:local:a", "remote:local:b"]
        );
        // Dropping b on the pinned a: index 1 of the daemon's own
        // [repo, a, b], where a sits — not 3, where it sits in the mirror.
        let roots = vec![
            ("remote:local:a".to_string(), true),
            ("remote:local:b".to_string(), false),
        ];
        let plan = plan_drop(
            "remote:local:b",
            &AgentDrop::BeforePinned("remote:local:a".into()),
            &roots,
            &local,
        )
        .unwrap();
        assert_eq!((plan.move_to, plan.toggle_pinned), (Some(1), true));
        // Ids with no prefix — a sidebar over its own workspace — are one
        // owner of their own.
        assert_eq!(
            order_of_owner(&["a".to_string(), "remote:far:x".to_string()], "a"),
            ["a"]
        );
    }
    use okena_workspace::state::ProjectData;

    fn session(id: &str, closed_at: Option<u64>) -> ProjectData {
        let mut p: ProjectData = serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "path": "/p", "custom_session": "goal",
        }))
        .unwrap();
        p.closed_at = closed_at;
        p
    }

    #[test]
    fn the_history_lists_closed_sessions_newest_closed_first() {
        let repo: ProjectData = serde_json::from_value(serde_json::json!({
            "id": "repo", "name": "repo", "path": "/p/repo", "closed_at": 9,
        }))
        .unwrap();
        let projects = vec![
            session("old", Some(100)),
            session("live", None),
            session("new", Some(300)),
            repo,
            session("mid", Some(200)),
        ];
        let ids: Vec<&str> = closed_sessions(&projects)
            .iter()
            .map(|p| p.id.as_str())
            .collect();
        // Live sessions stay in the Agents list; a project that is not an
        // agent session has no place in either.
        assert_eq!(ids, ["new", "mid", "old"]);
    }
}
