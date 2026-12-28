//! The sidebar's list header — one row for choosing a list and acting on it.
//!
//! This used to be two stacked rows: PROJECTS/AGENTS tabs above an "Overview"
//! row carrying that list's controls. Two headers for one list read as chrome
//! rather than structure, and their differing padding never lined up. One row
//! now holds all of it: the list selector, the way to see everything in that
//! list, an overflow menu for how it is arranged, and one button to add to it.
//!
//! Both lists wear the same shape. What differs is only what each puts behind
//! the overflow menu and the add button.

use gpui::prelude::*;
use gpui::*;
use gpui_component::h_flex;
use gpui_component::tooltip::Tooltip;
use okena_ui::theme::theme;

use super::{Sidebar, SidebarHeaderMenu, SidebarList};

/// One header icon's identity and state.
///
/// Bundled because five positional arguments to a button helper is where
/// transposing two of them stops being caught by the compiler.
struct HeaderIcon {
    id: &'static str,
    icon: &'static str,
    tooltip: &'static str,
    active: bool,
    /// Set only on a button that anchors a menu: the menu has to know where the
    /// button ended up.
    capture_bounds: Option<(Entity<Sidebar>, SidebarHeaderMenu)>,
}
use okena_workspace::state::{AgentListView, AgentSortMode, ProjectsView, WindowId};

/// What the Agents list's view button chooses between: a layout and, for the
/// project-grouped one, its sort. One choice to the user, two settings kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AgentsView {
    Activity,
    ProjectByName,
    ProjectByActivity,
    Custom,
}

impl AgentsView {
    const ALL: [AgentsView; 4] = [
        AgentsView::Activity,
        AgentsView::ProjectByName,
        AgentsView::ProjectByActivity,
        AgentsView::Custom,
    ];

    fn of(view: AgentListView, sort: AgentSortMode) -> Self {
        match (view, sort) {
            (AgentListView::Active, _) => AgentsView::Activity,
            (AgentListView::Custom, _) => AgentsView::Custom,
            (AgentListView::ByProject, AgentSortMode::Name) => AgentsView::ProjectByName,
            (AgentListView::ByProject, AgentSortMode::Activity) => AgentsView::ProjectByActivity,
        }
    }

    /// The layout and, where it has one, the sort it stands for.
    fn parts(self) -> (AgentListView, Option<AgentSortMode>) {
        match self {
            AgentsView::Activity => (AgentListView::Active, None),
            AgentsView::ProjectByName => (AgentListView::ByProject, Some(AgentSortMode::Name)),
            AgentsView::ProjectByActivity => {
                (AgentListView::ByProject, Some(AgentSortMode::Activity))
            }
            AgentsView::Custom => (AgentListView::Custom, None),
        }
    }

    fn id(self) -> &'static str {
        match self {
            AgentsView::Activity => "agents-view-activity",
            AgentsView::ProjectByName => "agents-view-project-name",
            AgentsView::ProjectByActivity => "agents-view-project-activity",
            AgentsView::Custom => "agents-view-custom",
        }
    }

    fn label(self) -> &'static str {
        match self {
            AgentsView::Activity => "Activity",
            AgentsView::ProjectByName => "Project (by name)",
            AgentsView::ProjectByActivity => "Project (by activity)",
            AgentsView::Custom => "Custom order",
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            AgentsView::Activity => "View: Activity",
            AgentsView::ProjectByName => "View: Project (by name)",
            AgentsView::ProjectByActivity => "View: Project (by activity)",
            AgentsView::Custom => "View: Custom order",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            AgentsView::Activity => "icons/bell.svg",
            AgentsView::ProjectByName => "icons/folder.svg",
            AgentsView::ProjectByActivity => "icons/clock.svg",
            AgentsView::Custom => "icons/arrow-up-down.svg",
        }
    }
}

impl Sidebar {
    /// Whether the main area is showing everything in `list`.
    pub(super) fn overview_is_active(&self, list: SidebarList, cx: &App) -> bool {
        let ws = self.workspace.read(cx);
        overview_is_showing(
            list,
            self.focus_manager.read(cx).focused_project_id().is_some(),
            ws.data()
                .window(self.window_id)
                .is_some_and(|w| w.agents_overview),
            ws.active_folder_filter(self.window_id).is_some(),
        )
    }

    /// Show the Agents overview (`agents`) or the Projects one in the main
    /// area: what the nav's entry does, for a shortcut.
    pub fn show_overview(&mut self, agents: bool, cx: &mut Context<Self>) {
        self.open_overview(
            if agents { SidebarList::Agents } else { SidebarList::Projects },
            cx,
        );
    }

    /// Show everything in `list` in the main area.
    ///
    /// Reached from the HARNESS nav's Projects and Agents entries. It does not
    /// switch the sidebar's list tab: which list you browse and what the main
    /// area shows are separate choices.
    pub(super) fn open_overview(&mut self, list: SidebarList, cx: &mut Context<Self>) {
        // A harness view covering the grid would make this look like it did
        // nothing, the same reason selecting a project leaves one.
        self.leave_harness_view(cx);
        let window_id = self.window_id;
        let agents = list == SidebarList::Agents;
        let workspace = self.workspace.clone();
        self.focus_manager.update(cx, |fm, cx| {
            workspace.update(cx, |ws, cx| {
                ws.set_focused_project(fm, window_id, None, cx);
                // The two overviews select different things and must not be
                // able to contradict each other.
                ws.set_agents_overview(window_id, agents, cx);
                if !agents {
                    ws.set_folder_filter(window_id, None, cx);
                }
            });
            cx.notify();
        });
        cx.notify();
    }

    /// Swap the agents list for the closed agents' history, or back.
    ///
    /// In place, in the same list: history is a different set of the same
    /// rows, not somewhere else to go.
    pub(super) fn toggle_closed_agents(&mut self, cx: &mut Context<Self>) {
        self.show_closed_agents = !self.show_closed_agents;
        // The cursor indexes into the list that is going away.
        self.cursor_index = None;
        self.header_menu = None;
        cx.notify();
    }

    /// One list tab.
    fn list_tab(
        &self,
        label: &'static str,
        mode: SidebarList,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let selected = self.list == mode;
        // A label like the section headings below it, uppercase and
        // monospaced: the chosen one bright with an accent underline, the
        // other muted.
        div()
            .id(ElementId::Name(label.into()))
            .debug_selector(move || format!("list-tab-{label}"))
            .cursor_pointer()
            .h(px(26.0))
            .px(px(4.0))
            .flex()
            .items_center()
            .border_b_2()
            .border_color(if selected {
                okena_ui::theme::with_alpha(t.button_primary_bg, 1.0)
            } else {
                okena_ui::theme::with_alpha(t.border, 0.0)
            })
            .when(!selected, |d| d.hover(|s| s.text_color(rgb(t.text_secondary))))
            .text_size(okena_ui::tokens::ui_text(11.5, cx))
            .font_family("monospace")
            .when(selected, |d| d.font_weight(FontWeight::SEMIBOLD))
            .text_color(rgb(if selected {
                t.text_primary
            } else {
                t.text_muted
            }))
            .child(label.to_uppercase())
            .on_click(cx.listener(move |this, _, _window, cx| {
                if this.list == mode {
                    return;
                }
                this.list = mode;
                // The cursor indexes into the list that is going away.
                this.cursor_index = None;
                // An open menu belongs to the tab that is leaving; its contents
                // and its anchor both change.
                this.header_menu = None;
                // Deliberately nothing else: the tabs choose which list you
                // are browsing, not what the main area shows. Clearing the
                // agents overview here made switching to Projects silently
                // replace whatever you were watching with the projects grid,
                // while switching the other way left it alone — the same
                // gesture doing two different things.
                cx.notify();
            }))
            .into_any_element()
    }

    /// A square icon button in the header.
    fn header_icon(
        &self,
        spec: HeaderIcon,
        on_click: impl Fn(&mut Sidebar, &ClickEvent, &mut Window, &mut Context<Sidebar>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let HeaderIcon {
            id,
            icon,
            tooltip,
            active,
            capture_bounds,
        } = spec;
        let t = theme(cx);
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .cursor_pointer()
            .size(px(22.0))
            .flex_shrink_0()
            .rounded(px(4.0))
            .when(active, |d| d.bg(rgb(t.bg_hover)))
            .hover(|s| s.bg(rgb(t.bg_hover)))
            .flex()
            .items_center()
            .justify_center()
            .child(svg().path(icon).size(px(13.0)).text_color(rgb(if active {
                t.text_primary
            } else {
                t.text_secondary
            })))
            // Menus anchor to the button they came from, so the button has to
            // report where it ended up.
            .children(capture_bounds.map(|(entity, menu)| {
                canvas(
                    move |bounds, _window, app| {
                        entity.update(app, |this, _cx| match menu {
                            SidebarHeaderMenu::View => this.view_button_bounds = bounds,
                            _ => this.overflow_button_bounds = bounds,
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full()
            }))
            .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
            .on_click(cx.listener(move |this, event, window, cx| {
                cx.stop_propagation();
                on_click(this, event, window, cx);
            }))
            .into_any_element()
    }

    /// The list header: selector, overview, overflow menu, add.
    pub(super) fn render_list_header(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let agents = self.list == SidebarList::Agents;
        let overflow_open = self.header_menu == Some(SidebarHeaderMenu::Overflow);
        let create_open = self.header_menu == Some(SidebarHeaderMenu::Create);
        let entity = cx.entity().clone();

        // No `relative()` here: the menu is deferred and anchored to the
        // window, so a positioned ancestor would only skew it.
        div()
            .child(
                h_flex()
                    .h(px(34.0))
                    .w_full()
                    .items_center()
                    .gap(px(8.0))
                    .pl(px(10.0))
                    .pr(px(8.0))
                    .child(self.list_tab("Agents", SidebarList::Agents, cx))
                    .child(self.list_tab("Projects", SidebarList::Projects, cx))
                    .child(div().flex_1().min_w_0())
                    .children(agents.then(|| {
                        let view = self.agents_view(cx);
                        let entity = entity.clone();
                        self.header_icon(
                            HeaderIcon {
                                id: "list-view",
                                icon: view.icon(),
                                tooltip: view.tooltip(),
                                active: self.header_menu == Some(SidebarHeaderMenu::View),
                                capture_bounds: Some((entity, SidebarHeaderMenu::View)),
                            },
                            |this, _, _window, cx| {
                                this.header_menu =
                                    if this.header_menu == Some(SidebarHeaderMenu::View) {
                                        None
                                    } else {
                                        Some(SidebarHeaderMenu::View)
                                    };
                                cx.notify();
                            },
                            cx,
                        )
                    }))
                    .children(shows_history_button(self.list).then(|| {
                        let showing = self.show_closed_agents;
                        self.header_icon(
                            HeaderIcon {
                                id: "list-history",
                                icon: "icons/history.svg",
                                tooltip: if showing {
                                    "Back to live agents"
                                } else {
                                    "Closed agents"
                                },
                                active: showing,
                                capture_bounds: None,
                            },
                            |this, _, _window, cx| this.toggle_closed_agents(cx),
                            cx,
                        )
                    }))
                    .child(self.header_icon(
                        HeaderIcon {
                            id: "list-overflow",
                            icon: "icons/more-horizontal.svg",
                            tooltip: "View options",
                            active: overflow_open,
                            capture_bounds: Some((entity, SidebarHeaderMenu::Overflow)),
                        },
                        |this, _, _window, cx| {
                            this.header_menu =
                                if this.header_menu == Some(SidebarHeaderMenu::Overflow) {
                                    None
                                } else {
                                    Some(SidebarHeaderMenu::Overflow)
                                };
                            cx.notify();
                        },
                        cx,
                    ))
                    // One add button on both tabs. Projects opens a menu, since
                    // there are two things to create; agents go straight to the
                    // launcher, since there is one.
                    .child(self.render_add_button(agents, create_open, cx)),
            )
            .child(self.render_header_menu(cx))
    }

    /// The header's add button.
    fn render_add_button(
        &mut self,
        agents: bool,
        create_open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let entity = cx.entity().clone();
        div()
            .id("list-add")
            .cursor_pointer()
            .size(px(22.0))
            .flex_shrink_0()
            .rounded(px(4.0))
            .when(create_open, |d| d.bg(rgb(t.bg_hover)))
            .hover(|s| s.bg(rgb(t.bg_hover)))
            .flex()
            .items_center()
            .justify_center()
            .child(
                svg()
                    .path("icons/plus.svg")
                    .size(px(14.0))
                    .text_color(rgb(t.text_secondary)),
            )
            .children((!agents).then(|| {
                canvas(
                    move |bounds, _window, app| {
                        entity.update(app, |this, _cx| {
                            this.create_button_bounds = bounds;
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full()
            }))
            .tooltip(move |window, cx| {
                Tooltip::new(if agents {
                    "New agent session"
                } else {
                    "New project, folder or resident"
                })
                .build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _window, cx| {
                cx.stop_propagation();
                if agents {
                    this.request_broker.update(cx, |broker, cx| {
                        broker.push_overlay_request(
                            okena_workspace::requests::OverlayRequest::AgentLauncher,
                            cx,
                        );
                    });
                } else {
                    this.header_menu = if this.header_menu == Some(SidebarHeaderMenu::Create) {
                        None
                    } else {
                        Some(SidebarHeaderMenu::Create)
                    };
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// A labelled row in the overflow menu, with a check when it is on.
    /// The two ways to lay the Projects list out, `cards` the one showing.
    fn projects_view_toggles(&self, cards: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .child(self.menu_toggle(
                "projects-view-cards",
                "Projects with agents",
                cards,
                "icons/bot.svg",
                |this, cx| this.set_projects_view(ProjectsView::Cards, cx),
                cx,
            ))
            .child(self.menu_toggle(
                "projects-view-tree",
                "Worktrees and terminals",
                !cards,
                "icons/git-branch.svg",
                |this, cx| this.set_projects_view(ProjectsView::Tree, cx),
                cx,
            ))
            .into_any_element()
    }

    fn menu_toggle(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        idle_icon: &'static str,
        on_click: impl Fn(&mut Sidebar, &mut Context<Sidebar>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        okena_ui::menu::menu_item(
            id,
            if on { "icons/check.svg" } else { idle_icon },
            label,
            &t,
        )
        .on_click(cx.listener(move |this, _, _window, cx| {
            this.header_menu = None;
            on_click(this, cx);
            cx.notify();
        }))
        .into_any_element()
    }

    /// The header's open menu, anchored under the button that opened it.
    fn render_header_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let window_id = self.window_id;
        let Some(menu) = self.header_menu else {
            return div().size_0().into_any_element();
        };
        let bounds = match menu {
            SidebarHeaderMenu::Create => self.create_button_bounds,
            SidebarHeaderMenu::Overflow => self.overflow_button_bounds,
            SidebarHeaderMenu::View => self.view_button_bounds,
        };
        let position = point(
            bounds.origin.x,
            bounds.origin.y + bounds.size.height + px(4.0),
        );

        let panel = match menu {
            SidebarHeaderMenu::Create => okena_ui::menu::context_menu_panel("list-create-menu", &t)
                .min_w(px(180.0))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.header_menu = None;
                    cx.notify();
                }))
                .child(
                    okena_ui::menu::menu_item(
                        "create-project-menu-item",
                        "icons/plus.svg",
                        "New project",
                        &t,
                    )
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.header_menu = None;
                        this.request_broker.update(cx, |broker, cx| {
                            broker.push_overlay_request(
                                okena_workspace::requests::OverlayRequest::AddProjectDialog {
                                    target_connection_id: None,
                                },
                                cx,
                            );
                        });
                        cx.notify();
                    })),
                )
                .child(
                    okena_ui::menu::menu_item(
                        "create-folder-menu-item",
                        "icons/folder.svg",
                        "New folder",
                        &t,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.header_menu = None;
                        this.create_folder(window, cx);
                    })),
                )
                .child(
                    okena_ui::menu::menu_item(
                        "create-resident-menu-item",
                        "icons/bot.svg",
                        "New resident",
                        &t,
                    )
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.header_menu = None;
                        this.request_new_resident(cx);
                        cx.notify();
                    })),
                )
                .into_any_element(),
            SidebarHeaderMenu::Overflow => self.render_overflow_menu(window_id, cx),
            SidebarHeaderMenu::View => self.render_view_menu(cx),
        };

        // Deferred and anchored to the window rather than placed inside the
        // header: the captured bounds are window-absolute, so positioning them
        // against a `relative()` ancestor offsets the menu by that ancestor's
        // own origin — and the sidebar clips anything wider than itself.
        // `snap_to_window` keeps it on screen when the button is near an edge.
        deferred(
            anchored()
                .position(position)
                .anchor(Anchor::TopLeft)
                .snap_to_window()
                .child(div().occlude().child(panel)),
        )
        .with_priority(1)
        .into_any_element()
    }

    /// Which of its views this window's Agents list is on.
    fn agents_view(&self, cx: &App) -> AgentsView {
        let sort = self
            .workspace
            .read(cx)
            .data()
            .window(self.window_id)
            .map(|w| w.agent_sort_mode)
            .unwrap_or_default();
        AgentsView::of(self.agent_list_view(cx), sort)
    }

    /// Put the Agents list on `view`, back on the live agents if it was
    /// showing the closed ones.
    fn choose_agents_view(&mut self, view: AgentsView, cx: &mut Context<Self>) {
        let (layout, sort) = view.parts();
        let window_id = self.window_id;
        if self.show_closed_agents {
            self.show_closed_agents = false;
            self.cursor_index = None;
        }
        self.view_before_active = None;
        // The layout first: a new Custom order starts from the list on screen.
        self.set_agent_list_view(layout, cx);
        if let Some(sort) = sort {
            self.workspace.update(cx, |ws, cx| {
                ws.set_agent_sort_mode(window_id, sort, cx);
            });
        }
    }

    /// The view button's menu: the Agents list's views, the current one checked.
    fn render_view_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let current = self.agents_view(cx);
        let mut panel = okena_ui::menu::context_menu_panel("agents-view-menu", &t)
            .min_w(px(190.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.header_menu = None;
                cx.notify();
            }));
        for view in AgentsView::ALL {
            let icon = if view == current { "icons/check.svg" } else { view.icon() };
            panel = panel.child(
                okena_ui::menu::menu_item(view.id(), icon, view.label(), &t)
                    .debug_selector(move || view.id().to_string())
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.header_menu = None;
                        this.choose_agents_view(view, cx);
                        cx.notify();
                    })),
            );
        }
        panel.into_any_element()
    }

    /// The overflow menu's contents, which depend on the list it belongs to.
    fn render_overflow_menu(&mut self, window_id: WindowId, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let (rows, grid, canvas) = {
            let ws = self.workspace.read(cx);
            let mode = ws.grid_layout_mode(window_id);
            (mode.is_rows(), mode.is_grid(), ws.grid_is_canvas(window_id))
        };
        let projects_list = matches!(self.list, SidebarList::Projects);
        let mut panel = okena_ui::menu::context_menu_panel("list-overflow-menu", &t)
            .min_w(px(220.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.header_menu = None;
                cx.notify();
            }));

        match self.list {
            // Cards: one per project with its agents; the tree's order and
            // row options do not apply to them.
            SidebarList::Projects if self.is_cards_view(cx) => {
                panel = panel
                    .child(okena_ui::menu::menu_section("View", &t))
                    .child(self.projects_view_toggles(true, cx));
            }
            SidebarList::Projects => {
                panel = panel
                    .child(okena_ui::menu::menu_section("View", &t))
                    .child(self.projects_view_toggles(false, cx))
                    .child(okena_ui::menu::menu_section("Order", &t));
                let activity = self
                    .workspace
                    .read(cx)
                    .data()
                    .window(window_id)
                    .is_some_and(|w| w.project_sort_mode.is_activity());
                let attention = self
                    .workspace
                    .read(cx)
                    .data()
                    .window(window_id)
                    .is_some_and(|w| w.show_attention_section);
                panel = panel
                    .child(self.menu_toggle(
                        "order-manual",
                        "Manual order",
                        !activity,
                        "icons/folder.svg",
                        move |this, cx| {
                            if activity {
                                this.workspace.update(cx, |ws, cx| {
                                    ws.toggle_project_sort_mode(window_id, cx);
                                });
                            }
                        },
                        cx,
                    ))
                    .child(self.menu_toggle(
                        "order-activity",
                        "By activity",
                        activity,
                        "icons/bell.svg",
                        move |this, cx| {
                            if !activity {
                                this.workspace.update(cx, |ws, cx| {
                                    ws.toggle_project_sort_mode(window_id, cx);
                                });
                            }
                        },
                        cx,
                    ));
                // Only meaningful in the manual view — the activity view has a
                // needs-attention tier of its own.
                if !activity {
                    panel =
                        panel
                            .child(okena_ui::menu::menu_separator(&t))
                            .child(self.menu_toggle(
                                "attention-section",
                                "Needs attention section",
                                attention,
                                "icons/bell.svg",
                                move |this, cx| {
                                    this.workspace.update(cx, |ws, cx| {
                                        ws.toggle_show_attention_section(window_id, cx);
                                    });
                                },
                                cx,
                            ));
                }
                let showing_info = self
                    .workspace
                    .read(cx)
                    .data()
                    .window(window_id)
                    .is_some_and(|w| w.projects_show_info);
                // Agent sessions under the worktrees they work in; on unless
                // turned off.
                let showing_agents = self
                    .workspace
                    .read(cx)
                    .data()
                    .window(window_id)
                    .is_none_or(|w| w.projects_show_agents);
                panel = panel
                    .child(okena_ui::menu::menu_separator(&t))
                    .child(self.menu_toggle(
                        "project-show-info",
                        "Show project info",
                        showing_info,
                        "icons/panel-right.svg",
                        move |this, cx| {
                            this.workspace.update(cx, |ws, cx| {
                                ws.set_projects_show_info(window_id, !showing_info, cx);
                            });
                        },
                        cx,
                    ))
                    .child(self.menu_toggle(
                        "project-show-agents",
                        "Show agents",
                        showing_agents,
                        "icons/bot.svg",
                        move |this, cx| {
                            this.workspace.update(cx, |ws, cx| {
                                ws.set_projects_show_agents(window_id, !showing_agents, cx);
                            });
                        },
                        cx,
                    ))
                    .child(okena_ui::menu::menu_separator(&t))
                    // Bulk expand / collapse of the active projects' terminal
                    // lists (also bound to Expand/CollapseActiveProjects).
                    .child(self.menu_toggle(
                        "expand-active-projects",
                        "Expand active projects",
                        false,
                        "icons/chevron-down.svg",
                        |this, cx| this.set_active_projects_expanded(true, cx),
                        cx,
                    ))
                    .child(self.menu_toggle(
                        "collapse-active-projects",
                        "Collapse active projects",
                        false,
                        "icons/chevron-up.svg",
                        |this, cx| this.set_active_projects_expanded(false, cx),
                        cx,
                    ));
                // Lanes for the overview grid (no project focused); a focused
                // family keeps its own toggle in the project menu.
                if okena_ui::board::status_board_enabled(cx) {
                    // The stored choice: what the toggle flips, even while
                    // the agents overview sets lanes aside.
                    let overview_lanes = self
                        .workspace
                        .read(cx)
                        .data()
                        .window(window_id)
                        .is_some_and(|w| w.status_lanes_overview);
                    panel = panel
                        .child(okena_ui::menu::menu_section("Overview", &t))
                        .child(self.menu_toggle(
                            "overview-status-lanes",
                            "Status lanes",
                            overview_lanes,
                            "icons/kanban.svg",
                            move |this, cx| {
                                this.workspace.update(cx, |ws, cx| {
                                    ws.toggle_status_lanes_overview(window_id, cx);
                                });
                            },
                            cx,
                        ));
                }
            }
            SidebarList::Agents => {
                // How the list is ordered is the header's view button's.
                let showing_info = self.workspace.read(cx).agents_show_info(window_id);
                panel = panel
                    .child(self.menu_toggle(
                        "agent-show-info",
                        "Show session info",
                        showing_info,
                        "icons/panel-right.svg",
                        move |this, cx| {
                            this.workspace.update(cx, |ws, cx| {
                                ws.set_agents_show_info(window_id, !showing_info, cx);
                            });
                        },
                        cx,
                    ));
            }
        }

        panel = panel
            .child(okena_ui::menu::menu_section("Layout", &t))
            .child(self.menu_toggle(
                "layout-columns",
                "Side by side",
                !rows && !grid && !canvas,
                "icons/split-vertical.svg",
                move |this, cx| {
                    this.workspace.update(cx, |ws, cx| {
                        ws.set_grid_layout_mode(
                            window_id,
                            okena_workspace::state::ProjectLayoutMode::Columns,
                            cx,
                        );
                    });
                },
                cx,
            ))
            .child(self.menu_toggle(
                "layout-rows",
                "Stacked",
                rows && !canvas,
                "icons/split-horizontal.svg",
                move |this, cx| {
                    this.workspace.update(cx, |ws, cx| {
                        ws.set_grid_layout_mode(
                            window_id,
                            okena_workspace::state::ProjectLayoutMode::Rows,
                            cx,
                        );
                    });
                },
                cx,
            ))
            // Equal tiles flowed into rows (upstream's grid layout).
            .child(self.menu_toggle(
                "layout-grid",
                "Grid",
                grid,
                "icons/tabs.svg",
                move |this, cx| {
                    this.workspace.update(cx, |ws, cx| {
                        ws.set_grid_layout_mode(
                            window_id,
                            okena_workspace::state::ProjectLayoutMode::Grid,
                            cx,
                        );
                    });
                },
                cx,
            ));
        // The canvas draws projects' maps; agent sessions have none.
        if projects_list {
            panel = panel.child(self.menu_toggle(
                "layout-canvas",
                "Canvas",
                canvas,
                "icons/select-all.svg",
                move |this, cx| {
                    this.workspace.update(cx, |ws, cx| {
                        ws.set_grid_layout_mode(
                            window_id,
                            okena_workspace::state::ProjectLayoutMode::Canvas,
                            cx,
                        );
                    });
                },
                cx,
            ));
        }
        panel.into_any_element()
    }
}

/// Whether the header offers the closed agents' history: only on the Agents
/// tab, whose rows it swaps.
fn shows_history_button(list: SidebarList) -> bool {
    list == SidebarList::Agents
}

/// Whether the grid is currently showing the whole of `list`.
///
/// The two overviews share the grid, so each has to account for the other:
/// with the agents overview on, the grid is showing sessions, and the projects
/// Overview button must not light up as though its own view were on screen.
fn overview_is_showing(
    list: SidebarList,
    project_focused: bool,
    agents_overview: bool,
    folder_filtered: bool,
) -> bool {
    // One project fills the grid, whichever list the sidebar is browsing.
    if project_focused {
        return false;
    }
    match list {
        SidebarList::Projects => !agents_overview && !folder_filtered,
        SidebarList::Agents => agents_overview,
    }
}

#[cfg(test)]
mod tests {
    use super::{AgentsView, SidebarList, overview_is_showing, shows_history_button};
    use okena_workspace::state::AgentSortMode;

    #[test]
    fn every_view_reads_back_as_itself() {
        for view in AgentsView::ALL {
            let (layout, sort) = view.parts();
            for kept in [AgentSortMode::Name, AgentSortMode::Activity] {
                assert_eq!(AgentsView::of(layout, sort.unwrap_or(kept)), view);
            }
        }
    }

    #[test]
    fn only_the_agents_tab_offers_the_history() {
        assert!(shows_history_button(SidebarList::Agents));
        assert!(!shows_history_button(SidebarList::Projects));
    }

    #[test]
    fn the_two_overviews_share_one_grid() {
        assert!(overview_is_showing(
            SidebarList::Projects,
            false,
            false,
            false
        ));
        assert!(overview_is_showing(SidebarList::Agents, false, true, false));

        // Only one of them can be on screen, so neither may claim the grid
        // while the other holds it.
        assert!(!overview_is_showing(
            SidebarList::Projects,
            false,
            true,
            false
        ));
        assert!(!overview_is_showing(
            SidebarList::Agents,
            false,
            false,
            false
        ));

        // A folder filter is a narrowed projects grid, not the overview.
        assert!(!overview_is_showing(
            SidebarList::Projects,
            false,
            false,
            true
        ));

        // Focus wins over every list: one project is filling the grid.
        assert!(!overview_is_showing(
            SidebarList::Projects,
            true,
            false,
            false
        ));
        assert!(!overview_is_showing(SidebarList::Agents, true, true, false));
    }
}
