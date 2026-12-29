//! Harness view nav, rendered above the project list.
//!
//! Clicking an entry pushes a `WorkbenchRequest` through the shared
//! `RequestBroker`; the window drains it and opens the view as a tab in the
//! main area. The sidebar never holds the window's entity, so the broker is the
//! only channel between them.

use gpui::prelude::*;
use gpui::*;
use gpui_component::tooltip::Tooltip;
use gpui_component::{h_flex, v_flex};
use okena_core::harness::HarnessSection;
use okena_ui::theme::theme;
use okena_ui::tokens::ui_text;
use okena_workspace::harness_state::{EXTENSIONS_PAGE, active_harness};
use okena_workspace::requests::WorkbenchRequest;

use super::{Sidebar, SidebarList};

/// The action that opens `section` from the keyboard, by its registered name:
/// the sidebar cannot name the app's action types, and a name lets the hint
/// follow whatever the user rebound it to.
fn section_action(section: HarnessSection) -> &'static str {
    match section {
        HarnessSection::Home => "okena::ShowHome",
        HarnessSection::Fleet => "okena::ShowFleet",
        HarnessSection::Tasks => "okena::ShowHarness",
        HarnessSection::Library => "okena::ShowLibrary",
    }
}

/// The overview a list opens, as for [`section_action`].
fn overview_action(list: SidebarList) -> &'static str {
    match list {
        SidebarList::Agents => "okena::ShowAgentsOverview",
        SidebarList::Projects => "okena::ShowProjectsOverview",
    }
}

/// Every action name the nav shows a shortcut for. Public so the app can
/// check each one names an action it registers: a stale name would only lose
/// its hint, silently.
pub fn nav_shortcut_actions() -> Vec<&'static str> {
    HarnessSection::all()
        .into_iter()
        .map(section_action)
        .chain([SidebarList::Agents, SidebarList::Projects].map(overview_action))
        // The search box.
        .chain(["okena::ShowCommandPalette"])
        .collect()
}

/// The shortcut bound to the action named `name`, formatted as tooltips show
/// it (`⌘K ⌘H`), or `None` when it is unbound.
fn shortcut_label(name: &str, cx: &App) -> Option<SharedString> {
    let action = cx.build_action(name, None).ok()?;
    okena_ui::shortcuts::shortcut_for_action_in(action.as_ref(), &[], cx).map(SharedString::from)
}

/// The harness views the nav lists, in order, with each entry's element id.
///
/// Public so the app can check that the nav, the views and the saved window
/// layout all cover the same sections — the three read `HarnessSection::all()`
/// separately, and a section one of them missed would fail silently.
pub fn harness_nav_entries() -> Vec<(HarnessSection, SharedString)> {
    HarnessSection::all()
        .into_iter()
        .map(|section| {
            let id = SharedString::from(format!("harness-nav-{}", section.slug()));
            (section, id)
        })
        .collect()
}

/// The icon a harness view's entry shows.
fn section_icon(section: HarnessSection) -> &'static str {
    match section {
        HarnessSection::Home => "icons/layout-grid.svg",
        HarnessSection::Fleet => "icons/map.svg",
        HarnessSection::Tasks => "icons/kanban.svg",
        HarnessSection::Library => "icons/library.svg",
    }
}

/// The icon an overview's entry shows.
fn overview_icon(list: SidebarList) -> &'static str {
    match list {
        SidebarList::Agents => "icons/bot.svg",
        SidebarList::Projects => "icons/folder.svg",
    }
}

/// What an entry shows on its right: a count, filled when it asks for you.
#[derive(Clone, Copy)]
enum Trailing {
    None,
    Count(usize),
    Urgent(usize),
}

impl Sidebar {
    pub(super) fn render_harness_nav(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);

        let active = active_harness(self.window_id, cx);
        // The Agents entry counts the agents that need you, filled; else
        // the live ones.
        let waiting = self.agent_step_order(true, cx).len();
        let live = self.live_agent_order(self.workspace.read(cx), cx).len();
        let agents_trailing = if waiting > 0 {
            Trailing::Urgent(waiting)
        } else if live > 0 {
            Trailing::Count(live)
        } else {
            Trailing::None
        };

        // The two overviews first: they are where the work is watched, and the
        // harness views below are where it is planned. Links rather than a
        // button in the list header, so every place the main area can show is
        // named in one list.
        let overviews: Vec<AnyElement> = [
            ("agents", "Agents", SidebarList::Agents),
            ("projects", "Projects", SidebarList::Projects),
        ]
        .into_iter()
        .map(|(slug, label, list)| {
            let is_active = active.is_none()
                && okena_workspace::harness_state::active_extension(self.window_id, cx).is_none()
                && self.overview_is_active(list, cx);
            let trailing = if list == SidebarList::Agents {
                agents_trailing
            } else {
                Trailing::None
            };
            self.nav_entry(
                SharedString::from(format!("harness-nav-{slug}")),
                Some(overview_icon(list)),
                label,
                shortcut_label(overview_action(list), cx),
                trailing,
                is_active,
                cx,
            )
            .on_click(cx.listener(move |this, _, _window, cx| {
                this.open_overview(list, cx);
            }))
            .into_any_element()
        })
        .collect();

        let section_entry = |(section, id): (HarnessSection, SharedString), cx: &mut Context<Self>| {
            let broker = self.request_broker.clone();
            let is_active = active == Some(section);
            self.nav_entry(
                id,
                Some(section_icon(section)),
                super::harness_label(section, cx),
                shortcut_label(section_action(section), cx),
                Trailing::None,
                is_active,
                cx,
            )
            .on_click(move |_, _window, cx| {
                broker.update(cx, |b, cx| {
                    b.push_workbench_request(WorkbenchRequest::OpenHarnessView(section), cx);
                });
            })
            .into_any_element()
        };
        // Home and Fleet lead the list, above the overviews: they are where
        // you look first, at everything at once.
        let (home, rest): (Vec<_>, Vec<_>) = harness_nav_entries()
            .into_iter()
            .partition(|(section, _)| {
                matches!(section, HarnessSection::Home | HarnessSection::Fleet)
            });
        let home: Vec<AnyElement> = home.into_iter().map(|e| section_entry(e, cx)).collect();
        let items: Vec<AnyElement> = rest.into_iter().map(|e| section_entry(e, cx)).collect();

        // The Extensions page closes the harness list: managing what extends
        // okena is okena's own view, like the ones above it.
        let active_extension = okena_workspace::harness_state::active_extension(self.window_id, cx);
        let manage = {
            let broker = self.request_broker.clone();
            let is_active = active.is_none() && active_extension.as_deref() == Some(EXTENSIONS_PAGE);
            self.nav_entry(
                "harness-nav-extensions",
                Some("icons/puzzle.svg"),
                "Extensions",
                None,
                Trailing::None,
                is_active,
                cx,
            )
            .on_click(move |_, _window, cx| {
                broker.update(cx, |b, cx| {
                    b.push_workbench_request(WorkbenchRequest::OpenExtensionsPage { open: None }, cx);
                });
            })
            .into_any_element()
        };

        // Extensions with a view of their own, in a section of their own below
        // okena's: these are pages an extension draws, not harness views. A
        // remote daemon's are named after it, since two daemons may run the
        // same extension.
        let extension_entries: Vec<(String, String)> =
            okena_workspace::extensions_state::extensions_entity(cx)
                .map(|entity| {
                    entity
                        .read(cx)
                        .with_views()
                        .map(|e| {
                            let title = e.ext.view_title.clone().unwrap_or_else(|| e.ext.name.clone());
                            let label = if e.local {
                                title
                            } else {
                                format!("{title} ({})", e.connection_name)
                            };
                            (e.key(), label)
                        })
                        .collect()
                })
                .unwrap_or_default();
        let extensions: Vec<AnyElement> = extension_entries
            .into_iter()
            .map(|(key, label)| {
                let broker = self.request_broker.clone();
                let is_active = active.is_none() && active_extension.as_deref() == Some(key.as_str());
                self.nav_entry(
                    SharedString::from(format!("harness-nav-ext-{key}")),
                    Some("icons/puzzle.svg"),
                    SharedString::from(label),
                    None,
                    Trailing::None,
                    is_active,
                    cx,
                )
                .on_click(move |_, _window, cx| {
                    let key = key.clone();
                    broker.update(cx, |b, cx| {
                        b.push_workbench_request(WorkbenchRequest::OpenExtensionView { key }, cx);
                    });
                })
                .into_any_element()
            })
            .collect();
        let has_extensions = !extensions.is_empty();

        // Edge to edge, like the line under the residents' row below it, and
        // with no space under it: what follows brings its own.
        let divider = || div().w_full().h(px(1.0)).mt(px(6.0)).bg(rgb(t.border));

        v_flex()
            .child(self.render_search_row(cx))
            .child(
                v_flex()
                    .gap(px(1.0))
                    .children(home)
                    .children(overviews)
                    .children(items)
                    .child(manage),
            )
            .when(has_extensions, |d| {
                d.child(
                    div()
                        .px(px(14.0))
                        .pt(px(10.0))
                        .pb(px(4.0))
                        .child(super::look::section_label("Extensions", cx)),
                )
                .child(v_flex().gap(px(1.0)).children(extensions))
            })
            .child(divider())
    }

    /// The top of the sidebar: a search box that opens the command palette.
    fn render_search_row(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let palette = shortcut_label("okena::ShowCommandPalette", cx);
        h_flex()
            .px(px(8.0))
            .pt(px(8.0))
            .pb(px(6.0))
            .gap(px(6.0))
            .child(
                h_flex()
                    .id("sidebar-search")
                    .debug_selector(|| "sidebar-search".to_string())
                    .flex_1()
                    .min_w_0()
                    .h(px(30.0))
                    .px(px(9.0))
                    .gap(px(7.0))
                    .items_center()
                    .cursor_pointer()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(rgb(t.border))
                    .bg(rgb(t.bg_primary))
                    .hover(|s| s.border_color(rgb(t.border_active)))
                    .child(
                        svg()
                            .path("icons/search.svg")
                            .flex_shrink_0()
                            .size(px(13.0))
                            .text_color(rgb(t.text_muted)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(ui_text(12.5, cx))
                            .text_color(rgb(t.text_muted))
                            .child("Search"),
                    )
                    .children(palette.map(|keys| {
                        div()
                            .flex_shrink_0()
                            .px(px(5.0))
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(rgb(t.border))
                            .text_size(ui_text(10.5, cx))
                            .font_family("monospace")
                            .text_color(rgb(t.text_muted))
                            .child(keys)
                    }))
                    .on_click(|_, window, cx| {
                        if let Ok(action) = cx.build_action("okena::ShowCommandPalette", None) {
                            window.dispatch_action(action, cx);
                        }
                    }),
            )
    }

    /// One entry in the nav: its icon and label, what it counts on the
    /// right, its shortcut on hover. The open one sits on a rounded fill.
    #[allow(clippy::too_many_arguments)]
    fn nav_entry(
        &self,
        id: impl Into<SharedString>,
        icon: Option<&'static str>,
        label: impl Into<SharedString>,
        shortcut: Option<SharedString>,
        trailing: Trailing,
        is_active: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let t = theme(cx);
        let label: SharedString = label.into();
        let tip: Option<SharedString> =
            shortcut.map(|keys| SharedString::from(format!("{label}  {keys}")));
        let trailing = match trailing {
            Trailing::None => None,
            Trailing::Count(n) => Some(
                div()
                    .flex_shrink_0()
                    .text_size(ui_text(11.0, cx))
                    .font_family("monospace")
                    .text_color(rgb(t.text_muted))
                    .child(n.to_string()),
            ),
            Trailing::Urgent(n) => Some(
                div()
                    .flex_shrink_0()
                    .min_w(px(18.0))
                    .px(px(5.0))
                    .rounded(px(5.0))
                    .bg(rgb(t.warning))
                    .flex()
                    .justify_center()
                    .text_size(ui_text(11.0, cx))
                    .font_family("monospace")
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(t.bg_primary))
                    .child(n.to_string()),
            ),
        };
        div()
            .id(ElementId::Name(id.into()))
            .cursor_pointer()
            .h(px(28.0))
            .mx(px(6.0))
            .px(px(8.0))
            .gap(px(9.0))
            .rounded(px(7.0))
            .flex()
            .items_center()
            .when(is_active, |d| d.bg(rgb(t.bg_selection)))
            .when(!is_active, |d| d.hover(|s| s.bg(rgb(t.bg_hover))))
            .text_size(ui_text(13.0, cx))
            .text_color(if is_active {
                rgb(t.text_primary)
            } else {
                rgb(t.text_secondary)
            })
            .when_some(icon, |d, icon| {
                d.child(
                    svg()
                        .path(icon)
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(rgb(if is_active { t.text_primary } else { t.text_muted })),
                )
            })
            .child(div().flex_1().min_w_0().truncate().child(label))
            .children(trailing)
            .when_some(tip, |d, tip| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
    }

    /// Leave the harness view so the projects grid shows again.
    ///
    /// Called from every path that selects a project — click and keyboard
    /// alike. Without it, selecting a project while a harness view is up would
    /// change the focus but leave the view covering the whole main area, so
    /// nothing would appear to happen.
    /// Focus a project from the sidebar, leaving any harness view.
    ///
    /// The two belong together: selecting a project means "show me that
    /// project", and a harness view left covering the main area makes the click
    /// look like it did nothing. Every sidebar row that focuses a project goes
    /// through here so a new row cannot forget the pairing — which is exactly
    /// how the project and worktree rows came to be missing it.
    ///
    /// `individual` picks the narrow focus a leaf row wants; a group header
    /// passes `false` so its worktrees stay visible alongside it.
    pub(crate) fn focus_project_from_sidebar(
        &mut self,
        project_id: String,
        individual: bool,
        cx: &mut Context<Self>,
    ) {
        self.leave_harness_view(cx);
        self.cursor_index = None;
        let workspace = self.workspace.clone();
        let window_id = self.window_id;
        self.focus_manager.update(cx, |fm, cx| {
            workspace.update(cx, |ws, cx| {
                if individual {
                    ws.set_focused_project_individual(fm, Some(project_id.clone()), cx);
                } else {
                    ws.set_focused_project(fm, window_id, Some(project_id.clone()), cx);
                }
            });
            cx.notify();
        });
    }

    pub(crate) fn leave_harness_view(&self, cx: &mut App) {
        okena_workspace::harness_state::set_active_harness(self.window_id, None, cx);
    }
}
