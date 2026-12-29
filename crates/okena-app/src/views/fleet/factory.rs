//! Drawing the factory: what needs you, a card per line with its specs, and a
//! line's own page. The agents on no spec are drawn by `threads`. The model is
//! `okena_core::factory_floor`, the pieces `okena_ui::factory`.

use super::lines::LineForm;
use super::{FleetView, Page};
use crate::theme::theme;
use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::factory_floor::{
    Floor, FloorLine, Loose, Mood, NeedAction, NeedCard, Placement, Role, RoleKind, Spec,
    Suggestion, ThreadsOf,
};
use okena_core::lines::{Line, LineEdit, PlacedBy};
use okena_core::spec_board::Stage;
use okena_core::theme::ThemeColors;
use okena_ui::color_utils::tint_color;
use okena_ui::factory::{
    Segment, Tone, big_number, branch_row, card, card_bg, icon_tile, inset, page_bg, pill_button,
    segment_bar, stage_dots, state_pill, title_block,
};
use okena_ui::simple_input::SimpleInput;
use okena_ui::theme::with_alpha;
use okena_ui::tokens::ui_text;

const GAP: f32 = 14.0;
/// The page's own margin.
const PAD: f32 = 24.0;

/// As many columns of at least `min` as fit in `width`, at most `max`.
fn columns(width: f32, min: f32, max: usize) -> u16 {
    (((width + GAP) / (min + GAP)).floor() as usize).clamp(1, max.max(1)) as u16
}

fn grid(columns: u16) -> Div {
    div().w_full().grid().grid_cols(columns).gap(px(GAP))
}

pub(super) fn tone(mood: Mood) -> Tone {
    match mood {
        Mood::NeedsYou => Tone::NeedsYou,
        Mood::Failed => Tone::Failed,
        Mood::Running => Tone::Running,
        Mood::Quiet => Tone::Quiet,
        Mood::Done => Tone::Done,
    }
}

/// Whether what `s` asks of you is to answer a revision.
fn reviews(s: &Spec) -> bool {
    let need = s.need.as_ref();
    need.is_some_and(|n| matches!(n.action, NeedAction::Revision(_)))
}

fn role_icon(kind: RoleKind) -> &'static str {
    match kind {
        RoleKind::Owner | RoleKind::Shaper => "icons/edit.svg",
        RoleKind::Builder => "icons/bot.svg",
        RoleKind::Parts => "icons/git-pull-request.svg",
        RoleKind::Qa => "icons/check.svg",
        RoleKind::Revision => "icons/history.svg",
    }
}

fn stage_index(stage: Stage) -> usize {
    Stage::ALL.iter().position(|s| *s == stage).unwrap_or(0)
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn specs_of(line: &FloorLine) -> String {
    match (line.specs.len(), line.loose.len()) {
        (0, 0) => "Nothing on it yet".to_string(),
        (0, n) => format!("{n} without a spec"),
        (n, 0) => count(n, "spec", "specs"),
        (n, loose) => format!("{}, {loose} without one", count(n, "spec", "specs")),
    }
}

/// The most pieces of work without a spec a line's card shows.
const LOOSE_SHOWN: usize = 4;

/// The loose work of `line` its card shows, what asks you first and what has
/// nobody on it last, and how many more there are.
fn loose_shown(line: &FloorLine) -> (Vec<&Loose>, usize) {
    let mut all: Vec<&Loose> = line.loose.iter().collect();
    all.sort_by_key(|l| (l.sessions.is_empty(), l.mood));
    let more = all.len().saturating_sub(LOOSE_SHOWN);
    all.truncate(LOOSE_SHOWN);
    (all, more)
}

/// An element id that is also what a test finds it by.
fn id(prefix: &str, of: &str) -> String {
    format!("factory-{prefix}-{of}")
}

pub(super) fn button(
    key: String,
    label: impl Into<SharedString>,
    primary: bool,
    t: &ThemeColors,
    cx: &App,
) -> Stateful<Div> {
    pill_button(SharedString::from(key.clone()), label, primary, t, cx).debug_selector(move || key)
}

/// A small heading over a list, and a line under it.
fn heading(title: &str, detail: &str, t: &ThemeColors, cx: &App) -> Div {
    h_flex().w_full().child(title_block(
        title.to_string(),
        detail.to_string(),
        16.0,
        t,
        cx,
    ))
}

pub(super) fn small(text: impl Into<SharedString>, t: &ThemeColors, cx: &App) -> Div {
    div()
        .text_size(ui_text(13.0, cx))
        .text_color(rgb(t.text_muted))
        .child(text.into())
}

impl FleetView {
    /// The factory or a line's page, scrolling.
    pub(super) fn render_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let (floor, _) = self.floor(cx);
        if let Page::Line(id) | Page::Threads(ThreadsOf::Line(id)) = &self.page
            && floor.line(id.as_deref()).is_none()
        {
            // The line was removed, here or on another desktop.
            self.page = self.home.clone();
        }
        let width = match self.size().0 {
            // Not painted yet: a common width, right on the next frame.
            w if w <= 0.0 => 1200.0,
            w => w,
        } - 2.0 * PAD;
        let (key, body) = match self.page.clone() {
            Page::Line(id) => {
                let key = format!("factory-page-{}", id.as_deref().unwrap_or("unsorted"));
                match floor.line(id.as_deref()) {
                    Some(line) => (key, self.render_line(line, &floor, width, &t, cx)),
                    None => (key, div().into_any_element()),
                }
            }
            Page::Threads(of) => (
                "factory-threads".to_string(),
                self.render_threads(&of, &floor, width, &t, cx),
            ),
            _ => (
                "factory-page".to_string(),
                self.render_floor(&floor, width, &t, cx),
            ),
        };

        let bounds = self.bounds.clone();
        let entity = cx.entity().downgrade();
        let capture = canvas(
            move |captured, _window, cx| {
                let before = std::mem::replace(&mut *bounds.borrow_mut(), captured);
                if before.size.width != captured.size.width {
                    // The columns follow the width.
                    let entity = entity.clone();
                    cx.defer(move |cx| {
                        let _ = entity.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(rgb(page_bg(&t)))
            .child(capture)
            .child(
                div()
                    .id(SharedString::from(key.clone()))
                    .debug_selector(move || key)
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        v_flex()
                            .w_full()
                            .p(px(PAD))
                            .gap(px(GAP))
                            .child(self.render_bar(&floor, &t, cx))
                            .child(body),
                    ),
            )
            .into_any_element()
    }

    /// What is shown on the left, or where you are; on the right what to add
    /// and where else to go.
    fn render_bar(&self, floor: &Floor, t: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let bar = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .justify_between()
            .gap(px(8.0))
            .text_size(ui_text(13.0, cx))
            .text_color(rgb(t.text_muted));
        let buttons = h_flex().flex_none().gap(px(8.0)).child(
            button("factory-all-agents".into(), "All agents", false, t, cx)
                .on_click(cx.listener(|this, _, _, cx| this.show(Page::Canvas, cx))),
        );
        let add =
            |label, primary, cx: &App| button("factory-new-agent".into(), label, primary, t, cx);
        let Page::Line(id) = &self.page else {
            let threads = matches!(self.page, Page::Threads(_));
            return bar
                .child(self.render_switch(floor, t, cx))
                .child(if threads {
                    buttons.child(
                        add("New agent", true, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.new_agent(cx))),
                    )
                } else {
                    buttons.children(self.render_resort(t, cx)).child(
                        button("factory-new-line".into(), "New line", false, t, cx).on_click(
                            cx.listener(|this, _, window, cx| this.open_form(None, window, cx)),
                        ),
                    )
                })
                .into_any_element();
        };
        let line = floor.line(id.as_deref());
        let title = line
            .and_then(|l| l.line.as_ref())
            .map_or_else(|| "Unsorted".to_string(), |l| l.title.clone());
        bar.child(
            h_flex()
                .min_w_0()
                .gap(px(8.0))
                .child(
                    div()
                        .id("factory-crumb")
                        .debug_selector(|| "factory-crumb".into())
                        .flex_none()
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(t.text_primary)))
                        .on_click(cx.listener(|this, _, _, cx| this.show(this.home.clone(), cx)))
                        .child("Factory"),
                )
                .child("/")
                .child(div().min_w_0().truncate().child(title)),
        )
        .child(buttons.children(line.cloned().map(|line| {
            add("New agent", false, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.new_agent_on_line(&line, cx)))
        })))
        .into_any_element()
    }

    /// Asks the curator to sort the work now; says so while it does. None
    /// with the curator off.
    fn render_resort(&self, t: &ThemeColors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let status = self.fetched.curator.as_ref().filter(|c| c.enabled)?;
        let sorting = status.sorting || self.asking;
        let label = if sorting { "Sorting…" } else { "Re-sort" };
        let b = button("factory-resort".into(), label, false, t, cx);
        Some(if sorting {
            b.opacity(0.6).cursor_default().into_any_element()
        } else {
            b.on_click(cx.listener(|this, _, _, cx| this.sort_if_changed(true, cx)))
                .into_any_element()
        })
    }

    // ─── The factory ────────────────────────────────────────────────────────

    fn render_floor(
        &self,
        floor: &Floor,
        width: f32,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (waiting, specs) = floor.waiting();
        let mut head = card(t).child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(12.0))
                .child(icon_tile("icons/network.svg", t.text_primary, 36.0, t))
                .child(title_block(
                    "Factory",
                    format!(
                        "{}, {}",
                        count(floor.lines.len(), "line", "lines"),
                        count(specs, "spec", "specs"),
                    ),
                    15.0,
                    t,
                    cx,
                ))
                .child(big_number(
                    "specs waiting\non you",
                    waiting,
                    Some(specs),
                    t,
                    cx,
                )),
        );
        if !floor.needs.is_empty() {
            let cards: Vec<AnyElement> = floor
                .needs
                .iter()
                .enumerate()
                .map(|(i, n)| self.render_need(i, n, t, cx))
                .collect();
            let fit = columns(width - 40.0, 240.0, cards.len());
            head = head.child(grid(fit).children(cards));
        }
        if specs > 0 {
            // Stages are an order, not a state: shades of grey.
            let shade = |i: usize| {
                tint_color(
                    card_bg(t),
                    t.text_primary,
                    [0.95, 0.68, 0.46, 0.28][i.min(3)],
                )
            };
            head = head.child(segment_bar(
                floor
                    .stages()
                    .into_iter()
                    .enumerate()
                    .map(|(i, (stage, n))| Segment {
                        label: stage.label().into(),
                        count: n,
                        color: shade(i),
                    })
                    .collect(),
                t,
                cx,
            ));
        }

        let mut cards: Vec<AnyElement> = Vec::new();
        // More than four lines go three across, as wide as there is room.
        let unsorted = !floor.unsorted.is_empty();
        let shown = floor.lines.len() + usize::from(unsorted);
        let fit = columns(width, 400.0, if shown > 4 { 3 } else { shown.min(2) });
        let each = (width + GAP) / fit as f32 - GAP;
        for line in floor.all().filter(|l| l.line.is_some() || unsorted) {
            cards.push(self.render_line_card(line, floor, each, t, cx));
        }
        let new_line = self.form.as_ref().filter(|f| f.id.is_none());
        let empty = floor.lines.is_empty() && new_line.is_none();
        v_flex()
            .w_full()
            .gap(px(GAP))
            .child(head)
            .children(new_line.map(|form| {
                card(t)
                    .child(heading("New line", "A product area that lasts", t, cx))
                    .child(self.render_form(form, t, cx))
            }))
            .when(empty, |d| {
                d.child(
                    card(t)
                        .child(heading(
                            "No lines yet",
                            "A line is a product area that lasts. Its rules say which work is on it.",
                            t,
                            cx,
                        ))
                        .child(h_flex().child(
                            button("factory-first-line".into(), "New line", true, t, cx).on_click(
                                cx.listener(|this, _, window, cx| this.open_form(None, window, cx)),
                            ),
                        )),
                )
            })
            .children(self.render_ideas(t, cx))
            .child(grid(fit).children(cards))
            .into_any_element()
    }

    /// The lines the curator suggests to add, each with the work it would
    /// hold, to say yes or no to.
    fn render_ideas(&self, t: &ThemeColors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ideas = self.book(cx).ideas;
        if ideas.is_empty() {
            return None;
        }
        let rows: Vec<AnyElement> = ideas
            .into_iter()
            .map(|idea| {
                let answer = |yes: bool| {
                    let id = idea.line.id.clone();
                    cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                        let edit = LineEdit::AnswerIdea {
                            id: id.clone(),
                            yes,
                        };
                        this.edit_lines(vec![edit], |_, _| {}, cx);
                    })
                };
                let (no, yes) = (answer(false), answer(true));
                let work: Vec<&str> = idea.work.iter().map(|(_, title)| title.as_str()).collect();
                let key = &idea.line.id;
                inset(t)
                    .child(h_flex().w_full().child(title_block(
                        idea.line.title.clone(),
                        idea.line.summary.clone(),
                        14.0,
                        t,
                        cx,
                    )))
                    .child(small(work.join(" · "), t, cx))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .when(self.saving, |d| d.opacity(0.6))
                            .child(button(id("idea-no", key), "No", false, t, cx).on_click(no))
                            .child(
                                button(id("idea-yes", key), "Add this line", true, t, cx)
                                    .on_click(yes),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        Some(
            card(t)
                .child(heading(
                    "Curator suggests a line",
                    "For work no line of yours covers",
                    t,
                    cx,
                ))
                .children(rows)
                .into_any_element(),
        )
    }

    /// Work without a spec: what it is, its ticket, how its agents stand.
    /// Pressed, it opens the terminal of the agent to look at first.
    fn render_loose(&self, l: &Loose, t: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let key = id("loose", &l.placed.work);
        let element = SharedString::from(key.clone());
        inset(t)
            .py(px(10.0))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(10.0))
                    .child(title_block(l.title.clone(), l.detail.clone(), 13.5, t, cx))
                    .child(state_pill(l.word.clone(), tone(l.mood), t, cx)),
            )
            .id(element)
            .debug_selector(move || key)
            .when_some(l.sessions.first().cloned(), |d, session| {
                d.cursor_pointer()
                    .hover(|s| s.opacity(0.88))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_terminal(&session, window, cx);
                    }))
            })
            .into_any_element()
    }

    /// One card of what needs you: what it is, what is asked, one button.
    fn render_need(
        &self,
        i: usize,
        n: &NeedCard,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let work = n.work.clone();
        inset(t)
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(12.0))
                    .child(icon_tile("icons/file-text.svg", t.warning, 36.0, t))
                    .child(title_block(
                        n.title.clone(),
                        n.line.clone().unwrap_or_else(|| "Unsorted".into()),
                        15.0,
                        t,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(ui_text(13.5, cx))
                    .text_color(rgb(t.text_muted))
                    .line_clamp(3)
                    .child(n.need.text.clone()),
            )
            .child(h_flex().child(
                button(format!("factory-need-{i}"), n.need.button, true, t, cx).on_click(
                    cx.listener(move |this, _, window, cx| this.act_on(&work, window, cx)),
                ),
            ))
            .into_any_element()
    }

    /// A line on the factory: its specs, and how many threads it has.
    fn render_line_card(
        &self,
        line: &FloorLine,
        floor: &Floor,
        width: f32,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let line_id = line.line.as_ref().map(|l| l.id.clone());
        let key = line_id.clone().unwrap_or_else(|| "unsorted".into());
        let title = line
            .line
            .as_ref()
            .map_or_else(|| "Unsorted".to_string(), |l| l.title.clone());
        let icon = if line.line.is_some() {
            "icons/layout-grid.svg"
        } else {
            "icons/more-horizontal.svg"
        };
        let mut body = card(t).child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(12.0))
                .child(icon_tile(icon, t.text_primary, 36.0, t))
                .child(title_block(title, specs_of(line), 15.0, t, cx))
                .child(button(id("open", &key), "Open", false, t, cx).on_click({
                    let line_id = line_id.clone();
                    cx.listener(move |this, _, _, cx| this.show(Page::Line(line_id.clone()), cx))
                })),
        );
        if !line.specs.is_empty() {
            let fit = columns(width - 40.0, 250.0, line.specs.len().min(2));
            let specs: Vec<AnyElement> = line
                .specs
                .iter()
                .map(|s| self.render_spec(s, t, cx))
                .collect();
            body = body.child(grid(fit).children(specs));
        }
        let (loose, more) = loose_shown(line);
        if !loose.is_empty() {
            let fit = columns(width - 40.0, 250.0, loose.len().min(2));
            let tiles: Vec<AnyElement> = loose
                .into_iter()
                .map(|l| self.render_loose(l, t, cx))
                .collect();
            body = body
                .when(!line.specs.is_empty(), |d| {
                    d.child(small("Without a spec", t, cx))
                })
                .child(grid(fit).children(tiles));
            if more > 0 {
                body = body.child(small(format!("and {more} more"), t, cx));
            }
        }
        let of = ThreadsOf::Line(line_id);
        let (waits, threads) = floor.threads_waiting(&of);
        if threads > 0 {
            let key = id("threads", &key);
            let label = count(threads, "thread", "threads");
            // At the bottom, where the card is as high as the one beside it.
            body = body.child(
                h_flex().mt_auto().child(
                    small(label, t, cx)
                        .id(SharedString::from(key.clone()))
                        .debug_selector(move || key)
                        .flex()
                        .gap(px(8.0))
                        .items_center()
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(t.text_primary)))
                        .children(super::threads::waiting(waits, t))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.show(Page::Threads(of.clone()), cx);
                        })),
                ),
            );
        }
        body.into_any_element()
    }

    /// A spec on the factory: a name, a state, a stage.
    fn render_spec(&self, s: &Spec, t: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let work = s.placed.work.clone();
        let key = id("spec", &work);
        let element = SharedString::from(key.clone());
        inset(t)
            .gap(px(10.0))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap(px(10.0))
                    .child(title_block(s.title.clone(), s.detail.clone(), 14.0, t, cx))
                    .child(state_pill(s.word.clone(), tone(s.mood), t, cx)),
            )
            .child(stage_dots(stage_index(s.stage), s.stage.label(), t, cx))
            .id(element)
            .debug_selector(move || key)
            .when(s.opens() || reviews(s), |d| {
                // What it asks is a revision: it lands on that, and the spec
                // is behind its Back.
                let reviews = reviews(s);
                d.cursor_pointer()
                    .hover(|s| s.opacity(0.88))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if reviews {
                            this.act_on(&work, window, cx)
                        } else {
                            this.open_spec(&work, cx)
                        }
                    }))
            })
            .into_any_element()
    }

    // ─── Putting work on a line ─────────────────────────────────────────────

    /// The button that opens the choice of lines; none without lines.
    fn render_place_button(
        &self,
        placed: &Placement,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.book(cx).lines.is_empty() {
            return None;
        }
        let work = placed.work.clone();
        let label = if placed.by.is_none() {
            "Put on a line"
        } else {
            "Move"
        };
        Some(
            button(id("place", &work), label, false, t, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_places(&work, cx);
                }))
                .into_any_element(),
        )
    }

    /// The lines to choose from, under what is being placed: a spec or a
    /// thread, by its `key`. `note` says what else goes along.
    pub(super) fn render_places(
        &self,
        key: &str,
        placed: &Placement,
        note: Option<String>,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.placing.as_deref() != Some(key) {
            return None;
        }
        let here = match &self.page {
            Page::Line(id) | Page::Threads(ThreadsOf::Line(id)) => id.clone(),
            _ => None,
        };
        let mut row = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(8.0))
            .py(px(8.0))
            .when(self.saving, |d| d.opacity(0.6));
        for line in self.book(cx).lines {
            if Some(&line.id) == here.as_ref() {
                continue;
            }
            let (placed, to) = (placed.clone(), line.id.clone());
            row = row.child(
                button(id("place-on", &line.id), line.title, false, t, cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.pin(&placed, Some(to.clone()), cx);
                    },
                )),
            );
        }
        if placed.by == Some(PlacedBy::Pin) {
            let placed = placed.clone();
            row = row.child(
                button("factory-unpin".into(), "Let the rules decide", false, t, cx).on_click(
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.pin(&placed, None, cx);
                    }),
                ),
            );
        }
        Some(
            row.children(note.map(|n| small(n, t, cx)))
                .into_any_element(),
        )
    }

    // ─── A line's page ──────────────────────────────────────────────────────

    fn render_line(
        &self,
        line: &FloorLine,
        floor: &Floor,
        width: f32,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, about) = match &line.line {
            Some(l) if l.summary.is_empty() => (l.title.clone(), specs_of(line)),
            Some(l) => (l.title.clone(), l.summary.clone()),
            None => (
                "Unsorted".to_string(),
                "No rule places this work yet".to_string(),
            ),
        };
        let (waiting, specs) = line.waiting();
        let mut head = card(t).child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(12.0))
                .child(icon_tile("icons/layout-grid.svg", t.text_primary, 36.0, t))
                .child(title_block(title, about, 15.0, t, cx))
                .when(specs > 0, |d| {
                    d.child(big_number(
                        "specs waiting\non you",
                        waiting,
                        Some(specs),
                        t,
                        cx,
                    ))
                }),
        );
        if line.specs.is_empty() && line.line.as_ref().is_some_and(|l| !l.summary.is_empty()) {
            head = head.child(small("No specs yet.", t, cx));
        } else if !line.specs.is_empty() {
            let fit = columns(width - 40.0, 400.0, line.specs.len().min(2));
            let cards: Vec<AnyElement> = line
                .specs
                .iter()
                .map(|s| self.render_spec_tree(s, t, cx))
                .collect();
            head = head.child(grid(fit).children(cards));
        }

        let of = ThreadsOf::Line(line.line.as_ref().map(|l| l.id.clone()));
        // Nobody is on it, so no thread stands for it.
        let left: Vec<AnyElement> = line
            .loose
            .iter()
            .filter(|l| l.sessions.is_empty())
            .map(|l| self.render_loose(l, t, cx))
            .collect();
        let left = (!left.is_empty()).then(|| {
            let fit = columns(width - 40.0, 300.0, left.len().min(3));
            card(t)
                .child(heading("To finish", "Work left with no agent on it", t, cx))
                .child(grid(fit).children(left))
        });
        let (_, threads) = floor.threads_waiting(&of);
        let threads = (threads > 0).then(|| {
            let detail = "Agents on work without a spec";
            let title = count(threads, "thread", "threads");
            // The rows have a margin of their own, for the one that is lit.
            card(t)
                .gap(px(10.0))
                .child(heading(&title, detail, t, cx))
                .child(
                    v_flex()
                        .mx(px(-10.0))
                        .mb(px(-8.0))
                        .children(self.render_rows(&of, floor, width - 20.0, t, cx)),
                )
        });
        let mut cards: Vec<AnyElement> = Vec::new();
        // A group of the curator's that is no line yet has nothing to change.
        let book = self.book(cx);
        if let Some(l) = line.line.as_ref().filter(|l| book.line(&l.id).is_some()) {
            if !line.suggests.is_empty() {
                let asked: Vec<AnyElement> = line
                    .suggests
                    .iter()
                    .map(|s| self.render_suggestion(s, l, t, cx))
                    .collect();
                cards.push(
                    card(t)
                        .child(heading(
                            "Curator suggests",
                            "Your answer sticks, it is not sorted again",
                            t,
                            cx,
                        ))
                        .children(asked)
                        .into_any_element(),
                );
            }
            cards.push(self.render_rules(l, floor, t, cx));
        }
        let fit = columns(width, 340.0, cards.len());
        v_flex()
            .w_full()
            .gap(px(GAP))
            .child(head)
            .children(threads)
            .children(left)
            .child(grid(fit).children(cards))
            .into_any_element()
    }

    /// A spec on its line's page: who is on it as a tree, its stage, and the
    /// way in.
    fn render_spec_tree(&self, s: &Spec, t: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let work = s.placed.work.clone();
        let last = s.roles.len().saturating_sub(1);
        let rows: Vec<AnyElement> = s
            .roles
            .iter()
            .enumerate()
            .map(|(i, r)| self.render_role(s, r, i == last, t, cx))
            .collect();
        inset(t)
            .p(px(16.0))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap(px(12.0))
                    .child(icon_tile("icons/file-text.svg", t.text_primary, 36.0, t))
                    .child(title_block(
                        s.title.clone(),
                        s.change.clone().unwrap_or_else(|| s.detail.clone()),
                        15.0,
                        t,
                        cx,
                    ))
                    .child(state_pill(s.word.clone(), tone(s.mood), t, cx)),
            )
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .flex_1()
                    .mt(px(-8.0))
                    .children(rows),
            )
            .child(
                // The buttons go under the stage where both do not fit.
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .gap(px(8.0))
                    .pt(px(12.0))
                    .border_t_1()
                    .border_color(with_alpha(t.text_primary, 0.10))
                    .child(stage_dots(stage_index(s.stage), s.stage.label(), t, cx))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .children(self.render_place_button(&s.placed, t, cx))
                            .child({
                                let starting = self.starting.as_ref() == Some(&work);
                                let label = if starting { "Starting…" } else { "New agent" };
                                let work = work.clone();
                                button(id("new-agent", &work), label, false, t, cx)
                                    .when(self.starting.is_some(), |d| d.opacity(0.6))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.new_agent_on_spec(&work, window, cx)
                                    }))
                            })
                            .when(s.opens(), |d| {
                                let open = work.clone();
                                let primary = s.need.is_some() && !reviews(s);
                                d.child(
                                    button(id("open-spec", &work), "Open spec", primary, t, cx)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_spec(&open, cx)
                                        })),
                                )
                            })
                            .children(s.need.as_ref().filter(|_| reviews(s)).map(|need| {
                                let work = work.clone();
                                button(id("review", &work), need.button, true, t, cx).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.act_on(&work, window, cx)
                                    }),
                                )
                            })),
                    ),
            )
            .children(self.render_places(&work, &s.placed, None, t, cx))
            .into_any_element()
    }

    /// One row of the tree; an agent's opens its terminal, a revision's its
    /// page.
    fn render_role(
        &self,
        s: &Spec,
        r: &Role,
        last: bool,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = r.session.clone();
        let work = s.placed.work.clone();
        let revision = s.revision.clone().filter(|_| r.kind == RoleKind::Revision);
        let key = id(r.kind.label(), &work);
        branch_row(
            role_icon(r.kind),
            r.kind.label(),
            r.detail.clone(),
            r.right.clone(),
            tone(r.mood),
            last,
            t,
            cx,
        )
        .id(SharedString::from(key.clone()))
        .debug_selector(move || key)
        .when_some(session, |d, session| {
            d.cursor_pointer()
                .hover(|s| s.opacity(0.88))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_terminal(&session, window, cx);
                }))
        })
        .when_some(revision, |d, revision| {
            d.cursor_pointer()
                .hover(|s| s.opacity(0.88))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_revision(&work, &revision, cx);
                }))
        })
        .into_any_element()
    }

    /// One proposal of the curator's, to say yes or no to.
    fn render_suggestion(
        &self,
        s: &Suggestion,
        line: &Line,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let answer = |yes: bool| {
            let (work, line) = (s.work.clone(), line.id.clone());
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                let edit = LineEdit::Answer {
                    work: work.clone(),
                    line: line.clone(),
                    yes,
                };
                this.edit_lines(vec![edit], |_, _| {}, cx);
            })
        };
        let (no, yes) = (answer(false), answer(true));
        inset(t)
            .child(h_flex().w_full().child(title_block(
                s.title.clone(),
                s.detail.clone(),
                14.0,
                t,
                cx,
            )))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .when(self.saving, |d| d.opacity(0.6))
                    .child(
                        button(
                            id("not", &s.work),
                            format!("Not {}", line.title),
                            false,
                            t,
                            cx,
                        )
                        .on_click(no),
                    )
                    .child(
                        button(
                            id("add", &s.work),
                            format!("Add to {}", line.title),
                            true,
                            t,
                            cx,
                        )
                        .on_click(yes),
                    ),
            )
            .into_any_element()
    }

    /// What belongs on the line: its rules, or the form that changes them.
    fn render_rules(
        &self,
        line: &Line,
        floor: &Floor,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = card(t).child(heading(
            "What belongs here",
            "These rules place work first",
            t,
            cx,
        ));
        if let Some(form) = self
            .form
            .as_ref()
            .filter(|f| f.id.as_deref() == Some(line.id.as_str()))
        {
            return body.child(self.render_form(form, t, cx)).into_any_element();
        }
        let rules = [
            ("Projects", &line.rules.projects),
            ("Specs", &line.rules.changes),
            ("Tickets", &line.rules.tickets),
            ("Labels", &line.rules.labels),
            ("Words", &line.rules.words),
            ("Repositories", &line.rules.repos),
        ];
        let rows: Vec<Div> = rules
            .into_iter()
            .filter(|(_, r)| !r.is_empty())
            .map(|(label, r)| {
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap(px(10.0))
                    .text_size(ui_text(13.0, cx))
                    .child(
                        div()
                            .flex_none()
                            .w(px(84.0))
                            .text_color(rgb(t.text_muted))
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(rgb(t.text_primary))
                            .child(r.join(", ")),
                    )
            })
            .collect();
        let at = floor
            .lines
            .iter()
            .position(|l| l.line.as_ref().is_some_and(|l| l.id == line.id))
            .unwrap_or(0);
        let move_to = |to: usize| {
            let id = line.id.clone();
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                let edit = LineEdit::Move { id: id.clone(), to };
                this.edit_lines(vec![edit], |_, _| {}, cx);
            })
        };
        let up = (at > 0).then(|| move_to(at - 1));
        let down = (at + 1 < floor.lines.len()).then(|| move_to(at + 1));
        let edited = line.clone();
        let removed = line.id.clone();
        let mut buttons = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(8.0))
            .when(self.saving, |d| d.opacity(0.6));
        if self.removing {
            buttons = buttons
                .child(small("Its work goes to Unsorted.", t, cx))
                .child(
                    button("factory-keep-line".into(), "Keep", false, t, cx).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.removing = false;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    button("factory-remove-yes".into(), "Remove line", true, t, cx).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let edit = LineEdit::Remove {
                                id: removed.clone(),
                            };
                            let done = |this: &mut Self, cx: &mut Context<Self>| {
                                this.show(this.home.clone(), cx);
                            };
                            this.edit_lines(vec![edit], done, cx);
                        }),
                    ),
                );
        } else {
            buttons = buttons
                .child(
                    button("factory-edit-rules".into(), "Edit rules", false, t, cx).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.open_form(Some(&edited), window, cx);
                        }),
                    ),
                )
                .children(up.map(|go| {
                    button("factory-line-up".into(), "Move up", false, t, cx).on_click(go)
                }))
                .children(down.map(|go| {
                    button("factory-line-down".into(), "Move down", false, t, cx).on_click(go)
                }))
                .child(
                    button("factory-remove-line".into(), "Remove", false, t, cx).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.removing = true;
                            cx.notify();
                        }),
                    ),
                );
        }
        body.child(if rows.is_empty() {
            inset(t).child(small(
                "No rules yet. Work gets here when you put it here.",
                t,
                cx,
            ))
        } else {
            inset(t).children(rows)
        })
        .child(buttons)
        .into_any_element()
    }

    /// The form of a line. Enter saves, Esc closes it.
    fn render_form(&self, form: &LineForm, t: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let fields: Vec<Div> = form
            .fields()
            .into_iter()
            .map(|(label, field)| {
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(10.0))
                    .text_size(ui_text(13.0, cx))
                    .child(
                        div()
                            .flex_none()
                            .w(px(84.0))
                            .text_color(rgb(t.text_muted))
                            .child(label),
                    )
                    .child(
                        okena_ui::input::input_container(t, None)
                            .flex_1()
                            .min_w_0()
                            .child(SimpleInput::new(field).text_size(ui_text(13.0, cx))),
                    )
            })
            .collect();
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(12.0))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "enter" => {
                        cx.stop_propagation();
                        this.save_form(cx);
                    }
                    "escape" => {
                        cx.stop_propagation();
                        this.close_form(window, cx);
                    }
                    _ => {}
                }
            }))
            .child(inset(t).children(fields))
            .child(small("Commas between entries. One match is enough.", t, cx))
            .child(
                h_flex()
                    .gap(px(8.0))
                    .when(self.saving, |d| d.opacity(0.6))
                    .child(
                        button("factory-form-cancel".into(), "Cancel", false, t, cx).on_click(
                            cx.listener(|this, _, window, cx| this.close_form(window, cx)),
                        ),
                    )
                    .child(
                        button("factory-form-save".into(), "Save", true, t, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.save_form(cx))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::columns;

    #[test]
    fn columns_follow_the_width_and_never_vanish() {
        assert_eq!(columns(1392.0, 400.0, 2), 2);
        assert_eq!(columns(852.0, 400.0, 3), 2);
        assert_eq!(columns(600.0, 400.0, 3), 1);
        assert_eq!(columns(0.0, 400.0, 0), 1);
    }
}
