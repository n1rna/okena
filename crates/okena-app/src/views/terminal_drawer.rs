//! A session's live terminal in a drawer beside a canvas (the studio, the
//! fleet), so you can read and type to an agent without leaving the map.
//!
//! The drawer shows the session's agent pane as a real `TerminalPane`, the
//! one its column would show, through the backend of the machine the session
//! is on. The column is not drawn while a canvas covers the main area, so
//! the pane is the terminal's only view meanwhile; closing the drawer hands
//! the terminal back to the column at its own size.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::agent_activity::AgentActivity;
use okena_ui::theme::{theme, with_alpha};
use okena_ui::tokens::{ui_text, ui_text_ms};
use okena_views_sidebar::look;
use okena_views_terminal::layout::terminal_pane::TerminalPane;

use crate::action_dispatch::ActionDispatcher;
use crate::views::agent_session::InfoPanelContext;

/// How wide the drawer opens, and the least and most it can be dragged to.
pub const DEFAULT_WIDTH: f32 = 620.0;
const MIN_WIDTH: f32 = 380.0;
const MAX_FRACTION: f32 = 0.75;

pub enum TerminalDrawerEvent {
    /// The drawer's close button.
    Close,
    /// **Open in column**: leave the canvas for the session's own column.
    OpenColumn(String),
    /// **Studio**: centre a studio on the session.
    OpenStudio(String),
}

impl EventEmitter<TerminalDrawerEvent> for TerminalDrawer {}

pub struct TerminalDrawer {
    ctx: InfoPanelContext,
    project_id: String,
    terminal_id: String,
    pane: Entity<TerminalPane<ActionDispatcher>>,
    /// Whether the header offers **Studio** (it does not inside a studio
    /// already centred on the session).
    offer_studio: bool,
}

impl TerminalDrawer {
    /// A drawer on `project_id`'s agent pane, or `None` when the session has
    /// no terminal or its machine is not connected.
    pub fn open(
        project_id: &str,
        ctx: &InfoPanelContext,
        offer_studio: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let (connection, path, terminal, layout_path) = {
            let ws = ctx.workspace.read(cx);
            let p = ws.project(project_id)?;
            let layout = p.layout.as_ref()?;
            let terminal = layout
                .agent_terminal_id()
                .or_else(|| layout.collect_terminal_ids().into_iter().next())?;
            let layout_path = layout.find_terminal_path(&terminal)?;
            (p.connection_id.clone()?, p.path.clone(), terminal, layout_path)
        };
        let manager = ctx.remote_manager.clone()?;
        let backend: Arc<dyn okena_terminal::backend::TerminalBackend> =
            manager.read(cx).backend_for(&connection)?;
        let dispatcher = ActionDispatcher::Remote {
            connection_id: connection,
            manager,
            workspace: ctx.workspace.clone(),
            focus_manager: ctx.focus_manager.clone(),
            window_id: ctx.window_id,
        };
        let ctx = ctx.clone();
        let project_id = project_id.to_string();
        let drawer = cx.new(|cx| {
            let pane = cx.new(|cx| {
                TerminalPane::new(
                    ctx.workspace.clone(),
                    ctx.focus_manager.clone(),
                    ctx.request_broker.clone(),
                    ctx.window_id,
                    project_id.clone(),
                    path,
                    layout_path,
                    Some(terminal.clone()),
                    false,
                    false,
                    backend,
                    ctx.terminals.clone(),
                    Some(dispatcher),
                    cx,
                )
            });
            cx.observe(&ctx.workspace, |_, _, cx| cx.notify()).detach();
            Self {
                ctx,
                project_id,
                terminal_id: terminal,
                pane,
                offer_studio,
            }
        });
        // Typing goes to the agent straight away.
        let handle = drawer.read(cx).pane.focus_handle(cx);
        window.focus(&handle, cx);
        Some(drawer)
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    /// Put the keyboard back in the terminal.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.pane.focus_handle(cx), cx);
    }

    /// `width` held between the least and most a drawer may be in a main
    /// area `available` wide.
    pub fn clamp_width(width: f32, available: f32) -> f32 {
        width
            .min(available * MAX_FRACTION)
            .max(MIN_WIDTH.min(available * MAX_FRACTION))
    }
}

impl Render for TerminalDrawer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let (name, activity, subtitle) = {
            let ws = self.ctx.workspace.read(cx);
            match ws.project(&self.project_id) {
                Some(p) => (
                    p.name.clone(),
                    crate::views::window::session_activity(ws, &self.ctx.terminals, p)
                        .unwrap_or(AgentActivity::Stopped),
                    p.agent
                        .as_ref()
                        .and_then(|a| a.panes.get(&self.terminal_id))
                        .and_then(|r| r.status.clone())
                        .filter(|s| !s.trim().is_empty()),
                ),
                None => (String::new(), AgentActivity::Stopped, None),
            }
        };
        let color = look::state_color(activity, &t);
        let attention = activity.wants_attention();
        let id = self.project_id.clone();

        let button = |key: &'static str, icon: &'static str, tip: &'static str| {
            div()
                .id(key)
                .debug_selector(move || key.to_string())
                .flex_shrink_0()
                .size(px(26.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(t.bg_hover)))
                .child(svg().path(icon).size(px(14.0)).text_color(rgb(t.text_secondary)))
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
                })
        };

        v_flex()
            .id("terminal-drawer")
            .size_full()
            .min_w_0()
            .bg(rgb(t.bg_primary))
            .border_l_1()
            .border_color(rgb(t.border))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .w_full()
                    .h(okena_ui::tokens::HEADER_HEIGHT)
                    .px(px(10.0))
                    .gap(px(8.0))
                    .items_center()
                    .bg(rgb(t.bg_header))
                    .border_b_1()
                    .border_color(rgb(t.border))
                    .child(look::state_indicator(&format!("drawer-{id}"), activity, color))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .gap(px(8.0))
                                    .items_center()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(ui_text(13.0, cx))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(t.text_primary))
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(6.0))
                                            .rounded(px(4.0))
                                            .bg(with_alpha(color, 0.14))
                                            .text_size(ui_text_ms(cx))
                                            .font_family("monospace")
                                            .text_color(rgb(color))
                                            .when(attention, |d| d.font_weight(FontWeight::MEDIUM))
                                            .child(activity.label()),
                                    ),
                            ),
                    )
                    .when(self.offer_studio, |d| {
                        let id = id.clone();
                        d.child(button("terminal-drawer-studio", "icons/network.svg", "Open its studio").on_click(
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(TerminalDrawerEvent::OpenStudio(id.clone()))
                            }),
                        ))
                    })
                    .child({
                        let id = id.clone();
                        button("terminal-drawer-column", "icons/fullscreen.svg", "Open in its column")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(TerminalDrawerEvent::OpenColumn(id.clone()))
                            }))
                    })
                    .child(
                        button("terminal-drawer-close", "icons/close.svg", "Close the terminal")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalDrawerEvent::Close))),
                    ),
            )
            .children(subtitle.map(|status| {
                div()
                    .flex_shrink_0()
                    .w_full()
                    .px(px(12.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(rgb(t.border))
                    .bg(with_alpha(t.bg_header, 0.5))
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_secondary))
                    .line_clamp(2)
                    .child(status)
            }))
            .child(div().flex_1().min_h_0().w_full().child(self.pane.clone()))
    }
}
