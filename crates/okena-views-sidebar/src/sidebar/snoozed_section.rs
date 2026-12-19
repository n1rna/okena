//! Snoozed agent sessions: put out of the way for a while
//! (`ActionRequest::AgentSnooze`), out of the Agents list, Needs you and Next
//! Agent, and back on their own when the time is up.
//!
//! The snooze is the daemon's (`ProjectData::snoozed_until`), mirrored like the
//! rest; this file asks for it and draws the folded "Snoozed" section under
//! the Agents list, and wakes the list when the next snooze runs out.

use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::api::ActionRequest;
use okena_ui::theme::theme;
use okena_ui::tokens::ui_text_ms;

use super::Sidebar;

/// How long the snooze shortcut, and the menu's first item, put an agent away.
pub const SNOOZE_DEFAULT_MS: u64 = 60 * 60 * 1000;

/// The agent menu's snooze lengths: label and milliseconds.
pub(super) const SNOOZE_CHOICES: [(&str, u64); 3] = [
    ("Snooze 1 hour", SNOOZE_DEFAULT_MS),
    ("Snooze 4 hours", 4 * 60 * 60 * 1000),
    ("Snooze 1 day", 24 * 60 * 60 * 1000),
];

/// How long until `until`, from `now`, in a word or two: "in 40 min".
pub(super) fn format_in(until: u64, now: u64) -> String {
    let minutes = until.saturating_sub(now).div_ceil(60_000);
    match minutes {
        0..=1 => "in a minute".to_string(),
        2..=59 => format!("in {minutes} min"),
        60..=1439 => format!("in {} h", minutes.div_ceil(60)),
        _ => format!("in {} d", minutes.div_ceil(1440)),
    }
}

/// The section's rows, soonest back first.
pub(super) fn snoozed_order(sessions: &mut [(String, String, u64)]) {
    sessions.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.1.cmp(&b.1)));
}

impl Sidebar {
    /// The snoozed agent sessions of the space showing: id, name, and when
    /// each is back, soonest first.
    pub(super) fn snoozed_sessions(&self, cx: &App) -> Vec<(String, String, u64)> {
        let now = okena_ui::ago::now_millis();
        let mut sessions: Vec<(String, String, u64)> = self
            .workspace
            .read(cx)
            .projects_in_active_space()
            .filter(|p| p.agent_role().is_some() && !p.is_closed() && p.is_snoozed(now))
            .filter_map(|p| Some((p.id.clone(), p.name.clone(), p.snoozed_until?)))
            .collect();
        snoozed_order(&mut sessions);
        sessions
    }

    /// Snooze the agent session `id` for `for_ms`, or wake it with `None`.
    pub fn snooze_agent(&mut self, id: &str, for_ms: Option<u64>, cx: &mut Context<Self>) {
        let until = for_ms.map(|ms| okena_ui::ago::now_millis() + ms);
        self.dispatch_action_for_project(
            id,
            ActionRequest::AgentSnooze {
                project_id: id.to_string(),
                until,
            },
            cx,
        );
        cx.notify();
    }

    /// Snooze the agent session on screen for an hour and go to the next
    /// one waiting on you. Returns `(snoozed, moved)`, like `settle_and_step`.
    pub fn snooze_and_step(&mut self, cx: &mut Context<Self>) -> (bool, bool) {
        let current = self.current_session(cx);
        let order = self.run_order(true, current.as_deref(), cx);
        let next = Self::step_through(&order, current.as_deref(), 1)
            .filter(|next| Some(next) != current.as_ref());
        let snoozed = current.filter(|id| {
            self.workspace
                .read(cx)
                .project(id)
                .is_some_and(|p| p.agent_role().is_some() && !p.is_closed())
        });
        if let Some(id) = &snoozed {
            self.snooze_agent(id, Some(SNOOZE_DEFAULT_MS), cx);
        }
        let moved = next.is_some();
        if let Some(next) = next {
            self.remember_step(true, order, next.clone());
            self.focus_project_from_sidebar(next, true, cx);
        }
        (snoozed.is_some(), moved)
    }

    /// Redraw when the next snooze runs out, so its agent comes back to the
    /// list without anything else happening first.
    fn schedule_snooze_wake(&mut self, next: Option<u64>, cx: &mut Context<Self>) {
        if self.snooze_wake_at == next {
            return;
        }
        self.snooze_wake_at = next;
        self.snooze_wake = next.map(|at| {
            let wait = at.saturating_sub(okena_ui::ago::now_millis()) + 500;
            cx.spawn(async move |this: WeakEntity<Self>, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(wait))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.snooze_wake_at = None;
                    cx.notify();
                });
            })
        });
    }

    /// The folded "Snoozed" section under the Agents list: how many, and
    /// unfolded each one with when it is back and a button to wake it now.
    /// `None` with nothing snoozed.
    pub(super) fn render_snoozed_section(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sessions = self.snoozed_sessions(cx);
        self.schedule_snooze_wake(sessions.first().map(|s| s.2), cx);
        if sessions.is_empty() {
            return None;
        }
        let t = theme(cx);
        let now = okena_ui::ago::now_millis();
        let open = self.snoozed_open;
        let header = h_flex()
            .id("agents-snoozed-header")
            .debug_selector(|| "agents-snoozed-header".to_string())
            .w_full()
            .px(px(2.0))
            .py(px(2.0))
            .gap(px(5.0))
            .items_center()
            .cursor_pointer()
            .rounded(px(3.0))
            .hover(|s| s.bg(rgb(t.bg_hover)))
            .child(
                svg()
                    .path(if open { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" })
                    .flex_shrink_0()
                    .size(px(10.0))
                    .text_color(rgb(t.text_muted)),
            )
            .child(
                div()
                    .text_size(ui_text_ms(cx))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(t.text_secondary))
                    .child("Snoozed"),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child(sessions.len().to_string()),
            )
            .on_click(cx.listener(|this, _, _window, cx| {
                this.snoozed_open = !this.snoozed_open;
                cx.notify();
            }));
        let rows = open.then(|| {
            sessions
                .into_iter()
                .map(|(id, name, until)| {
                    let focus_id = id.clone();
                    let wake_id = id.clone();
                    h_flex()
                        .id(SharedString::from(format!("agents-snoozed-{id}")))
                        .w_full()
                        .min_w_0()
                        .pl(px(17.0))
                        .pr(px(4.0))
                        .py(px(2.0))
                        .gap(px(6.0))
                        .items_center()
                        .cursor_pointer()
                        .rounded(px(3.0))
                        .hover(|s| s.bg(rgb(t.bg_hover)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(ui_text_ms(cx))
                                .text_color(rgb(t.text_primary))
                                .child(name),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(ui_text_ms(cx))
                                .text_color(rgb(t.text_muted))
                                .child(format_in(until, now)),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("agents-snoozed-wake-{id}")))
                                .flex_shrink_0()
                                .px(px(4.0))
                                .rounded(px(3.0))
                                .text_size(ui_text_ms(cx))
                                .text_color(rgb(t.text_secondary))
                                .hover(|s| s.bg(rgb(t.bg_secondary)))
                                .child("Wake")
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    this.snooze_agent(&wake_id, None, cx);
                                    cx.stop_propagation();
                                })),
                        )
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.focus_project_from_sidebar(focus_id.clone(), true, cx);
                        }))
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        });
        Some(
            v_flex()
                .w_full()
                .px(px(8.0))
                .pt(px(6.0))
                .pb(px(4.0))
                .gap(px(1.0))
                .child(header)
                .children(rows.into_iter().flatten())
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{format_in, snoozed_order};

    #[test]
    fn the_time_left_is_said_in_the_largest_unit_that_fits_rounded_up() {
        let min = 60_000;
        assert_eq!(format_in(30_000, 0), "in a minute");
        assert_eq!(format_in(40 * min, 0), "in 40 min");
        assert_eq!(format_in(61 * min, 0), "in 2 h");
        assert_eq!(format_in(25 * 60 * min, 0), "in 2 d");
        assert_eq!(format_in(5, 10), "in a minute");
    }

    #[test]
    fn the_soonest_back_comes_first() {
        let mut rows = vec![
            ("a".to_string(), "late".to_string(), 30),
            ("b".to_string(), "soon".to_string(), 10),
        ];
        snoozed_order(&mut rows);
        assert_eq!(rows[0].0, "b");
    }
}
