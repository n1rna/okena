//! Drawing the fleet: lane headers and topic cards on the canvas, a toolbar
//! that does not move with it, and the answer box over the canvas.

use super::{DOTS_BELOW_ZOOM, FleetView, fitted};
use crate::theme::{theme, with_alpha};
use crate::ui::tokens::{ui_text_md, ui_text_ms, ui_text_sm};
use crate::views::canvas_kit::{Rect, View, muted, toolbar_button};
use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::fleet::{
    Curated, FleetGraph, FleetRow, Heat, LANE_HEADER_H, LaneBy, ROW_H, Topic, TopicKey, header_h,
    lanes, topic_size,
};
use okena_core::fleet_map::{TopicLink, TopicState};
use okena_core::theme::ThemeColors;
use std::time::Instant;

/// A heat's colour: the sidebar's for the same states, so an agent reads
/// the same everywhere — amber wants you, green works, blue waits.
fn heat_color(heat: Heat, t: &ThemeColors) -> u32 {
    match heat {
        Heat::NeedsYou => t.warning,
        Heat::Working => t.success,
        Heat::Waiting => t.term_blue,
        Heat::Quiet => t.text_muted,
    }
}

/// The sidebar's state mark for a heat: a turning arc while working, a
/// ringed dot when it wants you, a ring while waiting, a faint ring quiet.
fn heat_mark(key: &str, heat: Heat, t: &ThemeColors) -> AnyElement {
    use okena_core::agent_activity::AgentActivity;
    let activity = match heat {
        Heat::NeedsYou => AgentActivity::NeedsInput,
        Heat::Working => AgentActivity::Working,
        Heat::Waiting => AgentActivity::Waiting,
        Heat::Quiet => AgentActivity::Stopped,
    };
    okena_views_sidebar::look::state_indicator(key, activity, heat_color(heat, t))
}

fn state_color(state: TopicState, t: &ThemeColors) -> u32 {
    match state {
        TopicState::NeedsYou => t.warning,
        TopicState::InProgress => t.success,
        TopicState::Blocked => t.error,
        TopicState::Waiting => t.term_blue,
        TopicState::ToFinish => t.term_cyan,
        TopicState::Done => t.success,
    }
}

/// How long ago `at` (unix seconds) was, in a few words.
fn ago(at: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(at);
    match (now - at).max(0) {
        s if s < 60 => "just now".to_string(),
        s if s < 3600 => format!("{} min ago", s / 60),
        s if s < 86_400 => format!("{} h ago", s / 3600),
        s => format!("{} d ago", s / 86_400),
    }
}

/// A topic's element id: stable across reads, unique on the canvas.
fn topic_id(prefix: &str, key: &TopicKey) -> SharedString {
    SharedString::from(format!("fleet-{prefix}-{}", key.id()))
}

impl Render for FleetView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let first_draw = self.drawn_at.is_none();
        self.drawn_at = Some(Instant::now());
        if first_draw {
            // Read now rather than at the next tick: the view was just shown.
            cx.defer_in(window, |this, _, cx| this.refresh(cx));
        }
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus_handle, cx);
        }
        let t = theme(cx);
        if self.drawer.is_some() {
            let canvas = f32::from(self.bounds.borrow().size.width);
            if canvas > 0.0 {
                self.drawer_width = crate::views::terminal_drawer::TerminalDrawer::clamp_width(
                    self.drawer_width,
                    canvas + self.drawer_width,
                );
            }
        }
        let (graph, _, at) = self.model(cx);
        if self.view.is_none() {
            self.view = fitted(&graph, &at, self.size());
            if self.view.is_none() && !graph.topics.is_empty() {
                // The canvas learns its size as it paints: fit on the next frame.
                window.request_animation_frame();
            }
        }
        let view = self.view.unwrap_or_default();

        let bounds = self.bounds.clone();
        let capture = canvas(
            move |captured, _window, _cx| {
                *bounds.borrow_mut() = captured;
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let mut layer = div()
            .id("fleet-canvas")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .bg(rgb(t.bg_primary))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    this.background_down(event.position);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.drag_to(event.position, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _window, cx| this.end_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _window, cx| this.end_drag(cx)),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _window, cx| {
                this.scroll(event, cx);
            }))
            .child(capture);

        for (column, lane) in lanes(&graph, self.lanes()).iter().enumerate() {
            let x = column as f32 * (okena_core::fleet::CARD_W + okena_core::fleet::GAP);
            let (sx, sy) = view.to_screen((x, 0.0));
            let label = if self.lanes() == LaneBy::Machine {
                crate::views::host_route::host_name(&lane.label, cx)
            } else {
                lane.label.clone()
            };
            let color = lane.heat.map_or(t.text_muted, |h| heat_color(h, &t));
            layer = layer.child(
                h_flex()
                    .absolute()
                    .left(px(sx))
                    .top(px(sy))
                    .h(px(LANE_HEADER_H * view.zoom))
                    .gap(px(7.0))
                    .items_center()
                    .child(div().size(px(7.0)).rounded_full().bg(rgb(color)))
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(px(10.5 * view.zoom.clamp(0.8, 1.2)))
                            .text_color(rgb(t.text_secondary))
                            .child(label.to_uppercase()),
                    )
                    .child(
                        div()
                            .px(px(5.0))
                            .rounded(px(4.0))
                            .bg(with_alpha(t.border, 0.6))
                            .font_family("monospace")
                            .text_size(px(10.0 * view.zoom.clamp(0.8, 1.2)))
                            .text_color(rgb(t.text_muted))
                            .child(lane.topics.len().to_string()),
                    ),
            );
        }

        for topic in &graph.topics {
            let Some(origin) = at.get(&topic.key).copied() else {
                continue;
            };
            layer = layer.child(self.render_topic(topic, origin, view, &t, cx));
        }

        if graph.topics.is_empty() && !self.filter.read(cx).value().trim().is_empty() {
            layer = layer.child(
                div()
                    .absolute()
                    .top(px(64.0))
                    .left(px(16.0))
                    .text_size(ui_text_md(cx))
                    .text_color(rgb(t.text_muted))
                    .child("Nothing matches the filter. Esc in the filter clears it."),
            );
        } else if graph.topics.is_empty() {
            layer = layer.child(
                div()
                    .absolute()
                    .top(px(64.0))
                    .left(px(16.0))
                    .text_size(ui_text_md(cx))
                    .text_color(rgb(t.text_muted))
                    .child("No agents in this space. Agents you start show up here, under what they work on."),
            );
        }
        let layer = layer
            .child(self.render_toolbar(&graph, view, &t, cx))
            .children(self.render_answer(&graph, &t, cx));

        h_flex()
            .size_full()
            .track_focus(&self.focus_handle)
            // Keys reach here from the filter and the answer box too: the
            // canvas's own keys only while the canvas itself has the keyboard.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.focus_handle.is_focused(window) {
                    this.key_down(event, window, cx);
                }
            }))
            .when(self.drawer.is_some(), |root| {
                // The main area's right edge: canvas, 5 px edge, drawer.
                let canvas = *self.bounds.borrow();
                let right = f32::from(canvas.origin.x)
                    + f32::from(canvas.size.width)
                    + 5.0
                    + self.drawer_width;
                root.on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _window, cx| {
                    if this.drawer_resizing {
                        this.drawer_width = right - f32::from(event.position.x);
                        cx.notify();
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseUpEvent, _window, cx| {
                        if this.drawer_resizing {
                            this.drawer_resizing = false;
                            cx.notify();
                        }
                    }),
                )
            })
            .child(layer)
            .children(self.render_drawer(&t, cx))
    }
}

impl FleetView {
    /// The drawer with an agent's live terminal, and its draggable edge.
    fn render_drawer(&self, t: &ThemeColors, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(drawer) = self.drawer.clone() else {
            return Vec::new();
        };
        let width = self.drawer_width;
        vec![
            div()
                .id("fleet-drawer-edge")
                .flex_shrink_0()
                .w(px(5.0))
                .h_full()
                .cursor_col_resize()
                .bg(rgb(if self.drawer_resizing {
                    t.border_active
                } else {
                    t.bg_primary
                }))
                .hover(|s| s.bg(rgb(t.border_active)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _window, cx| {
                        cx.stop_propagation();
                        this.drawer_resizing = true;
                        cx.notify();
                    }),
                )
                .into_any_element(),
            div()
                .flex_shrink_0()
                .w(px(width))
                .h_full()
                .child(drawer)
                .into_any_element(),
        ]
    }

    /// One topic card: its kind, title, machines and progress, then a row per
    /// agent — or below [`DOTS_BELOW_ZOOM`] a dot per agent.
    fn render_topic(
        &self,
        topic: &Topic,
        origin: (f32, f32),
        view: View,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let z = view.zoom;
        let text = |size: f32| px((size * z).max(5.0));
        let (w, h) = topic_size(topic);
        let rect = view.rect_to_screen(Rect {
            x: origin.0,
            y: origin.1,
            w,
            h,
        });
        let dots = z < DOTS_BELOW_ZOOM;

        let machines = topic
            .machines
            .iter()
            .map(|m| crate::views::host_route::host_name(m, cx))
            .collect::<Vec<_>>()
            .join(" · ");
        let mut meta = h_flex().gap(px(8.0 * z)).items_center().child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text(11.0))
                .text_color(rgb(t.text_muted))
                .child(machines),
        );
        if let Some((done, total)) = topic.progress
            && total > 0
        {
            let fraction = done as f32 / total as f32;
            meta = meta.child(
                h_flex()
                    .gap(px(5.0 * z))
                    .items_center()
                    .child(
                        div()
                            .w(px(56.0 * z))
                            .h(px(5.0 * z))
                            .rounded(px(3.0 * z))
                            .bg(with_alpha(t.border, 0.6))
                            .child(
                                div()
                                    .h_full()
                                    .w(px(56.0 * z * fraction))
                                    .rounded(px(3.0 * z))
                                    .bg(rgb(t.success)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(text(11.0))
                            .text_color(rgb(t.text_muted))
                            .child(format!("{done}/{total}")),
                    ),
            );
        }

        let mut eyebrow = h_flex()
            .justify_between()
            .items_center()
            .child(match &topic.curated {
                Some(c) => h_flex()
                    .gap(px(5.0 * z))
                    .items_center()
                    .child(
                        div()
                            .size(px(7.0 * z))
                            .rounded_full()
                            .bg(rgb(state_color(c.state, t))),
                    )
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(text(10.0))
                            .text_color(rgb(state_color(c.state, t)))
                            .child(c.state.label().to_uppercase()),
                    ),
                None => h_flex().child(
                    div()
                        .font_family("monospace")
                        .text_size(text(10.0))
                        .text_color(rgb(t.text_muted))
                        .child(topic.key.kind_label().to_uppercase()),
                ),
            });
        if topic.needs > 0 {
            eyebrow = eyebrow.child(
                div()
                    .px(px(6.0 * z))
                    .rounded(px(5.0 * z))
                    .bg(rgb(t.warning))
                    .font_family("monospace")
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(text(10.0))
                    .text_color(rgb(t.bg_primary))
                    .child(format!("{} needs you", topic.needs)),
            );
        }

        let header = v_flex()
            .h(px(header_h(topic) * z))
            .px(px(12.0 * z))
            .py(px(9.0 * z))
            .gap(px(2.0 * z))
            .child(eyebrow)
            .child(
                div()
                    .truncate()
                    .text_size(text(14.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(t.text_primary))
                    .child(topic.title.clone()),
            )
            .children(
                topic
                    .curated
                    .as_ref()
                    .filter(|_| !dots)
                    .map(|c| self.render_write_up(c, z, t)),
            )
            .child(if dots {
                h_flex()
                    .gap(px(4.0 * z))
                    .children(topic.rows.iter().map(|r| {
                        div()
                            .size(px(10.0 * z))
                            .rounded_full()
                            .bg(rgb(heat_color(r.heat, t)))
                    }))
            } else {
                meta
            });

        let folded = topic.heat == Heat::Quiet && topic.curated.is_none();
        let mut card = v_flex()
            .id(topic_id("card", &topic.key))
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
            .overflow_hidden()
            .rounded(px(11.0 * z))
            .map(|card| {
                if self.selected.as_ref() == Some(&topic.key) {
                    card.border_2().border_color(rgb(t.button_primary_bg))
                } else if topic.needs > 0 {
                    card.border_1().border_color(with_alpha(t.warning, 0.8))
                } else {
                    card.border_1().border_color(with_alpha(t.border, 0.9))
                }
            })
            .bg(rgb(t.bg_secondary))
            .shadow_md()
            .hover(|s| s.border_color(rgb(t.border_active)))
            .cursor_pointer()
            .child(header);
        if !folded && !dots {
            card = card.child(
                v_flex().py(px(3.0 * z)).border_t_1().border_color(with_alpha(t.border, 0.7)).children(
                    topic
                        .rows
                        .iter()
                        .map(|row| self.render_row(topic, row, z, t, cx)),
                ),
            );
        }

        let key = topic.key.clone();
        card.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                // The card, not the canvas behind it. A press that does not
                // move opens the topic; one that moves drags the card.
                cx.stop_propagation();
                window.focus(&this.focus_handle, cx);
                this.selected = Some(key.clone());
                this.card_down(key.clone(), origin, event.position);
            }),
        )
        .into_any_element()
    }

    /// What the curator wrote of a topic: its summary, what is next, and its
    /// links as chips (a click opens a ticket or a PR in the browser).
    fn render_write_up(&self, c: &Curated, z: f32, t: &ThemeColors) -> AnyElement {
        let text = |size: f32| px((size * z).max(5.0));
        v_flex()
            .flex_1()
            .min_h_0()
            .gap(px(4.0 * z))
            .pt(px(2.0 * z))
            .child(
                div()
                    .line_clamp(3)
                    .text_ellipsis()
                    .text_size(text(11.5))
                    .text_color(rgb(t.text_secondary))
                    .child(c.summary.clone()),
            )
            .children(c.next.clone().map(|next| {
                div()
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_size(text(11.0))
                    .text_color(rgb(t.text_primary))
                    .child(format!("Next: {next}"))
            }))
            .child(h_flex().gap(px(4.0 * z)).overflow_hidden().children(
                c.links.iter().take(5).enumerate().map(|(i, link)| {
                    let url = link.url().map(str::to_string);
                    div()
                        .id(SharedString::from(format!(
                            "fleet-link-{i}-{}",
                            link.label()
                        )))
                        .flex_shrink_0()
                        .px(px(6.0 * z))
                        .rounded(px(5.0 * z))
                        .bg(with_alpha(t.border, 0.45))
                        .font_family("monospace")
                        .text_size(text(10.0))
                        .text_color(rgb(t.text_secondary))
                        .when(url.is_some(), |chip| {
                            chip.cursor_pointer().hover(|s| s.bg(rgb(t.bg_hover)))
                        })
                        .child(match link {
                            TopicLink::Pr { .. } => format!("PR {}", link.label()),
                            _ => link.label(),
                        })
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            if let Some(url) = &url {
                                cx.stop_propagation();
                                cx.open_url(url);
                            }
                        })
                }),
            ))
            .into_any_element()
    }

    /// One agent on a topic card. Clicking it opens its terminal; **Studio**
    /// opens its studio, **Answer** (when it waits on you) a box to answer it.
    fn render_row(
        &self,
        topic: &Topic,
        row: &FleetRow,
        z: f32,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = |size: f32| px((size * z).max(5.0));
        let session = row.session_id.clone();
        let studio = row.session_id.clone();
        let answer = row.session_id.clone();
        let mut name = h_flex().gap(px(6.0 * z)).items_center().child(
            div()
                .truncate()
                .text_size(text(12.5))
                .text_color(rgb(t.text_primary))
                .child(row.name.clone()),
        );
        if let Some(key) = &row.key {
            name = name.child(
                div()
                    .flex_shrink_0()
                    .font_family("monospace")
                    .text_size(text(10.5))
                    .text_color(rgb(t.text_muted))
                    .child(key.clone()),
            );
        }
        let doing = row
            .doing
            .clone()
            .unwrap_or_else(|| row.heat.label().to_lowercase());

        h_flex()
            .id(SharedString::from(format!(
                "fleet-row-{}-{}",
                topic.key.id(),
                row.session_id
            )))
            .h(px(ROW_H * z))
            .pl(px((8.0 + 14.0 * row.depth as f32) * z))
            .pr(px(6.0 * z))
            .gap(px(8.0 * z))
            .items_center()
            .mx(px(4.0 * z))
            .rounded(px(7.0 * z))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(t.bg_hover)))
            .child(heat_mark(
                &format!("fleet-mark-{}-{}", topic.key.id(), row.session_id),
                row.heat,
                t,
            ))
            .child(
                v_flex().flex_1().min_w_0().child(name).child(
                    div()
                        .truncate()
                        .text_size(text(11.0))
                        .text_color(rgb(t.text_muted))
                        .child(doing),
                ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .font_family("monospace")
                    .text_size(text(10.5))
                    .text_color(rgb(t.text_muted))
                    .child(row.idle.clone()),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "fleet-studio-{}",
                        row.session_id
                    )))
                    .flex_shrink_0()
                    .size(px(22.0 * z))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0 * z))
                    .hover(|s| s.bg(rgb(t.bg_primary)))
                    .child(
                        svg()
                            .path("icons/network.svg")
                            .size(px(12.0 * z))
                            .text_color(rgb(t.text_secondary)),
                    )
                    .tooltip(|window, cx| {
                        gpui_component::tooltip::Tooltip::new("Open its studio").build(window, cx)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                            this.open_studio(&studio, false, cx);
                        }),
                    ),
            )
            .when(row.heat == Heat::NeedsYou, |r| {
                r.child(
                    div()
                        .id(SharedString::from(format!(
                            "fleet-answer-{}",
                            row.session_id
                        )))
                        .flex_shrink_0()
                        .h(px(20.0 * z))
                        .flex()
                        .items_center()
                        .px(px(8.0 * z))
                        .rounded(px(6.0 * z))
                        .bg(rgb(t.warning))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(text(10.5))
                        .text_color(rgb(t.bg_primary))
                        .child("Answer")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.toggle_answer(&answer, window, cx);
                            }),
                        ),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    // Its terminal opens beside the map; one with none to
                    // show leaves for its column.
                    if !this.open_drawer(&session, window, cx) {
                        this.open_session(&session, cx);
                    }
                }),
            )
            .into_any_element()
    }

    /// Two floating bars: on the left the curator's headline and how the
    /// fleet stands; on the right the filter, the lanes and the view.
    fn render_toolbar(
        &self,
        graph: &FleetGraph,
        view: View,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::views::canvas_kit::{bar_divider, floating_bar, toolbar_icon};
        let rows = || graph.topics.iter().flat_map(|t| &t.rows);
        let agents = rows().count();
        let by_heat = |heat: Heat| rows().filter(|r| r.heat == heat).count();
        let status = self.fetched.curator.as_ref();
        let sorted = match status {
            None => None,
            Some(c) if !c.enabled => Some("curator off".to_string()),
            Some(c) if c.sorting || self.asking => Some(match &c.map {
                Some(_) => "sorting again…".to_string(),
                None => "the curator is sorting the fleet…".to_string(),
            }),
            Some(c) => c
                .map
                .as_ref()
                .map(|m| format!("sorted {}", ago((m.published_at / 1000) as i64))),
        };
        let curator_on = status.is_some_and(|c| c.enabled);

        // How many agents are in each state, with the sidebar's colours.
        let counts: Vec<AnyElement> = [Heat::NeedsYou, Heat::Working, Heat::Waiting, Heat::Quiet]
            .into_iter()
            .filter_map(|heat| {
                let n = by_heat(heat);
                (n > 0).then(|| {
                    let label = heat.label().to_lowercase();
                    h_flex()
                        .id(SharedString::from(format!("fleet-count-{label}")))
                        .flex_shrink_0()
                        .gap(px(5.0))
                        .items_center()
                        .child(div().size(px(7.0)).rounded_full().bg(rgb(heat_color(heat, t))))
                        .child(
                            div()
                                .font_family("monospace")
                                .text_size(ui_text_ms(cx))
                                .text_color(rgb(t.text_secondary))
                                .child(n.to_string()),
                        )
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(format!("{n} {label}"))
                                .build(window, cx)
                        })
                        .into_any_element()
                })
            })
            .collect();

        let left = v_flex()
            .min_w_0()
            .max_w(px(560.0))
            .gap(px(4.0))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(10.0))
            .bg(with_alpha(t.bg_secondary, 0.96))
            .border_1()
            .border_color(rgb(t.border))
            .shadow_lg()
            .child(
                h_flex()
                    .gap(px(8.0))
                    .items_center()
                    .min_w_0()
                    .child(
                        div()
                            .flex_shrink_0()
                            .size(px(20.0))
                            .rounded(px(5.0))
                            .bg(with_alpha(t.button_primary_bg, 0.16))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                svg()
                                    .path("icons/map.svg")
                                    .size(px(12.0))
                                    .text_color(rgb(t.button_primary_bg)),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(ui_text_md(cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_primary))
                            .child(graph.headline.clone().unwrap_or_else(|| "Fleet".to_string())),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(10.0))
                    .items_center()
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("monospace")
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_muted))
                            .child(format!("{} topics · {agents} agents", graph.topics.len())),
                    )
                    .children(counts)
                    .children(sorted.map(|s| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_muted))
                            .child(s)
                    })),
            );

        let lane = |id: &'static str, label: &'static str, lanes: LaneBy, cx: &mut Context<Self>| {
            let on = self.lanes() == lanes;
            toolbar_button(id, label, t, cx)
                .when(on, |b| b.bg(rgb(t.bg_selection)).text_color(rgb(t.text_primary)))
                .when(!on, |b| b.text_color(rgb(t.text_secondary)))
                .on_click(cx.listener(move |this, _, _window, cx| this.set_lanes(lanes, cx)))
        };
        let mut lanes_bar = floating_bar(t);
        if self.map().is_some() {
            lanes_bar = lanes_bar.child(lane("fleet-lanes-area", "Area", LaneBy::Area, cx));
        }
        lanes_bar = lanes_bar
            .child(lane("fleet-lanes-heat", "State", LaneBy::Heat, cx))
            .child(lane("fleet-lanes-machine", "Machine", LaneBy::Machine, cx));
        if self.map().is_some() {
            lanes_bar = lanes_bar.child(bar_divider(t)).child(
                toolbar_button(
                    "fleet-done",
                    if self.show_done { "Hide done" } else { "Show done" },
                    t,
                    cx,
                )
                .on_click(cx.listener(|this, _, _window, cx| this.toggle_done(cx))),
            );
        }

        let right = v_flex()
            .flex_shrink_0()
            .items_end()
            .gap(px(8.0))
            .child(
                floating_bar(t)
                    .child(
                        h_flex()
                            .w(px(230.0))
                            .h(px(26.0))
                            .px(px(8.0))
                            .gap(px(6.0))
                            .items_center()
                            .rounded(px(7.0))
                            .bg(rgb(t.bg_primary))
                            .border_1()
                            .border_color(rgb(t.border))
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                                this.filter_key_down(event, window, cx);
                            }))
                            .child(
                                svg()
                                    .path("icons/search.svg")
                                    .flex_shrink_0()
                                    .size(px(12.0))
                                    .text_color(rgb(t.text_muted)),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    okena_ui::simple_input::SimpleInput::new(&self.filter)
                                        .text_size(ui_text_ms(cx)),
                                ),
                            ),
                    )
                    .when(curator_on, |bar| {
                        bar.child(bar_divider(t))
                            .child(
                                toolbar_button("fleet-resort", "Re-sort", t, cx).on_click(
                                    cx.listener(|this, _, _window, cx| this.sort_if_changed(true, cx)),
                                ),
                            )
                            .when(self.curator_session().is_some(), |bar| {
                                bar.child(
                                    toolbar_button("fleet-curator", "Curator", t, cx).on_click(
                                        cx.listener(|this, _, _window, cx| this.open_curator(cx)),
                                    ),
                                )
                            })
                    })
                    .child(bar_divider(t))
                    .child(
                        div()
                            .w(px(44.0))
                            .flex()
                            .justify_center()
                            .font_family("monospace")
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_secondary))
                            .child(format!("{:.0}%", view.zoom * 100.0)),
                    )
                    .child(
                        toolbar_button("fleet-fit", "Fit", t, cx)
                            .on_click(cx.listener(|this, _, _window, cx| this.fit(cx))),
                    )
                    .child(
                        toolbar_button("fleet-auto-layout", "Auto layout", t, cx)
                            .on_click(cx.listener(|this, _, _window, cx| this.auto_layout(cx))),
                    )
                    .child(toolbar_icon(
                        "fleet-help",
                        "icons/keyboard.svg",
                        "Click an agent to open its terminal beside the map · / filters · arrows move between topics · Enter opens · 1–9 jump · drag to move · ⌘/Ctrl-scroll to zoom",
                        t,
                    )),
            )
            .child(lanes_bar);

        h_flex()
            .absolute()
            .top(px(12.0))
            .left(px(12.0))
            .right(px(12.0))
            .gap(px(8.0))
            .items_start()
            .justify_between()
            .child(left)
            .child(right)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .into_any_element()
    }

    /// The box an answer is typed in, at the bottom of the canvas while
    /// open: whom it goes to and what they asked.
    fn render_answer(
        &self,
        graph: &FleetGraph,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (session, input) = self.answering.clone()?;
        let row = graph
            .topics
            .iter()
            .flat_map(|topic| &topic.rows)
            .find(|r| r.session_id == session);
        let name = row.map(|r| r.name.clone()).unwrap_or_default();
        let asked = row.and_then(|r| r.doing.clone());
        Some(
            div()
                .absolute()
                .bottom(px(24.0))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    v_flex()
                        .w(px(560.0))
                        .gap(px(8.0))
                        .p(px(12.0))
                        .rounded(px(10.0))
                        .bg(rgb(t.bg_secondary))
                        .border_2()
                        .border_color(rgb(t.warning))
                        .shadow_lg()
                        .child(
                            div()
                                .text_size(ui_text_sm(cx))
                                .text_color(rgb(t.text_muted))
                                .child(format!("ANSWER {}", name.to_uppercase())),
                        )
                        .children(asked.map(|q| {
                            div()
                                .text_size(ui_text_ms(cx))
                                .text_color(rgb(t.text_primary))
                                .child(q)
                        }))
                        .child(
                            okena_ui::input::input_container(t, Some(true))
                                .on_key_down(cx.listener(
                                    |this, event: &KeyDownEvent, window, cx| {
                                        match event.keystroke.key.as_str() {
                                            "enter" => {
                                                cx.stop_propagation();
                                                this.submit_answer(cx);
                                            }
                                            "escape" => {
                                                cx.stop_propagation();
                                                this.answering = None;
                                                window.focus(&this.focus_handle, cx);
                                                cx.notify();
                                            }
                                            _ => {}
                                        }
                                    },
                                ))
                                .child(
                                    okena_ui::simple_input::SimpleInput::new(&input)
                                        .text_size(ui_text_md(cx)),
                                )
                                .when(self.sending, |b| b.opacity(0.6)),
                        )
                        .child(muted("Enter sends · Esc closes", t, cx)),
                )
                .into_any_element(),
        )
    }
}
