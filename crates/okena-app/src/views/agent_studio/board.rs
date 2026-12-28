//! Drawing the studio's Board (`okena_core::studio_board`): the session on
//! top, what it needs from you, then one row per ticket read across —
//! ticket, agents, pull requests, CI — grouped by how they stand.

use super::AgentStudio;
use crate::theme::with_alpha;
use crate::ui::tokens::{ui_text, ui_text_md, ui_text_ms};
use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::agent_activity::AgentActivity;
use okena_core::agent_studio::{StudioAction, StudioGraph, StudioInput};
use okena_core::api::{CiStatus, MergeState, PrState, ReviewDecision};
use okena_core::studio_board::{Board, BoardAgent, BoardPr, BoardRow, RowRank, task_state_label};
use okena_core::tasks::TaskState;
use okena_core::theme::ThemeColors;
use okena_views_sidebar::look;

/// The share of a row each column takes: ticket, agents, PRs, CI.
const COLUMNS: [f32; 4] = [0.30, 0.28, 0.24, 0.18];

fn rank_color(rank: RowRank, t: &ThemeColors) -> u32 {
    match rank {
        RowRank::NeedsYou => t.warning,
        RowRank::Working => t.success,
        RowRank::Open => t.term_blue,
        RowRank::Done => t.text_muted,
    }
}

fn task_color(state: TaskState, t: &ThemeColors) -> u32 {
    match state {
        TaskState::InProgress => t.term_blue,
        TaskState::InReview => t.term_magenta,
        TaskState::Done => t.success,
        TaskState::Canceled => t.text_muted,
        _ => t.text_muted,
    }
}

fn pr_color(pr: &BoardPr, t: &ThemeColors) -> u32 {
    match pr.state {
        Some(PrState::Merged) => t.term_magenta,
        Some(PrState::Closed) => t.error,
        Some(PrState::Draft) => t.text_muted,
        _ if pr.merge == Some(MergeState::Conflicting) => t.error,
        _ => t.success,
    }
}

/// A small pill: `text` in `color` on a faint wash of it.
fn pill(text: impl Into<SharedString>, color: u32, cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .px(px(6.0))
        .h(px(18.0))
        .flex()
        .items_center()
        .rounded(px(5.0))
        .bg(with_alpha(color, 0.13))
        .font_family("monospace")
        .text_size(ui_text(10.5, cx))
        .text_color(rgb(color))
        .child(text.into())
}

impl AgentStudio {
    pub(super) fn render_board(
        &mut self,
        input: &StudioInput,
        board: &Board,
        graph: &StudioGraph,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bounds = self.bounds.clone();
        // The board's size, for the drawer's width, like the map's.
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

        let mut sections: Vec<AnyElement> = Vec::new();
        for rank in [
            RowRank::NeedsYou,
            RowRank::Working,
            RowRank::Open,
            RowRank::Done,
        ] {
            let rows: Vec<&BoardRow> = board.rows.iter().filter(|r| r.rank == rank).collect();
            if rows.is_empty() {
                continue;
            }
            let folded = rank == RowRank::Done && !self.done_open;
            sections.push(self.render_section_heading(rank, rows.len(), folded, t, cx));
            if !folded {
                for row in rows {
                    sections.push(self.render_board_row(row, t, cx));
                }
            }
        }
        if !board.loose_agents.is_empty() || !board.loose_prs.is_empty() {
            sections.push(self.render_loose(board, t, cx));
        }

        let body = v_flex()
            .id("studio-board-scroll")
            .size_full()
            .overflow_y_scroll()
            .px(px(20.0))
            .pt(px(60.0))
            .pb(px(24.0))
            .gap(px(8.0))
            .child(self.render_board_header(input, board, t, cx))
            .when(!board.rows.is_empty(), |d| {
                d.child(self.render_column_heads(t, cx))
            })
            .children(sections)
            .when(board.rows.is_empty(), |d| {
                d.child(
                    div()
                        .pt(px(24.0))
                        .text_size(ui_text_md(cx))
                        .text_color(rgb(t.text_muted))
                        .child("No tickets yet: the Map shows everything else around this agent."),
                )
            });

        div()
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
                if event.keystroke.key != "escape" {
                    return;
                }
                cx.stop_propagation();
                if this.lightbox.take().is_some() {
                    cx.notify();
                } else if this.drawer.is_some() {
                    this.close_drawer(window, cx);
                } else {
                    cx.emit(super::AgentStudioEvent::Close);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                }),
            )
            .child(capture)
            .child(body)
            .child(self.render_toolbar(graph, self.view.unwrap_or_default(), Some(true), t, cx))
            .into_any_element()
    }

    /// The session itself: its state, what it works on, what it last said,
    /// and its question with **Answer** when it asks one; then the counts.
    fn render_board_header(
        &self,
        input: &StudioInput,
        board: &Board,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = &input.agent;
        let activity = a.activity.unwrap_or(AgentActivity::Stopped);
        let color = look::state_color(activity, t);
        let id = a.project_id.clone();
        let meta: Vec<String> = [
            a.agent.clone().map(|cmd| {
                a.model
                    .clone()
                    .map_or(cmd.clone(), |m| format!("{cmd} · {m}"))
            }),
            a.branch.clone(),
            a.usage.clone(),
            (!a.idle.is_empty()).then(|| format!("idle {}", a.idle)),
        ]
        .into_iter()
        .flatten()
        .collect();

        let count_of = |rank: RowRank, cx: &App| {
            let n = board.count(rank);
            (n > 0).then(|| {
                h_flex()
                    .gap(px(6.0))
                    .items_center()
                    .child(
                        div()
                            .size(px(7.0))
                            .rounded_full()
                            .bg(rgb(rank_color(rank, t))),
                    )
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_secondary))
                            .child(format!("{n} {}", rank.label().to_lowercase())),
                    )
            })
        };
        let counts: Vec<_> = [
            RowRank::NeedsYou,
            RowRank::Working,
            RowRank::Open,
            RowRank::Done,
        ]
        .into_iter()
        .filter_map(|rank| count_of(rank, cx))
        .collect();

        v_flex()
            .w_full()
            .gap(px(10.0))
            .p(px(16.0))
            .rounded(px(12.0))
            .bg(rgb(t.bg_secondary))
            .border_1()
            .border_color(if activity.wants_attention() {
                with_alpha(t.warning, 0.7)
            } else {
                with_alpha(t.border, 1.0)
            })
            .child(
                h_flex()
                    .gap(px(10.0))
                    .items_center()
                    .child(look::state_indicator(
                        &format!("board-centre-{id}"),
                        activity,
                        color,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(ui_text(18.0, cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_primary))
                            .child(a.name.clone()),
                    )
                    .child(pill(activity.label(), color, cx))
                    .child(div().flex_1())
                    .child(self.board_button(
                        "board-centre-terminal",
                        "icons/terminal.svg",
                        "Terminal",
                        StudioAction::FocusSession(id.clone()),
                        false,
                        t,
                        cx,
                    )),
            )
            .children(a.subject.clone().map(|s| {
                div()
                    .text_size(ui_text_md(cx))
                    .text_color(rgb(t.text_secondary))
                    .line_clamp(2)
                    .child(s)
            }))
            .when(!meta.is_empty(), |d| {
                d.child(
                    div()
                        .truncate()
                        .font_family("monospace")
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_muted))
                        .child(meta.join("  ·  ")),
                )
            })
            .children(a.status.clone().filter(|s| !s.trim().is_empty()).map(|s| {
                div()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_secondary))
                    .line_clamp(3)
                    .child(s)
            }))
            .children(a.question.clone().map(|q| {
                h_flex()
                    .gap(px(10.0))
                    .items_center()
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(with_alpha(t.warning, 0.10))
                    .border_1()
                    .border_color(with_alpha(t.warning, 0.4))
                    .child(
                        svg()
                            .path("icons/bell.svg")
                            .size(px(14.0))
                            .text_color(rgb(t.warning)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(ui_text_md(cx))
                            .text_color(rgb(t.text_primary))
                            .line_clamp(3)
                            .child(q),
                    )
                    .child(self.board_button(
                        "board-centre-answer",
                        "icons/edit.svg",
                        "Answer",
                        StudioAction::Answer,
                        true,
                        t,
                        cx,
                    ))
            }))
            .child(
                h_flex()
                    .gap(px(16.0))
                    .items_center()
                    .pt(px(2.0))
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_muted))
                            .child(format!("{} tickets", board.rows.len())),
                    )
                    .children(counts),
            )
            .into_any_element()
    }

    /// A button on the board that does `action`.
    #[allow(clippy::too_many_arguments)]
    fn board_button(
        &self,
        id: impl Into<SharedString>,
        icon: &'static str,
        label: &'static str,
        action: StudioAction,
        primary: bool,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id: SharedString = id.into();
        h_flex()
            .id(id)
            .flex_shrink_0()
            .h(px(26.0))
            .px(px(10.0))
            .gap(px(6.0))
            .items_center()
            .rounded(px(7.0))
            .cursor_pointer()
            .when(primary, |d| {
                d.bg(rgb(t.button_primary_bg))
                    .hover(|s| s.bg(rgb(t.button_primary_hover)))
            })
            .when(!primary, |d| {
                d.border_1()
                    .border_color(rgb(t.border))
                    .hover(|s| s.bg(rgb(t.bg_hover)))
            })
            .child(svg().path(icon).size(px(12.0)).text_color(rgb(if primary {
                t.button_primary_fg
            } else {
                t.text_secondary
            })))
            .child(
                div()
                    .text_size(ui_text_ms(cx))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if primary {
                        t.button_primary_fg
                    } else {
                        t.text_primary
                    }))
                    .child(label),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.act(action.clone(), window, cx)))
    }

    fn render_column_heads(&self, t: &ThemeColors, cx: &App) -> AnyElement {
        let head = |label: &'static str, share: f32| {
            div()
                .w(relative(share))
                .min_w_0()
                .px(px(12.0))
                .child(look::section_label(label, cx))
        };
        h_flex()
            .w_full()
            .pt(px(10.0))
            .child(head("Ticket", COLUMNS[0]))
            .child(head("Agents", COLUMNS[1]))
            .child(head("Pull requests", COLUMNS[2]))
            .child(head("CI", COLUMNS[3]))
            .border_b_1()
            .border_color(with_alpha(t.border, 0.6))
            .pb(px(6.0))
            .into_any_element()
    }

    fn render_section_heading(
        &self,
        rank: RowRank,
        count: usize,
        folded: bool,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let color = rank_color(rank, t);
        h_flex()
            .id(SharedString::from(format!(
                "board-section-{}",
                rank.label()
            )))
            .pt(px(10.0))
            .gap(px(8.0))
            .items_center()
            .child(div().size(px(7.0)).rounded_full().bg(rgb(color)))
            .child(look::section_label(rank.label(), cx).text_color(rgb(color)))
            .child(
                div()
                    .font_family("monospace")
                    .text_size(ui_text(10.5, cx))
                    .text_color(rgb(t.text_muted))
                    .child(count.to_string()),
            )
            .when(rank == RowRank::Done, |d| {
                d.cursor_pointer()
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(ui_text(10.5, cx))
                            .text_color(rgb(t.text_muted))
                            .child(if folded { "show" } else { "hide" }),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.done_open = !this.done_open;
                        cx.notify();
                    }))
            })
            .into_any_element()
    }

    /// One ticket, read across: the ticket, its agents, its PRs, its CI;
    /// under them what on it waits on you.
    fn render_board_row(
        &self,
        row: &BoardRow,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let needs = row.rank == RowRank::NeedsYou;
        let done = row.rank == RowRank::Done;
        let cell = |share: f32| {
            v_flex()
                .w(relative(share))
                .min_w_0()
                .px(px(12.0))
                .py(px(10.0))
                .gap(px(6.0))
        };

        // The ticket.
        let ticket = {
            let url = row.url.clone();
            cell(COLUMNS[0])
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .items_center()
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family("monospace")
                                .text_size(ui_text_ms(cx))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(t.term_yellow))
                                .child(row.key.clone()),
                        )
                        .children(
                            row.state
                                .map(|s| pill(task_state_label(s), task_color(s, t), cx)),
                        ),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("board-ticket-{}", row.key)))
                        .text_size(ui_text_md(cx))
                        .text_color(rgb(t.text_primary))
                        .line_clamp(2)
                        .when(url.is_some(), |d| {
                            d.cursor_pointer()
                                .hover(|s| s.text_color(rgb(t.button_primary_bg)))
                        })
                        .child(row.title.clone())
                        .on_click(move |_, _, cx| {
                            if let Some(url) = &url {
                                cx.open_url(url);
                            }
                        }),
                )
        };

        // Its agents.
        let agents = {
            let mut c = cell(COLUMNS[1]);
            if row.agents.is_empty() {
                c = c.child(
                    div()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_muted))
                        .child("no agent"),
                );
            }
            for a in &row.agents {
                c = c.child(self.render_board_agent(&row.key, a, t, cx));
            }
            c
        };

        // Its PRs.
        let prs = {
            let mut c = cell(COLUMNS[2]);
            if row.prs.is_empty() {
                c = c.child(
                    div()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_muted))
                        .child("no PR"),
                );
            }
            for (i, pr) in row.prs.iter().enumerate() {
                c = c.child(self.render_board_pr(&format!("{}-{i}", row.key), pr, t, cx));
            }
            c
        };

        // CI of its open PRs (else its newest).
        let ci = {
            let mut c = cell(COLUMNS[3]);
            let shown: Vec<&BoardPr> = {
                let open: Vec<&BoardPr> = row
                    .prs
                    .iter()
                    .filter(|p| p.is_open() && p.ci.is_some())
                    .collect();
                if open.is_empty() {
                    row.prs.iter().filter(|p| p.ci.is_some()).take(1).collect()
                } else {
                    open
                }
            };
            if shown.is_empty() {
                c = c.child(
                    div()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_muted))
                        .child("—"),
                );
            }
            for pr in shown {
                c = c.child(self.render_board_ci(pr, t, cx));
            }
            c
        };

        v_flex()
            .w_full()
            .rounded(px(10.0))
            .bg(rgb(t.bg_secondary))
            .border_1()
            .border_color(if needs {
                with_alpha(t.warning, 0.6)
            } else {
                with_alpha(t.border, 0.9)
            })
            .when(done, |d| d.opacity(0.6))
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .child(ticket)
                    .child(agents)
                    .child(prs)
                    .child(ci),
            )
            .when(!row.needs.is_empty(), |d| {
                d.child(
                    v_flex()
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .gap(px(4.0))
                        .border_t_1()
                        .border_color(with_alpha(t.warning, 0.3))
                        .bg(with_alpha(t.warning, 0.06))
                        .children(row.needs.iter().map(|need| {
                            h_flex()
                                .gap(px(8.0))
                                .items_center()
                                .child(
                                    svg()
                                        .path("icons/bell.svg")
                                        .flex_shrink_0()
                                        .size(px(12.0))
                                        .text_color(rgb(t.warning)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(ui_text_ms(cx))
                                        .text_color(rgb(t.text_primary))
                                        .child(need.clone()),
                                )
                        })),
                )
            })
            .into_any_element()
    }

    /// An agent on a row: its mark, name and state, what it last said. A
    /// click opens its terminal in the drawer; the icon its studio.
    fn render_board_agent(
        &self,
        key: &str,
        a: &BoardAgent,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let color = look::state_color(a.activity, t);
        let open = a.project_id.clone();
        let studio = a.project_id.clone();
        let drawn = self
            .drawer
            .as_ref()
            .is_some_and(|d| d.read(cx).project_id() == a.project_id);
        v_flex()
            .id(SharedString::from(format!(
                "board-agent-{key}-{}",
                a.project_id
            )))
            .w_full()
            .px(px(6.0))
            .py(px(4.0))
            .mx(px(-6.0))
            .rounded(px(7.0))
            .cursor_pointer()
            .when(drawn, |d| d.bg(with_alpha(t.button_primary_bg, 0.12)))
            .hover(|s| s.bg(rgb(t.bg_hover)))
            .child(
                h_flex()
                    .gap(px(7.0))
                    .items_center()
                    .child(look::state_indicator(
                        &format!("board-{key}-{}", a.project_id),
                        a.activity,
                        color,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(ui_text_ms(cx))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.text_primary))
                            .child(a.name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("monospace")
                            .text_size(ui_text(10.5, cx))
                            .text_color(rgb(color))
                            .child(a.activity.label()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "board-studio-{key}-{}",
                                a.project_id
                            )))
                            .flex_shrink_0()
                            .size(px(20.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(rgb(t.bg_primary)))
                            .child(
                                svg()
                                    .path("icons/network.svg")
                                    .size(px(11.0))
                                    .text_color(rgb(t.text_muted)),
                            )
                            .tooltip(|window, cx| {
                                gpui_component::tooltip::Tooltip::new("Open its studio")
                                    .build(window, cx)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.act(StudioAction::OpenStudio(studio.clone()), window, cx);
                                }),
                            ),
                    ),
            )
            .children(a.status.clone().map(|s| {
                div()
                    .pl(px(21.0))
                    .text_size(ui_text(11.5, cx))
                    .text_color(rgb(t.text_muted))
                    .line_clamp(2)
                    .child(s)
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.act(StudioAction::FocusSession(open.clone()), window, cx);
            }))
            .into_any_element()
    }

    /// A PR on a row: number, state and what stands in its way. A click
    /// opens it.
    fn render_board_pr(
        &self,
        key: &str,
        pr: &BoardPr,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let color = pr_color(pr, t);
        let url = pr.url.clone();
        let state = match &pr.state {
            Some(s) => s.label().to_lowercase(),
            None => "open".to_string(),
        };
        let mut flags: Vec<(String, u32)> = Vec::new();
        if pr.is_open() {
            match pr.merge {
                Some(MergeState::Conflicting) => flags.push(("conflicts".into(), t.error)),
                Some(MergeState::Behind) => flags.push(("behind".into(), t.warning)),
                _ => {}
            }
            match pr.review {
                Some(ReviewDecision::ChangesRequested) => {
                    flags.push(("changes requested".into(), t.error))
                }
                Some(ReviewDecision::Approved) => flags.push(("approved".into(), t.success)),
                Some(ReviewDecision::ReviewRequired) => flags.push(("review".into(), t.text_muted)),
                _ => {}
            }
            if pr.unresolved_threads > 0 {
                flags.push((format!("{} threads", pr.unresolved_threads), t.warning));
            }
        }
        v_flex()
            .id(SharedString::from(format!("board-pr-{key}")))
            .w_full()
            .px(px(6.0))
            .py(px(4.0))
            .mx(px(-6.0))
            .gap(px(4.0))
            .rounded(px(7.0))
            .when(url.is_some(), |d| {
                d.cursor_pointer().hover(|s| s.bg(rgb(t.bg_hover)))
            })
            .child(
                h_flex()
                    .gap(px(7.0))
                    .items_center()
                    .child(
                        svg()
                            .path("icons/git-pull-request.svg")
                            .flex_shrink_0()
                            .size(px(13.0))
                            .text_color(rgb(color)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("monospace")
                            .text_size(ui_text_ms(cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_primary))
                            .child(
                                pr.number
                                    .map(|n| format!("#{n}"))
                                    .unwrap_or_else(|| "PR".into()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("monospace")
                            .text_size(ui_text(10.5, cx))
                            .text_color(rgb(color))
                            .child(state),
                    ),
            )
            .when(!flags.is_empty(), |d| {
                d.child(
                    h_flex()
                        .gap(px(4.0))
                        .flex_wrap()
                        .children(flags.into_iter().map(|(text, color)| pill(text, color, cx))),
                )
            })
            .tooltip({
                let title: SharedString = pr.title.clone().into();
                move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(title.clone()).build(window, cx)
                }
            })
            .on_click(move |_, _, cx| {
                if let Some(url) = &url {
                    cx.open_url(url);
                }
            })
            .into_any_element()
    }

    /// A PR's checks: passed of all as a bar, then the failing ones by name.
    fn render_board_ci(&self, pr: &BoardPr, t: &ThemeColors, cx: &App) -> AnyElement {
        let Some(ci) = &pr.ci else {
            return div().into_any_element();
        };
        let color = match ci.status {
            CiStatus::Success => t.success,
            CiStatus::Failure => t.error,
            CiStatus::Pending => t.warning,
        };
        let fraction = if ci.total == 0 {
            0.0
        } else {
            ci.passed as f32 / ci.total as f32
        };
        let failing = pr.failing_checks();
        let more = failing.len().saturating_sub(2);
        v_flex()
            .w_full()
            .gap(px(4.0))
            .child(
                h_flex()
                    .gap(px(8.0))
                    .items_center()
                    .when(pr.number.is_some() && pr.is_open(), |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .font_family("monospace")
                                .text_size(ui_text(10.5, cx))
                                .text_color(rgb(t.text_muted))
                                .child(pr.number.map(|n| format!("#{n}")).unwrap_or_default()),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .h(px(5.0))
                            .rounded(px(3.0))
                            .bg(with_alpha(t.border, 0.6))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(fraction))
                                    .rounded(px(3.0))
                                    .bg(rgb(color)),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("monospace")
                            .text_size(ui_text(10.5, cx))
                            .text_color(rgb(t.text_secondary))
                            .child(format!("{}/{}", ci.passed, ci.total)),
                    ),
            )
            .children(failing.into_iter().take(2).map(|name| {
                div()
                    .truncate()
                    .font_family("monospace")
                    .text_size(ui_text(10.5, cx))
                    .text_color(rgb(t.error))
                    .child(format!("✕ {name}"))
            }))
            .when(more > 0, |d| {
                d.child(
                    div()
                        .font_family("monospace")
                        .text_size(ui_text(10.5, cx))
                        .text_color(rgb(t.text_muted))
                        .child(format!("+{more} more failing")),
                )
            })
            .into_any_element()
    }

    /// Agents and open PRs on no ticket the session lists.
    fn render_loose(&self, board: &Board, t: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let mut list = h_flex().w_full().gap(px(16.0)).items_start();
        if !board.loose_agents.is_empty() {
            let mut col = v_flex().flex_1().min_w_0().gap(px(4.0));
            for a in &board.loose_agents {
                col = col.child(self.render_board_agent("loose", a, t, cx));
            }
            list = list.child(col);
        }
        if !board.loose_prs.is_empty() {
            let mut col = v_flex().flex_1().min_w_0().gap(px(4.0));
            for (i, pr) in board.loose_prs.iter().enumerate() {
                col = col.child(self.render_board_pr(&format!("loose-{i}"), pr, t, cx));
            }
            list = list.child(col);
        }
        v_flex()
            .w_full()
            .gap(px(6.0))
            .pt(px(10.0))
            .child(look::section_label("On no ticket", cx))
            .child(
                div()
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .bg(rgb(t.bg_secondary))
                    .border_1()
                    .border_color(with_alpha(t.border, 0.9))
                    .child(list),
            )
            .into_any_element()
    }
}
