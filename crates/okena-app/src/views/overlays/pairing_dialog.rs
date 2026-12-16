use crate::keybindings::Cancel;
use crate::theme::theme;
use crate::ui::tokens::{ui_text, ui_text_md, ui_text_sm};
use crate::views::components::{modal_backdrop, modal_content, modal_header};
use gpui::prelude::*;
use gpui::*;
use okena_core::api::ActionRequest;
use okena_core::machines::{MachinePairCode, PairTarget};
use okena_remote_server::local::{DaemonEndpoint, LocalPairCode};
use okena_transport::client::tls::format_fingerprint;
use std::time::Instant;

pub struct PairingDialog {
    focus_handle: FocusHandle,
    endpoint: Option<DaemonEndpoint>,
    code: String,
    code_created_at: Instant,
    remaining_secs: u64,
    expired: bool,
    error: Option<String>,
    /// Machines this computer is connected to that a device can be paired
    /// with through it; empty until the daemon answers.
    targets: Vec<PairTarget>,
    /// The machine the code is for: an index into `targets`, `None` for
    /// this computer.
    selected: Option<usize>,
    /// Where a device reaches the selected machine, when it can.
    address: Option<String>,
    /// The selected machine's certificate pin, as this computer saved it.
    machine_fingerprint: Option<String>,
    expires_in: u64,
    /// Bumped per request, so a slow answer for a machine no longer
    /// selected is dropped.
    request_seq: u64,
}

/// A code from either this computer's daemon or a machine it is connected to.
enum CodeOutcome {
    Local(LocalPairCode),
    Machine(MachinePairCode),
}

pub enum PairingDialogEvent {
    Close,
}

impl EventEmitter<PairingDialogEvent> for PairingDialog {}

impl PairingDialog {
    pub fn new(endpoint: Option<DaemonEndpoint>, cx: &mut Context<Self>) -> Self {
        // Start countdown timer
        cx.spawn(async move |this: WeakEntity<PairingDialog>, cx| {
            loop {
                smol::Timer::after(std::time::Duration::from_secs(1)).await;
                let should_continue = this.update(cx, |this, cx| {
                    if !this.code.is_empty() {
                        this.remaining_secs =
                            seconds_remaining(this.code_created_at, this.expires_in);
                        if this.remaining_secs == 0 {
                            this.expired = true;
                        }
                        cx.notify();
                    }
                    true
                });
                if should_continue.is_err() {
                    break;
                }
            }
        })
        .detach();

        let dialog = Self {
            focus_handle: cx.focus_handle(),
            endpoint,
            code: String::new(),
            code_created_at: Instant::now(),
            remaining_secs: 0,
            expired: false,
            error: None,
            targets: Vec::new(),
            selected: None,
            address: None,
            machine_fingerprint: None,
            expires_in: 60,
            request_seq: 0,
        };

        dialog.load_targets(cx);
        let mut dialog = dialog;
        dialog.request_new_code(cx);
        dialog
    }

    /// Ask the daemon which machines a device can be paired with through it.
    fn load_targets(&self, cx: &mut Context<Self>) {
        let Some(endpoint) = self.endpoint.clone() else {
            return;
        };
        cx.spawn(async move |this: WeakEntity<PairingDialog>, cx| {
            let targets = cx
                .background_executor()
                .spawn(async move {
                    okena_remote_server::local::post_action(
                        &endpoint,
                        &ActionRequest::MachinePairTargets,
                        std::time::Duration::from_secs(10),
                    )
                    .ok()
                    .and_then(|v| serde_json::from_value::<Vec<PairTarget>>(v).ok())
                    .unwrap_or_default()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.targets = targets;
                cx.notify();
            });
        })
        .detach();
    }

    /// Reach this computer through the selected machine, or stop.
    fn toggle_share(&mut self, cx: &mut Context<Self>) {
        let (Some(index), Some(endpoint)) = (self.selected, self.endpoint.clone()) else {
            return;
        };
        let Some(target) = self.targets.get(index).cloned() else {
            return;
        };
        let share = !target.shared;
        cx.spawn(async move |this: WeakEntity<PairingDialog>, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    okena_remote_server::local::post_action(
                        &endpoint,
                        &ActionRequest::MachineShare {
                            name: target.id,
                            share,
                        },
                        std::time::Duration::from_secs(20),
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(_) => {
                        if let Some(t) = this.targets.get_mut(index) {
                            t.shared = share;
                        }
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select(&mut self, selected: Option<usize>, cx: &mut Context<Self>) {
        if self.selected == selected {
            return;
        }
        if self.selected.is_none() {
            // Leaving this computer: its code is not needed any more.
            self.invalidate_code(cx);
        }
        self.selected = selected;
        self.generate_new_code(cx);
    }

    fn request_new_code(&mut self, cx: &mut Context<Self>) {
        self.request_seq += 1;
        let seq = self.request_seq;
        let machine = self
            .selected
            .and_then(|i| self.targets.get(i))
            .map(|t| t.id.clone());
        let Some(endpoint) = self.endpoint.clone() else {
            cx.spawn(async move |this: WeakEntity<PairingDialog>, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.code.clear();
                    this.remaining_secs = 0;
                    this.expired = true;
                    this.error = Some("Local daemon connection is not ready".to_string());
                    cx.notify();
                });
            })
            .detach();
            return;
        };

        cx.spawn(async move |this: WeakEntity<PairingDialog>, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    match machine {
                        None => okena_remote_server::local::request_pair_code(&endpoint)
                            .map(CodeOutcome::Local),
                        Some(name) => okena_remote_server::local::post_action(
                            &endpoint,
                            &ActionRequest::MachinePairCode { name },
                            std::time::Duration::from_secs(40),
                        )
                        .and_then(|v| {
                            serde_json::from_value::<MachinePairCode>(v)
                                .map_err(|e| format!("Unexpected answer: {e}"))
                        })
                        .map(CodeOutcome::Machine),
                    }
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                if this.request_seq != seq {
                    return;
                }
                match outcome {
                    Ok(outcome) => {
                        let (code, expires_in) = match outcome {
                            CodeOutcome::Local(code) => {
                                this.address = None;
                                this.machine_fingerprint = None;
                                (code.code, code.expires_in)
                            }
                            CodeOutcome::Machine(code) => {
                                this.address = code.address;
                                this.machine_fingerprint = code.fingerprint;
                                (code.code, code.expires_in)
                            }
                        };
                        this.code = code;
                        this.code_created_at = Instant::now();
                        this.expires_in = expires_in;
                        this.remaining_secs = expires_in;
                        this.expired = false;
                        this.error = None;
                    }
                    Err(e) => {
                        this.code.clear();
                        this.remaining_secs = 0;
                        this.expired = true;
                        this.error = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Drop this computer's code. A machine's code expires on its own.
    fn invalidate_code(&self, cx: &mut Context<Self>) {
        if self.selected.is_some() {
            return;
        }
        let Some(endpoint) = self.endpoint.clone() else {
            return;
        };

        cx.spawn(async move |_this: WeakEntity<PairingDialog>, cx| {
            cx.background_executor()
                .spawn(async move {
                    okena_remote_server::local::invalidate_pair_code(&endpoint);
                })
                .await;
        })
        .detach();
    }

    fn clear_current_code(&mut self) {
        self.code.clear();
        self.remaining_secs = 0;
        self.expired = false;
        self.error = None;
        self.address = None;
        self.machine_fingerprint = None;
    }

    fn close(&self, cx: &mut Context<Self>) {
        self.invalidate_code(cx);
        cx.emit(PairingDialogEvent::Close);
    }

    fn generate_new_code(&mut self, cx: &mut Context<Self>) {
        self.clear_current_code();
        self.request_new_code(cx);
        cx.notify();
    }
}

fn seconds_remaining(created_at: Instant, expires_in: u64) -> u64 {
    expires_in.saturating_sub(created_at.elapsed().as_secs())
}

impl Render for PairingDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let focus_handle = self.focus_handle.clone();

        if !focus_handle.is_focused(window) {
            window.focus(&focus_handle, cx);
        }

        let code = self.code.clone();
        let code_for_copy = code.clone();
        let expired = self.expired;
        let remaining = self.remaining_secs;
        let error = self.error.clone();
        let loading = code.is_empty() && error.is_none() && !expired;
        // TLS cert fingerprint, shown so the host can read it out for the client
        // to verify during pairing. `None` when the server runs without TLS.
        let fingerprint = match self.selected {
            None => crate::remote::tls::read_fingerprint(
                &crate::workspace::persistence::config_dir(),
            ),
            Some(_) => self.machine_fingerprint.clone(),
        };
        let selected = self.selected;
        let targets = self.targets.clone();
        let machine_note = selected.and_then(|i| targets.get(i)).map(|target| {
            match &self.address {
                Some(address) => format!("For {} at {address}", target.name),
                None => format!(
                    "For {}. It is reached through this computer, so a device needs its own way to it.",
                    target.name
                ),
            }
        });

        modal_backdrop("pairing-dialog-backdrop", &t)
            .track_focus(&focus_handle)
            .key_context("PairingDialog")
            .items_center()
            .on_action(cx.listener(|this, _: &Cancel, _, cx| {
                this.close(cx);
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.close(cx);
            }))
            .child(
                modal_content("pairing-dialog-modal", &t)
                    .w(px(400.0))
                    .child(modal_header(
                        "Pair Device",
                        Some("Enter this code on your client to connect"),
                        &t,
                        cx,
                        cx.listener(|this, _, _, cx| this.close(cx)),
                    ))
                    .child(
                        div()
                            .px(px(24.0))
                            .py(px(24.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(16.0))
                            // Which machine the code is for.
                            .when(!targets.is_empty(), |d| {
                                let mut row = div().w_full().flex().flex_wrap().gap(px(6.0));
                                let names = std::iter::once((None, "This computer".to_string()))
                                    .chain(
                                        targets
                                            .iter()
                                            .enumerate()
                                            .map(|(i, t)| (Some(i), t.name.clone())),
                                    );
                                for (index, name) in names {
                                    let active = index == selected;
                                    row = row.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "pair-target-{}",
                                                index.map_or(-1, |i| i as i64)
                                            )))
                                            .cursor_pointer()
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(px(4.0))
                                            .border_1()
                                            .border_color(rgb(if active { t.term_cyan } else { t.border }))
                                            .bg(rgb(if active { t.bg_hover } else { t.bg_secondary }))
                                            .text_size(ui_text_sm(cx))
                                            .text_color(rgb(t.text_primary))
                                            .hover(|s| s.bg(rgb(t.bg_hover)))
                                            .child(name)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.select(index, cx);
                                            })),
                                    );
                                }
                                d.child(row)
                            })
                            .when_some(machine_note, |d, note| {
                                d.child(
                                    div()
                                        .w_full()
                                        .text_size(ui_text_sm(cx))
                                        .text_color(rgb(t.text_muted))
                                        .child(note),
                                )
                            })
                            // Reach this computer through the selected machine.
                            .when_some(
                                selected.and_then(|i| targets.get(i)).cloned(),
                                |d, target| {
                                    d.child(
                                        div()
                                            .id("pair-share-toggle")
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .cursor_pointer()
                                            .text_size(ui_text_sm(cx))
                                            .text_color(rgb(t.text_primary))
                                            .child(
                                                div()
                                                    .size(px(14.0))
                                                    .rounded(px(3.0))
                                                    .border_1()
                                                    .border_color(rgb(t.border))
                                                    .when(target.shared, |b| b.bg(rgb(t.term_cyan))),
                                            )
                                            .child(format!(
                                                "Reach this computer through {} too",
                                                target.name
                                            ))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_share(cx);
                                            })),
                                    )
                                },
                            )
                            .when(loading, |d| {
                                d.child(
                                    div()
                                        .text_size(ui_text_md(cx))
                                        .text_color(rgb(t.text_muted))
                                        .child("Generating code..."),
                                )
                            })
                            .when_some(error, |d, error| {
                                d.child(
                                    div()
                                        .text_size(ui_text_md(cx))
                                        .text_color(rgb(t.term_red))
                                        .child(error),
                                )
                            })
                            // Code display
                            .when(!expired && !code.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(ui_text(32.0, cx))
                                        .font_weight(FontWeight::BOLD)
                                        .font_family("JetBrains Mono")
                                        .text_color(rgb(t.term_yellow))
                                        .child(code.clone()),
                                )
                            })
                            .when(expired, |d| {
                                d.child(
                                    div()
                                        .text_size(ui_text(18.0, cx))
                                        .text_color(rgb(t.text_muted))
                                        .child(if code.is_empty() { "No code available" } else { "Code expired" }),
                                )
                            })
                            // Countdown or generate button
                            .when(!expired && !code.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(ui_text_md(cx))
                                        .text_color(rgb(t.text_muted))
                                        .child(format!("Expires in {}s", remaining)),
                                )
                            })
                            // TLS certificate fingerprint (when serving over TLS)
                            .when_some(fingerprint, |d, fp| {
                                d.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_size(ui_text_sm(cx))
                                                .text_color(rgb(t.text_muted))
                                                .child("TLS certificate fingerprint — verify it matches the one shown on the client:"),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .bg(rgb(t.bg_secondary))
                                                .border_1()
                                                .border_color(rgb(t.border))
                                                .rounded(px(4.0))
                                                .px(px(8.0))
                                                .py(px(6.0))
                                                .text_size(ui_text_sm(cx))
                                                .text_color(rgb(t.text_primary))
                                                .child(format_fingerprint(&fp)),
                                        ),
                                )
                            })
                            // Buttons row
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.0))
                                    .when(!expired && !code_for_copy.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .id("copy-code-btn")
                                                .cursor_pointer()
                                                .px(px(12.0))
                                                .py(px(6.0))
                                                .rounded(px(4.0))
                                                .bg(rgb(t.bg_secondary))
                                                .border_1()
                                                .border_color(rgb(t.border))
                                                .text_size(ui_text_md(cx))
                                                .text_color(rgb(t.text_primary))
                                                .hover(|s| s.bg(rgb(t.bg_hover)))
                                                .child("Copy Code")
                                                .on_click(move |_, _window, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(code_for_copy.clone()),
                                                    );
                                                }),
                                        )
                                    })
                                    .when(expired, |d| {
                                        d.child(
                                            div()
                                                .id("generate-new-code-btn")
                                                .cursor_pointer()
                                                .px(px(12.0))
                                                .py(px(6.0))
                                                .rounded(px(4.0))
                                                .bg(rgb(t.term_cyan))
                                                .text_size(ui_text_md(cx))
                                                .text_color(rgb(t.bg_primary))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .hover(|s| s.opacity(0.9))
                                                .child("Generate New Code")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.generate_new_code(cx);
                                                })),
                                        )
                                    }),
                            ),
                    ),
            )
    }
}

impl_focusable!(PairingDialog);
