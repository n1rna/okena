//! The Projects list as cards: one per project, with the machine it is on and
//! the top-level agents working in it, each card folded to its heading on a
//! click.
//!
//! The tree (worktrees, terminals, services, hooks) stays one menu choice
//! away (`ProjectsView::Tree`). Here a worktree is not a row of its own: an
//! agent goes on the card of the repo it is most about (`session_repos`), as
//! the Agents list groups it. Sub-agents are left to the Agents list, where
//! they sit under the agent that started them.

use gpui::prelude::*;
use gpui::*;
use gpui_component::h_flex;
use okena_core::api::ActionRequest;
use okena_ui::theme::theme;
use okena_ui::tokens::{ui_text_md, ui_text_ms};
use okena_workspace::state::{ProjectsView, agent_links::session_repos};
use std::collections::{HashMap, HashSet};

use super::agents_section::order_of_owner;
use super::project_agents::{ProjectAgentRow, ProjectAgents};
use super::sections::remote_connection_of;
use super::{Sidebar, SidebarCursorItem};
use crate::drag::{ProjectDrag, ProjectDragView};

/// The id of the card for agents whose project has no card of its own.
const OTHER_AGENTS: &str = "\u{0}other-agents";

/// One project card's contents, read before anything is drawn.
struct ProjectCard {
    id: String,
    name: String,
    color: u32,
    /// The remote machine it is on, by name; `None` on this one.
    machine: Option<String>,
    /// Its top-level agents, in the Agents list's order.
    agents: Vec<String>,
    attention: bool,
    focused: bool,
}

impl Sidebar {
    /// How this window's Projects list is laid out.
    pub(super) fn projects_view(&self, cx: &App) -> ProjectsView {
        self.workspace.read(cx).projects_view(self.window_id)
    }

    pub(super) fn is_cards_view(&self, cx: &App) -> bool {
        !self.projects_view(cx).is_tree()
    }

    /// Lay this window's Projects list out as `view`.
    pub(super) fn set_projects_view(&mut self, view: ProjectsView, cx: &mut Context<Self>) {
        let window_id = self.window_id;
        self.workspace.update(cx, |ws, cx| {
            ws.set_projects_view(window_id, view, cx);
        });
        self.cursor_index = None;
        self.header_menu = None;
        cx.notify();
    }

    fn is_project_card_collapsed(&self, project_id: &str, cx: &App) -> bool {
        self.sidebar_tree(cx)
            .is_some_and(|tree| tree.collapsed_project_cards.contains(project_id))
    }

    /// Fold a project card to its heading, or open it again.
    pub(super) fn toggle_project_card(&mut self, project_id: &str, cx: &mut Context<Self>) {
        self.workspace.update(cx, |ws, cx| {
            ws.update_sidebar_tree(
                self.window_id,
                |tree| {
                    if !tree.collapsed_project_cards.remove(project_id) {
                        tree.collapsed_project_cards.insert(project_id.to_owned());
                    }
                },
                cx,
            );
        });
        cx.notify();
    }

    /// The cards in the order they are drawn, and a row for every agent on
    /// them: this machine's projects first in the user's order, then each
    /// remote machine's, by machine name.
    fn collect_project_cards(&self, cx: &App) -> (Vec<ProjectCard>, ProjectAgents) {
        let t = theme(cx);
        let workspace = self.workspace.read(cx);
        let focused_id = self.focus_manager.read(cx).focused_project_id().cloned();
        let machine_names: HashMap<String, String> = self
            .remote_connection_snapshots(cx)
            .into_iter()
            .map(|c| (c.config.id, c.config.name))
            .collect();
        let (all_projects, all_project_ids) = super::visible_projects_by_id(workspace);

        // The user's arrangement, folders opened in place.
        let data = workspace.data();
        let mut order: Vec<&str> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for id in &data.project_order {
            let members: Vec<&str> = match data.folders.iter().find(|f| &f.id == id) {
                Some(folder) => folder.project_ids.iter().map(String::as_str).collect(),
                None => vec![id.as_str()],
            };
            for id in members {
                if seen.insert(id) {
                    order.push(id);
                }
            }
        }

        let mut cards: Vec<ProjectCard> = Vec::new();
        for id in order {
            let Some(&p) = all_projects.get(id) else { continue };
            // Agents get rows, not cards; a worktree is its repo's.
            if p.agent_role().is_some() {
                continue;
            }
            if p.worktree_info
                .as_ref()
                .is_some_and(|wt| all_project_ids.contains(wt.parent_project_id.as_str()))
            {
                continue;
            }
            let machine = remote_connection_of(&p.id).map(|conn| {
                machine_names
                    .get(conn)
                    .cloned()
                    .unwrap_or_else(|| conn.to_string())
            });
            cards.push(ProjectCard {
                id: p.id.clone(),
                name: p.name.clone(),
                color: t.get_folder_color(p.folder_color),
                machine,
                agents: Vec::new(),
                attention: false,
                focused: false,
            });
        }
        // Stable: within a machine the user's order holds.
        cards.sort_by(|a, b| match (&a.machine, &b.machine) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (Some(a), Some(b)) => a.cmp(b),
        });

        // A project's card is also the card of its worktrees: an agent
        // started in one lands on its repo.
        let card_of: HashMap<String, usize> = cards
            .iter()
            .enumerate()
            .map(|(i, card)| (card.id.clone(), i))
            .collect();
        let mut agents = ProjectAgents::default();
        let mut other: Vec<String> = Vec::new();
        let mut other_attention = false;
        let projects = &data.projects;
        for placed in self.live_agent_order(workspace, cx) {
            if placed.depth > 0 {
                continue;
            }
            let Some(p) = workspace.project(&placed.id) else { continue };
            let Some(role) = p.agent_role() else { continue };
            let mut row = self.live_session_row(p, role, workspace, focused_id.as_deref(), cx);
            row.pinned = placed.pinned;
            let attention = row.wants_attention();
            let focused = row.focused;
            agents
                .rows
                .insert(p.id.clone(), ProjectAgentRow::Live(Box::new(row)));
            let at = session_repos(p, projects)
                .into_iter()
                .find_map(|repo| card_of.get(&repo).copied());
            match at {
                Some(at) => {
                    let card = &mut cards[at];
                    card.agents.push(p.id.clone());
                    card.attention |= attention;
                    card.focused |= focused;
                }
                None => {
                    other.push(p.id.clone());
                    other_attention |= attention;
                }
            }
        }
        if let Some(focused) = focused_id.as_deref()
            && let Some(&at) = card_of.get(focused)
        {
            cards[at].focused = true;
        }
        if !other.is_empty() {
            cards.push(ProjectCard {
                id: OTHER_AGENTS.to_string(),
                name: "Other agents".to_string(),
                color: t.text_muted,
                machine: None,
                agents: other,
                attention: other_attention,
                focused: false,
            });
        }
        (cards, agents)
    }

    /// The Projects list as cards, and the cursor list that walks it: a card's
    /// heading, then each agent on it while it is open.
    pub(super) fn build_project_cards(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (cards, agents) = self.collect_project_cards(cx);
        let collapsed: HashSet<String> = cards
            .iter()
            .filter(|card| self.is_project_card_collapsed(&card.id, cx))
            .map(|card| card.id.clone())
            .collect();

        // One flat element per card, so every cursor row scrolls to its card.
        let mut cursor_items: Vec<SidebarCursorItem> = Vec::new();
        let mut scroll_indices: Vec<usize> = Vec::new();
        for (at, card) in cards.iter().enumerate() {
            if card.id != OTHER_AGENTS {
                cursor_items.push(SidebarCursorItem::Project {
                    project_id: card.id.clone(),
                });
                scroll_indices.push(at);
            }
            if !collapsed.contains(&card.id) {
                Self::push_agent_cursor_items(&card.agents, &mut cursor_items);
                scroll_indices.extend(std::iter::repeat_n(at, card.agents.len()));
            }
        }
        self.restore_bulk_cursor(&cursor_items);
        self.validate_cursor(cursor_items.len());
        let cursor_index = self.cursor_index;
        self.activity_cursor_items = cursor_items;
        self.cursor_scroll_indices = scroll_indices;

        let mut flat_idx = 0;
        let mut elements = Vec::with_capacity(cards.len());
        for card in &cards {
            let is_collapsed = collapsed.contains(&card.id);
            let heading_cursor = card.id != OTHER_AGENTS && cursor_index == Some(flat_idx);
            if card.id != OTHER_AGENTS {
                flat_idx += 1;
            }
            let mut rows = Vec::new();
            if !is_collapsed {
                self.render_project_agents(
                    &agents,
                    &card.agents,
                    &card.id,
                    6.0,
                    cursor_index,
                    &mut flat_idx,
                    &mut rows,
                    cx,
                );
            }
            elements.push(self.render_project_card(card, is_collapsed, heading_cursor, rows, cx));
        }
        if elements.is_empty() {
            let t = theme(cx);
            elements.push(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child("No projects in this space")
                    .into_any_element(),
            );
        }
        elements
    }

    /// Put the project `dragged` in the place of `target`'s card: above it when
    /// it comes from below, below it when it comes from above. The same order
    /// the tree is arranged in, kept by the daemon that owns both.
    fn drop_project_card(&mut self, dragged: &str, target: &str, cx: &mut Context<Self>) {
        if dragged == target || remote_connection_of(dragged) != remote_connection_of(target) {
            return;
        }
        let (cards, _) = self.collect_project_cards(cx);
        let at = |id: &str| cards.iter().position(|card| card.id == id);
        let (Some(from), Some(to)) = (at(dragged), at(target)) else { return };
        let below = usize::from(from < to);
        let action = {
            let workspace = self.workspace.read(cx);
            let data = workspace.data();
            // An index counts the entries left once the project is out: with
            // its worktrees at the top level, alone in a folder.
            let place = |ids: &[String], alone: bool| {
                ids.iter()
                    .filter(|id| {
                        id.as_str() != dragged
                            && (alone || workspace
                                .project(id)
                                .and_then(|p| p.worktree_info.as_ref())
                                .is_none_or(|wt| wt.parent_project_id != dragged))
                    })
                    .position(|id| id == target)
                    .map(|at| at + below)
            };
            let folder = data.folders.iter().find(|f| f.project_ids.iter().any(|id| id == target));
            match folder {
                Some(folder) => place(&folder.project_ids, true).map(|at| {
                    ActionRequest::MoveProjectToFolder {
                        project_id: dragged.to_string(),
                        folder_id: folder.id.clone(),
                        position: Some(at),
                    }
                }),
                None => place(&order_of_owner(&data.project_order, dragged), false).map(|at| {
                    ActionRequest::MoveProject {
                        project_id: dragged.to_string(),
                        new_index: at,
                    }
                }),
            }
        };
        if let Some(action) = action {
            self.dispatch_action_for_project(dragged, action, cx);
        }
    }

    fn render_project_card(
        &self,
        card: &ProjectCard,
        is_collapsed: bool,
        is_cursor: bool,
        rows: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let id = card.id.clone();
        let is_other = card.id == OTHER_AGENTS;
        let has_agents = !card.agents.is_empty();
        let count = card.agents.len();

        let chevron = div()
            .id(SharedString::from(format!("project-card-fold-{id}")))
            .flex_shrink_0()
            .w(px(14.0))
            .h(px(16.0))
            .flex()
            .items_center()
            .justify_center()
            .when(has_agents, |d| {
                d.cursor_pointer()
                    .child(
                        svg()
                            .path(if is_collapsed {
                                "icons/chevron-right.svg"
                            } else {
                                "icons/chevron-down.svg"
                            })
                            .size(px(12.0))
                            .text_color(rgb(t.text_muted)),
                    )
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |this, _, _window, cx| {
                            cx.stop_propagation();
                            this.toggle_project_card(&id, cx);
                        }
                    }))
            });

        let machine = card.machine.clone();
        let heading = h_flex()
            .id(SharedString::from(format!("project-card-head-{id}")))
            .debug_selector({
                let id = id.clone();
                move || format!("project-card-head-{id}")
            })
            .h(px(26.0))
            .pl(px(4.0))
            .pr(px(8.0))
            .gap(px(4.0))
            .items_center()
            .rounded(px(4.0))
            .when(!is_other, |d| d.cursor_pointer().hover(|s| s.bg(rgb(t.bg_hover))))
            .when(is_cursor, |d| d.border_l_2().border_color(rgb(t.border_active)))
            .child(chevron)
            .when(!is_other, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .size(px(8.0))
                        .rounded(px(2.0))
                        .bg(rgb(card.color)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(ui_text_md(cx))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if is_other { t.text_secondary } else { t.text_primary }))
                    .child(card.name.clone()),
            )
            .when(!is_other, |d| {
                d.child(machine_chip(machine.as_deref(), &t, cx))
            })
            // Folded, the heading says what it hides and whether any of it
            // wants you.
            .when(is_collapsed && has_agents, |d| {
                d.child(
                    h_flex()
                        .flex_shrink_0()
                        .gap(px(3.0))
                        .items_center()
                        .when(card.attention, |d| {
                            d.child(
                                div()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(rgb(t.term_yellow)),
                            )
                        })
                        .child(
                            div()
                                .text_size(ui_text_ms(cx))
                                .text_color(rgb(t.text_muted))
                                .child(count.to_string()),
                        ),
                )
            })
            .when(!is_other, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener({
                        let id = id.clone();
                        move |this, event: &MouseDownEvent, _window, cx| {
                            this.request_context_menu(id.clone(), event.position, cx);
                            cx.stop_propagation();
                        }
                    }),
                )
                .on_drag(
                    ProjectDrag { project_id: id.clone(), project_name: card.name.clone() },
                    |drag, _position, _window, cx| {
                        cx.new(|_| ProjectDragView { name: drag.project_name.clone() })
                    },
                )
                .on_click(cx.listener({
                    let id = id.clone();
                    move |this, _, _window, cx| {
                        this.focus_project_from_sidebar(id.clone(), false, cx);
                    }
                }))
            });

        div()
            .id(SharedString::from(format!("project-card-{id}")))
            .mx(px(6.0))
            .my(px(3.0))
            .p(px(2.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(rgb(if card.focused { t.border_active } else { t.border }))
            .bg(rgb(t.bg_secondary))
            .when(!is_other, |d| {
                let (over, target) = (id.clone(), id.clone());
                // Each machine keeps its own order.
                d.can_drop(move |drag, _, _| {
                    drag.downcast_ref::<ProjectDrag>().is_some_and(|drag| {
                        drag.project_id != over
                            && remote_connection_of(&drag.project_id) == remote_connection_of(&over)
                    })
                })
                .drag_over::<ProjectDrag>(move |style, _, _, _| {
                    style
                        .border_color(rgb(t.border_active))
                        .bg(okena_ui::theme::with_alpha(t.border_active, 0.12))
                })
                .on_drop(cx.listener(move |this, drag: &ProjectDrag, _window, cx| {
                    this.drop_project_card(&drag.project_id, &target, cx);
                }))
            })
            .child(heading)
            .children(rows)
            .into_any_element()
    }
}

/// Where a project is: this machine, or the remote one by name.
fn machine_chip(
    machine: Option<&str>,
    t: &okena_core::theme::ThemeColors,
    cx: &App,
) -> impl IntoElement {
    let (icon, label, color) = match machine {
        Some(name) => ("icons/server.svg", name.to_string(), t.term_blue),
        None => ("icons/laptop.svg", "local".to_string(), t.text_muted),
    };
    h_flex()
        .flex_shrink_0()
        .max_w(px(110.0))
        .gap(px(3.0))
        .px(px(4.0))
        .rounded(px(3.0))
        .items_center()
        .bg(okena_ui::theme::with_alpha(color, 0.12))
        .child(svg().path(icon).flex_shrink_0().size(px(10.0)).text_color(rgb(color)))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .text_size(ui_text_ms(cx))
                .text_color(rgb(color))
                .child(label),
        )
}
