//! The header over the Agents overview.
//!
//! One row across the top of the page, always there: a search box, a chip
//! per state somebody is in with how many (a click narrows to it), the role
//! filter while some agent has a role, the sort, then "N of M" and Clear
//! while anything narrows the grid, "Next waiting", the actions on every
//! shown session, and + Agent. It takes its own space above the grid, so it
//! never covers a terminal. The Projects overview has no bar: its cards are
//! few enough to read whole.
//!
//! Narrows the list `Workspace::visible_projects` already produced, in the
//! view only: what counts as visible — for git polling, focus and scroll
//! restore — is unchanged. The rules live in `overview_filter`; this is the
//! state per window and the drawing. `FocusIslandSearch` (Cmd/Ctrl+F outside
//! a terminal) puts the cursor in its search box here and in the island's on
//! the harness pages (`views/harness/island.rs`).

use crate::keybindings::Cancel;
use crate::theme::theme;
use crate::ui::tokens::{ui_text_md, ui_text_xl};
use crate::views::components::SimpleInputState;
use crate::views::components::agent_state::session_state;
use crate::views::components::island::{
    island_button, island_chip, island_count, island_filters_button, island_menu,
    island_menu_group, island_search_box,
};
use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::agent_activity::AgentActivity;

use super::WindowView;
use super::overview_filter::{
    AgentFacts, Candidate, Facets, OverviewFilter, OverviewSort, apply_sorted, collect_facets,
    state_counts, state_label, waits_on_you,
};
use crate::views::agent_session::SessionCommand;

/// The Agents overview's search box and what it is narrowed to, one per
/// window. Never saved: a restart starts empty.
pub(super) struct OverviewSearch {
    pub input: Entity<SimpleInputState>,
    pub filter: OverviewFilter,
    /// The order the grid draws what the filter left.
    pub sort: OverviewSort,
}

impl OverviewSearch {
    /// A box that narrows the grid as you type — the rows are all there is to
    /// search, so there is nothing to ask the daemon.
    pub fn new(cx: &mut Context<WindowView>) -> Self {
        let input = cx.new(|cx| SimpleInputState::new(cx).placeholder("Search agents"));
        cx.subscribe(
            &input,
            move |this: &mut WindowView,
                  input,
                  _: &okena_ui::simple_input::InputChangedEvent,
                  cx| {
                let text = input.read(cx).value().to_string();
                this.agents_search.filter.set_search(&text);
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

    /// Narrow `ids` — the Agents grid's list, in order — by the header.
    ///
    /// Selections no session has any more are ignored here and dropped by the
    /// next render (`prune_overview_filter`), so a chip that went stale cannot
    /// empty the grid in between.
    pub(super) fn narrow_overview(&self, ids: &[String], cx: &App) -> NarrowedOverview {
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
                agent: Some(AgentFacts {
                    // What the agent's card says: stopped when nothing runs,
                    // otherwise what the daemon decided.
                    state: session_state(workspace, p, |tid| registry.contains_key(tid)),
                    role: p.agent_role(),
                }),
            })
            .collect();
        let facets = collect_facets(&candidates);
        let search = &self.agents_search;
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
    pub(super) fn prune_overview_filter(&mut self, facets: &Facets) {
        self.agents_search.filter.prune(facets);
    }

    fn clear_overview_filter(&mut self, cx: &mut Context<Self>) {
        let search = &mut self.agents_search;
        search.filter.clear();
        let input = search.input.clone();
        input.update(cx, |input, cx| input.set_value("", cx));
        cx.notify();
    }

    /// Whether the Agents overview, and so its header, is on screen: not
    /// while a harness view, an extension's view or a single project fills
    /// the main area instead.
    fn agents_header_showing(&self, cx: &App) -> bool {
        self.active_harness_pane(cx).is_none()
            && self.active_extension_pane(cx).is_none()
            && self.active_extensions_page(cx).is_none()
            && self.shown_overview(cx) == Some(true)
    }

    /// Open or close the island of the harness page on screen. The overviews
    /// have none: the Agents header is always there.
    pub(super) fn toggle_overview_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.active_harness_pane(cx) {
            pane.update(cx, |pane, cx| pane.toggle_island(window, cx));
        }
    }

    /// Cmd/Ctrl+F: put the cursor in the search box of whichever page has
    /// one — Tasks, Specs and Knowledge in their island, Agents in its
    /// header — opening a closed island first.
    ///
    /// A focused terminal never gets here: the binding is scoped outside
    /// terminal panes, so its Cmd/Ctrl+F stays its own search. Anywhere the
    /// key is not a page's to take — a modal is up, or the page has no
    /// search — it is let through, so a viewer's own find still hears it.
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
        if !self.agents_header_showing(cx) {
            cx.propagate();
            return;
        }
        self.agents_search.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(cx);
        });
        cx.notify();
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

    /// The header over the Agents grid, with the menu its Filters or Actions
    /// button opened hanging under it.
    pub(super) fn render_agents_header(
        &self,
        narrowed: &NarrowedOverview,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let search = &self.agents_search;
        let active = search.filter.is_active();
        let first = narrowed.shown.first().cloned();

        let search_box = h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.0))
            .child(
                svg()
                    .path("icons/search.svg")
                    .flex_shrink_0()
                    .size(px(13.0))
                    .text_color(rgb(t.text_muted)),
            )
            .child(
                island_search_box("overview-search", &search.input, cx)
                    // Enter goes to the top match: type a few letters of an
                    // agent and land in it, without reaching for the mouse.
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _window, cx| {
                        if event.keystroke.key != "enter" || event.keystroke.modifiers.modified()
                        {
                            return;
                        }
                        if let Some(id) = first.clone() {
                            cx.stop_propagation();
                            this.expand_project(id, cx);
                        }
                    }))
                    // Esc clears the text and hands the keyboard back.
                    .on_action(cx.listener(move |this, _: &Cancel, window, cx| {
                        let input = this.agents_search.input.clone();
                        input.update(cx, |input, cx| input.set_value("", cx));
                        window.focus(&this.focus_handle, cx);
                    })),
            );

        let mut left = h_flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(6.0))
            .overflow_hidden()
            .child(search_box);

        // Where every session stands, always in view: each state somebody is
        // in, with how many, and a click narrows to it.
        for &(state, n) in &narrowed.state_counts {
            left = left.child(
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
        let has_filters = !narrowed.facets.roles.is_empty();
        if has_filters {
            left = left.child(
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
        left = left.child(
            island_button("overview-sort", format!("Sort: {}", search.sort.label()), cx)
                .on_click(cx.listener(|this, _, _window, cx| {
                    this.agents_search.sort = this.agents_search.sort.next();
                    cx.notify();
                })),
        );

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
        let has_actions = !bulk.is_empty();

        let mut right = h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.0))
            .children(active.then(|| island_count(narrowed.shown.len(), narrowed.total, cx)))
            .children(active.then(|| {
                island_button("overview-clear", "Clear", cx).on_click(cx.listener(
                    move |this, _, _window, cx| {
                        this.clear_overview_filter(cx);
                    },
                ))
            }));
        if narrowed.waiting() > 0 {
            right = right.child(
                island_button("overview-next-waiting", "Next waiting →", cx).on_click(
                    cx.listener(|this, _, _window, cx| this.step_agent(1, true, cx)),
                ),
            );
        }
        if has_actions {
            right = right.child(
                island_chip("overview-actions", "Actions", self.overview_actions_open, cx)
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.overview_actions_open = !this.overview_actions_open;
                        this.overview_menu_open = false;
                        cx.notify();
                    })),
            );
        }
        right = right.child(
            island_button("overview-new", "+ Agent", cx).on_click(move |_, window, cx| {
                window.dispatch_action(Box::new(crate::keybindings::ShowAgentLauncher), cx);
            }),
        );

        // The menu under the header: the roles on offer, or the bulk actions.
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
            Some((
                false,
                island_menu("overview-header-menu", cx).child(island_menu_group("Role", roles, cx)),
            ))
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
            Some((
                true,
                island_menu("overview-header-actions", cx).child(island_menu_group(
                    &format!("On {scope} sessions"),
                    items,
                    cx,
                )),
            ))
        } else {
            None
        };

        // Where the header was laid out, so a click on it (on the button that
        // opened the menu, say) is not taken for a click outside the menu.
        let header_bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let record = header_bounds.clone();
        h_flex()
            .id("agents-header")
            .debug_selector(|| "agents-header".to_string())
            .relative()
            .w_full()
            .flex_shrink_0()
            .items_center()
            .gap(px(12.0))
            .px(px(12.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(rgb(t.border))
            .bg(rgb(t.bg_secondary))
            .child(
                canvas(move |b, _, _| record.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(left)
            .child(right)
            .children(menu.map(|(right_side, menu)| {
                // Under the button that opened it: Actions on the right,
                // Filters on the left.
                div()
                    .absolute()
                    .top_full()
                    .mt(px(4.0))
                    .map(|d| if right_side { d.right(px(12.0)) } else { d.left(px(12.0)) })
                    .child(menu)
                    // A click anywhere outside the menu and the header shuts
                    // it.
                    .on_mouse_down_out(cx.listener(
                        move |this, event: &MouseDownEvent, _window, cx| {
                            if header_bounds.get().contains(&event.position) {
                                return;
                            }
                            this.overview_menu_open = false;
                            this.overview_actions_open = false;
                            cx.notify();
                        },
                    ))
            }))
            .into_any_element()
    }

    /// What the grid shows when the bar, not the workspace, emptied it.
    pub(super) fn render_overview_no_match(&self, cx: &mut Context<Self>) -> AnyElement {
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
                    .child("No agents match these filters"),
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
                        this.clear_overview_filter(cx);
                    })),
            )
            .into_any_element()
    }
}
