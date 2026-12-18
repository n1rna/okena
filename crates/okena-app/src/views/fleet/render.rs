//! Drawing the fleet: lane headers and topic cards on the canvas, a toolbar
//! that does not move with it, and the needs-you rail beside it.

use super::{DOTS_BELOW_ZOOM, FleetView, fitted};
use crate::theme::theme;
use crate::ui::tokens::{ui_text_md, ui_text_ms, ui_text_sm};
use crate::views::canvas_kit::{Rect, View, muted, toolbar_button};
use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::agent_studio::Urgency;
use okena_core::fleet::{
    CARD_HEADER_H, FleetGraph, FleetRow, Heat, LANE_HEADER_H, LaneBy, NeedItem, ROW_H, Topic,
    TopicKey, lanes, topic_size,
};
use okena_core::theme::ThemeColors;
use std::time::Instant;

/// The rail's width, in pixels.
const RAIL_W: f32 = 300.0;

fn heat_color(heat: Heat, t: &ThemeColors) -> u32 {
    match heat {
        Heat::NeedsYou => t.error,
        Heat::Working => t.term_blue,
        Heat::Waiting => t.warning,
        Heat::Quiet => t.text_muted,
    }
}

fn urgency_color(urgency: Urgency, t: &ThemeColors) -> u32 {
    match urgency {
        Urgency::Blocking => t.error,
        Urgency::Failing => t.warning,
        Urgency::Review => t.term_magenta,
    }
}

fn urgency_label(urgency: Urgency) -> &'static str {
    match urgency {
        Urgency::Blocking => "Blocking",
        Urgency::Failing => "Failing",
        Urgency::Review => "Your turn",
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

        for (column, lane) in lanes(&graph, self.lanes).iter().enumerate() {
            let x = column as f32 * (okena_core::fleet::CARD_W + okena_core::fleet::GAP);
            let (sx, sy) = view.to_screen((x, 0.0));
            let label = match lane.heat {
                Some(_) => lane.label.clone(),
                None => crate::views::host_route::host_name(&lane.label, cx),
            };
            let color = lane.heat.map_or(t.text_muted, |h| heat_color(h, &t));
            layer = layer.child(
                h_flex()
                    .absolute()
                    .left(px(sx))
                    .top(px(sy))
                    .h(px(LANE_HEADER_H * view.zoom))
                    .gap(px(6.0))
                    .items_center()
                    .child(div().size(px(8.0)).rounded_full().bg(rgb(color)))
                    .child(
                        div()
                            .text_size(ui_text_sm(cx))
                            .text_color(rgb(t.text_secondary))
                            .child(label.to_uppercase()),
                    )
                    .child(muted(lane.topics.len().to_string(), &t, cx)),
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
        let layer = layer.child(self.render_toolbar(&graph, view, &t, cx));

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
            .child(layer)
            .child(self.render_rail(&graph, &t, cx))
    }
}

impl FleetView {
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
                            .w(px(48.0 * z))
                            .h(px(4.0 * z))
                            .rounded(px(2.0 * z))
                            .bg(rgb(t.border))
                            .child(
                                div()
                                    .h_full()
                                    .w(px(48.0 * z * fraction))
                                    .rounded(px(2.0 * z))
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

        let mut eyebrow = h_flex().justify_between().items_center().child(
            div()
                .text_size(text(10.0))
                .text_color(rgb(t.text_muted))
                .child(topic.key.kind_label().to_uppercase()),
        );
        if topic.needs > 0 {
            eyebrow = eyebrow.child(
                div()
                    .px(px(6.0 * z))
                    .rounded(px(8.0 * z))
                    .bg(rgb(t.error))
                    .text_size(text(10.0))
                    .text_color(rgb(t.bg_primary))
                    .child(format!("{} needs you", topic.needs)),
            );
        }

        let header = v_flex()
            .h(px(CARD_HEADER_H * z))
            .px(px(12.0 * z))
            .py(px(9.0 * z))
            .gap(px(2.0 * z))
            .child(eyebrow)
            .child(
                div()
                    .truncate()
                    .text_size(text(14.0))
                    .text_color(rgb(t.text_primary))
                    .child(topic.title.clone()),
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

        let folded = topic.heat == Heat::Quiet;
        let mut card = v_flex()
            .id(topic_id("card", &topic.key))
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
            .overflow_hidden()
            .rounded(px(8.0 * z))
            .map(|card| {
                if self.selected.as_ref() == Some(&topic.key) {
                    card.border_2().border_color(rgb(t.border_active))
                } else {
                    card.border_1().border_color(rgb(if topic.needs > 0 {
                        t.error
                    } else {
                        t.border
                    }))
                }
            })
            .bg(rgb(t.bg_secondary))
            .cursor_pointer()
            .child(header);
        if !folded && !dots {
            card = card.child(
                v_flex().border_t_1().border_color(rgb(t.border)).children(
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

    /// One agent on a topic card. Clicking it opens its terminal; **Studio**
    /// opens its studio.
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
                    .text_size(text(11.0))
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
            .pl(px((12.0 + 14.0 * row.depth as f32) * z))
            .pr(px(10.0 * z))
            .gap(px(8.0 * z))
            .items_center()
            .hover(|s| s.bg(rgb(t.bg_hover)))
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(8.0 * z))
                    .rounded_full()
                    .bg(rgb(heat_color(row.heat, t))),
            )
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
                    .text_size(text(11.0))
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
                    .px(px(6.0 * z))
                    .rounded(px(4.0 * z))
                    .border_1()
                    .border_color(rgb(t.border))
                    .hover(|s| s.bg(rgb(t.bg_primary)))
                    .text_size(text(10.5))
                    .text_color(rgb(t.text_secondary))
                    .child("Studio")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                            this.open_studio(&studio, false, cx);
                        }),
                    ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    this.open_session(&session, cx);
                }),
            )
            .into_any_element()
    }

    /// The bar over the canvas: the count, the lanes, fit and auto layout.
    fn render_toolbar(
        &self,
        graph: &FleetGraph,
        view: View,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let agents: usize = graph.topics.iter().map(|t| t.rows.len()).sum();
        let working = graph
            .topics
            .iter()
            .flat_map(|t| &t.rows)
            .filter(|r| r.heat == Heat::Working)
            .count();
        let lanes_button =
            |id: &'static str, label: &'static str, lanes: LaneBy, cx: &mut Context<Self>| {
                let on = self.lanes == lanes;
                toolbar_button(id, label, t, cx)
                    .when(on, |b| b.border_color(rgb(t.border_active)))
                    .on_click(cx.listener(move |this, _, _window, cx| this.set_lanes(lanes, cx)))
            };
        h_flex()
            .absolute()
            .top(px(8.0))
            .left(px(8.0))
            .right(px(8.0))
            .gap(px(6.0))
            .items_center()
            .flex_wrap()
            .child(muted(
                format!(
                    "{} topics · {agents} agents · {working} working",
                    graph.topics.len()
                ),
                t,
                cx,
            ))
            .child(div().flex_1())
            .child(
                div()
                    .w(px(240.0))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        this.filter_key_down(event, window, cx);
                    }))
                    .child(
                        okena_ui::input::input_container(t, None).child(
                            okena_ui::simple_input::SimpleInput::new(&self.filter)
                                .text_size(ui_text_ms(cx)),
                        ),
                    ),
            )
            .child(lanes_button(
                "fleet-lanes-heat",
                "By state",
                LaneBy::Heat,
                cx,
            ))
            .child(lanes_button(
                "fleet-lanes-machine",
                "By machine",
                LaneBy::Machine,
                cx,
            ))
            .child(
                toolbar_button("fleet-fit", "Fit", t, cx)
                    .on_click(cx.listener(|this, _, _window, cx| this.fit(cx))),
            )
            .child(
                toolbar_button("fleet-auto-layout", "Auto layout", t, cx)
                    .on_click(cx.listener(|this, _, _window, cx| this.auto_layout(cx))),
            )
            .child(muted(format!("{:.0}%", view.zoom * 100.0), t, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .into_any_element()
    }

    /// What needs you, across every topic, most urgent first.
    fn render_rail(
        &self,
        graph: &FleetGraph,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title_of = |key: &TopicKey| {
            graph
                .topics
                .iter()
                .find(|topic| &topic.key == key)
                .map(|topic| topic.title.clone())
                .unwrap_or_default()
        };
        let mut rail = v_flex()
            .id("fleet-rail")
            .w(px(RAIL_W))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(rgb(t.border))
            .bg(rgb(t.bg_secondary))
            .p(px(12.0))
            .gap(px(8.0))
            .child(
                h_flex()
                    .gap(px(8.0))
                    .items_center()
                    .child(
                        div()
                            .text_size(ui_text_md(cx))
                            .text_color(rgb(t.text_primary))
                            .child("Needs you"),
                    )
                    .child(muted(graph.needs.len().to_string(), t, cx)),
            );
        if graph.needs.is_empty() {
            rail = rail.child(muted("Nothing waits on you.", t, cx));
        } else {
            rail = rail.child(muted(
                "1–9 opens one · ↑↓←→ Enter for topics · / filters",
                t,
                cx,
            ));
        }
        for (i, need) in graph.needs.iter().enumerate() {
            rail = rail.child(self.render_need(i, need, title_of(&need.topic), t, cx));
        }
        rail.into_any_element()
    }

    fn render_need(
        &self,
        i: usize,
        need: &NeedItem,
        topic: String,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let color = urgency_color(need.urgency, t);
        let session = need.session_id.clone();
        let studio = need.session_id.clone();
        let answer = need.session_id.clone();
        let input = self
            .answering
            .as_ref()
            .filter(|(s, _)| s == &need.session_id)
            .map(|(_, input)| input.clone());
        v_flex()
            .id(SharedString::from(format!(
                "fleet-need-{}",
                need.session_id
            )))
            .p(px(9.0))
            .gap(px(4.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(rgb(color))
            .bg(rgb(t.bg_primary))
            .child(
                h_flex()
                    .gap(px(6.0))
                    .items_center()
                    .child(
                        div()
                            .px(px(4.0))
                            .rounded(px(3.0))
                            .bg(rgb(color))
                            .text_size(ui_text_sm(cx))
                            .text_color(rgb(t.bg_primary))
                            .child((i + 1).to_string()),
                    )
                    .child(
                        div()
                            .text_size(ui_text_sm(cx))
                            .text_color(rgb(t.text_muted))
                            .child(urgency_label(need.urgency).to_uppercase()),
                    ),
            )
            .child(
                div()
                    .truncate()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_primary))
                    .child(format!("{} · {topic}", need.name)),
            )
            .children(need.doing.clone().map(|doing| {
                div()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_secondary))
                    .child(doing)
            }))
            .child(
                h_flex()
                    .gap(px(6.0))
                    .child(
                        toolbar_button(
                            SharedString::from(format!("fleet-need-open-{i}")),
                            "Terminal",
                            t,
                            cx,
                        )
                        .on_click(cx.listener(
                            move |this, _, _window, cx| {
                                this.open_session(&session, cx);
                            },
                        )),
                    )
                    .child(
                        toolbar_button(
                            SharedString::from(format!("fleet-need-studio-{i}")),
                            "Studio",
                            t,
                            cx,
                        )
                        .on_click(cx.listener(
                            move |this, _, _window, cx| {
                                this.open_studio(&studio, false, cx);
                            },
                        )),
                    )
                    .child(
                        toolbar_button(
                            SharedString::from(format!("fleet-need-answer-{i}")),
                            "Answer",
                            t,
                            cx,
                        )
                        .when(input.is_some(), |b| b.border_color(rgb(t.border_active)))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.toggle_answer(&answer, window, cx);
                            },
                        )),
                    ),
            )
            .children(input.map(|input| {
                okena_ui::input::input_container(t, Some(true))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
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
                    }))
                    .child(
                        okena_ui::simple_input::SimpleInput::new(&input).text_size(ui_text_ms(cx)),
                    )
                    .when(self.sending, |box_| box_.opacity(0.6))
            }))
            .into_any_element()
    }
}
