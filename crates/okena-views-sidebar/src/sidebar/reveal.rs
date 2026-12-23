//! Scrolling the sidebar to the agent that was just opened.
//!
//! Opening an agent moves its card to the top of the Agents list, and it may
//! be opened from elsewhere (a shortcut, a view, a toast), so its card can be
//! out of sight. When the selection changes the list scrolls to it once, by
//! as little as shows it; after that it stays where the user scrolls it.
//!
//! The cards sit deep inside the scroll area's children, so the scroll
//! handle's `scroll_to_item` cannot find them: the selected one measures
//! itself as it is laid out.

use gpui::*;

use super::Sidebar;

/// Room left above a card scrolled down to, for the heading over it.
const ABOVE: Pixels = px(36.0);
const BELOW: Pixels = px(8.0);

/// The scroll offset that shows `card` in `view`, both as laid out at
/// `offset` (0 at the top, negative below); `None` when it already shows.
fn offset_showing(offset: Pixels, card: Bounds<Pixels>, view: Bounds<Pixels>) -> Option<Pixels> {
    let to_top = (offset + view.top() + ABOVE - card.top()).min(px(0.0));
    let next = if card.top() < view.top() {
        to_top
    } else if card.bottom() > view.bottom() {
        // Its top wins when it is taller than the view.
        (offset + view.bottom() - BELOW - card.bottom()).max(to_top)
    } else {
        return None;
    };
    (next != offset).then_some(next)
}

impl Sidebar {
    /// Note a change of selection, to scroll to its card when it is laid out.
    pub(super) fn track_selection(&mut self, cx: &App) {
        let selected = self.focus_manager.read(cx).focused_project_id().cloned();
        if selected != self.last_selected {
            self.reveal = selected.clone();
            self.last_selected = selected;
        }
    }

    /// Put in the selected agent's card: scrolls to it if it was just
    /// selected and does not show.
    pub(super) fn reveal_probe(&self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let sidebar = cx.entity().downgrade();
        let id = id.to_string();
        canvas(
            move |card, window, cx| {
                // After this frame: the view's own bounds are known then, and
                // a scroll now would miss what is already laid out.
                window.defer(cx, move |_window, cx| {
                    let _ = sidebar.update(cx, |this, cx| {
                        if this.reveal.as_deref() != Some(id.as_str()) {
                            return;
                        }
                        this.reveal = None;
                        let mut offset = this.scroll_handle.offset();
                        if let Some(y) =
                            offset_showing(offset.y, card, this.scroll_handle.bounds())
                        {
                            offset.y = y;
                            this.scroll_handle.set_offset(offset);
                            cx.notify();
                        }
                    });
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::offset_showing;
    use gpui::{Bounds, Pixels, point, px, size};

    fn span(top: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(0.0), px(top)), size(px(200.0), px(height)))
    }

    #[test]
    fn it_scrolls_only_to_what_does_not_show() {
        let view = span(100.0, 400.0);
        let at = |offset: f32, card| offset_showing(px(offset), card, view);
        assert_eq!(at(-50.0, span(200.0, 40.0)), None);
        // Above: down to it, with room for its heading, never past the top.
        assert_eq!(at(-600.0, span(-100.0, 40.0)), Some(px(-364.0)));
        assert_eq!(at(-300.0, span(-190.0, 40.0)), Some(px(0.0)));
        // Below: up until its end shows.
        assert_eq!(at(0.0, span(600.0, 40.0)), Some(px(-148.0)));
        // Taller than the view: from its top.
        assert_eq!(at(0.0, span(300.0, 900.0)), Some(px(-164.0)));
    }
}
