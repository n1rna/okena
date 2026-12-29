//! Drawing the studio: edges on a paint layer, cards over it scaled with the
//! canvas, and what does not move with it — the toolbar, the legend and
//! the wireframe lightbox.
//!
//! Every card is drawn to the size `okena_core::agent_studio::node_size`
//! gives it, part by part (header, progress, image, rows, buttons), so the
//! layout's arithmetic and what is painted agree at any zoom.

use super::{AgentStudio, AgentStudioEvent, StudioPage};
use crate::theme::{theme, with_alpha};
use crate::ui::tokens::{ui_text_md, ui_text_ms, ui_text_sm};
use crate::views::canvas_kit::{Drag, Stroke, View, muted, paint_stroke, toolbar_button};
use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::agent_studio::{
    AGENT, BUTTONS_HEIGHT, CARD_PADDING, EdgeKind, IMAGE_HEIGHT, NodeKind, PROGRESS_HEIGHT,
    StudioGraph, StudioNode, Tone, fit_view, header_height, lane_headers, node_rect, routes,
    row_height,
};
use okena_core::theme::ThemeColors;
use std::time::Duration;

/// Below this zoom a card shows its title only: rows, eyebrows and buttons
/// would be unreadable, and a clean title reads better than a smudge.
const DETAIL_MIN_ZOOM: f32 = 0.5;

fn tone_color(tone: Tone, t: &ThemeColors) -> u32 {
    match tone {
        Tone::Muted => t.text_muted,
        Tone::Live => t.term_blue,
        Tone::Good => t.success,
        Tone::Warn => t.warning,
        Tone::Bad => t.error,
        Tone::Accent => t.term_magenta,
    }
}

/// Each kind's colour: its eyebrow and its legend dot.
fn kind_color(kind: NodeKind, t: &ThemeColors) -> u32 {
    match kind {
        NodeKind::Agent | NodeKind::Run => t.button_primary_bg,
        NodeKind::Worker => t.term_cyan,
        NodeKind::Attention => t.error,
        NodeKind::SubAgent | NodeKind::Peer => t.term_cyan,
        NodeKind::Project | NodeKind::Worktree => t.folder_teal,
        NodeKind::Task => t.term_yellow,
        NodeKind::Spec | NodeKind::Wireframe => t.term_magenta,
        NodeKind::PullRequest | NodeKind::Checks | NodeKind::Loop => t.term_green,
        NodeKind::Tests => t.term_blue,
        NodeKind::TestEnv | NodeKind::Resource => t.folder_orange,
    }
}

/// Each kind's icon, on its card's header tile and its legend chip.
pub(crate) fn kind_icon(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Agent | NodeKind::SubAgent | NodeKind::Peer | NodeKind::Worker => "icons/bot.svg",
        NodeKind::Run => "icons/play.svg",
        NodeKind::Attention => "icons/bell.svg",
        NodeKind::Project => "icons/folder.svg",
        NodeKind::Worktree => "icons/git-branch.svg",
        NodeKind::Task => "icons/kanban.svg",
        NodeKind::Spec => "icons/book-open.svg",
        NodeKind::Wireframe => "icons/layout-grid.svg",
        NodeKind::PullRequest => "icons/git-pull-request.svg",
        NodeKind::Checks => "icons/check.svg",
        NodeKind::Loop => "icons/refresh.svg",
        NodeKind::Tests => "icons/select-all.svg",
        NodeKind::TestEnv => "icons/server.svg",
        NodeKind::Resource => "icons/link.svg",
    }
}

impl Render for AgentStudio {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        if self.project.is_none()
            && let Some(page) = self.render_lone_revision(&t, window, cx)
        {
            return self.with_drawer(page, &t, cx);
        }
        // The spec as a page is the factory's; without it a project's studio
        // is its canvas.
        let factory = okena_views_sidebar::factory_on(self.ctx.client.connection_id(), cx);
        if factory
            && self.page != StudioPage::Map
            && let Some(input) = self.project_input(cx)
        {
            let page = self.render_page(&input, &t, window, cx);
            return self.with_drawer(page, &t, cx);
        }
        let Some((full, graph)) = self.graphs(cx) else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .bg(rgb(t.bg_primary))
                .child(muted("This session is gone.", &t, cx))
                .child(
                    toolbar_button("studio-gone-close", "Close studio", &t, cx)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(AgentStudioEvent::Close))),
                )
                .into_any_element();
        };
        if let Some((input, board)) = self.board(cx) {
            let body = self.render_board(&input, &board, &graph, &t, cx);
            return self.with_drawer(body, &t, cx);
        }
        let at = self.origins(&graph, cx);

        // The first view: everything fitted, once the canvas knows its size.
        if self.view.is_none() {
            let size = self.size();
            if size.0 > 0.0
                && let Some(view) = fit_view(&graph, &at, size)
            {
                self.view = Some(view);
            } else {
                // Painted once to learn the size; fitted on the next frame.
                cx.notify();
            }
        }
        let view = self.view.unwrap_or_default();

        let strokes: Vec<Stroke> = routes(&graph, &at)
            .into_iter()
            .map(|r| Stroke {
                curve: r.curve.map(|p| view.to_screen(p)),
                color: match r.kind {
                    EdgeKind::Attention => tone_color(r.tone, &t),
                    _ if r.tone == Tone::Muted => t.border_active,
                    _ => tone_color(r.tone, &t),
                },
                dashed: r.kind == EdgeKind::Session,
                width: match r.kind {
                    EdgeKind::Attention => 2.0,
                    _ => 1.5,
                } * view.zoom.clamp(0.6, 1.2),
                arrow: r.arrow,
            })
            .collect();

        let bounds = self.bounds.clone();
        let grid_color = with_alpha(t.border, 0.35);
        let grid = view;
        let edge_layer = canvas(
            move |captured, _window, _cx| {
                *bounds.borrow_mut() = captured;
            },
            move |painted, _, window, _cx| {
                paint_dots(window, painted, grid, grid_color);
                for stroke in &strokes {
                    paint_stroke(window, painted.origin, stroke);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let mut layer = div()
            .id("agent-studio")
            .key_context("AgentStudio")
            .track_focus(&self.focus_handle)
            .relative()
            .flex_1()
            .h_full()
            .min_w_0()
            .overflow_hidden()
            .bg(rgb(t.bg_primary))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.escape(window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    this.drag =
                        Drag::pan(this.local(event.position), this.view.unwrap_or_default());
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.drag_to(event.position, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, window, cx| this.end_drag(window, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, window, cx| this.end_drag(window, cx)),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _window, cx| {
                let view = this.view.unwrap_or_default();
                this.view = Some(crate::views::canvas_kit::scrolled(
                    view,
                    event,
                    this.local(event.position),
                ));
                cx.notify();
            }))
            .child(edge_layer);

        if view.zoom >= DETAIL_MIN_ZOOM {
            for header in lane_headers(&graph, &at) {
                let (x, y) = view.to_screen((header.x, header.y));
                layer = layer.child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(header.w * view.zoom))
                        .truncate()
                        .font_family("monospace")
                        .text_size(px(10.5 * view.zoom))
                        .text_color(with_alpha(t.text_muted, 0.85))
                        .child(header.text.to_uppercase()),
                );
            }
        }

        for node in &graph.nodes {
            let Some(origin) = at.get(&node.id) else {
                continue;
            };
            if let Some(urgency) = node.attention {
                layer = layer.child(self.render_pulse(
                    node,
                    *origin,
                    view,
                    tone_color(urgency.tone(), &t),
                ));
            }
            layer = layer.child(self.render_card(node, *origin, view, &t, cx));
        }

        let canvas = layer
            .child(self.render_toolbar(
                &graph,
                view,
                self.project.is_none().then_some(false),
                &t,
                cx,
            ))
            .child(self.render_legend(&full, &graph, &t, cx))
            .children(self.render_lightbox(&t, cx));

        self.with_drawer(canvas.into_any_element(), &t, cx)
    }
}

impl AgentStudio {
    /// Esc: shut what is open on top, one thing a press, then the studio.
    pub(super) fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lightbox.take().is_some() {
            cx.notify();
        } else if self.drawer.is_some() {
            self.close_drawer(window, cx);
        } else if matches!(self.page, StudioPage::Revision(_)) {
            self.leave_revision(cx);
        } else {
            cx.emit(AgentStudioEvent::Close);
        }
    }

    pub(super) fn show_page(&mut self, page: StudioPage, cx: &mut Context<Self>) {
        self.page = page;
        cx.notify();
    }

    /// The page a project studio is on.
    fn render_page(
        &mut self,
        input: &okena_core::project_studio::ProjectStudioInput,
        t: &ThemeColors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let board = okena_core::spec_board::build(input);
        let mut revision = None;
        if let StudioPage::Revision(id) = &self.page
            && let Some(factory) = self.factory(cx)
        {
            revision = factory.revisions.iter().find(|r| r.id == *id).cloned();
            if revision.is_none() {
                self.page = StudioPage::Spec;
            }
        }
        let body = match &revision {
            Some(r) => self.render_revision_page(r, &board, t, window, cx),
            None => self.render_spec_page(input, &board, t, window, cx),
        };
        self.page_shell(body, t, cx)
    }

    /// The revision's page in a studio with no project: over a session's
    /// studio, or on its own. `None` when it shows none; a session's studio
    /// goes back to the session when the revision is gone.
    fn render_lone_revision(
        &mut self,
        t: &ThemeColors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let StudioPage::Revision(id) = &self.page else {
            return None;
        };
        let factory = self.factory(cx);
        let read = factory.is_some();
        let revision = factory.and_then(|f| f.revisions.iter().find(|r| r.id == *id).cloned());
        let Some(revision) = revision else {
            if read && !self.on_its_own() {
                self.page = StudioPage::Spec;
                return None;
            }
            let text = if read {
                "This spec change is gone."
            } else {
                "Reading the spec change"
            };
            let body = v_flex()
                .debug_selector(|| "revision-missing".into())
                .w_full()
                .pt(px(120.0))
                .items_center()
                .gap(px(10.0))
                .child(muted(text, t, cx))
                .child(
                    toolbar_button("revision-missing-back", self.back_label(cx), t, cx)
                        .on_click(cx.listener(|this, _, _, cx| this.leave_revision(cx))),
                );
            return Some(self.page_shell(body.into_any_element(), t, cx));
        };
        let board = self.revision_board(&revision);
        let body = self.render_revision_page(&revision, &board, t, window, cx);
        Some(self.page_shell(body, t, cx))
    }

    /// `body` as a page of the studio, scrolling.
    fn page_shell(
        &mut self,
        body: AnyElement,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // How wide the page is decides its columns, so a new width (the
        // drawer opened) draws it again.
        let bounds = self.bounds.clone();
        let capture = canvas(
            move |captured, window, _cx| {
                let before = bounds.replace(captured);
                if before.size.width != captured.size.width {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        div()
            .id("agent-studio")
            .key_context("AgentStudio")
            .track_focus(&self.focus_handle)
            .relative()
            .flex_1()
            .h_full()
            .min_w_0()
            .overflow_hidden()
            .bg(rgb(okena_ui::factory::page_bg(t)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.escape(window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                }),
            )
            .child(capture)
            .child(
                div()
                    .id("studio-page-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(body),
            )
            .into_any_element()
    }

    /// `canvas` (the map or the board) and, while one is open, the drawer
    /// with an agent's terminal beside it, its left edge dragged to resize.
    pub(super) fn with_drawer(
        &mut self,
        canvas: AnyElement,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(drawer) = self.drawer.clone() else {
            return h_flex().size_full().child(canvas).into_any_element();
        };
        // The canvas and the drawer share the main area; the drawer's left
        // edge drags to resize it.
        let canvas_bounds = *self.bounds.borrow();
        let available = f32::from(canvas_bounds.size.width) + self.drawer_width;
        if f32::from(canvas_bounds.size.width) > 0.0 {
            self.drawer_width = crate::views::terminal_drawer::TerminalDrawer::clamp_width(
                self.drawer_width,
                available,
            );
        }
        let width = self.drawer_width;
        // The main area's right edge: the canvas, the 5 px edge, the drawer.
        let right =
            f32::from(canvas_bounds.origin.x) + f32::from(canvas_bounds.size.width) + 5.0 + width;
        h_flex()
            .size_full()
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, _window, cx| {
                    if this.drawer_resizing {
                        this.drawer_width = right - f32::from(event.position.x);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _window, cx| {
                    if this.drawer_resizing {
                        this.drawer_resizing = false;
                        cx.notify();
                    }
                }),
            )
            .child(canvas)
            .child(
                div()
                    .id("studio-drawer-edge")
                    .flex_shrink_0()
                    .w(px(5.0))
                    .h_full()
                    .cursor_col_resize()
                    .bg(if self.drawer_resizing {
                        rgb(t.border_active)
                    } else {
                        rgb(t.bg_primary)
                    })
                    .hover(|s| s.bg(rgb(t.border_active)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                            this.drawer_resizing = true;
                            cx.notify();
                        }),
                    ),
            )
            .child(div().flex_shrink_0().w(px(width)).h_full().child(drawer))
            .into_any_element()
    }
}

/// A faint dot grid that moves with the canvas, so panning reads as panning.
fn paint_dots(window: &mut Window, bounds: Bounds<Pixels>, view: View, color: Hsla) {
    let step = 28.0 * view.zoom;
    if step < 10.0 {
        return;
    }
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let start_x = view.x.rem_euclid(step);
    let start_y = view.y.rem_euclid(step);
    let dot = (1.6 * view.zoom).clamp(1.0, 2.0);
    let mut y = start_y;
    while y < h {
        let mut x = start_x;
        while x < w {
            window.paint_quad(fill(
                Bounds::new(
                    point(bounds.origin.x + px(x), bounds.origin.y + px(y)),
                    size(px(dot), px(dot)),
                ),
                color,
            ));
            x += step;
        }
        y += step;
    }
}

impl AgentStudio {
    /// The ring that breathes around a card something needs you on.
    fn render_pulse(
        &self,
        node: &StudioNode,
        origin: (f32, f32),
        view: View,
        color: u32,
    ) -> AnyElement {
        let z = view.zoom;
        let r = view.rect_to_screen(node_rect(node, origin));
        let grow = 5.0 * z;
        div()
            .id(SharedString::from(format!("studio-pulse-{}", node.id)))
            .absolute()
            .left(px(r.x - grow))
            .top(px(r.y - grow))
            .w(px(r.w + 2.0 * grow))
            .h(px(r.h + 2.0 * grow))
            .rounded(px(14.0 * z))
            .border_2()
            .border_color(rgb(color))
            .bg(with_alpha(color, 0.08))
            .with_animation(
                SharedString::from(format!("studio-pulse-anim-{}", node.id)),
                Animation::new(Duration::from_millis(1600))
                    .repeat()
                    .with_easing(pulsating_between(0.25, 1.0)),
                |el, delta| el.opacity(delta),
            )
            .into_any_element()
    }

    fn render_card(
        &self,
        node: &StudioNode,
        origin: (f32, f32),
        view: View,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let z = view.zoom;
        let r = view.rect_to_screen(node_rect(node, origin));
        let is_agent = node.kind.is_hero();
        let detail = z >= DETAIL_MIN_ZOOM;
        let pad = CARD_PADDING * z;
        let title_color = if node.empty {
            t.text_muted
        } else {
            t.text_primary
        };

        let body = if !detail {
            // Zoomed far out: the title alone, as large as the card allows,
            // so the canvas still reads as a map.
            v_flex().size_full().justify_center().px(px(pad)).child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px((if is_agent { 22.0 } else { 17.0 } * z).max(7.0)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(title_color))
                    .child(node.title.clone()),
            )
        } else {
            self.render_card_detail(node, r.w, view, t, cx)
        };

        // A quiet surface with a hairline border. What needs you takes its
        // urgency's colour on the border; the agent sits on a faint wash of
        // the primary colour with a stronger border, so the eye lands there.
        let border = match node.attention {
            Some(u) => with_alpha(tone_color(u.tone(), t), 1.0),
            None if is_agent => with_alpha(t.button_primary_bg, 0.55),
            None => with_alpha(t.border, 0.9),
        };
        let id = node.id.clone();
        div()
            .id(SharedString::from(format!("studio-card-{}", node.id)))
            .absolute()
            .left(px(r.x))
            .top(px(r.y))
            .w(px(r.w))
            .h(px(r.h))
            .rounded(px((if is_agent { 14.0 } else { 11.0 }) * z))
            .overflow_hidden()
            .border_1()
            .when(node.attention.is_some(), |d| d.border_2())
            .border_color(border)
            .bg(rgb(if node.empty {
                t.bg_primary
            } else {
                t.bg_secondary
            }))
            .when(is_agent, |d| d.shadow_xl())
            .when(node.empty, |d| d.opacity(0.6))
            .when(!node.empty && !is_agent, |d| d.shadow_md())
            .when(node.action.is_some(), |d| {
                d.cursor_pointer()
                    .hover(|s| s.border_color(rgb(t.border_active)))
            })
            .child(body)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    // The card, not the canvas behind it.
                    cx.stop_propagation();
                    window.focus(&this.focus_handle, cx);
                    this.drag = Drag::card(
                        id.clone(),
                        this.local(event.position),
                        origin,
                        event.modifiers.shift,
                    );
                }),
            )
            .into_any_element()
    }

    /// A card's parts at a readable zoom: header, progress, image, rows,
    /// buttons, each to the height `node_size` gives it.
    fn render_card_detail(
        &self,
        node: &StudioNode,
        width: f32,
        view: View,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Div {
        let z = view.zoom;
        let text = |size: f32| px((size * z).max(4.0));
        let tone = tone_color(node.tone, t);
        let accent = kind_color(node.kind, t);
        let is_agent = node.kind.is_hero();
        let pad = CARD_PADDING * z;

        // ── Header: kind tile, eyebrow and state, title, subtitle ──
        // The state as a pill with a dot, in monospace like the sidebar's
        // meta: `working`, `needs input`, `3/5 passed`.
        let status_chip = node.status.clone().map(|status| {
            h_flex()
                .flex_shrink_0()
                .max_w(px(160.0 * z))
                .items_center()
                .gap(px(5.0 * z))
                .px(px(7.0 * z))
                .h(px((if is_agent { 20.0 } else { 18.0 }) * z))
                .rounded(px(9.0 * z))
                .bg(with_alpha(tone, 0.13))
                .border_1()
                .border_color(with_alpha(tone, 0.28))
                .child(
                    div()
                        .flex_shrink_0()
                        .size(px(6.0 * z))
                        .rounded_full()
                        .bg(rgb(tone)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family("monospace")
                        .text_size(text(if is_agent { 11.5 } else { 10.5 }))
                        .text_color(rgb(tone))
                        .child(status),
                )
        });
        let tile = (if is_agent { 22.0 } else { 18.0 }) * z;
        let header = v_flex()
            .h(px(header_height(node) * z))
            .px(px(pad))
            .pt(px(10.0 * z))
            .gap(px(3.0 * z))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(7.0 * z))
                    .child(
                        div()
                            .flex_shrink_0()
                            .size(px(tile))
                            .rounded(px(5.0 * z))
                            .bg(with_alpha(if node.empty { t.border } else { accent }, 0.16))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                svg()
                                    .path(kind_icon(node.kind))
                                    .size(px(tile * 0.62))
                                    .text_color(rgb(if node.empty {
                                        t.text_muted
                                    } else {
                                        accent
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family("monospace")
                            .text_size(text(10.0))
                            .text_color(rgb(t.text_muted))
                            .child(node.kind.eyebrow().to_uppercase()),
                    )
                    .children(status_chip),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(text(if is_agent { 19.0 } else { 14.0 }))
                    .font_weight(if is_agent {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(rgb(if node.empty {
                        t.text_muted
                    } else {
                        t.text_primary
                    }))
                    .child(node.title.clone()),
            )
            .children(node.subtitle.clone().map(|s| {
                div()
                    .w_full()
                    .truncate()
                    .text_size(text(if is_agent { 12.5 } else { 11.5 }))
                    .text_color(rgb(t.text_muted))
                    .child(s)
            }));

        let mut body = v_flex().w_full().child(header);

        if let Some((done, total)) = node.progress {
            let fraction = if total == 0 {
                0.0
            } else {
                done as f32 / total as f32
            };
            let inner = (width - 2.0 * pad).max(0.0);
            body = body.child(
                h_flex()
                    .h(px(PROGRESS_HEIGHT * z))
                    .px(px(pad))
                    .items_center()
                    .gap(px(6.0 * z))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .h(px(5.0 * z))
                            .rounded(px(3.0 * z))
                            .bg(with_alpha(t.border, 0.6))
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top_0()
                                    .h_full()
                                    .w(px((inner - 44.0 * z).max(0.0) * fraction))
                                    .rounded(px(3.0 * z))
                                    .bg(rgb(tone)),
                            ),
                    )
                    .child(
                        div()
                            .w(px(38.0 * z))
                            .font_family("monospace")
                            .text_size(text(10.5))
                            .text_color(rgb(t.text_secondary))
                            .child(format!("{done}/{total}")),
                    ),
            );
        }

        if let Some(screen) = &node.image {
            let image = self.images.get(screen);
            let frame = div()
                .mx(px(pad))
                .h(px((IMAGE_HEIGHT - 8.0) * z))
                .mb(px(8.0 * z))
                .rounded(px(6.0 * z))
                .overflow_hidden()
                .border_1()
                .border_color(rgb(t.border))
                .bg(rgb(t.bg_primary))
                .flex()
                .items_center()
                .justify_center();
            body = body.child(match image.and_then(|i| i.image.clone()) {
                Some(image) => frame
                    .child(img(image).size_full().object_fit(ObjectFit::Cover))
                    .into_any_element(),
                None => frame
                    .child(
                        div()
                            .text_size(text(11.5))
                            .text_color(rgb(t.text_muted))
                            .child(if image.is_some_and(|i| i.failed) {
                                "Could not read the image"
                            } else {
                                "Loading…"
                            }),
                    )
                    .into_any_element(),
            });
        }

        for (i, row) in node.rows.iter().enumerate() {
            body = body.child(self.render_row(node, i, row, view, t, cx));
        }
        if !node.buttons.is_empty() {
            let mut bar = h_flex()
                .h(px(BUTTONS_HEIGHT * z))
                .px(px(pad))
                .items_center()
                .gap(px(6.0 * z))
                .overflow_hidden();
            for (i, (label, action)) in node.buttons.iter().enumerate() {
                let primary = i == 0 && node.kind == NodeKind::Attention;
                let action = action.clone();
                bar = bar.child(
                    div()
                        .id(SharedString::from(format!("studio-btn-{}-{i}", node.id)))
                        .flex_shrink_0()
                        .h(px(24.0 * z))
                        .flex()
                        .items_center()
                        .px(px(10.0 * z))
                        .rounded(px(6.0 * z))
                        .when(primary, |d| {
                            d.bg(rgb(t.button_primary_bg))
                                .text_color(rgb(t.button_primary_fg))
                        })
                        .when(!primary, |d| {
                            d.bg(with_alpha(t.bg_primary, 0.6))
                                .border_1()
                                .border_color(rgb(t.border))
                                .text_color(rgb(t.text_primary))
                                .hover(|s| s.bg(rgb(t.bg_hover)).border_color(rgb(t.border_active)))
                        })
                        .text_size(text(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .child(label.clone())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.act(action.clone(), window, cx);
                            }),
                        ),
                );
            }
            body = body.child(bar);
        }
        body
    }

    fn render_row(
        &self,
        node: &StudioNode,
        index: usize,
        row: &okena_core::agent_studio::NodeRow,
        view: View,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let z = view.zoom;
        let text = |size: f32| px((size * z).max(4.0));
        let color = tone_color(row.tone, t);
        let is_agent = node.kind.is_hero();
        let (font, line) = if is_agent {
            (13.5, 18.0)
        } else if node.compact {
            (11.5, 15.0)
        } else {
            (12.5, 16.5)
        };
        let height = row_height(node, row) * z;
        let row_id = SharedString::from(format!("studio-row-{}-{index}", node.id));
        let mut el = h_flex()
            .id(row_id.clone())
            .group(row_id.clone())
            .h(px(height))
            .mx(px(CARD_PADDING * z * 0.5))
            .px(px(CARD_PADDING * z * 0.5))
            .gap(px(7.0 * z))
            .rounded(px(4.0 * z))
            .when(row.tall, |d| d.items_start().pt(px(3.0 * z)))
            .when(!row.tall, |d| d.items_center())
            .when(row.highlight, |d| {
                d.bg(with_alpha(t.button_primary_bg, 0.14))
            })
            .child(
                div()
                    .flex_shrink_0()
                    .when(row.tall, |d| d.mt(px((line - 7.0) / 2.0 * z)))
                    .size(px(7.0 * z))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(color))
                    .bg(with_alpha(color, 0.35)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(text(font))
                    .line_height(px(line * z))
                    // One line ends in an ellipsis; a tall row in two.
                    .when(!row.tall, |d| d.truncate())
                    .when(row.tall, |d| d.line_clamp(2).text_ellipsis())
                    .text_color(rgb(if row.highlight || row.action.is_some() {
                        t.text_primary
                    } else {
                        t.text_secondary
                    }))
                    .when(row.highlight, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(row.text.clone()),
            )
            .children(row.detail.clone().filter(|d| !d.is_empty()).map(|d| {
                div()
                    .flex_shrink_0()
                    .max_w(px(150.0 * z))
                    .truncate()
                    .font_family("monospace")
                    .text_size(text(font - 2.0))
                    .text_color(rgb(t.text_muted))
                    .child(d)
            }))
            // A worktree's Diff and Hide: shown on the line's hover.
            .children(row.buttons.iter().enumerate().map(|(i, (label, action))| {
                let action = action.clone();
                div()
                    .id(SharedString::from(format!("{row_id}-btn-{i}")))
                    .flex_shrink_0()
                    .px(px(5.0 * z))
                    .rounded(px(4.0 * z))
                    .border_1()
                    .border_color(rgb(t.border))
                    .bg(rgb(t.bg_primary))
                    .text_size(text(font - 2.0))
                    .text_color(rgb(t.text_secondary))
                    .cursor_pointer()
                    .opacity(0.0)
                    .group_hover(row_id.clone(), |s| s.opacity(1.0))
                    .hover(|s| s.bg(rgb(t.bg_hover)))
                    .child(label.clone())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.act(action.clone(), window, cx);
                        }),
                    )
            }));
        if let Some(action) = row.action.clone() {
            el = el
                .cursor_pointer()
                .hover(|s| s.bg(rgb(t.bg_hover)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.act(action.clone(), window, cx);
                    }),
                );
        }
        el.into_any_element()
    }

    /// Two floating bars: on the left Back, what the studio is on and how
    /// its work stands; on the right zoom, Fit, Auto layout, help and Close.
    /// `board`: `Some(true)` on the board, `Some(false)` on the map of a
    /// studio that has a board, `None` where there is none (a project's).
    pub(super) fn render_toolbar(
        &self,
        graph: &StudioGraph,
        view: View,
        board: Option<bool>,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::views::canvas_kit::{bar_divider, floating_bar, toolbar_icon};
        let centre = graph.node(AGENT);
        let name = centre.map(|n| n.title.clone()).unwrap_or_default();
        let centre_icon = centre
            .map(|n| kind_icon(n.kind))
            .unwrap_or("icons/network.svg");
        let asks = graph.needing();

        // How the work around the centre stands, by the tones of its cards:
        // what is failing, waiting, under way and good, each with a count.
        let count = |tone: Tone| {
            graph
                .nodes
                .iter()
                .filter(|n| !n.empty && n.kind != NodeKind::Attention && n.tone == tone)
                .count()
        };
        let summary: Vec<AnyElement> = [
            (Tone::Bad, "failing"),
            (Tone::Warn, "waiting"),
            (Tone::Live, "under way"),
            (Tone::Good, "good"),
        ]
        .into_iter()
        .filter_map(|(tone, label)| {
            let n = count(tone);
            (n > 0).then(|| {
                let color = tone_color(tone, t);
                h_flex()
                    .id(SharedString::from(format!("studio-summary-{label}")))
                    .flex_shrink_0()
                    .gap(px(5.0))
                    .px(px(6.0))
                    .items_center()
                    .child(div().size(px(7.0)).rounded_full().bg(rgb(color)))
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
        let has_summary = !summary.is_empty();

        let left = floating_bar(t)
            .when(!self.history.is_empty(), |bar| {
                bar.child(
                    toolbar_icon("studio-back", "icons/arrow-left.svg", "Back", t)
                        .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                )
                .child(bar_divider(t))
            })
            .child(
                h_flex()
                    .px(px(6.0))
                    .gap(px(7.0))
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
                                    .path(centre_icon)
                                    .size(px(12.0))
                                    .text_color(rgb(t.button_primary_bg)),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("monospace")
                            .text_size(crate::ui::tokens::ui_text(10.5, cx))
                            .text_color(rgb(t.text_muted))
                            .child("STUDIO"),
                    )
                    .child(
                        div()
                            .max_w(px(320.0))
                            .truncate()
                            .text_size(ui_text_md(cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_primary))
                            .child(name),
                    ),
            )
            .when(asks > 0, |bar| {
                bar.child(bar_divider(t)).child(
                    h_flex()
                        .flex_shrink_0()
                        .h(px(22.0))
                        .px(px(8.0))
                        .gap(px(5.0))
                        .items_center()
                        .rounded(px(6.0))
                        .bg(rgb(t.warning))
                        .child(
                            svg()
                                .path("icons/bell.svg")
                                .size(px(11.0))
                                .text_color(rgb(t.bg_primary)),
                        )
                        .child(
                            div()
                                .text_size(ui_text_ms(cx))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(t.bg_primary))
                                .child(format!(
                                    "{asks} need{} you",
                                    if asks == 1 { "s" } else { "" }
                                )),
                        ),
                )
            })
            .when(has_summary, |bar| {
                bar.child(bar_divider(t)).children(summary)
            })
            .children(self.reading.then(|| {
                div()
                    .px(px(6.0))
                    .child(okena_views_sidebar::look::state_indicator(
                        "studio-reading",
                        okena_core::agent_activity::AgentActivity::Working,
                        t.text_muted,
                    ))
            }))
            .children(self.error.clone().map(|e| {
                div()
                    .px(px(6.0))
                    .max_w(px(300.0))
                    .truncate()
                    .text_size(ui_text_sm(cx))
                    .text_color(rgb(t.warning))
                    .child(e)
            }));

        let on_board = board == Some(true);
        let mode =
            |id: &'static str, label: &'static str, to_board: bool, cx: &mut Context<Self>| {
                let on = board == Some(to_board);
                toolbar_button(id, label, t, cx)
                    .when(on, |b| {
                        b.bg(rgb(t.bg_selection)).text_color(rgb(t.text_primary))
                    })
                    .when(!on, |b| b.text_color(rgb(t.text_secondary)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.board_choice = Some(to_board);
                        cx.notify();
                    }))
            };
        let modes = board.map(|_| {
            (
                mode("studio-mode-board", "Board", true, cx),
                mode("studio-mode-map", "Map", false, cx),
            )
        });
        let zoom_to = |factor: f32| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _window, cx| {
                let (w, h) = this.size();
                let view = this.view.unwrap_or_default();
                this.view = Some(view.zoomed_at(factor, (w / 2.0, h / 2.0)));
                cx.notify();
            })
        };
        let factory = okena_views_sidebar::factory_on(self.ctx.client.connection_id(), cx);
        let right = floating_bar(t)
            .when_some(modes, |bar, (board_button, map_button)| {
                bar.child(board_button).child(map_button).child(bar_divider(t))
            })
            .when(self.project.is_some() && factory, |bar| {
                bar.child(
                    toolbar_button("studio-spec", "Spec", t, cx)
                        .debug_selector(|| "studio-spec".into())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_page(StudioPage::Spec, cx)
                        })),
                )
                .child(bar_divider(t))
            })
            .when(!on_board, |bar| {
                bar.child(toolbar_icon("studio-zoom-out", "icons/minimize.svg", "Zoom out", t).on_click(zoom_to(1.0 / 1.2)))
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
                    .child(toolbar_icon("studio-zoom-in", "icons/plus.svg", "Zoom in", t).on_click(zoom_to(1.2)))
                    .child(bar_divider(t))
                    .child(
                        toolbar_button("studio-fit", "Fit", t, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.fit(cx))),
                    )
                    .child(
                        toolbar_button("studio-auto", "Auto layout", t, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.auto_layout(cx))),
                    )
                    .child(bar_divider(t))
            })
            .child(toolbar_icon(
                "studio-help",
                "icons/keyboard.svg",
                "Click an agent to open its terminal beside the map · drag a card to move it · scroll to pan · ⌘/Ctrl-scroll to zoom · Esc closes",
                t,
            ))
            .child({
                // Back to the view it was opened from (`← Fleet`) says so;
                // a plain close is the cross.
                let label = self.close_label(cx);
                let close = if label == "Close" {
                    toolbar_icon("studio-close", "icons/close.svg", "Close the studio (Esc)", t)
                } else {
                    toolbar_button("studio-close", label, t, cx)
                };
                close.on_click(cx.listener(|_, _, _, cx| cx.emit(AgentStudioEvent::Close)))
            });

        h_flex()
            .absolute()
            .top(px(12.0))
            .left(px(12.0))
            .right(px(12.0))
            .justify_between()
            .items_start()
            .gap(px(8.0))
            // Clicks here are for the toolbar, not a pan of the canvas.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(left.min_w_0().flex_shrink(1.0))
            .child(right.flex_shrink_0())
            .into_any_element()
    }

    /// Every kind with its colour; clicking one hides or shows it. The agent
    /// and what needs you always show. A kind with nothing in it is greyed
    /// out, and says on hover what would appear.
    fn render_legend(
        &self,
        full: &StudioGraph,
        graph: &StudioGraph,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let empty = full.empty_kinds();
        let mut kinds: Vec<NodeKind> = graph
            .nodes
            .iter()
            .filter(|n| !n.empty)
            .map(|n| n.kind)
            .chain(self.hidden.iter().copied())
            // Kinds with nothing to show only once asked for: listed always,
            // they wrapped the legend over the cards.
            .chain(empty.iter().filter(|_| self.show_empty).map(|(k, _)| *k))
            .collect();
        kinds.sort();
        kinds.dedup();
        let mut legend = h_flex()
            .gap(px(2.0))
            .max_w_full()
            .overflow_hidden()
            .items_center()
            .p(px(4.0))
            .rounded(px(10.0))
            .bg(with_alpha(t.bg_secondary, 0.96))
            .border_1()
            .border_color(rgb(t.border))
            .shadow_lg();
        for kind in kinds {
            let note = empty
                .iter()
                .find(|(k, _)| *k == kind)
                .map(|(_, note)| note.clone());
            let is_empty = note.is_some();
            let hidden = self.hidden.contains(&kind);
            let color = if is_empty {
                t.border
            } else {
                kind_color(kind, t)
            };
            let mut chip = div()
                .id(SharedString::from(format!("studio-legend-{kind:?}")))
                .flex()
                .items_center()
                .gap(px(6.0))
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .when(hidden || is_empty, |d| d.opacity(0.45))
                .child(
                    svg()
                        .path(kind_icon(kind))
                        .size(px(12.0))
                        .text_color(rgb(color)),
                )
                .child(
                    div()
                        .text_size(ui_text_sm(cx))
                        .text_color(rgb(if is_empty {
                            t.text_muted
                        } else {
                            t.text_secondary
                        }))
                        .when(hidden, |d| d.line_through())
                        .child(kind.label()),
                );
            if let Some(note) = note {
                chip = chip.tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(note.clone()).build(window, cx)
                });
            } else if kind.hideable() {
                chip = chip
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(t.bg_hover)))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_kind(kind, cx)));
            }
            legend = legend.child(chip);
        }
        if !empty.is_empty() {
            legend = legend.child(
                toolbar_button(
                    "studio-empty-toggle",
                    if self.show_empty {
                        "Hide empty".to_string()
                    } else {
                        format!("+{} empty", empty.len())
                    },
                    t,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_empty(cx))),
            );
        }
        h_flex()
            .absolute()
            .bottom(px(12.0))
            .left(px(12.0))
            .right(px(12.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(legend)
            .into_any_element()
    }

    /// A wireframe shown large over the canvas; a click anywhere closes it.
    fn render_lightbox(&self, t: &ThemeColors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.lightbox.clone()?;
        let image = self.images.get(&key).and_then(|i| i.image.clone());
        let records = self.wireframe_records(cx);
        let (record, screen) = records.iter().find_map(|r| {
            r.screens
                .iter()
                .find(|s| okena_core::agent_studio::wireframe_image_key(&r.id, &s.name) == key)
                .map(|s| (r, s))
        })?;
        let jsx = screen.source.clone();
        // Every screen of the wireframe, to page through.
        let keys: Vec<String> = record
            .screens
            .iter()
            .filter(|s| s.image.is_some())
            .map(|s| okena_core::agent_studio::wireframe_image_key(&record.id, &s.name))
            .collect();
        let at = keys.iter().position(|k| *k == key).unwrap_or(0);
        let neighbour = |step: isize| {
            let n = keys.len() as isize;
            (n > 1).then(|| keys[((at as isize + step).rem_euclid(n)) as usize].clone())
        };
        use okena_core::agent_studio::StudioAction;
        let mut actions: Vec<(String, StudioAction)> = Vec::new();
        if let Some(prev) = neighbour(-1) {
            actions.push(("‹ Previous".into(), StudioAction::OpenWireframe(prev)));
        }
        if let Some(next) = neighbour(1) {
            actions.push(("Next ›".into(), StudioAction::OpenWireframe(next)));
        }
        if record.status != okena_core::wireframe::WireframeStatus::Approved {
            actions.push((
                "Approve".into(),
                StudioAction::ReviewWireframe {
                    id: record.id.clone(),
                    approve: true,
                },
            ));
        }
        actions.push((
            "Request changes".into(),
            StudioAction::ReviewWireframe {
                id: record.id.clone(),
                approve: false,
            },
        ));
        if screen.pen.is_some() || screen.source.is_some() {
            actions.push((
                "Open in OpenPencil".into(),
                StudioAction::OpenInPencil {
                    id: record.id.clone(),
                    screen: screen.name.clone(),
                },
            ));
        }
        let title = format!(
            "{} · {} · rev {} · {}",
            record.title,
            screen.title.clone().unwrap_or_else(|| screen.name.clone()),
            record.revision,
            record.status.label()
        );
        let buttons = h_flex()
            .gap(px(6.0))
            .children(actions.into_iter().enumerate().map(|(i, (label, action))| {
                div()
                    .id(SharedString::from(format!("studio-lightbox-btn-{i}")))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .bg(rgb(t.bg_secondary))
                    .border_1()
                    .border_color(rgb(t.border))
                    .text_color(rgb(t.text_primary))
                    .hover(|s| s.bg(rgb(t.bg_hover)))
                    .text_size(ui_text_sm(cx))
                    .cursor_pointer()
                    .child(label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.act(action.clone(), window, cx);
                        }),
                    )
            }));
        Some(
            v_flex()
                .id("studio-lightbox")
                .absolute()
                .inset_0()
                .p(px(36.0))
                .gap(px(10.0))
                .bg(with_alpha(0x000000, 0.72))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.lightbox = None;
                        cx.notify();
                    }),
                )
                .child(
                    h_flex()
                        .gap(px(10.0))
                        .items_center()
                        .child(
                            div()
                                .text_size(ui_text_md(cx))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xffffff))
                                .child(title),
                        )
                        .children(jsx.map(|j| {
                            div()
                                .text_size(ui_text_sm(cx))
                                .text_color(rgb(0xcccccc))
                                .child(format!("drawn from {j}"))
                        }))
                        .child(div().flex_1())
                        .child(buttons)
                        .child(
                            div()
                                .text_size(ui_text_sm(cx))
                                .text_color(rgb(0xcccccc))
                                .child("· click or Esc to close"),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .rounded(px(8.0))
                        .overflow_hidden()
                        .bg(rgb(t.bg_primary))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(match image {
                            Some(image) => img(image)
                                .size_full()
                                .object_fit(ObjectFit::Contain)
                                .into_any_element(),
                            None => muted("Loading…", t, cx).into_any_element(),
                        }),
                )
                .into_any_element(),
        )
    }
}
