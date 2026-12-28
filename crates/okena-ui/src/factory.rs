//! The pieces the software factory's pages are drawn with: cards and insets,
//! the agent tree's nodes, wires and rows, the segmented bar and the stage
//! dots. The look is described in
//! `docs/sprints/sprint-2026-12-25-software-factory.md` (The look).
//!
//! Three surfaces only: the page, a [`card`] on it, an [`inset`] in a card.
//! Colour means state and nothing else: see [`Tone`].

use crate::color_utils::tint_color;
use crate::theme::{ThemeColors, with_alpha};
use crate::tokens::ui_text;
use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use std::time::Duration;

/// What a colour says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    /// Waits on the person.
    NeedsYou,
    /// An agent is on it.
    Running,
    Done,
    /// It went wrong.
    Failed,
    /// Nothing to say.
    #[default]
    Quiet,
}

impl Tone {
    pub fn color(self, t: &ThemeColors) -> u32 {
        match self {
            Tone::NeedsYou => t.warning,
            // The terminal's blue is too close to a dark card to read as text.
            Tone::Running => tint_color(t.term_blue, t.text_primary, 0.35),
            Tone::Done => t.success,
            Tone::Failed => t.error,
            Tone::Quiet => t.text_muted,
        }
    }
}

/// The page behind the cards: the theme's own background.
pub fn page_bg(t: &ThemeColors) -> u32 {
    t.bg_primary
}

/// A card's surface: the page, lifted towards the text colour.
pub fn card_bg(t: &ThemeColors) -> u32 {
    tint_color(t.bg_primary, t.text_primary, 0.10)
}

/// An inset's surface: between the page and the card.
pub fn inset_bg(t: &ThemeColors) -> u32 {
    tint_color(t.bg_primary, t.text_primary, 0.05)
}

/// An icon tile's and a quiet button's surface, on a card or an inset.
pub fn tile_bg(t: &ThemeColors) -> u32 {
    tint_color(t.bg_primary, t.text_primary, 0.17)
}

pub fn card(t: &ThemeColors) -> Div {
    v_flex()
        .min_w_0()
        .p(px(20.0))
        .gap(px(16.0))
        .rounded(px(20.0))
        .bg(rgb(card_bg(t)))
        .border_1()
        .border_color(with_alpha(t.text_primary, 0.08))
}

/// A surface inside a card. Never put a card or another inset in it.
pub fn inset(t: &ThemeColors) -> Div {
    v_flex()
        .min_w_0()
        .p(px(14.0))
        .gap(px(12.0))
        .rounded(px(16.0))
        .bg(rgb(inset_bg(t)))
}

/// A square with an icon (`icons/bot.svg`) in it; `size` is 36 for a head,
/// 22 for a row.
pub fn icon_tile(icon: &'static str, color: u32, size: f32, t: &ThemeColors) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(if size > 30.0 { 10.0 } else { 7.0 }))
        .bg(rgb(tile_bg(t)))
        .flex()
        .items_center()
        .justify_center()
        .child(
            svg()
                .path(icon)
                .size(px((size * 0.5).max(12.0)))
                .text_color(rgb(color)),
        )
}

/// A title over a line of detail, both cut short to the width there is.
pub fn title_block(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    size: f32,
    t: &ThemeColors,
    cx: &App,
) -> Div {
    let detail: SharedString = detail.into();
    v_flex()
        .min_w_0()
        .flex_1()
        .child(
            div()
                .truncate()
                .text_size(ui_text(size, cx))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(t.text_primary))
                .child(title.into()),
        )
        .children(
            Some(detail)
                .filter(|d: &SharedString| !d.is_empty())
                .map(|d| {
                    div()
                        .truncate()
                        .text_size(ui_text(12.0, cx))
                        .text_color(rgb(t.text_muted))
                        .child(d)
                }),
        )
}

/// A small state pill: a dot and a word.
pub fn state_pill(text: impl Into<SharedString>, tone: Tone, t: &ThemeColors, cx: &App) -> Div {
    let color = tone.color(t);
    h_flex()
        .flex_none()
        .gap(px(6.0))
        .h(px(22.0))
        .px(px(9.0))
        .rounded(px(11.0))
        .bg(with_alpha(color, 0.15))
        .text_size(ui_text(11.5, cx))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(color))
        .child(
            div()
                .flex_none()
                .size(px(5.0))
                .rounded_full()
                .bg(rgb(color)),
        )
        .child(text.into())
}

/// A round-ended button. `primary` is the one thing that waits on the
/// person; use it once per item. Chain `.on_click`.
pub fn pill_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
    t: &ThemeColors,
    cx: &App,
) -> Stateful<Div> {
    let (bg, fg) = if primary {
        (t.text_primary, t.bg_primary)
    } else {
        (tile_bg(t), t.text_primary)
    };
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .h(px(30.0))
        .px(px(14.0))
        .flex()
        .items_center()
        .rounded(px(15.0))
        .bg(rgb(bg))
        .hover(|s| s.opacity(0.88))
        .text_size(ui_text(12.5, cx))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(fg))
        .child(label.into())
}

/// The page's one big number: `13 of 20` with a short label before it.
pub fn big_number(
    label: impl Into<SharedString>,
    n: usize,
    of: Option<usize>,
    t: &ThemeColors,
    cx: &App,
) -> Div {
    h_flex()
        .flex_none()
        .gap(px(12.0))
        .child(
            div()
                .max_w(px(90.0))
                .text_right()
                .text_size(ui_text(12.0, cx))
                .text_color(rgb(t.text_muted))
                .child(label.into()),
        )
        .child(
            h_flex()
                .gap(px(8.0))
                .text_size(ui_text(34.0, cx))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(t.text_primary))
                .child(n.to_string())
                .when_some(of, |d, of| {
                    d.child(
                        div()
                            .text_color(rgb(t.text_muted))
                            .child(format!("of {of}")),
                    )
                }),
        )
}

/// One part of a [`segment_bar`].
pub struct Segment {
    pub label: SharedString,
    pub count: usize,
    pub color: u32,
}

/// The whole as one bar, with a legend under it. Empty parts are left out.
pub fn segment_bar(segments: Vec<Segment>, t: &ThemeColors, cx: &App) -> Div {
    let segments: Vec<Segment> = segments.into_iter().filter(|s| s.count > 0).collect();
    let mut bar = h_flex().w_full().gap(px(3.0));
    let mut legend = h_flex().flex_wrap().gap_x(px(18.0)).gap_y(px(6.0));
    for s in segments {
        let mut piece = div().h(px(5.0)).rounded(px(3.0)).bg(rgb(s.color));
        piece.style().flex_grow = Some(s.count as f32);
        piece.style().flex_basis = Some(px(0.0).into());
        bar = bar.child(piece);
        legend = legend.child(
            h_flex()
                .gap(px(7.0))
                .text_size(ui_text(12.0, cx))
                .text_color(rgb(t.text_muted))
                .child(div().size(px(7.0)).rounded_full().bg(rgb(s.color)))
                .child(s.label)
                .child(
                    div()
                        .text_color(rgb(t.text_primary))
                        .child(s.count.to_string()),
                ),
        );
    }
    v_flex().w_full().gap(px(12.0)).child(bar).child(legend)
}

/// A spec's stage as four dots and its name; `index` is 0 to 3.
pub fn stage_dots(index: usize, label: impl Into<SharedString>, t: &ThemeColors, cx: &App) -> Div {
    let mut row = h_flex().flex_none().gap(px(5.0));
    for i in 0..4 {
        let dot = div().size(px(7.0)).rounded_full();
        row = row.child(if i <= index {
            dot.bg(rgb(t.text_primary))
        } else {
            dot.border_1().border_color(rgb(t.text_muted))
        });
    }
    row.child(
        div()
            .ml(px(4.0))
            .text_size(ui_text(12.0, cx))
            .text_color(rgb(t.text_primary))
            .child(label.into()),
    )
}

/// An agent at the top of a tree (the spec owner, the builder): `right` is
/// its state pill.
pub fn tree_node(
    icon: &'static str,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    tone: Tone,
    right: impl IntoElement,
    t: &ThemeColors,
    cx: &App,
) -> Div {
    h_flex()
        .flex_none()
        .gap(px(12.0))
        .py(px(10.0))
        .pl(px(10.0))
        .pr(px(14.0))
        .rounded(px(16.0))
        .bg(rgb(tint_color(t.bg_primary, t.text_primary, 0.15)))
        .border_1()
        .border_color(with_alpha(t.text_primary, 0.07))
        .child(icon_tile(icon, tone.color(t), 36.0, t))
        .child(title_block(title, detail, 14.0, t, cx))
        .child(div().ml(px(14.0)).child(right))
}

/// A row hanging off the head above it by a line. `last` ends the line.
/// Put rows in a `v_flex` straight under a head with a 36 px tile.
#[allow(clippy::too_many_arguments)]
pub fn branch_row(
    icon: &'static str,
    label: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    right: impl Into<SharedString>,
    tone: Tone,
    last: bool,
    t: &ThemeColors,
    cx: &App,
) -> Div {
    let detail = div().min_w_0().flex_1().truncate().child(detail.into());
    row_on_branch(icon, label, Some(detail), false, right, tone, last, t, cx)
}

/// A [`branch_row`] for a ticket: its `key` goes under the title where both do
/// not fit beside each other.
#[allow(clippy::too_many_arguments)]
pub fn ticket_row(
    icon: &'static str,
    title: impl Into<SharedString>,
    key: impl Into<SharedString>,
    right: impl Into<SharedString>,
    tone: Tone,
    last: bool,
    t: &ThemeColors,
    cx: &App,
) -> Div {
    let key: SharedString = key.into();
    let key = (!key.is_empty()).then(|| div().flex_none().child(key));
    row_on_branch(icon, title, key, true, right, tone, last, t, cx)
}

#[allow(clippy::too_many_arguments)]
fn row_on_branch(
    icon: &'static str,
    label: impl Into<SharedString>,
    detail: Option<Div>,
    wrap: bool,
    right: impl Into<SharedString>,
    tone: Tone,
    last: bool,
    t: &ThemeColors,
    cx: &App,
) -> Div {
    let line = with_alpha(t.text_primary, 0.22);
    h_flex()
        .relative()
        .w_full()
        .min_w_0()
        .min_h(px(30.0))
        .pl(px(32.0))
        .gap(px(9.0))
        .text_size(ui_text(12.5, cx))
        .child(
            div()
                .absolute()
                .left(px(17.0))
                .top_0()
                .w(px(10.0))
                // Down to the middle of the icon, however high the row is.
                .h(relative(0.5))
                .border_l_1()
                .border_b_1()
                .rounded_bl(px(6.0))
                .border_color(line),
        )
        .when(!last, |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(17.0))
                    .top_0()
                    .bottom_0()
                    .border_l_1()
                    .border_color(line),
            )
        })
        .child(icon_tile(icon, t.text_primary, 22.0, t))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .when(wrap, |d| d.flex_wrap())
                .gap_x(px(5.0))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(t.text_primary))
                        .child(label.into()),
                )
                .children(detail.map(|d| d.text_color(rgb(t.text_muted)))),
        )
        .child(
            div()
                .flex_none()
                .text_color(rgb(tone.color(t)))
                .child(right.into()),
        )
}

/// The wires from the node above, at the middle, down to `tones.len()` equal
/// columns with `gap` between them. A branch is coloured only when it needs
/// the person. While `running`, a glint moves along the bar; pass `false`
/// when nothing works or the person asked for less motion.
pub fn wires(
    id: impl Into<ElementId>,
    tones: &[Tone],
    gap: f32,
    running: bool,
    t: &ThemeColors,
) -> AnyElement {
    const H: f32 = 36.0;
    const BAR: f32 = 14.0;
    let n = tones.len();
    let line = with_alpha(t.text_primary, 0.30);
    let stem = div()
        .absolute()
        .left(relative(0.5))
        .top_0()
        .h(px(if n > 1 { BAR } else { H }))
        .border_l_1()
        .border_color(line);
    let mut row = h_flex().w_full().h_full().gap(px(gap));
    for (i, tone) in tones.iter().enumerate() {
        let color = match tone {
            Tone::NeedsYou | Tone::Failed => rgb(tone.color(t)).into(),
            _ => line,
        };
        let mut col = div().relative().flex_1().h_full().min_w_0();
        if n > 1 {
            // The bar, over this column and half of each gap beside it.
            let bar = div()
                .absolute()
                .top(px(BAR))
                .border_t_1()
                .border_color(line);
            let bar = if i == 0 {
                bar.left(relative(0.5)).right(px(-gap / 2.0))
            } else if i == n - 1 {
                bar.left(px(-gap / 2.0)).right(relative(0.5))
            } else {
                bar.left(px(-gap / 2.0)).right(px(-gap / 2.0))
            };
            col = col.child(bar).child(
                div()
                    .absolute()
                    .left(relative(0.5))
                    .top(px(BAR))
                    .bottom_0()
                    .border_l_1()
                    .border_color(color),
            );
        }
        row = row.child(col);
    }
    let wires = div().relative().w_full().h(px(H)).child(stem).child(row);
    if !running || n < 2 {
        return wires.into_any_element();
    }
    wires
        .child(
            div()
                .absolute()
                .left_0()
                .top(px(BAR - 1.0))
                .w_full()
                .h(px(2.0))
                .child(GlintSlot {
                    id: id.into(),
                    columns: n,
                    color: t.text_primary,
                }),
        )
        .into_any_element()
}

/// Where the glint is at `d` of its way, from 0 to 1 along the wires, and how
/// strong: out to the left for the first half, to the right for the second,
/// gone at both ends.
fn glint_at(d: f32, columns: usize) -> (f32, f32) {
    let (p, side) = if d < 0.5 {
        (d * 2.0, -1.0)
    } else {
        (d * 2.0 - 1.0, 1.0)
    };
    let reach = (0.5 - 0.5 / columns as f32) * p;
    (
        0.5 + side * reach,
        (p * std::f32::consts::PI).sin().max(0.0),
    )
}

/// The light that moves along the wires. A view of its own, so a frame of it
/// draws only itself again and not the page it is on; for that it must never
/// change its layout either, so it moves in what it paints.
struct Glint {
    columns: usize,
    color: u32,
}

impl Render for Glint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        const W: f32 = 48.0;
        let (columns, color) = (self.columns, self.color);
        div().size_full().with_animation(
            "glint",
            Animation::new(Duration::from_millis(3600)).repeat(),
            move |el, d| {
                let (x, strength) = glint_at(d, columns);
                el.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let at =
                                bounds.origin + point(bounds.size.width * x - px(W / 2.0), px(0.0));
                            window.paint_quad(
                                fill(
                                    Bounds::new(at, size(px(W), bounds.size.height)),
                                    with_alpha(color, 0.8 * strength),
                                )
                                .corner_radii(px(1.0)),
                            );
                        },
                    )
                    .size_full(),
                )
            },
        )
    }
}

/// Keeps one [`Glint`] from frame to frame under `id`.
#[derive(IntoElement)]
struct GlintSlot {
    id: ElementId,
    columns: usize,
    color: u32,
}

impl RenderOnce for GlintSlot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (columns, color) = (self.columns, self.color);
        // Another look is another glint. The state holds the view and is not
        // it: a view is told when its own keyed state changes, which would
        // draw the whole page on every frame after all.
        let key = ElementId::from((self.id, SharedString::from(format!("{columns}-{color:x}"))));
        window
            .use_keyed_state(key, cx, |_, cx| cx.new(|_| Glint { columns, color }))
            .read(cx)
            .clone()
    }
}

/// What a [`check_row`]'s mark says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Open,
    Running,
    NeedsYou,
    Done,
}

/// A line of a list: a mark, what it is, a detail, and `right` when given.
/// `first` leaves out the rule above it.
pub fn check_row(
    mark: Mark,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    right: Option<AnyElement>,
    first: bool,
    t: &ThemeColors,
    cx: &App,
) -> Div {
    let ring = div().flex_none().size(px(18.0)).rounded_full();
    let mark = match mark {
        Mark::Open => ring.border_1().border_color(rgb(t.text_muted)),
        Mark::Running => ring.border_2().border_color(rgb(Tone::Running.color(t))),
        Mark::NeedsYou => ring.border(px(5.0)).border_color(rgb(t.warning)),
        Mark::Done => ring
            .bg(rgb(t.success))
            .flex()
            .items_center()
            .justify_center()
            .child(
                svg()
                    .path("icons/check.svg")
                    .size(px(11.0))
                    .text_color(rgb(t.bg_primary)),
            ),
    };
    h_flex()
        .w_full()
        .min_w_0()
        .gap(px(12.0))
        .py(px(10.0))
        .when(!first, |d| {
            d.border_t_1()
                .border_color(with_alpha(t.text_primary, 0.10))
        })
        .child(mark)
        .child(title_block(title, detail, 13.5, t, cx))
        .children(right)
}

#[cfg(test)]
mod tests {
    use super::{Tone, glint_at, wires};
    use crate::theme::ThemeColors;
    use gpui::{
        Context, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext, Window, div,
        px,
    };
    use std::cell::Cell;
    use std::rc::Rc;

    struct Page {
        drawn: Rc<Cell<usize>>,
        running: bool,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.drawn.set(self.drawn.get() + 1);
            let t: ThemeColors = okena_core::theme::DARK_THEME;
            div().size_full().child(div().h(px(20.0))).child(wires(
                "w",
                &[Tone::Quiet; 3],
                12.0,
                self.running,
                &t,
            ))
        }
    }

    #[gpui::test]
    fn a_moving_glint_does_not_draw_its_page_again(cx: &mut TestAppContext) {
        let drawn = Rc::new(Cell::new(0));
        let count = drawn.clone();
        let (page, cx) = cx.add_window_view(|_, _| Page {
            drawn: count,
            running: true,
        });
        cx.run_until_parked();
        let before = drawn.get();
        for _ in 0..20 {
            let asked = cx.update(|window, cx| window.simulate_next_frame(cx));
            assert!(asked > 0, "the glint asks for the next frame");
            cx.run_until_parked();
        }
        assert_eq!(drawn.get(), before, "only the glint was drawn again");

        page.update(cx, |p, cx| {
            p.running = false;
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        let asked = cx.update(|window, cx| window.simulate_next_frame(cx));
        assert_eq!(asked, 0, "nothing moves once nothing works");
    }

    #[test]
    fn the_glint_goes_from_the_middle_to_each_end() {
        assert_eq!(glint_at(0.0, 4), (0.5, 0.0));
        assert_eq!(glint_at(0.25, 4), (0.3125, 1.0));
        assert_eq!(glint_at(0.75, 4), (0.6875, 1.0));
        assert!(glint_at(0.499, 4).1 < 0.01, "gone at the end of the bar");
    }
}
