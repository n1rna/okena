//! The search island under the Projects and Agents overviews.
//!
//! Narrows the list `Workspace::visible_projects` already produced, in the
//! view only: what counts as visible — for git polling, focus and scroll
//! restore — is unchanged. The rules live in `overview_filter`; this is the
//! state per window and the drawing.
//!
//! The island sits centred at the bottom of the overview and closes, from its
//! own button or `ToggleOverviewSearch`, to a pill naming the shortcut that
//! opens it again. It floats over the grid and takes no space of its own.
//! `FocusIslandSearch` (Cmd/Ctrl+F outside a terminal) puts the cursor in it
//! here and on the harness pages, whose islands `views/harness/island.rs`
//! holds.

use crate::keybindings::{Cancel, shortcut_for_action};
use crate::theme::theme;
use crate::ui::tokens::{ui_text_md, ui_text_xl};
use crate::views::components::SimpleInputState;
use crate::views::components::agent_state::session_state;
use crate::views::components::island::{
    island_anchor, island_bar, island_button, island_chip, island_close, island_count,
    island_filters_button, island_menu, island_menu_group, island_pill, island_search_box,
    island_stack, pill_label,
};
use gpui::prelude::*;
use gpui::*;
use gpui_component::v_flex;
use okena_core::agent_activity::AgentActivity;

use super::WindowView;
use super::overview_filter::{
    AgentFacts, Candidate, Facets, OverviewFilter, OverviewSort, apply_sorted, collect_facets,
    state_counts, state_label, waits_on_you,
};
use crate::views::agent_session::SessionCommand;

/// One overview's search box and what it is narrowed to. Each window holds
/// one per overview, so switching between them keeps both. Never saved: a
/// restart starts empty.
pub(super) struct OverviewSearch {
    pub input: Entity<SimpleInputState>,
    pub filter: OverviewFilter,
    /// The order the grid draws what the filter left.
    pub sort: OverviewSort,
}

impl OverviewSearch {
    /// A box that narrows the grid as you type — the rows are all there is to
    /// search, so there is nothing to ask the daemon.
    pub fn new(agents: bool, cx: &mut Context<WindowView>) -> Self {
        let placeholder = if agents {
            "Search agents"
        } else {
            "Search projects"
        };
        let input = cx.new(|cx| SimpleInputState::new(cx).placeholder(placeholder));
        cx.subscribe(
            &input,
            move |this: &mut WindowView,
                  input,
                  _: &okena_ui::simple_input::InputChangedEvent,
                  cx| {
                let text = input.read(cx).value().to_string();
                this.overview_search_mut(agents).filter.set_search(&text);
                cx.notify();
            },
        )
        .detach();
        Self {
            input,
            filter: OverviewFilter::default(),
            sort: OverviewSort::default(),
        }
    }
}

/// The grid's list after the bar has had its say.
pub(super) struct NarrowedOverview {
    /// What the grid draws, in order.
    pub shown: Vec<String>,
    /// How many there were before the bar narrowed them.
    pub total: usize,
    pub facets: Facets,
    /// On Agents: how many sessions are in each state, before the filter.
    pub state_counts: Vec<(AgentActivity, usize)>,
    /// On Agents: the state of each session the grid draws, for the actions
    /// that run on all of them.
    pub shown_states: Vec<(String, AgentActivity)>,
}

impl NarrowedOverview {
    /// How many sessions, shown or not, are stalled until you answer.
    fn waiting(&self) -> usize {
        self.state_counts
            .iter()
            .filter(|(state, _)| waits_on_you(*state))
            .map(|(_, n)| n)
            .sum()
    }

    /// The shown sessions a bulk command applies to: stopping is for what
    /// runs, resuming and closing for what has stopped.
    fn targets(&self, command: SessionCommand) -> Vec<String> {
        let stopped = matches!(command, SessionCommand::Restart | SessionCommand::Close);
        self.shown_states
            .iter()
            .filter(|(_, state)| (*state == AgentActivity::Stopped) == stopped)
            .map(|(id, _)| id.clone())
            .collect()
    }
}

impl WindowView {
    fn overview_search(&self, agents: bool) -> &OverviewSearch {
        if agents {
            &self.agents_search
        } else {
            &self.projects_search
        }
    }

    fn overview_search_mut(&mut self, agents: bool) -> &mut OverviewSearch {
        if agents {
            &mut self.agents_search
        } else {
            &mut self.projects_search
        }
    }

    /// Which overview the grid is showing, `Some(true)` for Agents — or `None`
    /// while a project is focused or fullscreen, which is not an overview and
    /// has no bar.
    pub(super) fn shown_overview(&self, cx: &App) -> Option<bool> {
        let fm = self.focus_manager.read(cx);
        if fm.focused_project_id().is_some() || fm.fullscreen_project_id().is_some() {
            return None;
        }
        Some(
            self.workspace
                .read(cx)
                .data()
                .window(self.window_id)
                .is_some_and(|w| w.agents_overview),
        )
    }

    /// Narrow `ids` — the grid's list, in order — by this overview's bar.
    ///
    /// Selections no session has any more are ignored here and dropped by the
    /// next render (`prune_overview_filter`), so a chip that went stale cannot
    /// empty the grid in between.
    pub(super) fn narrow_overview(
        &self,
        agents: bool,
        ids: &[String],
        cx: &App,
    ) -> NarrowedOverview {
        let workspace = self.workspace.read(cx);
        let registry = self.terminals.lock();
        let candidates: Vec<Candidate> = ids
            .iter()
            .filter_map(|id| workspace.project(id))
            .map(|p| Candidate {
                project: p,
                branch: workspace
                    .remote_snapshot(&p.id)
                    .and_then(|s| s.git_status.as_ref())
                    .and_then(|g| g.branch.as_deref()),
                agent: agents.then(|| AgentFacts {
                    // What the agent's card says: stopped when nothing runs,
                    // otherwise what the daemon decided.
                    state: session_state(workspace, p, |tid| registry.contains_key(tid)),
                    role: p.agent_role(),
                }),
            })
            .collect();
        let facets = collect_facets(&candidates);
        let search = self.overview_search(agents);
        let mut filter = search.filter.clone();
        filter.prune(&facets);
        let shown = apply_sorted(&filter, search.sort, &candidates);
        let shown_states = shown
            .iter()
            .filter_map(|id| {
                let c = candidates.iter().find(|c| &c.project.id == id)?;
                Some((id.clone(), c.agent?.state))
            })
            .collect();
        NarrowedOverview {
            shown,
            total: candidates.len(),
            state_counts: state_counts(&candidates),
            shown_states,
            facets,
        }
    }

    /// Drop chips nothing on offer has, so a finished agent does not leave a
    /// selection behind.
    pub(super) fn prune_overview_filter(&mut self, agents: bool, facets: &Facets) {
        self.overview_search_mut(agents).filter.prune(facets);
    }

    fn clear_overview_filter(&mut self, agents: bool, cx: &mut Context<Self>) {
        let search = self.overview_search_mut(agents);
        search.filter.clear();
        let input = search.input.clone();
        input.update(cx, |input, cx| input.set_value("", cx));
        cx.notify();
    }

    /// The overview whose island is on screen — `None` when a harness view,
    /// an extension's view or a single project fills the main area instead.
    fn overview_with_island(&self, cx: &App) -> Option<bool> {
        if self.active_harness_pane(cx).is_some()
            || self.active_extension_pane(cx).is_some()
            || self.active_extensions_page(cx).is_some()
        {
            return None;
        }
        self.shown_overview(cx)
    }

    /// Open or close the island of the page on screen. Opening puts the
    /// cursor in its box; closing hands focus back if the box had it. What it
    /// narrows stays narrowed.
    pub(super) fn toggle_overview_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.active_harness_pane(cx) {
            pane.update(cx, |pane, cx| pane.toggle_island(window, cx));
            return;
        }
        let Some(agents) = self.overview_with_island(cx) else {
            return;
        };
        self.set_overview_search_open(agents, !self.overview_search_open, window, cx);
    }

    /// Cmd/Ctrl+F: put the cursor in the island's search box on whichever
    /// page has one — Tasks, Specs, Knowledge, Projects or Agents — opening
    /// the island first if it is closed to its pill.
    ///
    /// A focused terminal never gets here: the binding is scoped outside
    /// terminal panes, so its Cmd/Ctrl+F stays its own search. Anywhere the
    /// key is not the island's to take — a modal is up, or the page has no
    /// island — it is let through, so a viewer's own find still hears it.
    pub(super) fn focus_island_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus_manager.read(cx).is_modal() {
            cx.propagate();
            return;
        }
        if let Some(pane) = self.active_harness_pane(cx) {
            if !pane.update(cx, |pane, cx| pane.focus_island_search(window, cx)) {
                cx.propagate();
            }
            return;
        }
        match self.overview_with_island(cx) {
            Some(agents) => self.set_overview_search_open(agents, true, window, cx),
            None => cx.propagate(),
        }
    }

    fn set_overview_search_open(
        &mut self,
        agents: bool,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overview_search_open = open;
        if !open {
            self.overview_menu_open = false;
            self.overview_actions_open = false;
        }
        let input = self.overview_search(agents).input.clone();
        if open {
            input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(cx);
            });
        } else if input.read(cx).focus_handle(cx).is_focused(window) {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    /// What floats at the bottom of the grid: the island when open — the
    /// search box, on Agents the Filters button whose menu holds the state and
    /// role chips on offer, then "N of M" and Clear while anything narrows it —
    /// or the pill it closes to.
    pub(super) fn render_overview_island(
        &self,
        agents: bool,
        narrowed: &NarrowedOverview,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = if self.overview_search_open {
            self.render_island(agents, narrowed, cx)
        } else {
            self.render_island_pill(agents, narrowed, cx)
        };
        island_anchor(content).into_any_element()
    }

    /// Expand `project_id` to fill the view, as its Focus button does.
    fn expand_project(&mut self, project_id: String, cx: &mut Context<Self>) {
        let window_id = self.window_id;
        let workspace = self.workspace.clone();
        self.focus_manager.update(cx, |fm, cx| {
            workspace.update(cx, |ws, cx| {
                ws.set_focused_project(fm, window_id, Some(project_id), cx);
            });
            cx.notify();
        });
    }

    /// Run a session command on each of `ids`, and say how many it reached.
    fn run_on_sessions(
        &mut self,
        command: SessionCommand,
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let columns: Vec<_> = ids
            .iter()
            .filter_map(|id| self.project_columns.get(id).cloned())
            .collect();
        for column in &columns {
            column.update(cx, |col, cx| col.run_session_command(command, window, cx));
        }
        let verb = match command {
            SessionCommand::Stop => "Stopping",
            SessionCommand::Close => "Closing",
            _ => "Resuming",
        };
        let n = columns.len();
        crate::views::panels::toast::ToastManager::info(
            format!("{verb} {n} session{}", if n == 1 { "" } else { "s" }),
            cx,
        );
        self.overview_actions_open = false;
        cx.notify();
    }

    fn render_island(
        &self,
        agents: bool,
        narrowed: &NarrowedOverview,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let search = self.overview_search(agents);
        let active = search.filter.is_active();
        let first = narrowed.shown.first().cloned();

        let mut row = island_bar("overview-island", cx).child(
            island_search_box("overview-search", &search.input, cx)
                // Enter goes to the top match: type a few letters of an agent
                // or project and land in it, without reaching for the mouse.
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _window, cx| {
                    if event.keystroke.key != "enter" || event.keystroke.modifiers.modified() {
                        return;
                    }
                    if let Some(id) = first.clone() {
                        cx.stop_propagation();
                        this.expand_project(id, cx);
                    }
                }))
                // Esc clears the text and hands focus back; on an empty
                // box it closes the island.
                .on_action(cx.listener(move |this, _: &Cancel, window, cx| {
                    let input = this.overview_search(agents).input.clone();
                    if input.read(cx).value().is_empty() {
                        this.set_overview_search_open(agents, false, window, cx);
                        return;
                    }
                    input.update(cx, |input, cx| input.set_value("", cx));
                    window.focus(&this.focus_handle, cx);
                })),
        );

        // On Agents, where every session stands, always in view: each state
        // somebody is in, with how many, and a click narrows to it.
        for &(state, n) in &narrowed.state_counts {
            row = row.child(
                island_chip(
                    SharedString::from(format!("overview-state-{state:?}")),
                    format!("{} {n}", state_label(state)),
                    search.filter.state_selected(state),
                    cx,
                )
                .on_click(cx.listener(move |this, _, _window, cx| {
                    this.agents_search.filter.toggle_state(state);
                    cx.notify();
                })),
            );
        }

        // Roles are the one thing behind Filters, and only while some agent
        // has one: a button that opens an empty menu is worse than no button.
        let has_filters = agents && !narrowed.facets.roles.is_empty();
        if has_filters {
            row = row.child(
                island_filters_button(
                    "overview-filters",
                    search.filter.role_count(),
                    self.overview_menu_open,
                    cx,
                )
                .on_click(cx.listener(|this, _, _window, cx| {
                    this.overview_menu_open = !this.overview_menu_open;
                    this.overview_actions_open = false;
                    cx.notify();
                })),
            );
        }

        // Agents only: the Projects page lays its cards out by repository,
        // and an order it would not follow is not offered.
        if agents {
            row = row.child(
                island_button("overview-sort", format!("Sort: {}", search.sort.label()), cx)
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.agents_search.sort = this.agents_search.sort.next();
                        cx.notify();
                    })),
            );
        }

        // What can be done to everything on screen at once. Each line says
        // how many it reaches, and one that reaches none is not offered.
        let bulk: Vec<(&'static str, SessionCommand, Vec<String>)> = [
            ("Stop", SessionCommand::Stop),
            ("Resume", SessionCommand::Restart),
            ("Close", SessionCommand::Close),
        ]
        .into_iter()
        .map(|(verb, command)| (verb, command, narrowed.targets(command)))
        .filter(|(_, _, ids)| !ids.is_empty())
        .collect();
        let has_actions = agents && !bulk.is_empty();

        let mut bar = row
            .children(active.then(|| island_count(narrowed.shown.len(), narrowed.total, cx)))
            .children(active.then(|| {
                island_button("overview-clear", "Clear", cx).on_click(cx.listener(
                    move |this, _, _window, cx| {
                        this.clear_overview_filter(agents, cx);
                    },
                ))
            }));
        if has_actions {
            bar = bar.child(
                island_chip("overview-actions", "Actions", self.overview_actions_open, cx)
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.overview_actions_open = !this.overview_actions_open;
                        this.overview_menu_open = false;
                        cx.notify();
                    })),
            );
        }
        if agents && narrowed.waiting() > 0 {
            bar = bar.child(
                island_button("overview-next-waiting", "Next waiting →", cx).on_click(
                    cx.listener(|this, _, _window, cx| this.step_agent(1, true, cx)),
                ),
            );
        }
        let bar = bar
            .child(
                island_button(
                    "overview-new",
                    if agents { "+ Agent" } else { "+ Project" },
                    cx,
                )
                .on_click(move |_, window, cx| {
                    if agents {
                        window.dispatch_action(Box::new(crate::keybindings::ShowAgentLauncher), cx);
                    } else {
                        window.dispatch_action(Box::new(crate::keybindings::NewProject), cx);
                    }
                }),
            )
            .child(
                island_close(
                    "overview-island-close",
                    shortcut_for_action("ToggleOverviewSearch"),
                    cx,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_overview_search_open(agents, false, window, cx);
                })),
            );

        // The menu above the bar: the roles on offer, or the bulk actions.
        let menu = if has_filters && self.overview_menu_open {
            let roles: Vec<_> = narrowed
                .facets
                .roles
                .iter()
                .map(|&r| {
                    island_chip(
                        SharedString::from(format!("overview-role-{r:?}")),
                        r.badge().to_string(),
                        search.filter.role_selected(r),
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.agents_search.filter.toggle_role(r);
                        cx.notify();
                    }))
                })
                .collect();
            Some(
                island_menu("overview-island-menu", cx)
                    .child(island_menu_group("Role", roles, cx)),
            )
        } else if has_actions && self.overview_actions_open {
            let scope = if active { "shown" } else { "all" };
            let items: Vec<_> = bulk
                .into_iter()
                .map(|(verb, command, ids)| {
                    let what = if command == SessionCommand::Stop {
                        "running"
                    } else {
                        "stopped"
                    };
                    island_chip(
                        SharedString::from(format!("overview-bulk-{verb}")),
                        format!("{verb} {} {what}", ids.len()),
                        false,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_on_sessions(command, ids.clone(), window, cx);
                    }))
                })
                .collect();
            Some(
                island_menu("overview-island-actions", cx).child(island_menu_group(
                    &format!("On {scope} sessions"),
                    items,
                    cx,
                )),
            )
        } else {
            None
        };
        let open = menu.is_some();
        island_stack(menu, bar)
            // A click anywhere outside the menu and the bar shuts the menu.
            .when(open, |d| {
                d.on_mouse_down_out(cx.listener(|this, _, _window, cx| {
                    this.overview_menu_open = false;
                    this.overview_actions_open = false;
                    cx.notify();
                }))
            })
            .into_any_element()
    }

    /// The closed island: a pill naming the shortcut that opens it, and — so
    /// a narrowed grid never passes for the whole one — how much it shows.
    fn render_island_pill(
        &self,
        agents: bool,
        narrowed: &NarrowedOverview,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.overview_search(agents).filter.is_active();
        // Closed, it still says the one thing worth knowing at a glance:
        // whether anything is stalled on you.
        let label = match narrowed.waiting() {
            0 => pill_label(active, narrowed.shown.len(), narrowed.total),
            n => format!(
                "{} · {n} waiting",
                pill_label(active, narrowed.shown.len(), narrowed.total)
            ),
        };
        island_pill(
            "overview-island-pill",
            label,
            active,
            shortcut_for_action("ToggleOverviewSearch"),
            cx,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.set_overview_search_open(agents, true, window, cx);
        }))
        .into_any_element()
    }

    /// What the grid shows when the bar, not the workspace, emptied it.
    pub(super) fn render_overview_no_match(
        &self,
        agents: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        v_flex()
            .id("projects-grid-empty")
            .flex_1()
            .h_full()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(ui_text_xl(cx))
                    .text_color(rgb(t.text_muted))
                    .child(if agents {
                        "No agents match these filters"
                    } else {
                        "No projects match this search"
                    }),
            )
            .child(
                div()
                    .id("overview-no-match-clear")
                    .text_size(ui_text_md(cx))
                    .text_color(rgb(t.border_active))
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child("Clear")
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.clear_overview_filter(agents, cx);
                    })),
            )
            .into_any_element()
    }
}
