//! Shared active-harness-view state.
//!
//! The sidebar renders the HARNESS nav and the window renders the view, but
//! they live in different crates and hold no handle to each other. Both can see
//! `okena-workspace`, so the selection lives here as an [`Entity`] behind a
//! global — the same shape as the project-hover state — so the sidebar can
//! `cx.observe` it and re-highlight when the window changes views.

use gpui::*;
use okena_core::harness::HarnessSection;
use okena_state::WindowId;
use std::collections::HashMap;

/// The Extensions page, kept where an extension's key goes: it shows in the
/// main area the way an extension's view does, and excludes the other views
/// the same way. No extension can have this key — theirs are
/// `connection/extension`, and this has no `/`.
pub const EXTENSIONS_PAGE: &str = "extensions";

/// Which harness view is showing, per window.
///
/// Keyed by window because each window shows its own view: switching to Agents
/// in one window must not yank another window off its terminals.
pub struct HarnessState {
    active: HashMap<WindowId, HarnessSection>,
    /// An extension's view showing instead, by
    /// [`extension_key`](crate::extensions_state::extension_key). A window
    /// shows at most one of the two.
    extension: HashMap<WindowId, String>,
    /// Where a window came from when a harness view sent it to a session or
    /// a studio: the view to go back to.
    return_to: HashMap<WindowId, ReturnTo>,
}

/// A harness view that sent the window somewhere, and to which session (empty
/// for a studio that is about no session).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReturnTo {
    pub section: HarnessSection,
    pub project_id: String,
}

impl HarnessState {
    pub fn new() -> Self {
        Self {
            active: HashMap::new(),
            extension: HashMap::new(),
            return_to: HashMap::new(),
        }
    }

    /// The view `window` was sent from, while it has not gone back.
    pub fn return_to(&self, window: WindowId) -> Option<&ReturnTo> {
        self.return_to.get(&window)
    }

    /// Remember (or forget, with `None`) the view `window` was sent from.
    pub fn set_return_to(
        &mut self,
        window: WindowId,
        to: Option<ReturnTo>,
        cx: &mut Context<Self>,
    ) {
        let changed = match to {
            Some(to) => self.return_to.insert(window, to.clone()).as_ref() != Some(&to),
            None => self.return_to.remove(&window).is_some(),
        };
        if changed {
            cx.notify();
        }
    }

    pub fn active_extension(&self, window: WindowId) -> Option<&str> {
        self.extension.get(&window).map(String::as_str)
    }

    /// Show an extension's view in `window`, leaving any harness view.
    pub fn set_extension(&mut self, window: WindowId, key: Option<String>, cx: &mut Context<Self>) {
        if self.extension.get(&window) == key.as_ref() && (key.is_none() || self.active(window).is_none()) {
            return;
        }
        self.active.remove(&window);
        match key {
            Some(key) => {
                self.extension.insert(window, key);
            }
            None => {
                self.extension.remove(&window);
            }
        }
        cx.notify();
    }

    pub fn active(&self, window: WindowId) -> Option<HarnessSection> {
        self.active.get(&window).copied()
    }

    /// Whether setting `section` would actually change anything. Split out so
    /// the no-churn rule is testable without a GPUI context.
    pub fn is_change(&self, window: WindowId, section: Option<HarnessSection>) -> bool {
        self.active(window) != section || self.extension.contains_key(&window)
    }

    /// Replace the active view for `window`, notifying observers only on a real
    /// change so re-selecting the same entry doesn't churn every observer.
    pub fn set(
        &mut self,
        window: WindowId,
        section: Option<HarnessSection>,
        cx: &mut Context<Self>,
    ) {
        if !self.is_change(window, section) {
            return;
        }
        // A harness view, or none, replaces an extension's view.
        self.extension.remove(&window);
        match section {
            Some(s) => {
                // Showing a view is going back, or going somewhere new:
                // either way there is no longer a way back to offer.
                self.return_to.remove(&window);
                self.active.insert(window, s);
            }
            None => {
                self.active.remove(&window);
            }
        }
        cx.notify();
    }
}

impl Default for HarnessState {
    fn default() -> Self {
        Self::new()
    }
}

/// Global handle to the shared [`HarnessState`].
pub struct GlobalHarnessState(pub Entity<HarnessState>);

impl Global for GlobalHarnessState {}

/// The active harness view for `window`, or `None` when the terminal workspace
/// is showing.
pub fn active_harness(window: WindowId, cx: &App) -> Option<HarnessSection> {
    cx.try_global::<GlobalHarnessState>()
        .and_then(|g| g.0.read(cx).active(window))
}

/// Handle to the shared state, when it has been registered.
pub fn harness_state_entity(cx: &App) -> Option<Entity<HarnessState>> {
    cx.try_global::<GlobalHarnessState>().map(|g| g.0.clone())
}

/// The extension view showing in `window`, by key.
pub fn active_extension(window: WindowId, cx: &App) -> Option<String> {
    cx.try_global::<GlobalHarnessState>()
        .and_then(|g| g.0.read(cx).active_extension(window).map(str::to_string))
}

/// Show an extension's view in `window` (or leave it with `None`).
pub fn set_active_extension(window: WindowId, key: Option<String>, cx: &mut App) {
    let Some(entity) = harness_state_entity(cx) else {
        return;
    };
    entity.update(cx, |state, cx| state.set_extension(window, key, cx));
}

/// The view `window` was sent from by a harness view, while it has not gone
/// back.
pub fn return_to(window: WindowId, cx: &App) -> Option<ReturnTo> {
    cx.try_global::<GlobalHarnessState>()
        .and_then(|g| g.0.read(cx).return_to(window).cloned())
}

/// Remember the view `window` is being sent from, or forget it with `None`.
pub fn set_return_to(window: WindowId, to: Option<ReturnTo>, cx: &mut App) {
    let Some(entity) = harness_state_entity(cx) else {
        return;
    };
    entity.update(cx, |state, cx| state.set_return_to(window, to, cx));
}

/// Publish the active harness view. A no-op when the global has not been
/// registered (headless contexts).
pub fn set_active_harness(window: WindowId, section: Option<HarnessSection>, cx: &mut App) {
    let Some(entity) = harness_state_entity(cx) else {
        return;
    };
    entity.update(cx, |state, cx| state.set(window, section, cx));
}

#[cfg(test)]
mod tests {
    // Deliberately NOT `use super::*`: that re-exports the `gpui::*` glob from
    // this module, which brings gpui's own `test` attribute macro into scope.
    // A bare `#[test]` would then resolve to `gpui::test`, which expands to
    // `#[test]` again — infinite macro recursion, reported as "recursion limit
    // reached". Import only what the tests need.
    use super::HarnessState;
    use okena_core::harness::HarnessSection;
    use okena_state::WindowId;

    fn with(section: HarnessSection) -> HarnessState {
        let mut state = HarnessState::new();
        state.active.insert(WindowId::Main, section);
        state
    }

    #[test]
    fn reselecting_the_same_view_is_not_a_change() {
        // Clicking the active nav entry again must be a no-op, not a toggle —
        // this is the rule that keeps the view from disappearing under the user.
        let state = with(HarnessSection::Tasks);
        assert!(!state.is_change(WindowId::Main, Some(HarnessSection::Tasks)));
    }

    #[test]
    fn switching_views_is_a_change() {
        let state = with(HarnessSection::Tasks);
        assert!(state.is_change(WindowId::Main, Some(HarnessSection::Library)));
    }

    #[test]
    fn clearing_from_active_is_a_change() {
        let state = with(HarnessSection::Library);
        assert!(state.is_change(WindowId::Main, None));
        assert!(!HarnessState::new().is_change(WindowId::Main, None));
    }

    #[test]
    fn leaving_an_extension_view_is_a_change() {
        // Opening the terminals (section `None`) while an extension's view
        // shows must clear it, even though no harness section was active.
        let mut state = HarnessState::new();
        state.extension.insert(WindowId::Main, "local/x".into());
        assert!(state.is_change(WindowId::Main, None));
    }

    #[test]
    fn windows_are_independent() {
        // A view selected in one window must not appear active in another.
        let state = with(HarnessSection::Tasks);
        let other = WindowId::Extra(uuid::Uuid::nil());
        assert_eq!(state.active(WindowId::Main), Some(HarnessSection::Tasks));
        assert_eq!(state.active(other), None);
    }
}
