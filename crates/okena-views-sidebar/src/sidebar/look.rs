//! The sidebar's shared look: section labels and the state indicator every
//! agent row starts with. One place, so a list drawn by another file reads
//! the same.

use std::time::Duration;

use gpui::prelude::*;
use gpui::*;
use okena_core::pr_stage::PrStage;
use okena_ui::theme::theme;
use okena_ui::tokens::ui_text;

use crate::agent_card::CardState;

/// A section's label: small, uppercase, monospaced and muted, like a
/// column header. `label` is shown as given, uppercased.
pub fn section_label(label: &str, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex_shrink_0()
        .text_size(ui_text(10.5, cx))
        .font_family("monospace")
        .text_color(rgb(t.text_muted))
        .child(label.to_uppercase())
}

/// What an agent is doing, as a 14 px mark in `color`: a turning arc while
/// it works, a ringed dot when it wants you, a ring while it waits, a check
/// when done, a faint ring when stopped. `key` names the arc's animation, so
/// each row turns on its own.
pub fn state_indicator(key: &str, state: CardState, color: u32) -> AnyElement {
    let frame = || div().size(px(14.0)).flex_shrink_0().flex().items_center().justify_center();
    let alpha = okena_ui::theme::with_alpha;
    match state {
        CardState::Working => frame()
            .child(
                svg()
                    .path("icons/spinner-arc.svg")
                    .size(px(12.0))
                    .text_color(rgb(color))
                    .with_animation(
                        SharedString::from(format!("agent-turning-{key}")),
                        Animation::new(Duration::from_millis(1100)).repeat(),
                        |svg, delta| svg.with_transformation(Transformation::rotate(percentage(delta))),
                    ),
            )
            .into_any_element(),
        state if state.wants_attention() => frame()
            .child(
                div()
                    .size(px(12.0))
                    .rounded_full()
                    .border_2()
                    .border_color(alpha(color, 0.45))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(4.0)).rounded_full().bg(rgb(color))),
            )
            .into_any_element(),
        CardState::Waiting => frame()
            .child(
                div()
                    .size(px(10.0))
                    .rounded_full()
                    .border_2()
                    .border_color(alpha(color, 0.8)),
            )
            .into_any_element(),
        CardState::Done => frame()
            .child(
                svg()
                    .path("icons/check.svg")
                    .size(px(11.0))
                    .text_color(rgb(color)),
            )
            .into_any_element(),
        _ => frame()
            .child(
                div()
                    .size(px(9.0))
                    .rounded_full()
                    .border_1()
                    .border_color(alpha(color, 0.7)),
            )
            .into_any_element(),
    }
}

/// The colour a session's pull requests are drawn in: green when they are
/// yours, purple while a loop carries them, the merge queue's orange, and
/// once merged the blue a merged PR has elsewhere.
pub fn pr_color(stage: PrStage, t: &okena_ui::theme::ThemeColors) -> u32 {
    match stage {
        PrStage::Open => t.text_muted,
        PrStage::Ready => t.success,
        PrStage::Looping => t.term_magenta,
        PrStage::Queued => t.merge_queue_emphasis,
        PrStage::Merged => t.button_primary_bg,
    }
}

/// The colour an agent's state is drawn in, on its mark and its label.
pub fn state_color(state: CardState, t: &okena_ui::theme::ThemeColors) -> u32 {
    match state {
        CardState::NeedsInput | CardState::ReadyForReview | CardState::Unknown => t.warning,
        CardState::Blocked => t.error,
        CardState::Working => t.success,
        CardState::Waiting => t.term_blue,
        CardState::Done | CardState::Stopped => t.text_muted,
    }
}
