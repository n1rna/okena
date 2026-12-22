//! Cards in columns, moved between them by dragging.

use std::collections::HashMap;

use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::extension::{ExtBoard, ExtCard};
use okena_ui::theme::{theme, with_alpha};
use okena_ui::tokens::{ui_text_md, ui_text_ms};
use okena_workspace::extensions_state::ClientExtension;

use crate::AgentBadge;
use crate::detail::Opened;
use crate::layout::offered;
use crate::pane::ExtensionPane;
use crate::render::{agent_badge, badge, tone_color};

const COLUMN_WIDTH: f32 = 264.0;

/// A card on its way to another column.
#[derive(Clone)]
struct CardDrag {
    board: String,
    card: String,
    from: String,
    title: String,
}

struct CardDragView {
    title: String,
}

impl Render for CardDragView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .w(px(COLUMN_WIDTH - 24.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(rgb(t.border_active))
            .bg(rgb(t.bg_secondary))
            .shadow_lg()
            .text_size(ui_text_md(cx))
            .text_color(rgb(t.text_primary))
            .child(self.title.clone())
    }
}

/// The cards of each column, with a card the user just moved already in its
/// new one.
fn placed<'a>(board: &'a ExtBoard, moved: &HashMap<(String, String), String>) -> Vec<Vec<&'a ExtCard>> {
    let column_of = |card: &ExtCard| {
        moved
            .get(&(board.id.clone(), card.id.clone()))
            .cloned()
            .unwrap_or_else(|| card.column.clone())
    };
    board
        .columns
        .iter()
        .map(|column| board.cards.iter().filter(|c| column_of(c) == column.id).collect())
        .collect()
}

pub(crate) fn render_board(
    pane: &mut ExtensionPane,
    ext: &ClientExtension,
    board: &ExtBoard,
    agents: &HashMap<String, AgentBadge>,
    cx: &mut Context<ExtensionPane>,
) -> AnyElement {
    let t = theme(cx);
    if board.cards.is_empty()
        && let Some(text) = &board.empty_text
    {
        return okena_ui::empty_state::empty_state(text.clone(), &t, cx).into_any_element();
    }
    let movable = board.move_action.as_ref().filter(|id| ext.ext.action(id).is_some());
    let columns = board.columns.iter().zip(placed(board, &pane.moved)).map(|(column, cards)| {
        let count = cards.len();
        let cards: Vec<_> = cards
            .into_iter()
            .map(|card| render_card(pane, ext, board, card, &column.id, movable.is_some(), agents, cx))
            .collect();
        let accent = column.tone.map_or(t.text_muted, |tone| tone_color(tone, &t));
        v_flex()
            .id(SharedString::from(format!("ext-{}-column-{}", board.id, column.id)))
            .w(px(COLUMN_WIDTH))
            .flex_shrink_0()
            .gap(px(8.0))
            .p(px(8.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(with_alpha(t.border, 0.6))
            .bg(rgb(t.bg_secondary))
            .child(
                h_flex()
                    .gap(px(6.0))
                    .px(px(2.0))
                    .child(div().size(px(7.0)).rounded_full().bg(rgb(accent)))
                    .child(
                        div()
                            .text_size(ui_text_md(cx))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.text_primary))
                            .child(column.label.clone()),
                    )
                    .child(
                        div()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_muted))
                            .child(count.to_string()),
                    ),
            )
            .children(cards)
            .when_some(movable.cloned(), |d, action| {
                let (board_id, column_id) = (board.id.clone(), column.id.clone());
                d.min_h(px(120.0))
                    .drag_over::<CardDrag>(move |style, _, _, _| style.border_color(rgb(t.border_active)))
                    .on_drop(cx.listener(move |this, drag: &CardDrag, _, cx| {
                        if drag.board != board_id || drag.from == column_id || this.running.is_some() {
                            return;
                        }
                        this.move_card(&board_id, &drag.card, &column_id, &action, cx);
                    }))
            })
    });
    h_flex()
        .id(SharedString::from(format!("ext-board-{}", board.id)))
        .w_full()
        .items_start()
        .gap(px(10.0))
        .overflow_x_scroll()
        .children(columns.collect::<Vec<_>>())
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_card(
    pane: &ExtensionPane,
    ext: &ClientExtension,
    board: &ExtBoard,
    card: &ExtCard,
    column: &str,
    movable: bool,
    agents: &HashMap<String, AgentBadge>,
    cx: &mut Context<ExtensionPane>,
) -> AnyElement {
    let t = theme(cx);
    let opened = pane.opened
        == Some(Opened {
            owner: board.id.clone(),
            item: card.id.clone(),
        });
    let moving = card.column != column;
    let agent = agents.get(&card.id).map(|agent| {
        let session = agent.project_id.clone();
        agent_badge(agent, SharedString::from(format!("ext-{}-agent-{}", board.id, card.id)), cx).on_click(
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_session(session.clone(), cx)
            }),
        )
    });
    let has_menu = !offered(&board.card_actions, card.actions.as_deref(), |id| ext.ext.action(id)).is_empty();
    let (owner, item) = (board.id.clone(), card.id.clone());
    let (menu_owner, menu_item) = (owner.clone(), item.clone());
    v_flex()
        .id(SharedString::from(format!("ext-{}-card-{}", board.id, card.id)))
        .gap(px(5.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(rgb(if opened { t.border_active } else { t.border }))
        .bg(rgb(t.bg_primary))
        .hover(|s| s.bg(rgb(t.bg_hover)))
        .cursor_pointer()
        .when(moving, |d| d.opacity(0.6))
        .child(
            div()
                .text_size(ui_text_md(cx))
                .text_color(rgb(t.text_primary))
                .line_clamp(3)
                .text_ellipsis()
                .child(card.title.clone()),
        )
        .when_some(card.subtitle.clone(), |d, subtitle| {
            d.child(
                div()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .truncate()
                    .child(subtitle),
            )
        })
        .when(!card.badges.is_empty() || agent.is_some(), |d| {
            d.child(
                h_flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(card.badges.iter().map(|b| badge(b, &t, cx)))
                    .children(agent),
            )
        })
        .on_click(cx.listener(move |this, _, window, cx| {
            window.focus(&this.focus, cx);
            this.toggle_opened(&owner, &item, cx);
        }))
        .when(has_menu, |d| {
            d.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_menu(&menu_owner, &menu_item, event.position, cx);
                }),
            )
        })
        .when(movable, |d| {
            let drag = CardDrag {
                board: board.id.clone(),
                card: card.id.clone(),
                from: column.to_string(),
                title: card.title.clone(),
            };
            d.on_drag(drag, |drag, _, _, cx| {
                cx.new(|_| CardDragView {
                    title: drag.title.clone(),
                })
            })
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    // Not `use super::*`: the gpui glob would shadow `#[test]` with
    // `gpui::test`, which expands into itself forever.
    use super::placed;
    use okena_core::extension::{ExtBoard, ExtBoardColumn, ExtCard};
    use std::collections::HashMap;

    #[test]
    fn a_moved_card_shows_in_its_new_column_until_the_refresh() {
        let card = |id: &str, column: &str| ExtCard {
            id: id.into(),
            column: column.into(),
            title: id.into(),
            subtitle: None,
            badges: vec![],
            detail: vec![],
            form: None,
            actions: None,
        };
        let column = |id: &str| ExtBoardColumn {
            id: id.into(),
            label: id.into(),
            tone: None,
        };
        let board = ExtBoard {
            id: "b".into(),
            columns: vec![column("todo"), column("done")],
            cards: vec![card("x", "todo"), card("y", "todo")],
            card_actions: vec![],
            move_action: Some("move".into()),
            empty_text: None,
        };
        let ids = |moved: &HashMap<_, _>| {
            placed(&board, moved)
                .into_iter()
                .map(|cards| cards.into_iter().map(|c| c.id.as_str()).collect::<Vec<_>>())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&HashMap::new()), [vec!["x", "y"], vec![]]);
        let moved = HashMap::from([(("b".to_string(), "x".to_string()), "done".to_string())]);
        assert_eq!(ids(&moved), [vec!["y"], vec!["x"]]);
    }
}
