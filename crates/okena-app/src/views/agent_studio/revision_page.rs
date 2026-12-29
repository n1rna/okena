//! One revision of a spec: what changed, and how far it got with every part
//! it affects.
//!
//! What it says comes from `okena_core::revision_view`; here it is drawn and
//! its buttons ask the daemon (`FactoryCall::Revision*`).

use super::AgentStudio;
use crate::theme::with_alpha;
use crate::ui::tokens::ui_text;
use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::agent_studio::StudioAction;
use okena_core::factory::{FactoryCall, PartDelivery, PartEffect, Revision, RevisionStatus};
use okena_core::project_studio::ProjectStudioInput;
use okena_core::revision_view::{self, Group, Row};
use okena_core::spec_board::{self, SpecBoard};
use okena_core::tasks::Task;
use okena_core::theme::ThemeColors;
use okena_ui::ago::{format_ago, now_millis};
use okena_ui::factory::{
    Tone, big_number, card, card_bg, icon_tile, inset, page_bg, pill_button, state_pill,
    ticket_row, title_block, tree_node, wires,
};

/// Between the columns under the wires.
const GAP: f32 = 12.0;
/// Below this width four columns leave no room for a part's title: the
/// groups stack in two, and the cards below in one.
const NARROW: f32 = 1080.0;

fn delivery_tone(delivery: PartDelivery) -> Tone {
    match delivery {
        PartDelivery::Sending => Tone::Running,
        PartDelivery::Confirmed => Tone::Done,
        // An objection waits on the person too: `Revision::needs_you`.
        PartDelivery::Objected | PartDelivery::NeedsYou => Tone::NeedsYou,
        PartDelivery::Waiting | PartDelivery::Sent | PartDelivery::Unknown => Tone::Quiet,
    }
}

fn group_tone(group: &Group) -> Tone {
    if group.needs_you() {
        Tone::NeedsYou
    } else if group.done() {
        Tone::Done
    } else if group.moving() {
        Tone::Running
    } else {
        Tone::Quiet
    }
}

fn group_icon(effect: PartEffect) -> &'static str {
    match effect {
        PartEffect::Steer => "icons/bot.svg",
        PartEffect::Rebrief => "icons/clock.svg",
        PartEffect::Drop => "icons/stop.svg",
        PartEffect::FollowUp => "icons/check.svg",
    }
}

/// How long ago Unix second `at` was.
fn ago(at: i64) -> String {
    format_ago(u64::try_from(at).unwrap_or(0) * 1_000, now_millis())
}

/// Put the daemon's answer in the app's copy of its state, so every view
/// changes now and not on the next read of the daemon.
fn keep_reply(connection_id: &str, reply: serde_json::Value, cx: &mut App) {
    let revision: Revision = match serde_json::from_value(reply) {
        Ok(revision) => revision,
        Err(e) => {
            // The next read brings it.
            log::warn!("[studio] unexpected revision: {e}");
            return;
        }
    };
    crate::views::factory_mirror::change(connection_id, cx, |state| {
        match state.revisions.iter_mut().find(|r| r.id == revision.id) {
            Some(had) => *had = revision,
            None => state.revisions.push(revision),
        }
    });
}

fn muted_text(text: impl Into<SharedString>, t: &ThemeColors, cx: &App) -> Div {
    div()
        .min_w_0()
        .text_size(ui_text(12.0, cx))
        .text_color(rgb(t.text_muted))
        .child(text.into())
}

/// A card's title over a line about it, both in full.
fn heading(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    t: &ThemeColors,
    cx: &App,
) -> Div {
    v_flex()
        .min_w_0()
        .flex_1()
        .gap(px(2.0))
        .child(
            div()
                .text_size(ui_text(15.0, cx))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(t.text_primary))
                .child(title.into()),
        )
        .child(muted_text(detail, t, cx))
}

impl AgentStudio {
    /// The parts of a spec with no project, as far as the studio knows them:
    /// the tickets of its change, and those the revision names. No run works
    /// on them.
    pub(super) fn revision_board(&self, revision: &Revision) -> SpecBoard {
        let of_change = self
            .facts
            .as_ref()
            .map(|f| f.spec.ticket_keys())
            .unwrap_or_default();
        let named = |key: &str| {
            let affected = revision.parts.iter().map(|p| &p.ticket);
            affected
                .chain(&of_change)
                .any(|k| k.eq_ignore_ascii_case(key))
        };
        let tasks: Vec<Task> = self
            .tickets
            .values()
            .filter(|t| named(&t.display_key))
            .cloned()
            .collect();
        spec_board::build(&ProjectStudioInput {
            tickets: super::collect::plain_tickets(&tasks),
            ..Default::default()
        })
    }

    /// What Back says on a revision's page: where it goes.
    pub(super) fn back_label(&self, cx: &App) -> String {
        let ws = self.ctx.workspace.read(cx);
        match ws.project(&self.project_id) {
            _ if self.on_its_own() => self.close_label(cx),
            Some(session) => format!("← {}", session.name),
            None => "← Back".to_string(),
        }
    }

    pub(super) fn render_revision_page(
        &mut self,
        revision: &Revision,
        board: &SpecBoard,
        t: &ThemeColors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewport = f32::from(window.viewport_size().width);
        let narrow = window.use_keyed_state("revision-narrow", cx, |_, _| viewport < NARROW);
        let is_narrow = *narrow.read(cx);
        let measure = canvas(
            move |bounds, window, cx| {
                let now = f32::from(bounds.size.width) < NARROW;
                if *narrow.read(cx) != now {
                    // A notify while drawing is lost: do it once this is drawn.
                    let narrow = narrow.clone();
                    window.defer(cx, move |_, cx| {
                        narrow.update(cx, |n, cx| {
                            *n = now;
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();

        let view = revision_view::build(revision, board);
        let head = self.render_revision_head(revision, &view, is_narrow, t, window, cx);
        let parts = self.render_instructions(revision, &view.groups, t, cx);
        let diff = self.render_spec_diff(revision, t, cx);

        div()
            .id("revision-page")
            .relative()
            .size_full()
            .min_w_0()
            .overflow_y_scroll()
            .bg(rgb(page_bg(t)))
            .child(measure)
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .px(px(24.0))
                    .pt(px(24.0))
                    .pb(px(32.0))
                    .gap(px(14.0))
                    .child(self.render_revision_crumb(revision, t, cx))
                    .child(head)
                    .child(div().flex().w_full().min_w_0().gap(px(14.0)).map(|d| {
                        if is_narrow {
                            d.flex_col()
                                .children(parts.map(|p| p.w_full()))
                                .child(diff.w_full())
                        } else {
                            d.flex_row()
                                .items_stretch()
                                .children(parts.map(|p| p.flex_1()))
                                .child(diff.flex_1())
                        }
                    })),
            )
            .into_any_element()
    }

    fn render_revision_crumb(
        &self,
        revision: &Revision,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Div {
        // Back goes to the spec's page. With no project there is none: it
        // goes to the session, and the change is only named.
        let on_spec = self.project.is_some();
        let back = if on_spec {
            format!("← {}", revision.change)
        } else {
            self.back_label(cx)
        };
        let slash = || div().flex_none().child("/");
        h_flex()
            .w_full()
            .min_w_0()
            .gap(px(8.0))
            .text_size(ui_text(12.5, cx))
            .text_color(rgb(t.text_muted))
            .child(
                div()
                    .id("revision-back")
                    .debug_selector(|| "revision-back".into())
                    .min_w_0()
                    .truncate()
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(t.text_primary)))
                    .on_click(cx.listener(|this, _, _, cx| this.leave_revision(cx)))
                    .child(back),
            )
            .when(!on_spec, |d| {
                d.child(slash())
                    .child(div().min_w_0().truncate().child(revision.change.clone()))
            })
            .child(slash())
            .child(
                div()
                    .flex_none()
                    .child(format!("Spec change {}", revision.number)),
            )
    }

    fn render_revision_head(
        &mut self,
        revision: &Revision,
        view: &revision_view::RevisionView,
        narrow: bool,
        t: &ThemeColors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let when = ago(revision.decided_at.unwrap_or(revision.proposed_at));
        let (confirmed, all) = revision.progress();
        // Before a yes there is nothing to confirm: how much it touches is
        // what the person weighs.
        let number = match revision.status {
            _ if all == 0 => None,
            RevisionStatus::Proposed | RevisionStatus::Rejected => {
                Some(big_number("parts affected", all, None, t, cx))
            }
            _ => Some(big_number("parts confirmed", confirmed, Some(all), t, cx)),
        };
        let actions = self.render_revision_actions(revision, t, window, cx);
        card(t)
            .w_full()
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(12.0))
                    .child(icon_tile("icons/file-text.svg", t.text_primary, 36.0, t))
                    // In full: it is what the person agrees to.
                    .child(heading(
                        revision.summary.clone(),
                        revision_view::status_line(revision, &when),
                        t,
                        cx,
                    ))
                    .children(number),
            )
            .child(self.render_revision_tree(revision, &view.groups, narrow, t, cx))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .justify_between()
                    .gap(px(12.0))
                    .child(muted_text(
                        revision_view::others_line(revision.status, view.others)
                            .unwrap_or_default(),
                        t,
                        cx,
                    ))
                    .children(actions),
            )
    }

    fn render_revision_tree(
        &self,
        revision: &Revision,
        groups: &[Group],
        narrow: bool,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Div {
        let (owner, builder) = match revision.status {
            RevisionStatus::Proposed => {
                (("Waits for you", Tone::NeedsYou), ("Not told", Tone::Quiet))
            }
            RevisionStatus::Agreed if revision.outstanding() => {
                (("Agreed", Tone::Done), ("Steering", Tone::Running))
            }
            RevisionStatus::Agreed => (("Agreed", Tone::Done), ("Done", Tone::Done)),
            RevisionStatus::Rejected => (("Rejected", Tone::Quiet), ("Not told", Tone::Quiet)),
            RevisionStatus::Withdrawn => (("Taken back", Tone::Quiet), ("Taken back", Tone::Quiet)),
            RevisionStatus::Unknown => (("Not known", Tone::Quiet), ("Not known", Tone::Quiet)),
        };
        let node = |icon,
                    title: &'static str,
                    detail: &'static str,
                    (word, tone): (&'static str, Tone)| {
            tree_node(
                icon,
                title,
                detail,
                tone,
                state_pill(word, tone, t, cx),
                t,
                cx,
            )
            .flex_1()
            .min_w_0()
            .max_w(px(330.0))
        };
        let line = with_alpha(t.text_primary, 0.30);
        // Both nodes are as wide as each other, so the revision between them
        // sits over the middle, where the wires start.
        let between = div()
            .relative()
            .flex_none()
            .w(px(104.0))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(relative(0.5))
                    .border_t_1()
                    .border_color(line),
            )
            .when(!groups.is_empty(), |d| {
                d.child(
                    div()
                        .absolute()
                        .left(relative(0.5))
                        .top(relative(0.5))
                        .bottom_0()
                        .border_l_1()
                        .border_color(line),
                )
            })
            .child(
                div()
                    .relative()
                    .px(px(6.0))
                    .bg(rgb(card_bg(t)))
                    .text_size(ui_text(12.0, cx))
                    .text_color(rgb(t.text_muted))
                    .child(format!("spec change {}", revision.number)),
            );
        let heads = h_flex()
            .w_full()
            .min_w_0()
            .items_stretch()
            .justify_center()
            .child(node(
                "icons/edit.svg",
                "Spec owner",
                "Wrote the change",
                owner,
            ))
            .child(between)
            .child(node(
                "icons/bot.svg",
                "Builder",
                "Steers the workers",
                builder,
            ));
        let tree = v_flex().w_full().min_w_0().child(heads);
        if groups.is_empty() {
            return tree.child(
                muted_text("It affects no part of the build.", t, cx)
                    .pt(px(14.0))
                    .text_center(),
            );
        }

        let columns = if narrow && groups.len() > 2 {
            2
        } else {
            groups.len()
        };
        // A wire asks for the person when anything on it does.
        let tones: Vec<Tone> = (0..columns)
            .map(|c| {
                if groups.iter().skip(c).step_by(columns).any(Group::needs_you) {
                    Tone::NeedsYou
                } else {
                    group_tone(&groups[c])
                }
            })
            .collect();
        let running = revision.status == RevisionStatus::Agreed
            && groups.iter().any(Group::moving)
            && !cx.reduce_motion();
        let row = || h_flex().w_full().min_w_0().items_stretch().gap(px(GAP));
        let column = || div().flex_1().min_w_0();
        let mut tree = tree.child(wires("revision-wires", &tones, GAP, running, t));
        for (i, groups) in groups.chunks(columns).enumerate() {
            if i > 0 {
                // The wires go on to the groups under it.
                let wire = || div().h(px(GAP)).ml(relative(0.5)).border_l_1();
                tree = tree.child(
                    row()
                        .children(
                            groups
                                .iter()
                                .map(|_| column().child(wire().border_color(line))),
                        )
                        .children((groups.len()..columns).map(|_| column())),
                );
            }
            // Side by side they are as tall as each other.
            tree = tree.child(
                row()
                    .children(groups.iter().map(|group| {
                        column()
                            .flex()
                            .flex_col()
                            .child(self.render_group(revision, group, t, cx))
                    }))
                    .children((groups.len()..columns).map(|_| column())),
            );
        }
        tree
    }

    fn render_group(
        &self,
        revision: &Revision,
        group: &Group,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Div {
        let last = group.rows.len().saturating_sub(1);
        let rule = with_alpha(t.text_primary, 0.10);
        let mut asks = Vec::new();
        for row in &group.rows {
            asks.extend(self.render_question(revision, row, t, cx));
        }
        let tone = if revision.status == RevisionStatus::Agreed {
            group_tone(group)
        } else {
            Tone::Quiet
        };
        let name = format!("revision-group-{}", group.title);
        inset(t)
            .debug_selector(move || name)
            // As tall as its row, and never less than what is in it.
            .flex_auto()
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(12.0))
                    .child(icon_tile(group_icon(group.effect), t.text_primary, 36.0, t))
                    .child(title_block(group.title, group.detail.clone(), 14.0, t, cx)),
            )
            .child(v_flex().w_full().min_w_0().mt(px(-6.0)).children(
                group.rows.iter().enumerate().map(|(i, row)| {
                    ticket_row(
                        "icons/kanban.svg",
                        row.title.clone(),
                        row.key().to_string(),
                        row.state,
                        delivery_tone(row.delivery),
                        i == last,
                        t,
                        cx,
                    )
                }),
            ))
            .children(asks)
            .child(
                h_flex()
                    .mt_auto()
                    .w_full()
                    .min_w_0()
                    .pt(px(12.0))
                    .border_t_1()
                    .border_color(rule)
                    .child(state_pill(group.summary.clone(), tone, t, cx)),
            )
    }

    /// What `row` asks the person, and the two answers.
    fn render_question(
        &self,
        revision: &Revision,
        row: &Row,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let question = row.question.as_ref()?;
        let ticket = row.ticket.clone();
        let answer = |yes: bool| FactoryCall::RevisionPartAnswer {
            id: revision.id.clone(),
            ticket: ticket.clone(),
            yes,
        };
        let (yes, no) = (answer(true), answer(false));
        Some(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(10.0))
                .pt(px(12.0))
                .border_t_1()
                .border_color(with_alpha(t.text_primary, 0.10))
                .child(
                    div()
                        .min_w_0()
                        .text_size(ui_text(12.5, cx))
                        .text_color(rgb(t.text_primary))
                        .child(question.text.clone()),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(self.revision_button(
                            format!("revision-yes-{ticket}"),
                            question.yes,
                            true,
                            t,
                            cx,
                            move |this, _, cx| this.ask_revision(yes.clone(), cx),
                        ))
                        .child(self.revision_button(
                            format!("revision-no-{ticket}"),
                            question.no,
                            false,
                            t,
                            cx,
                            move |this, _, cx| this.ask_revision(no.clone(), cx),
                        ))
                        .children(row.worker.clone().map(|worker| {
                            // Only looks, so it stays usable while a call
                            // is out.
                            pill_button(
                                ElementId::from(format!("revision-terminal-{ticket}")),
                                "Terminal",
                                false,
                                t,
                                cx,
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.act(StudioAction::FocusSession(worker.clone()), window, cx)
                                },
                            ))
                        })),
                ),
        )
    }

    /// The buttons for the revision as a whole: agree or reject it, or take
    /// back what was agreed.
    fn render_revision_actions(
        &self,
        revision: &Revision,
        t: &ThemeColors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let row = h_flex().flex_wrap().gap(px(8.0));
        let id = revision.id.clone();
        match revision.status {
            RevisionStatus::Proposed => {
                let decide = |agree| FactoryCall::RevisionDecide {
                    id: id.clone(),
                    agree,
                };
                let (agree, reject) = (decide(true), decide(false));
                Some(
                    row.child(muted_text("No agent hears of it before you agree", t, cx))
                        .child(self.revision_button(
                            "revision-reject".into(),
                            "Reject",
                            false,
                            t,
                            cx,
                            move |this, _, cx| this.ask_revision(reject.clone(), cx),
                        ))
                        .child(self.revision_button(
                            "revision-agree".into(),
                            "Agree and send",
                            true,
                            t,
                            cx,
                            move |this, _, cx| this.ask_revision(agree.clone(), cx),
                        )),
                )
            }
            RevisionStatus::Agreed => {
                // Keyed by revision, so moving to another never finds its
                // button already pressed once.
                let armed = window.use_keyed_state(
                    ElementId::from(format!("revision-take-back-{id}")),
                    cx,
                    |_, _| false,
                );
                if !*armed.read(cx) {
                    return Some(row.child(self.revision_button(
                        "revision-take-back".into(),
                        "Take back",
                        false,
                        t,
                        cx,
                        move |_, _, cx| set_armed(&armed, true, cx),
                    )));
                }
                let disarm = armed.clone();
                Some(
                    row.child(muted_text(
                        "Workers it reached are told, and their merges let go",
                        t,
                        cx,
                    ))
                    .child(self.revision_button(
                        "revision-take-back-no".into(),
                        "Cancel",
                        false,
                        t,
                        cx,
                        move |_, _, cx| set_armed(&disarm, false, cx),
                    ))
                    .child(self.revision_button(
                        "revision-take-back-yes".into(),
                        "Yes, take it back",
                        true,
                        t,
                        cx,
                        move |this, _, cx| {
                            set_armed(&armed, false, cx);
                            this.ask_revision(FactoryCall::RevisionWithdraw { id: id.clone() }, cx)
                        },
                    )),
                )
            }
            RevisionStatus::Rejected | RevisionStatus::Withdrawn | RevisionStatus::Unknown => None,
        }
    }

    /// A button that does nothing while an earlier call is out. `id` also
    /// names it for tests.
    fn revision_button(
        &self,
        id: String,
        label: &'static str,
        primary: bool,
        t: &ThemeColors,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Div {
        let button = pill_button(ElementId::from(id.clone()), label, primary, t, cx)
            .debug_selector(move || id);
        div().flex_none().map(|d| {
            if self.sending {
                d.opacity(0.5).child(button.cursor_default())
            } else {
                d.child(
                    button.on_click(
                        cx.listener(move |this, _, window, cx| on_click(this, window, cx)),
                    ),
                )
            }
        })
    }

    /// Send a call that answers with the revision, and show the answer.
    fn ask_revision(&mut self, call: FactoryCall, cx: &mut Context<Self>) {
        // Two clicks can land before the button is drawn as disabled.
        if self.sending {
            return;
        }
        self.factory_call(
            call,
            |this, reply, cx| keep_reply(this.ctx.client.connection_id(), reply, cx),
            cx,
        );
    }

    /// What each affected part is told, in full. `None` without parts.
    fn render_instructions(
        &self,
        revision: &Revision,
        groups: &[Group],
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if groups.is_empty() {
            return None;
        }
        let (title, detail) = match revision.status {
            RevisionStatus::Proposed => (
                "What happens when you agree",
                "Each part gets its own instruction",
            ),
            RevisionStatus::Rejected => ("What each part would be told", "None of it was sent"),
            _ => (
                "What each part is told",
                "The instruction, as its worker or ticket gets it",
            ),
        };
        let rows = groups.iter().flat_map(|g| &g.rows).enumerate();
        Some(
            card(t)
                .child(heading(title, detail, t, cx).flex_none())
                .child(v_flex().w_full().min_w_0().children(rows.map(|(i, row)| {
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap(px(4.0))
                        .py(px(12.0))
                        .when(i > 0, |d| {
                            d.border_t_1()
                                .border_color(with_alpha(t.text_primary, 0.10))
                        })
                        .text_size(ui_text(13.0, cx))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(t.text_primary))
                                        .child(row.title.clone()),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(rgb(t.text_muted))
                                        .child(row.key().to_string()),
                                ),
                        )
                        .child(muted_text(row.plan, t, cx))
                        .when(!row.instruction.is_empty(), |d| {
                            d.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_color(rgb(t.text_primary))
                                    .child(row.instruction.clone()),
                            )
                        })
                        .children(
                            row.note
                                .as_ref()
                                .map(|note| muted_text(format!("Result: {note}"), t, cx)),
                        )
                }))),
        )
    }

    fn render_spec_diff(&self, revision: &Revision, t: &ThemeColors, cx: &App) -> Div {
        let commit = match revision.commit.as_deref() {
            // A short hash is enough to find it.
            Some(c) => format!("In commit {}", c.chars().take(8).collect::<String>()),
            None => "Not committed yet".to_string(),
        };
        card(t)
            .child(heading("What changed in the spec", commit, t, cx).flex_none())
            .when(revision.diff.is_empty(), |d| {
                d.child(muted_text("The spec owner listed no lines.", t, cx))
            })
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(8.0))
                    .children(revision.diff.iter().map(|line| {
                        let (sign, color) = if line.added {
                            ("+", t.success)
                        } else {
                            ("−", t.error)
                        };
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_start()
                            .gap(px(12.0))
                            .px(px(14.0))
                            .py(px(10.0))
                            .rounded(px(12.0))
                            .bg(with_alpha(color, 0.13))
                            .text_size(ui_text(13.0, cx))
                            .text_color(rgb(color))
                            .child(div().flex_none().child(sign))
                            .child(div().flex_1().min_w_0().child(line.text.clone()))
                    })),
            )
    }
}

fn set_armed(armed: &Entity<bool>, to: bool, cx: &mut App) {
    armed.update(cx, |armed, cx| {
        *armed = to;
        cx.notify();
    });
}

#[cfg(test)]
mod tests {
    use super::{AgentStudio, keep_reply};
    use crate::settings::{GlobalSettings, SettingsState};
    use crate::theme::{AppTheme, GlobalTheme, ThemeMode};
    use crate::views::agent_session::InfoPanelContext;
    use crate::views::agent_studio::{AgentStudioEvent, StudioPage};
    use crate::workspace::focus::FocusManager;
    use crate::workspace::request_broker::RequestBroker;
    use crate::workspace::state::{WindowId, Workspace, WorkspaceData};
    use gpui::{
        AnyElement, App, AppContext as _, Context, Entity, IntoElement, Modifiers, Render,
        TestAppContext, VisualTestContext, Window, px, size,
    };
    use okena_core::factory::{
        PartDelivery, PartEffect, Revision, RevisionPart, RevisionStatus, SpecDiffLine,
    };
    use okena_core::spec_board::{Part, SpecBoard, Stage, Standing};
    use okena_views_sidebar::GlobalFactory;
    use std::cell::Cell;
    use std::rc::Rc;

    /// The page on its own, as the studio draws it.
    struct Page {
        studio: Entity<AgentStudio>,
        revision: Revision,
        board: SpecBoard,
    }

    impl Render for Page {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = crate::theme::theme(cx);
            let page: AnyElement = self.studio.update(cx, |s, cx| {
                s.render_revision_page(&self.revision, &self.board, &t, window, cx)
            });
            page
        }
    }

    fn revision(status: RevisionStatus, deliveries: &[(PartEffect, PartDelivery)]) -> Revision {
        Revision {
            id: "currency/2".into(),
            root: "spec:store:plans".into(),
            change: "currency".into(),
            number: 2,
            summary: "Every record carries its own currency".into(),
            diff: vec![SpecDiffLine {
                added: true,
                text: "A record holds an amount and its currency.".into(),
            }],
            commit: Some("0123456789abcdef".into()),
            status,
            parts: deliveries
                .iter()
                .enumerate()
                .map(|(i, (effect, delivery))| RevisionPart {
                    delivery: *delivery,
                    ..RevisionPart::new(format!("A-{i}"), *effect, "Keep the source currency.")
                })
                .collect(),
            proposed_at: 0,
            decided_at: None,
        }
    }

    fn init(cx: &mut App) {
        gpui_component::init(cx);
        let theme = cx.new(|_| AppTheme::new(ThemeMode::Dark, true));
        cx.set_global(GlobalTheme(theme));
        cx.set_global(okena_ui::theme::GlobalThemeProvider(crate::theme::theme));
        let settings = cx.new(|_| SettingsState::new(Default::default()));
        cx.set_global(GlobalSettings(settings));
    }

    /// What a studio on the machine `test`, which does not answer, is made
    /// with.
    fn context(data: WorkspaceData, cx: &mut App) -> InfoPanelContext {
        let config = okena_transport::RemoteConnectionConfig {
            id: "test".into(),
            name: "test".into(),
            host: "127.0.0.1".into(),
            port: 1,
            saved_token: None,
            token_obtained_at: None,
            tls: false,
            pinned_cert_sha256: None,
            local_endpoint: None,
            ssh: None,
            share_through: false,
        };
        InfoPanelContext {
            client: okena_transport::remote_action::RemoteActionClient::new(config, "t".into()),
            request_broker: cx.new(|_| RequestBroker::new()),
            workspace: cx.new(|_| Workspace::new(data)),
            focus_manager: cx.new(|_| FocusManager::new()),
            window_id: WindowId::Main,
            terminals: Default::default(),
            remote_manager: None,
        }
    }

    fn page(revision: Revision, cx: &mut TestAppContext) -> (Entity<Page>, &mut VisualTestContext) {
        cx.update(init);
        let board = SpecBoard {
            stage: Stage::Build,
            parts: vec![Part {
                key: "A-0".into(),
                title: "A very long title of a part that has to be cut short somewhere".into(),
                url: String::new(),
                standing: Standing::Building,
                step: "building",
                line: None,
                worker: Some("remote:test:w".into()),
                pr: None,
                from_qa: false,
            }],
        };
        let (view, cx) = cx.add_window_view(move |_, cx| {
            let ctx = context(WorkspaceData::empty(), cx);
            Page {
                studio: cx.new(|cx| AgentStudio::new(String::new(), ctx, false, cx)),
                revision,
                board,
            }
        });
        cx.run_until_parked();
        (view, cx)
    }

    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(selector).expect(selector).center();
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn only_a_proposed_revision_can_be_agreed_to(cx: &mut TestAppContext) {
        let parts = [(PartEffect::Steer, PartDelivery::Waiting)];
        let (view, cx) = page(revision(RevisionStatus::Proposed, &parts), cx);
        assert!(cx.debug_bounds("revision-agree").is_some());
        assert!(cx.debug_bounds("revision-reject").is_some());
        assert!(cx.debug_bounds("revision-take-back").is_none());

        view.update(cx, |p, cx| {
            p.revision.status = RevisionStatus::Agreed;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("revision-agree").is_none());
        assert!(cx.debug_bounds("revision-reject").is_none());
        assert!(cx.debug_bounds("revision-take-back").is_some());
    }

    #[gpui::test]
    fn taking_back_asks_once_more_first(cx: &mut TestAppContext) {
        let parts = [(PartEffect::Steer, PartDelivery::Sent)];
        let (view, cx) = page(revision(RevisionStatus::Agreed, &parts), cx);
        cx.simulate_resize(size(px(1440.0), px(900.0)));
        cx.run_until_parked();
        click("revision-take-back", cx);
        let sending =
            |cx: &mut VisualTestContext| view.read_with(cx, |p, cx| p.studio.read(cx).sending);
        assert!(!sending(cx), "the first click sends nothing");
        assert!(cx.debug_bounds("revision-take-back-yes").is_some());
        click("revision-take-back-no", cx);
        assert!(cx.debug_bounds("revision-take-back").is_some());
        assert!(!sending(cx));
    }

    #[gpui::test]
    fn a_part_that_needs_the_person_can_be_answered_on_a_narrow_page(cx: &mut TestAppContext) {
        let parts = [
            (PartEffect::Steer, PartDelivery::Objected),
            (PartEffect::Rebrief, PartDelivery::Confirmed),
            (PartEffect::Drop, PartDelivery::NeedsYou),
            (PartEffect::FollowUp, PartDelivery::Confirmed),
        ];
        let (_, cx) = page(revision(RevisionStatus::Agreed, &parts), cx);
        for width in [900.0, 1440.0] {
            cx.simulate_resize(size(px(width), px(1600.0)));
            cx.run_until_parked();
            for button in ["yes-A-0", "no-A-0", "yes-A-2", "no-A-2"] {
                let button: &'static str = Box::leak(format!("revision-{button}").into_boxed_str());
                let b = cx.debug_bounds(button).expect(button);
                assert!(b.right() <= px(width - 24.0), "{button} fits at {width}");
            }
            assert!(cx.debug_bounds("revision-yes-A-1").is_none());
            let built = cx.debug_bounds("revision-group-Being built").unwrap();
            let drop = cx.debug_bounds("revision-group-No longer needed").unwrap();
            let yes = cx.debug_bounds("revision-yes-A-2").unwrap();
            assert!(drop.contains(&yes.origin) && drop.contains(&yes.bottom_right()));
            if width < super::NARROW {
                assert!(drop.top() >= built.bottom(), "stacked, not overlapping");
            } else {
                assert_eq!(drop.top(), built.top(), "side by side");
                assert_eq!(drop.bottom(), built.bottom());
            }
        }
    }

    #[gpui::test]
    fn back_goes_to_the_spec(cx: &mut TestAppContext) {
        let (view, cx) = page(revision(RevisionStatus::Rejected, &[]), cx);
        view.update(cx, |p, cx| {
            p.studio.update(cx, |s, _| {
                s.project = Some(okena_core::project_studio::StudioCentre {
                    provider: "linear".into(),
                    group_id: "p1".into(),
                    title: "Currency".into(),
                    url: None,
                    change: None,
                });
                s.page = StudioPage::Revision("currency/2".into())
            })
        });
        click("revision-back", cx);
        view.read_with(cx, |p, cx| {
            assert_eq!(p.studio.read(cx).page, StudioPage::Spec)
        });
    }

    /// A studio opened on `currency/2` over `session`, or on its own, whose
    /// machine has `known` revisions. The count is how often it closed.
    fn opened<'a>(
        session: Option<&str>,
        known: Option<Vec<Revision>>,
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<AgentStudio>,
        Rc<Cell<usize>>,
        &'a mut VisualTestContext,
    ) {
        cx.update(|cx| {
            init(cx);
            if let Some(revisions) = known {
                keep_only(revisions, cx);
            }
        });
        let mut data = WorkspaceData::empty();
        data.projects = vec![
            serde_json::from_value(serde_json::json!({
                "id": "s1", "name": "Currency shaper", "path": "/specs", "agent": {},
                "spec_change": "currency",
            }))
            .unwrap(),
        ];
        let session = session.map(str::to_string);
        let closed = Rc::new(Cell::new(0));
        let count = closed.clone();
        let (studio, cx) = cx.add_window_view(move |_, cx| {
            cx.subscribe(&cx.entity(), move |_, _, event: &AgentStudioEvent, _| {
                if matches!(event, AgentStudioEvent::Close) {
                    count.set(count.get() + 1);
                }
            })
            .detach();
            let ctx = context(data, cx);
            AgentStudio::for_revision("currency/2".into(), None, session, ctx, false, cx)
        });
        cx.simulate_resize(size(px(1440.0), px(900.0)));
        cx.run_until_parked();
        (studio, closed, cx)
    }

    /// The machine `test` keeps just `revisions`.
    fn keep_only(revisions: Vec<Revision>, cx: &mut App) {
        crate::views::factory_mirror::change("test", cx, |s| s.revisions = revisions);
    }

    #[gpui::test]
    fn a_spec_with_no_project_has_its_revision_over_its_session(cx: &mut TestAppContext) {
        let known = vec![revision(RevisionStatus::Proposed, &[])];
        let (studio, closed, cx) = opened(Some("s1"), Some(known), cx);
        assert!(
            cx.debug_bounds("revision-agree").is_some(),
            "it is answered here"
        );
        click("revision-back", cx);
        assert!(cx.debug_bounds("revision-agree").is_none());
        studio.read_with(cx, |s, _| {
            assert_eq!(s.page, StudioPage::Spec);
            assert_eq!(s.project_id(), "s1");
        });
        assert_eq!(closed.get(), 0, "the session's studio is behind it");

        // Esc goes the same way, and only then closes.
        studio.update_in(cx, |s, window, cx| {
            s.page = StudioPage::Revision("currency/2".into());
            s.escape(window, cx);
            assert_eq!(s.page, StudioPage::Spec);
            s.escape(window, cx);
        });
        assert_eq!(closed.get(), 1);
    }

    #[gpui::test]
    fn with_no_session_open_the_revision_stands_on_its_own(cx: &mut TestAppContext) {
        let known = vec![revision(RevisionStatus::Proposed, &[])];
        let (_, closed, cx) = opened(None, Some(known), cx);
        assert!(cx.debug_bounds("revision-agree").is_some());
        click("revision-back", cx);
        assert_eq!(closed.get(), 1);
        // Taken away on the machine: it says so and does not go blank.
        cx.update(|_, cx| keep_only(vec![], cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("revision-missing").is_some());
    }

    #[gpui::test]
    fn a_revision_waits_for_the_first_read_of_its_machine(cx: &mut TestAppContext) {
        let (studio, _, cx) = opened(Some("s1"), None, cx);
        assert!(cx.debug_bounds("revision-missing").is_some());
        let known = vec![revision(RevisionStatus::Proposed, &[])];
        cx.update(|_, cx| keep_only(known, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("revision-agree").is_some());
        cx.update(|_, cx| keep_only(vec![], cx));
        cx.run_until_parked();
        studio.read_with(cx, |s, _| assert_eq!(s.page, StudioPage::Spec));
    }

    #[gpui::test]
    fn a_reply_replaces_the_revision_the_app_holds(cx: &mut TestAppContext) {
        cx.update(|cx| {
            for status in [RevisionStatus::Proposed, RevisionStatus::Agreed] {
                let reply = serde_json::to_value(revision(status, &[])).unwrap();
                keep_reply("test", reply, cx);
                let held = &cx.global::<GlobalFactory>().0["test"].revisions;
                assert_eq!(held.len(), 1);
                assert_eq!(held[0].status, status);
            }
        });
    }
}
