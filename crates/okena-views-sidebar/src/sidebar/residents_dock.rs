//! The residents' row: one face per long-lived agent, above the sidebar's
//! lists, in every view of them.
//!
//! Residents (`docs/reference/residents.md`) are kept one of each and known by
//! name, so they get neither a card nor a place in the lists: their sessions
//! are left out of those (`is_resident`). A face shows how its session is
//! doing (a ring in the state's colour, a dot when it wants you, grey and
//! asleep when it is not running), its name sits under it, and a click opens
//! it — starting or resuming it on its machine when it is not running.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::prelude::*;
use gpui::*;
use gpui_component::tooltip::Tooltip;
use okena_core::residents::{ApiResident, Mood, blob_svg};
use okena_ui::theme::theme;

use super::Sidebar;
use crate::agent_card::{CardState, card_state};

/// The face's size, and the ring's around it.
const FACE: f32 = 30.0;
const RING: f32 = 38.0;

/// One face in the row.
pub(super) struct DockResident {
    /// The machine it is on: its connection's id.
    pub(super) connection_id: String,
    /// That machine's name, for a resident not on this one.
    pub(super) machine: Option<String>,
    pub(super) resident: ApiResident,
    /// Its open session's project id, when it has one.
    pub(super) session: Option<String>,
    /// What its session is doing, as its card would say.
    pub(super) card: CardState,
    pub(super) mood: Mood,
    /// What its agent last said it is doing.
    pub(super) status: Option<String>,
}

/// Whether `p` is a resident's session: listed by its face, not in the lists.
pub fn is_resident(p: &okena_workspace::state::ProjectData) -> bool {
    p.agent_purpose
        .as_ref()
        .is_some_and(|purpose| purpose.resident_id().is_some())
}

/// The face of a resident in `color` and `mood`, made once per pair.
fn face(color: &str, mood: Mood) -> Arc<Image> {
    static FACES: OnceLock<Mutex<HashMap<(String, Mood), Arc<Image>>>> = OnceLock::new();
    let mut faces = FACES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    faces
        .entry((color.to_string(), mood))
        .or_insert_with(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                blob_svg(color, mood).into_bytes(),
            ))
        })
        .clone()
}

impl Sidebar {
    /// Every machine's residents with their sessions: this machine's first,
    /// then each connected machine's, as each daemon lists them.
    pub(super) fn dock_residents(&self, cx: &App) -> Vec<DockResident> {
        let local = okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
        let mut machines = self.remote_connection_snapshots(cx);
        machines.retain(|c| {
            c.config.id == local
                || matches!(
                    c.status,
                    okena_transport::client::ConnectionStatus::Connected
                )
        });
        machines.sort_by_key(|c| c.config.id != local);
        let workspace = self.workspace.read(cx);
        let registry = self.terminals.lock();
        let mut out = Vec::new();
        for machine in machines {
            let connection_id = machine.config.id.clone();
            for resident in machine.residents {
                let session = workspace.data().projects.iter().find(|p| {
                    !p.is_closed()
                        && p.connection_id.as_deref().unwrap_or(local) == connection_id
                        && p.agent_purpose
                            .as_ref()
                            .and_then(|purpose| purpose.resident_id())
                            == Some(resident.id.as_str())
                });
                let (card, activity, status) = match session {
                    Some(p) => {
                        let split = p.pane_split(|tid| {
                            registry.contains_key(tid)
                                && workspace.agent_activity(&p.id, tid).is_some()
                        });
                        let lead = split.lead.as_deref();
                        let running = lead.is_some_and(|tid| registry.contains_key(tid));
                        let activity = lead.and_then(|tid| workspace.agent_activity(&p.id, tid));
                        let status = p
                            .agent
                            .as_ref()
                            .and_then(|a| a.status.clone())
                            .filter(|s| !s.trim().is_empty());
                        (card_state(running, activity), activity, status)
                    }
                    None => (CardState::Stopped, None, None),
                };
                let mood = if card == CardState::Stopped {
                    Mood::Stopped
                } else {
                    Mood::of(activity.or(Some(card)), true)
                };
                out.push(DockResident {
                    connection_id: connection_id.clone(),
                    machine: (connection_id != local).then(|| machine.config.name.clone()),
                    resident,
                    session: session.map(|p| p.id.clone()),
                    card,
                    mood,
                    status,
                });
            }
        }
        out
    }

    /// The row of faces; nothing when no machine has a resident.
    pub(super) fn render_residents_dock(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let residents = self.dock_residents(cx);
        if residents.is_empty() {
            return None;
        }
        let t = theme(cx);
        let focused = self.focus_manager.read(cx).focused_project_id().cloned();
        let faces: Vec<AnyElement> = residents
            .into_iter()
            .map(|r| {
                let open = r.session.is_some() && r.session == focused;
                self.render_resident_face(r, open, cx)
            })
            .collect();
        Some(
            div()
                .id("residents-dock")
                .debug_selector(|| "residents-dock".to_string())
                .w_full()
                .flex_shrink_0()
                .flex()
                .items_start()
                .gap(px(2.0))
                .px(px(8.0))
                .pt(px(8.0))
                .pb(px(6.0))
                .border_b_1()
                .border_color(rgb(t.border))
                .overflow_x_scroll()
                .children(faces)
                .into_any_element(),
        )
    }

    fn render_resident_face(
        &self,
        r: DockResident,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let state_color = super::look::state_color(r.card, &t);
        let attention = r.mood == Mood::Attention;
        // The ring says what the face already shows, louder: the state's
        // colour while it works or wants you, nothing while it idles, a quiet
        // dashed one while it is not running.
        let ring = div()
            .absolute()
            .top_0()
            .left_0()
            .size(px(RING))
            .rounded_full()
            .border_2();
        let ring = match r.mood {
            Mood::Attention => ring.border_color(rgb(state_color)),
            Mood::Working => ring.border_dashed().border_color(rgb(state_color)),
            Mood::Stopped => ring
                .border_dashed()
                .border_color(okena_ui::theme::with_alpha(t.text_muted, 0.45)),
            Mood::Idle if open => {
                ring.border_color(okena_ui::theme::with_alpha(t.text_primary, 0.5))
            }
            Mood::Idle => ring.border_color(okena_ui::theme::with_alpha(t.border, 0.0)),
        };
        let mut tip = r.resident.name.clone();
        if !r.resident.role.is_empty() {
            tip.push_str(" · ");
            tip.push_str(&r.resident.role);
        }
        if let Some(machine) = &r.machine {
            tip.push_str(&format!(" · on {machine}"));
        }
        tip.push('\n');
        tip.push_str(r.mood.label());
        if let Some(status) = &r.status {
            tip.push_str(" — ");
            tip.push_str(status);
        }
        if r.session.is_none() || r.mood == Mood::Stopped {
            tip.push_str("\nClick to start");
        }
        let tip: SharedString = tip.into();
        let selector = format!("resident-{}-{}", r.connection_id, r.resident.id);
        let broker = self.request_broker.clone();
        let connection_id = r.connection_id.clone();
        let resident_id = r.resident.id.clone();
        let name_color = if attention {
            state_color
        } else if open {
            t.text_primary
        } else {
            t.text_muted
        };
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .cursor_pointer()
            .flex_shrink_0()
            .w(px(52.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(3.0))
            .child(
                div()
                    .relative()
                    .size(px(RING))
                    .child(ring)
                    .child(
                        div()
                            .absolute()
                            .top(px((RING - FACE) / 2.0))
                            .left(px((RING - FACE) / 2.0))
                            .size(px(FACE))
                            .child(img(face(&r.resident.color, r.mood)).size(px(FACE))),
                    )
                    .when(attention, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(-1.0))
                                .right(px(-1.0))
                                .size(px(10.0))
                                .rounded_full()
                                .bg(rgb(state_color))
                                .border_2()
                                .border_color(rgb(t.bg_secondary)),
                        )
                    }),
            )
            .child(
                div()
                    .max_w(px(52.0))
                    .truncate()
                    .text_size(okena_ui::tokens::ui_text(11.0, cx))
                    .when(attention, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .text_color(rgb(name_color))
                    .child(r.resident.name.clone()),
            )
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(move |_, _window, cx| {
                let connection_id = connection_id.clone();
                let resident = resident_id.clone();
                broker.update(cx, |b, cx| {
                    b.push_workbench_request(
                        okena_workspace::requests::WorkbenchRequest::OpenResident {
                            connection_id,
                            resident,
                        },
                        cx,
                    );
                });
            })
            .into_any_element()
    }
}
