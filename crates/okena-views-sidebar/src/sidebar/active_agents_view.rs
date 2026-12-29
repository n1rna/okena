//! The Agents tab's **Active** view: every live agent session of the space
//! showing, in one flat list, the working ones first, then the most recently
//! active. The agents that need you are listed apart, one line each, in a
//! foldable "Needs you" strip on top.
//!
//! The alternative to grouping agents under their project. The unit listed is
//! the agent *group* — a session with the sessions grouped under it and the
//! agents opened in its panes (`okena_state::agent_groups`) — placed by its
//! most recent member (working counts as now), drawn as the top session's
//! card with the others as lines. A member that needs you does not move its
//! group: it is in the strip. Ordering and the idle cutoff are
//! `okena_state::active_agents`, pure and unit-tested; this file gathers the
//! inputs from what the desktop already mirrors from the daemon (each
//! session's resolved activity and `last_activity_at`) and draws the answer
//! with the same cards the grouped view uses. Nothing here writes
//! daemon-owned state: the view choice is the window's own, like its sort.
//!
//! The order is held while the pointer is over the list (the same hover
//! freeze the Projects activity view uses), so a row never moves away from
//! under a click; cards still restyle live.

use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_ui::theme::theme;
use okena_ui::tokens::ui_text_ms;
use okena_core::project_studio::StudioCentre;
use okena_workspace::requests::OverlayRequest;
use okena_workspace::state::AgentListView;
use okena_workspace::state::active_agents::{self, ActiveAgent, AgentTier, DEFAULT_IDLE_CUTOFF_MS};
use okena_workspace::state::agent_groups;
use std::collections::HashMap;

use super::agents_section::SessionRow;
use super::{Sidebar, SidebarList};

/// The fleet curator's latest map, when it is on and has published one: the
/// Active view draws the groups it puts on one topic together. Kept by the
/// app (it reads the local daemon's `fleet_map_get`); `None` leaves the list
/// as it is without one.
#[derive(Default)]
pub struct GlobalFleetMap(pub Option<std::sync::Arc<okena_core::fleet_map::FleetMap>>);

impl Global for GlobalFleetMap {}

/// The curator's map with the agents it has not sorted yet put on the work
/// they say they are on; with no curator, the agents of each spec together.
/// Without the factory, the curator's map as it is.
pub fn placed_map(
    projects: &[okena_workspace::state::ProjectData],
    cx: &gpui::App,
) -> Option<okena_core::fleet_map::FleetMap> {
    let map = cx.try_global::<GlobalFleetMap>().and_then(|g| g.0.clone());
    if !factory_here(cx) {
        return map.as_deref().cloned();
    }
    okena_state::spec_index::SpecIndex::new(projects).place_new(map.as_deref(), true)
}

/// Each machine's factory state (lines, spec owners, revisions), by
/// connection id. Kept by the app. The lines that count are the local
/// daemon's: see [`GlobalFactory::book`].
#[derive(Default)]
pub struct GlobalFactory(pub HashMap<String, std::sync::Arc<okena_core::factory::FactoryState>>);

impl Global for GlobalFactory {}

impl GlobalFactory {
    /// The person's lines, once the local daemon answered.
    pub fn book(&self) -> Option<&okena_core::lines::LineBook> {
        self.0
            .get(okena_transport::client::LOCAL_DAEMON_CONNECTION_ID)
            .map(|s| &s.book)
    }
}

/// Whether the software factory is on for the machine behind `connection`.
pub fn factory_on(connection: &str, cx: &gpui::App) -> bool {
    cx.try_global::<GlobalFactory>()
        .is_some_and(|f| f.0.contains_key(connection))
}

/// Whether it is on for the person's own machine: the views that show every
/// machine at once are the factory's then.
pub fn factory_here(cx: &gpui::App) -> bool {
    factory_on(okena_transport::client::LOCAL_DAEMON_CONNECTION_ID, cx)
}

/// Whether it is on for the machine the session `id` (a client id) is on.
pub fn factory_has(id: &str, cx: &gpui::App) -> bool {
    cx.try_global::<GlobalFactory>().is_some_and(|f| {
        f.0.keys()
            .any(|machine| id.starts_with(&okena_transport::client::make_prefixed_id(machine, "")))
    })
}

/// Whether the session `id` (a client id) is recorded as a spec's owner.
pub(super) fn owns_spec(id: &str, cx: &gpui::App) -> bool {
    cx.try_global::<GlobalFactory>().is_some_and(|f| {
        f.0.iter().any(|(machine, state)| {
            let prefix = okena_transport::client::make_prefixed_id(machine, "");
            let session = id.strip_prefix(prefix.as_str());
            session.is_some_and(|id| state.owners.iter().any(|o| o.session == id))
        })
    })
}

/// A harness view's name: the Fleet is the Factory once that is on.
pub fn harness_label(
    section: okena_core::harness::HarnessSection,
    cx: &gpui::App,
) -> &'static str {
    match section {
        okena_core::harness::HarnessSection::Fleet if factory_here(cx) => "Factory",
        section => section.label(),
    }
}

/// An agent in the Active view's "Needs you" strip.
pub(super) struct NeedsYouLine {
    /// The group it is in, by its top session.
    pub(super) group: String,
    /// Its session.
    pub(super) session: String,
    /// The pane's terminal, for an agent in a pane of the session's window.
    pub(super) pane: Option<String>,
    pub(super) last_activity_at: Option<u64>,
}

/// What a folded topic is kept as, among the sidebar's folded agent groups.
fn topic_fold(id: &str) -> String {
    format!("{}{id}", okena_state::TOPIC_FOLD)
}

/// The topic a group is drawn on: its top session's, else a member's. The
/// builder of a spec is on the topic of its spec agent, wherever the curator
/// put it, so the two are always in one box.
pub(super) fn topic_of_group(
    groups: &HashMap<String, Vec<SessionRow>>,
    group: &str,
    topic_of: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    use okena_workspace::state::agent_tree::Head;
    let own = |rows: &[SessionRow]| rows.iter().find_map(|row| topic_of(&row.info.id));
    let rows = groups.get(group)?;
    let top = rows.first()?;
    let beside = (top.part.and_then(|p| p.head()) == Some(Head::Builder) && top.change.is_some())
        .then(|| {
            groups
                .values()
                .filter(|rows| {
                    rows.first().is_some_and(|row| {
                        row.part.and_then(|p| p.head()) == Some(Head::Spec)
                            && row.change == top.change
                    })
                })
                .min_by_key(|rows| rows[0].info.id.clone())
        })
        .flatten();
    beside.and_then(|rows| own(rows)).or_else(|| own(rows))
}

impl Sidebar {
    /// How this window's Agents list is laid out.
    pub(super) fn agent_list_view(&self, cx: &App) -> AgentListView {
        self.workspace.read(cx).agent_list_view(self.window_id)
    }

    /// Set how this window's Agents list is laid out.
    pub(super) fn set_agent_list_view(&mut self, view: AgentListView, cx: &mut Context<Self>) {
        let window_id = self.window_id;
        // The first time, the Custom order starts from the list on screen.
        let seed = view.is_custom()
            && self
                .workspace
                .read(cx)
                .data()
                .window(window_id)
                .is_some_and(|w| w.agents_custom_order.is_empty());
        let seed = seed.then(|| self.listed_roots(cx));
        self.workspace.update(cx, |ws, cx| {
            if let Some(order) = seed {
                ws.set_agents_custom_order(window_id, order, cx);
            }
            ws.set_agent_list_view(window_id, view, cx);
        });
        // A held order belongs to the view that is going away.
        self.active_agents_order.clear();
        self.header_menu = None;
        cx.notify();
    }

    /// Flip between the Active view and the one it was flipped from (else the
    /// project-grouped one), showing the live Agents tab either way: what the `ToggleActiveAgents` action does.
    pub fn toggle_active_agents_view(&mut self, cx: &mut Context<Self>) {
        let current = self.agent_list_view(cx);
        let next = if self.list == SidebarList::Agents && !self.show_closed_agents {
            if current.is_active() {
                self.view_before_active.take().unwrap_or(current.toggled())
            } else {
                self.view_before_active = Some(current);
                current.toggled()
            }
        } else {
            // Coming from elsewhere, the shortcut means "show me the active
            // agents", not "flip whatever the Agents tab was on".
            AgentListView::Active
        };
        self.list = SidebarList::Agents;
        self.show_closed_agents = false;
        self.cursor_index = None;
        self.set_agent_list_view(next, cx);
    }

    /// Show the live Agents tab in the Active view.
    pub fn show_active_agents_view(&mut self, cx: &mut Context<Self>) {
        self.list = SidebarList::Agents;
        self.show_closed_agents = false;
        self.cursor_index = None;
        self.set_agent_list_view(AgentListView::Active, cx);
    }

    /// Gather every live group of the space showing — its rows in list
    /// order, the top session first — plus the Active ordering of the groups.
    pub(super) fn collect_active_agents(
        &self,
        now: u64,
        cx: &App,
    ) -> (
        HashMap<String, Vec<SessionRow>>,
        active_agents::ActiveList,
        Option<String>,
        Vec<NeedsYouLine>,
    ) {
        let workspace = self.workspace.read(cx);
        let focused_id = self.focus_manager.read(cx).focused_project_id().cloned();
        let projects = &workspace.data().projects;
        // The space showing, like every other list in the sidebar: remote and
        // devbox sessions are in it too, mirrored into the same workspace.
        let placed = self.live_agent_order(workspace, cx);
        let mut rows: Vec<SessionRow> = Vec::new();
        for agent in &placed {
            let Some(p) = workspace.project(&agent.id) else {
                continue;
            };
            let Some(role) = p.agent_role() else {
                continue;
            };
            let mut row = self.live_session_row(p, role, workspace, focused_id.as_deref(), cx);
            row.depth = agent.depth;
            row.repos = okena_workspace::state::agent_links::session_repos(p, projects)
                .into_iter()
                .filter_map(|id| {
                    let name = workspace.project(&id)?.name.clone();
                    Some((id, name))
                })
                .collect();
            row.last_active = p
                .last_activity_at
                .map(|at| okena_ui::ago::format_ago(at, now));
            rows.push(row);
        }

        let depths: Vec<(String, usize)> = rows
            .iter()
            .map(|row| (row.info.id.clone(), row.depth))
            .collect();
        let mut by_group: HashMap<String, Vec<SessionRow>> = HashMap::new();
        let mut entries: Vec<ActiveAgent> = Vec::new();
        let mut needs_you: Vec<NeedsYouLine> = Vec::new();
        // The group of the session open in the main area.
        let mut open: Option<String> = None;
        let mut rows = rows.into_iter();
        for group in agent_groups::groups_of(&depths) {
            let members: Vec<SessionRow> = rows.by_ref().take(1 + group.members.len()).collect();
            // A running top session takes its members' reviews: a member
            // ready for review does not put the group in "Needs you".
            let parent_takes = members
                .first()
                .is_some_and(|root| agent_groups::parent_takes_reports(root.card));
            let agents: Vec<ActiveAgent> = members
                .iter()
                .enumerate()
                .flat_map(|(i, row)| {
                    let last = workspace
                        .project(&row.info.id)
                        .and_then(|p| p.last_activity_at);
                    let for_you = move |a| {
                        if i == 0 {
                            a
                        } else {
                            agent_groups::shown_to_you(a, parent_takes)
                        }
                    };
                    std::iter::once(ActiveAgent {
                        id: row.info.id.clone(),
                        activity: for_you(row.card),
                        last_activity_at: last,
                    })
                    .chain(row.panes.iter().map(move |pane| ActiveAgent {
                        id: format!("{}/{}", pane.project_id, pane.terminal_id),
                        activity: for_you(pane.card),
                        last_activity_at: last,
                    }))
                })
                .collect();
            for (i, row) in members.iter().enumerate() {
                let for_you = |a| {
                    if i == 0 {
                        a
                    } else {
                        agent_groups::shown_to_you(a, parent_takes)
                    }
                };
                let last = workspace
                    .project(&row.info.id)
                    .and_then(|p| p.last_activity_at);
                let line = |pane: Option<String>| NeedsYouLine {
                    group: group.root.clone(),
                    session: row.info.id.clone(),
                    pane,
                    last_activity_at: last,
                };
                if AgentTier::of(for_you(row.card)) == AgentTier::NeedsYou {
                    needs_you.push(line(None));
                }
                for pane in &row.panes {
                    if AgentTier::of(for_you(pane.card)) == AgentTier::NeedsYou {
                        needs_you.push(line(Some(pane.terminal_id.clone())));
                    }
                }
            }
            if let Some(entry) = agent_groups::as_recent_entry(&group.root, &agents) {
                entries.push(entry);
            }
            if members.iter().any(|row| row.focused) {
                open = Some(group.root.clone());
            }
            by_group.insert(group.root, members);
        }
        // A spec's agent and its builder are shown together: neither is left
        // out as quiet while the other is not.
        let leads = |id: &str| {
            let top = by_group.get(id)?.first()?;
            top.part?.head()?;
            top.change.clone()
        };
        let mut last: HashMap<String, Option<u64>> = HashMap::new();
        for entry in &entries {
            if let Some(change) = leads(&entry.id) {
                let at = last.entry(change).or_default();
                *at = (*at).max(entry.last_activity_at);
            }
        }
        for entry in &mut entries {
            if let Some(at) = leads(&entry.id).and_then(|change| last.get(&change)) {
                entry.last_activity_at = *at;
            }
        }
        let list = active_agents::arrange_by_recency(
            entries,
            now,
            DEFAULT_IDLE_CUTOFF_MS,
            self.active_agents_show_all,
            open.as_deref(),
        );
        // Most recent first, like the list.
        needs_you.sort_by(|a, b| {
            b.last_activity_at
                .cmp(&a.last_activity_at)
                .then_with(|| a.session.cmp(&b.session))
                .then_with(|| a.pane.cmp(&b.pane))
        });
        (by_group, list, open, needs_you)
    }

    /// The Active view: the "Needs you" strip, the agent open in the main
    /// area, then one card per group, working first, then most recent; and a
    /// footer saying how many quiet agents it left out, with the switch to
    /// show them.
    pub(super) fn render_active_agents_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let now = okena_ui::ago::now_millis();
        let (mut rows, list, open, needs_you) = self.collect_active_agents(now, cx);
        let held = active_agents::hold_order(
            &self.active_agents_order,
            &list.rows,
            self.activity_pointer_inside,
        );
        self.active_agents_order = held.clone();
        // The open agent first, wherever it would sit.
        let t = theme(cx);
        let mut children: Vec<AnyElement> = Vec::new();
        children.extend(self.render_needs_you_strip(&needs_you, &rows, cx));
        let mut headed = !children.is_empty();

        // The groups the curator put on one topic, together in its box.
        let map = placed_map(self.workspace.read(cx).projects(), cx);
        let topic_of_session: HashMap<&str, &okena_core::fleet_map::MapTopic> = map
            .iter()
            .flat_map(|map| map.topics.iter())
            .flat_map(|topic| topic.sessions.iter().map(move |s| (s.as_str(), topic)))
            .collect();
        let blocks = active_agents::gather_topics(&held, |group| {
            topic_of_group(&rows, group, |id| topic_of_session.get(id).map(|t| t.id.clone()))
        });
        let blocks = active_agents::heads_first(blocks, |group| rows.get(group)?.first()?.part?.head());
        // The open agent first, with its whole topic, wherever it would sit.
        let (first, rest) = active_agents::open_block_first(blocks, open.as_deref());
        if let Some(block) = first
            && let Some(drawn) = self.render_active_block(block, &mut rows, map.as_ref(), cx)
        {
            children.push(self.render_agents_heading("Open", None, t.text_secondary, cx));
            children.push(drawn);
            headed = true;
        }
        let cards: Vec<AnyElement> = rest
            .into_iter()
            .filter_map(|block| self.render_active_block(block, &mut rows, map.as_ref(), cx))
            .collect();
        // A heading only where something above needs telling apart.
        if headed && !cards.is_empty() {
            children.push(self.render_agents_heading(
                "Recent",
                Some(cards.len()),
                t.text_secondary,
                cx,
            ));
        }
        children.extend(cards);

        let empty = held.is_empty().then(|| {
            div()
                .px(px(4.0))
                .py(px(10.0))
                .text_size(ui_text_ms(cx))
                .text_color(rgb(t.text_muted))
                .child(if list.hidden > 0 {
                    "No active agents in the last day."
                } else {
                    "No agent sessions. Start work on a task, draft a change \
                     in the Library, or use + above."
                })
                .into_any_element()
        });

        v_flex()
            .w_full()
            .px(px(8.0))
            .pb(px(4.0))
            .gap(px(6.0))
            .children(children)
            .children(empty)
            .children(self.render_active_footer(list.hidden, cx))
            .children(self.render_system_agents(cx))
            .into_any_element()
    }

    /// One stretch of the Active view: a group's card, or a topic's box with
    /// its groups' cards. `None` when none of its groups is still there.
    fn render_active_block(
        &self,
        block: active_agents::ActiveBlock,
        rows: &mut HashMap<String, Vec<SessionRow>>,
        map: Option<&okena_core::fleet_map::FleetMap>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match block {
            active_agents::ActiveBlock::Single((_, id)) => {
                let group = rows.remove(&id).filter(|group| !group.is_empty())?;
                Some(self.render_agent_group(&group, None, cx).0)
            }
            active_agents::ActiveBlock::Topic {
                topic,
                rows: members,
            } => {
                let groups: Vec<Vec<SessionRow>> = members
                    .iter()
                    .filter_map(|(_, id)| rows.remove(id))
                    .filter(|group| !group.is_empty())
                    .collect();
                if groups.is_empty() {
                    return None;
                }
                let topic = map.and_then(|map| map.topics.iter().find(|t| t.id == topic));
                let page = topic.and_then(|t| self.topic_page(t, &groups, cx));
                let folded = topic.is_some_and(|t| self.topic_folded(&t.id, cx));
                let count = groups.len();
                let groups: Vec<AnyElement> = groups
                    .iter()
                    .filter(|_| !folded)
                    .map(|group| self.render_agent_group(group, None, cx).0)
                    .collect();
                match topic {
                    Some(topic) => Some(self.render_topic(topic, count, page, folded, groups, cx)),
                    None => Some(
                        v_flex()
                            .w_full()
                            .gap(px(6.0))
                            .children(groups)
                            .into_any_element(),
                    ),
                }
            }
        }
    }

    /// Whether the box of the topic `id` is folded to its heading.
    pub(super) fn topic_folded(&self, id: &str, cx: &App) -> bool {
        self.sidebar_tree(cx)
            .is_some_and(|tree| tree.collapsed_agent_groups.contains(&topic_fold(id)))
    }

    /// The page a topic's heading opens, the one the Factory has for the
    /// work, and the machine to read it from: its project's, else that of the
    /// spec its agents lead or it links. `None` for work with neither.
    fn topic_page(
        &self,
        topic: &okena_core::fleet_map::MapTopic,
        groups: &[Vec<SessionRow>],
        cx: &App,
    ) -> Option<(Option<String>, StudioCentre)> {
        use okena_core::work_facts::{topic_change, topic_project};
        let tops = || groups.iter().filter_map(|group| group.first());
        let head = tops().find(|row| {
            row.change.is_some() && row.part.is_some_and(|part| part.head().is_some())
        });
        let centre = match topic_project(topic) {
            Some((provider, id, name)) => StudioCentre {
                provider: provider.to_string(),
                group_id: id.to_string(),
                title: if name.is_empty() { &topic.title } else { name }.to_string(),
                ..Default::default()
            },
            None => {
                let change = head
                    .and_then(|row| row.change.clone())
                    .or_else(|| topic_change(topic).map(str::to_string))?;
                StudioCentre::of_change(change, topic.title.clone())
            }
        };
        let session = head.or_else(|| tops().next())?;
        let machine = self
            .workspace
            .read(cx)
            .project(&session.info.id)
            .and_then(|p| p.connection_id.clone());
        Some((machine, centre))
    }

    /// A fleet curator's topic with its `count` groups: a one-line heading
    /// (its title, the curator's state, how many groups), its summary and
    /// next step on hover, the cards under it along a guide. The arrow folds
    /// it to the heading; the heading opens the topic's `page`, or folds too
    /// when there is none.
    fn render_topic(
        &self,
        topic: &okena_core::fleet_map::MapTopic,
        count: usize,
        page: Option<(Option<String>, StudioCentre)>,
        folded: bool,
        groups: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use okena_core::fleet_map::TopicState;
        let t = theme(cx);
        let state_color = match topic.state {
            TopicState::NeedsYou => t.warning,
            TopicState::Blocked => t.error,
            TopicState::InProgress => t.success,
            TopicState::Waiting | TopicState::ToFinish | TopicState::Done => t.text_muted,
        };
        let tip: SharedString = match &topic.next {
            Some(next) => format!("{}\n{}\nNext: {next}", topic.title, topic.summary),
            None => format!("{}\n{}", topic.title, topic.summary),
        }
        .into();
        let id = topic.id.clone();
        let fold = topic_fold(&id);
        let fold_too = fold.clone();
        let arrow = {
            let id = id.clone();
            div()
                .id(SharedString::from(format!("agent-topic-fold-{id}")))
                .debug_selector(move || format!("agent-topic-fold-{id}"))
                .flex_shrink_0()
                .p(px(3.0))
                .m(px(-3.0))
                .rounded(px(3.0))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(t.bg_hover)))
                .child(
                    svg()
                        .path(if folded {
                            "icons/chevron-right.svg"
                        } else {
                            "icons/chevron-down.svg"
                        })
                        .size(px(9.0))
                        .text_color(rgb(t.text_muted)),
                )
                .on_click(cx.listener(move |this, _, _window, cx| {
                    this.toggle_agent_group(&fold, cx);
                    cx.stop_propagation();
                    cx.notify();
                }))
        };
        // A framed box, tinted like the sidebar's headers, so the agents in
        // it read as one piece of work.
        v_flex()
            .w_full()
            .min_w_0()
            .rounded(px(8.0))
            .border_1()
            .border_color(rgb(t.border))
            .bg(okena_ui::theme::with_alpha(t.bg_header, 0.6))
            .child(
                h_flex()
                    .id(SharedString::from(format!("agent-topic-{id}")))
                    .debug_selector(move || format!("agent-topic-{id}"))
                    .w_full()
                    .min_w_0()
                    .px(px(8.0))
                    .py(px(5.0))
                    .gap(px(6.0))
                    .items_center()
                    .cursor_pointer()
                    .rounded_t(px(7.0))
                    .hover(|s| s.bg(rgb(t.bg_hover)))
                    .when(folded, |d| d.rounded_b(px(7.0)))
                    .when(!folded, |d| d.border_b_1().border_color(rgb(t.border)))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        cx.stop_propagation();
                        let Some((connection_id, centre)) = page.clone() else {
                            this.toggle_agent_group(&fold_too, cx);
                            cx.notify();
                            return;
                        };
                        this.request_broker.update(cx, |broker, cx| {
                            broker.push_overlay_request(
                                OverlayRequest::ProjectStudio {
                                    connection_id,
                                    centre,
                                },
                                cx,
                            );
                        });
                    }))
                    .child(arrow)
                    .child(
                        svg()
                            .path("icons/folder.svg")
                            .flex_shrink_0()
                            .size(px(12.0))
                            .text_color(rgb(state_color)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(okena_ui::tokens::ui_text(12.5, cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_primary))
                            .child(topic.title.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_muted))
                            .child(format!("{count} agents")),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(5.0))
                            .rounded(px(3.0))
                            .bg(okena_ui::theme::with_alpha(state_color, 0.15))
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(state_color))
                            .child(topic.state.label()),
                    )
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    }),
            )
            .when(!folded, |d| {
                d.child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .p(px(6.0))
                        .gap(px(6.0))
                        .children(groups),
                )
            })
            .into_any_element()
    }

    /// The agents that need you, one line each, most recent first, under a
    /// header that folds them away. Nothing when none does.
    fn render_needs_you_strip(
        &self,
        lines: &[NeedsYouLine],
        rows: &HashMap<String, Vec<SessionRow>>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if lines.is_empty() {
            return None;
        }
        let t = theme(cx);
        let folded = self.needs_you_folded;
        let header = h_flex()
            .id("needs-you-strip")
            .debug_selector(|| "needs-you-strip".to_string())
            .w_full()
            .px(px(2.0))
            .pt(px(2.0))
            .gap(px(6.0))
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
                    .text_color(rgb(t.warning)),
            )
            .child(super::look::section_label("Needs you", cx).text_color(rgb(t.warning)))
            .child(div().flex_1())
            .child(
                div()
                    .min_w(px(16.0))
                    .px(px(4.0))
                    .rounded(px(4.0))
                    .bg(rgb(t.warning))
                    .text_size(okena_ui::tokens::ui_text(10.5, cx))
                    .font_family("monospace")
                    .text_color(rgb(t.bg_primary))
                    .flex()
                    .justify_center()
                    .child(lines.len().to_string()),
            )
            .on_click(cx.listener(|this, _, _window, cx| {
                this.needs_you_folded = !this.needs_you_folded;
                cx.notify();
            }));
        let body = (!folded).then(|| {
            let items: Vec<AnyElement> = lines
                .iter()
                .filter_map(|line| {
                    let row = rows
                        .get(&line.group)?
                        .iter()
                        .find(|row| row.info.id == line.session)?;
                    Some(match &line.pane {
                        None => self.render_agent_line(row, "needs-you", cx),
                        Some(terminal) => {
                            let pane = row.panes.iter().find(|p| &p.terminal_id == terminal)?;
                            self.render_pane_agent_line(pane, "needs-you-pane", cx)
                        }
                    })
                })
                .collect();
            v_flex().w_full().min_w_0().gap(px(1.0)).children(items)
        });
        Some(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(2.0))
                .child(header)
                .children(body)
                .into_any_element(),
        )
    }

    /// A compact section header in an agents list: `label` in `color`, and
    /// how many are under it when that is worth saying.
    pub(super) fn render_agents_heading(
        &self,
        label: &'static str,
        count: Option<usize>,
        color: u32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        h_flex()
            .debug_selector(move || format!("active-agents-tier-{label}"))
            .w_full()
            .px(px(4.0))
            .pt(px(8.0))
            .pb(px(2.0))
            .gap(px(6.0))
            .items_center()
            .child(super::look::section_label(label, cx).text_color(rgb(color)))
            .child(div().flex_1())
            .children(count.map(|count| {
                div()
                    .text_size(okena_ui::tokens::ui_text(10.5, cx))
                    .font_family("monospace")
                    .text_color(rgb(t.text_muted))
                    .child(count.to_string())
            }))
            .into_any_element()
    }

    /// How many quiet agents the view leaves out, and the switch to show them
    /// all — or, while showing all, to hide them again. Nothing when there is
    /// nothing to hide.
    fn render_active_footer(&self, hidden: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let showing_all = self.active_agents_show_all;
        if hidden == 0 && !showing_all {
            return None;
        }
        let t = theme(cx);
        let text = if showing_all {
            "Hide agents quiet for over a day".to_string()
        } else if hidden == 1 {
            "1 agent quiet for over a day · Show all".to_string()
        } else {
            format!("{hidden} agents quiet for over a day · Show all")
        };
        Some(
            div()
                .id("active-agents-show-all")
                .debug_selector(|| "active-agents-show-all".to_string())
                .w_full()
                .px(px(4.0))
                .py(px(4.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .text_size(ui_text_ms(cx))
                .text_color(rgb(t.text_muted))
                .hover(|s| s.bg(rgb(t.bg_hover)).text_color(rgb(t.text_primary)))
                .child(text)
                .on_click(cx.listener(|this, _, _window, cx| {
                    this.active_agents_show_all = !this.active_agents_show_all;
                    // Showing more is asked for: let the rows move now.
                    this.active_agents_order.clear();
                    cx.notify();
                }))
                .into_any_element(),
        )
    }
}
