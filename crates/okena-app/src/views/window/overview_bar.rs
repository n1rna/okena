//! The page search shortcuts, as the window routes them.
//!
//! `FocusIslandSearch` (Cmd/Ctrl+F outside a terminal) and
//! `ToggleOverviewSearch` reach the search island of the harness page on
//! screen — Tasks, Specs, Knowledge — whose islands `views/harness/island.rs`
//! holds. The Projects and Agents overviews have no search bar: anywhere else
//! the key is let through.

use gpui::*;

use super::WindowView;

impl WindowView {
    /// Which overview the grid is showing, `Some(true)` for Agents — or `None`
    /// while a project is focused or fullscreen, which is not an overview.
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

    /// Open or close the island of the harness page on screen.
    pub(super) fn toggle_overview_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.active_harness_pane(cx) {
            pane.update(cx, |pane, cx| pane.toggle_island(window, cx));
        }
    }

    /// Cmd/Ctrl+F: put the cursor in the search island of the harness page
    /// on screen, opening it first if it is closed to its pill.
    ///
    /// A focused terminal never gets here: the binding is scoped outside
    /// terminal panes, so its Cmd/Ctrl+F stays its own search. Anywhere the
    /// key is not a page's to take — a modal is up, or the page has no
    /// island — it is let through, so a viewer's own find still hears it.
    pub(super) fn focus_island_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus_manager.read(cx).is_modal() {
            cx.propagate();
            return;
        }
        match self.active_harness_pane(cx) {
            Some(pane) => {
                if !pane.update(cx, |pane, cx| pane.focus_island_search(window, cx)) {
                    cx.propagate();
                }
            }
            None => cx.propagate(),
        }
    }
}
