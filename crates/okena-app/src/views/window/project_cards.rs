//! The Projects overview in the window: the page of cards, with the search
//! island under it.
//!
//! The cards themselves are `views/projects_overview`. This is when they show
//! — the Projects overview, unless the window's layout is the canvas — and
//! the island narrowing them, which matches a repository by its own name,
//! path and branch or by any of its worktrees'.

use super::WindowView;
use super::handlers::project_action_client;
use super::overview_bar::NarrowedOverview;
use crate::views::layout::navigation::prune_pane_map;
use crate::views::projects_overview::{ProjectClient, ProjectsOverview, card_members};
use gpui::*;
use okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
use std::collections::HashSet;
use std::rc::Rc;

/// Whether the main area shows the project cards: on the Projects overview
/// (`shown_overview` is `Some(false)`; `Some(true)` is Agents, `None` a
/// focused project), unless the window's layout is the canvas, which draws
/// the same repositories' maps instead.
pub(super) fn shows_project_cards(shown_overview: Option<bool>, canvas: bool) -> bool {
    shown_overview == Some(false) && !canvas
}

impl WindowView {
    /// Whether this window's main area is the page of cards right now.
    pub(super) fn project_cards_showing(&self, cx: &App) -> bool {
        shows_project_cards(
            self.shown_overview(cx),
            self.workspace.read(cx).grid_is_canvas(self.window_id),
        )
    }

    /// The page, created on first use. Handed the local daemon's client as
    /// soon as there is one, to learn the GitHub login once.
    fn projects_overview_entity(&mut self, cx: &mut Context<Self>) -> Entity<ProjectsOverview> {
        let entity = match &self.projects_overview {
            Some(entity) => entity.clone(),
            None => {
                let workspace = self.workspace.clone();
                let focus_manager = self.focus_manager.clone();
                let window_id = self.window_id;
                let terminals = self.terminals.clone();
                let entity = cx.new(|cx| {
                    ProjectsOverview::new(workspace, focus_manager, window_id, terminals, cx)
                });
                self.projects_overview = Some(entity.clone());
                entity
            }
        };
        if entity.read(cx).wants_client()
            && let Ok(client) = self.local_daemon_action_client(cx)
        {
            entity.update(cx, |page, cx| page.set_client(client, cx));
        }
        if entity.read(cx).wants_project_client()
            && let Some(manager) = self.remote_manager.clone()
        {
            let workspace = self.workspace.clone();
            let resolve: ProjectClient = Rc::new(move |project_id, cx| {
                let connection_id = workspace
                    .read(cx)
                    .project(project_id)?
                    .connection_id
                    .clone()
                    .unwrap_or_else(|| LOCAL_DAEMON_CONNECTION_ID.to_string());
                project_action_client(manager.read(cx), project_id, &connection_id)
            });
            entity.update(cx, |page, _| page.set_project_client(resolve));
        }
        entity
    }

    pub(super) fn render_project_cards(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // No columns are drawn, so there is no grid position to restore and
        // no pane to navigate to.
        self.pending_center_scroll = None;
        self.saved_grid_offset = None;
        prune_pane_map(self.window_id, &HashSet::new());

        let members = card_members(self.workspace.read(cx), self.window_id);
        let rows: Vec<String> = members
            .iter()
            .flat_map(|m| std::iter::once(m.repo_id.clone()).chain(m.worktree_ids.iter().cloned()))
            .collect();
        let matched = self.narrow_overview(false, &rows, cx);
        self.prune_overview_filter(false, &matched.facets);
        let hits: HashSet<&str> = matched.shown.iter().map(String::as_str).collect();
        let shown: Vec<String> = members
            .iter()
            .filter(|m| {
                hits.contains(m.repo_id.as_str())
                    || m.worktree_ids.iter().any(|w| hits.contains(w.as_str()))
            })
            .map(|m| m.repo_id.clone())
            .collect();
        let narrowing = self.projects_search.filter.is_active();
        let narrowed = NarrowedOverview {
            shown,
            total: members.len(),
            facets: matched.facets,
            state_counts: Vec::new(),
            shown_states: Vec::new(),
        };

        let page = self.projects_overview_entity(cx);
        let filter = narrowing.then(|| narrowed.shown.iter().cloned().collect());
        page.update(cx, |page, cx| page.set_filter(filter, cx));

        let island = self.render_overview_island(false, &narrowed, cx);
        let content = if narrowed.shown.is_empty() && narrowed.total > 0 {
            self.render_overview_no_match(false, cx)
        } else {
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(page)
                .into_any_element()
        };
        div()
            .id("overview")
            .relative()
            .flex_1()
            .h_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(content),
            )
            .child(island)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::shows_project_cards;

    #[test]
    fn cards_replace_the_projects_overview_but_not_agents_focus_or_the_canvas() {
        assert!(shows_project_cards(Some(false), false));
        assert!(
            !shows_project_cards(Some(false), true),
            "the canvas stays reachable"
        );
        assert!(
            !shows_project_cards(Some(true), false),
            "Agents keeps its columns"
        );
        assert!(
            !shows_project_cards(None, false),
            "a focused project keeps its column"
        );
    }
}
