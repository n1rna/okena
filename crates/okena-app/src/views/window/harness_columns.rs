//! Harness views in the main content area.
//!
//! Exactly one view shows at a time and it takes the whole main area, replacing
//! the projects grid. Selecting the active entry again is a no-op rather than a
//! toggle — the view must not vanish under a user who clicks it twice. The way
//! back to the terminal workspace is the view's own close button.
//!
//! Pane entities are kept alive after being switched away from, so returning to
//! a view restores what it had loaded instead of refetching.

use crate::views::harness::HarnessPane;
use gpui::*;
use okena_core::harness::HarnessSection;

use super::WindowView;

/// A view the sidebar's nav lists: what the main area can be switched to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MainView {
    Harness(HarnessSection),
    Agents,
    Projects,
}

impl MainView {
    /// Every view, in the order the nav lists them.
    pub(crate) const ORDER: [MainView; 6] = [
        MainView::Harness(HarnessSection::Home),
        MainView::Harness(HarnessSection::Fleet),
        MainView::Agents,
        MainView::Projects,
        MainView::Harness(HarnessSection::Tasks),
        MainView::Harness(HarnessSection::Library),
    ];

    /// The view `delta` steps from `current`, wrapping at the ends. From a
    /// page that is not in the list, forward starts at the top and back at
    /// the bottom.
    pub(crate) fn step(current: Option<MainView>, delta: isize) -> MainView {
        let len = Self::ORDER.len() as isize;
        let at = current.and_then(|view| Self::ORDER.iter().position(|v| *v == view));
        let next = match at {
            Some(at) => (at as isize + delta).rem_euclid(len),
            None if delta >= 0 => 0,
            None => len - 1,
        };
        Self::ORDER[next as usize]
    }
}

impl WindowView {
    /// Show `section` full-width. A no-op if it is already showing.
    pub(crate) fn show_harness_view(&mut self, section: HarnessSection, cx: &mut Context<Self>) {
        if okena_workspace::harness_state::active_harness(self.window_id, cx) == Some(section) {
            return;
        }
        if !self.harness_panes.iter().any(|(s, _)| *s == section) {
            let client = match self.local_daemon_action_client(cx) {
                Ok(client) => client,
                Err(error) => {
                    crate::views::panels::toast::ToastManager::error(error, cx);
                    return;
                }
            };
            let ctx = crate::views::harness::PaneContext {
                client,
                request_broker: self.request_broker.clone(),
                workspace: self.workspace.clone(),
                focus_manager: self.focus_manager.clone(),
                window_id: self.window_id,
                terminals: self.terminals.clone(),
                active_drag: self.active_drag.clone(),
                window_focus: self.focus_handle.clone(),
                remote_manager: self.remote_manager.clone(),
            };
            let pane = cx.new(|cx| HarnessPane::new(section, ctx, cx));
            self.harness_panes.push((section, pane));
        } else if section == HarnessSection::Tasks
            && let Some((_, pane)) = self.harness_panes.iter().find(|(s, _)| *s == section)
        {
            // Coming back to Tasks: take focus again, so the keyboard is in
            // the view without a click first.
            pane.update(cx, |pane, _| pane.tasks.focus_on_show = true);
        } else if section == HarnessSection::Home
            && let Some((_, pane)) = self.harness_panes.iter().find(|(s, _)| *s == section)
        {
            // Back on Home: read what changed while it was not showing.
            pane.update(cx, |pane, cx| pane.show_home(cx));
        }
        okena_workspace::harness_state::set_active_harness(self.window_id, Some(section), cx);
        cx.notify();
    }

    /// Reopen the harness view this window showed when okena last closed.
    ///
    /// A no-op until the local daemon connection is known: a pane cannot be
    /// built without its client, and trying earlier would toast an error about
    /// a view nobody just asked for.
    pub(crate) fn restore_harness_view(&mut self, cx: &mut Context<Self>) {
        let Some(section) = self.pending_harness_restore else {
            return;
        };
        if self.local_daemon_action_client(cx).is_err() {
            return;
        }
        self.pending_harness_restore = None;
        self.show_harness_view(section, cx);
    }

    /// Show one of the views the sidebar's nav lists, as its entry would.
    pub(crate) fn show_main_view(&mut self, view: MainView, cx: &mut Context<Self>) {
        match view {
            MainView::Harness(section) => self.show_harness_view(section, cx),
            MainView::Agents | MainView::Projects => {
                let agents = view == MainView::Agents;
                self.sidebar.update(cx, |sidebar, cx| sidebar.show_overview(agents, cx));
            }
        }
        cx.notify();
    }

    /// The nav view on screen. A focused project counts as the overview it
    /// was opened from, so stepping from it moves on from there; an
    /// extension's page is none of them.
    pub(crate) fn current_main_view(&self, cx: &App) -> Option<MainView> {
        if let Some(section) = okena_workspace::harness_state::active_harness(self.window_id, cx) {
            return Some(MainView::Harness(section));
        }
        if okena_workspace::harness_state::active_extension(self.window_id, cx).is_some() {
            return None;
        }
        let agents = self
            .workspace
            .read(cx)
            .data()
            .window(self.window_id)
            .is_some_and(|w| w.agents_overview);
        Some(if agents { MainView::Agents } else { MainView::Projects })
    }

    /// Step to the next (`delta` 1) or previous (-1) view in the nav's order.
    pub(crate) fn step_main_view(&mut self, delta: isize, cx: &mut Context<Self>) {
        let next = MainView::step(self.current_main_view(cx), delta);
        self.show_main_view(next, cx);
    }

    /// The pane filling the main area, if a harness view is showing.
    pub(crate) fn active_harness_pane(&self, cx: &App) -> Option<Entity<HarnessPane>> {
        let section = okena_workspace::harness_state::active_harness(self.window_id, cx)?;
        self.harness_panes
            .iter()
            .find(|(s, _)| *s == section)
            .map(|(_, pane)| pane.clone())
    }
}

#[cfg(test)]
mod tests {
    // Not `use super::*`: the gpui glob would shadow `#[test]` with
    // `gpui::test`, which expands into itself forever.
    use crate::workspace::state::{WindowId, WorkspaceData};
    use okena_core::harness::HarnessSection;

    #[test]
    fn stepping_views_follows_the_nav_and_wraps() {
        use super::MainView;
        // Every harness section is a stop, so a new one cannot be unreachable.
        for section in HarnessSection::all() {
            assert!(MainView::ORDER.contains(&MainView::Harness(section)), "{section:?}");
        }
        let home = MainView::Harness(HarnessSection::Home);
        let library = MainView::Harness(HarnessSection::Library);
        let fleet = MainView::Harness(HarnessSection::Fleet);
        assert_eq!(MainView::step(Some(home), 1), fleet);
        assert_eq!(MainView::step(Some(fleet), 1), MainView::Agents);
        assert_eq!(MainView::step(Some(MainView::Agents), 1), MainView::Projects);
        assert_eq!(MainView::step(Some(library), 1), home);
        assert_eq!(MainView::step(Some(home), -1), library);
        // From an extension's page: in at either end.
        assert_eq!(MainView::step(None, 1), home);
        assert_eq!(MainView::step(None, -1), library);
    }

    #[test]
    fn every_nav_shortcut_names_an_action_the_app_registers() {
        for name in okena_views_sidebar::sidebar::nav_shortcut_actions() {
            let bare = name.strip_prefix("okena::").expect("in the okena namespace");
            assert!(
                crate::keybindings::action_for_name(bare).is_some(),
                "{name} is not an action the app registers"
            );
        }
    }

    #[test]
    fn every_section_reaches_the_nav_the_views_and_the_saved_layout() {
        // The nav, the pane's views and the window layout each read
        // `HarnessSection::all()` on their own. The pane's render is an
        // exhaustive match, so a new section cannot compile without a view;
        // this covers the two that would drift at runtime instead.
        let nav = okena_views_sidebar::sidebar::harness_nav_entries();
        assert_eq!(
            nav.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
            HarnessSection::all().to_vec(),
            "the nav lists every section, in order"
        );
        let mut ids: Vec<_> = nav.iter().map(|(_, id)| id.clone()).collect();
        ids.dedup();
        assert_eq!(ids.len(), nav.len(), "nav entry ids are distinct");

        for section in HarnessSection::all() {
            // Selected in a window, saved, and read back after a restart.
            let mut data = WorkspaceData::empty();
            data.set_harness_section(WindowId::Main, Some(section));
            let saved = serde_json::to_string(&data.main_window).expect("save layout");
            let restored: crate::workspace::state::WindowState =
                serde_json::from_str(&saved).expect("load layout");
            assert_eq!(restored.harness_section, Some(section), "{section:?}");
        }
    }
}
