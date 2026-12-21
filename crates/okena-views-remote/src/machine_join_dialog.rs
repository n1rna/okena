//! "Add machine": join a Linux box over SSH through the local daemon and
//! follow its steps (`docs/reference/remote.md` § Machines over SSH). It is
//! the sidebar's one way to add a remote; a daemon SSH does not reach is
//! added by address and pairing code instead (`EnterAddress`, which opens
//! the Connect dialog).
//!
//! The dialog only asks and shows: the local daemon runs the join
//! (`MachineJoin`), this polls `MachineJoinStatus` and draws the step list
//! with each step's log. Once paired, the manager picks the saved connection
//! up, and "Set up with an agent" starts a local agent session whose goal is
//! the rendered `machine-setup` brief the job carries.

use crate::Cancel;
use gpui::prelude::*;
use gpui::*;
use okena_core::api::ActionRequest;
use okena_core::machines::{JoinState, JoinStepState, MachineJob, MachineReach};
use okena_remote_client::RemoteConnectionManager;
use okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
use okena_ui::button::{button, button_primary};
use okena_ui::input::{input_container, labeled_input};
use okena_ui::modal::{modal_backdrop, modal_content, modal_header};
use okena_ui::simple_input::{SimpleInput, SimpleInputState};
use okena_ui::theme::theme;
use okena_ui::toggle::{Segment, segmented_control};
use okena_ui::tokens::{ui_text_md, ui_text_ms, ui_text_sm};
use std::time::Duration;

/// How often a running join is read.
const POLL: Duration = Duration::from_millis(700);

pub struct MachineJoinDialog {
    remote_manager: Entity<RemoteConnectionManager>,
    focus_handle: FocusHandle,
    destination_input: Entity<SimpleInputState>,
    name_input: Entity<SimpleInputState>,
    /// Reach the daemon at the box's own address (a box on a tailnet), not
    /// through an SSH tunnel.
    direct: bool,
    initial_focus_done: bool,
    stage: Stage,
    /// Steps whose log is open. A running or failed step opens by itself.
    expanded: std::collections::HashSet<okena_core::machines::JoinStepId>,
}

enum Stage {
    Form {
        error: Option<String>,
    },
    Starting,
    Joining {
        job: Option<MachineJob>,
    },
    /// The setup agent was started.
    AgentStarted,
}

pub enum MachineJoinDialogEvent {
    Close,
    /// Add it by address and pairing code instead (the Connect dialog).
    EnterAddress,
}

impl okena_ui::overlay::CloseEvent for MachineJoinDialogEvent {
    fn is_close(&self) -> bool {
        matches!(self, Self::Close)
    }
}

impl EventEmitter<MachineJoinDialogEvent> for MachineJoinDialog {}

impl MachineJoinDialog {
    pub fn new(remote_manager: Entity<RemoteConnectionManager>, cx: &mut Context<Self>) -> Self {
        let destination_input = cx
            .new(|cx| SimpleInputState::new(cx).placeholder("user@host or an ~/.ssh/config alias"));
        let name_input =
            cx.new(|cx| SimpleInputState::new(cx).placeholder("Name (default: the host)"));
        Self {
            remote_manager,
            focus_handle: cx.focus_handle(),
            destination_input,
            name_input,
            direct: false,
            initial_focus_done: false,
            stage: Stage::Form { error: None },
            expanded: Default::default(),
        }
    }

    fn close(&self, cx: &mut Context<Self>) {
        cx.emit(MachineJoinDialogEvent::Close);
    }

    fn send(
        &self,
        action: ActionRequest,
        cx: &mut Context<Self>,
    ) -> Task<Result<serde_json::Value, String>> {
        self.remote_manager.update(cx, |rm, cx| {
            rm.send_action_with_result(LOCAL_DAEMON_CONNECTION_ID, action, cx)
        })
    }

    fn join(&mut self, cx: &mut Context<Self>) {
        let destination = self.destination_input.read(cx).value().trim().to_string();
        let name = self.name_input.read(cx).value().trim().to_string();
        if destination.is_empty() {
            self.stage = Stage::Form {
                error: Some("An SSH destination is required".into()),
            };
            cx.notify();
            return;
        }
        self.stage = Stage::Starting;
        cx.notify();
        let started = self.send(
            ActionRequest::MachineJoin {
                destination,
                name: (!name.is_empty()).then_some(name),
                repo_url: None,
                reach: self.direct.then_some(MachineReach::Direct),
            },
            cx,
        );
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let job = match started.await {
                Ok(v) => match v.get("job").and_then(|j| j.as_str()) {
                    Some(job) => job.to_string(),
                    None => {
                        let _ = this.update(cx, |this, cx| {
                            this.stage = Stage::Form {
                                error: Some(format!("Unexpected answer: {v}")),
                            };
                            cx.notify();
                        });
                        return;
                    }
                },
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        this.stage = Stage::Form { error: Some(e) };
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.stage = Stage::Joining { job: None };
                cx.notify();
            });
            loop {
                let Ok(read) = this.update(cx, |this, cx| {
                    this.send(ActionRequest::MachineJoinStatus { job: job.clone() }, cx)
                }) else {
                    return; // The dialog is gone.
                };
                let read = read.await.and_then(|v| {
                    serde_json::from_value::<MachineJob>(v).map_err(|e| e.to_string())
                });
                let done = match &read {
                    Ok(job) => job.state != JoinState::Running,
                    Err(_) => false,
                };
                let alive = this.update(cx, |this, cx| {
                    if let Ok(job) = read {
                        let finished = job.state == JoinState::Done;
                        this.stage = Stage::Joining { job: Some(job) };
                        if finished {
                            // The daemon saved the connection; connect to it.
                            this.remote_manager
                                .update(cx, |rm, cx| rm.auto_connect_all(cx));
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() || done {
                    return;
                }
                cx.background_executor().timer(POLL).await;
            }
        })
        .detach();
    }

    /// Start a local agent session briefed to finish setting the box up.
    fn set_up_with_agent(&mut self, cx: &mut Context<Self>) {
        let Stage::Joining { job: Some(job) } = &self.stage else {
            return;
        };
        let Some(brief) = job.setup_brief.clone().filter(|b| !b.trim().is_empty()) else {
            return;
        };
        let name = format!("Set up {}", job.name);
        // The agent works over `ssh`; it needs a directory here, and home is
        // as good as any.
        let root = std::env::var("HOME").unwrap_or_default();
        let started = self.send(
            ActionRequest::AgentStartSession {
                goal: brief,
                brief: None,
                name,
                root,
                project_ids: Vec::new(),
                agent_command: None,
                model: None,
                task_draft: None,
                task: None,
                purpose: None,
                context: Vec::new(),
                launch: None,
            },
            cx,
        );
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let result = started.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(_) => this.stage = Stage::AgentStarted,
                    Err(e) => {
                        if let Stage::Joining { job: Some(job) } = &mut this.stage {
                            job.error = Some(format!("Could not start the agent: {e}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_steps(&self, job: &MachineJob, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let mut list = div().flex().flex_col().gap(px(6.0));
        for step in &job.steps {
            let (mark, color) = match step.state {
                JoinStepState::Pending => ("○", t.text_muted),
                JoinStepState::Running => ("◐", t.term_blue),
                JoinStepState::Done => ("✓", t.term_green),
                JoinStepState::Failed => ("✗", t.term_red),
            };
            let open = self.expanded.contains(&step.id)
                || matches!(step.state, JoinStepState::Running | JoinStepState::Failed);
            let id = step.id;
            let header = div()
                .id(SharedString::from(format!("machine-step-{id:?}")))
                .flex()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.expanded.remove(&id) {
                        this.expanded.insert(id);
                    }
                    cx.notify();
                }))
                .child(div().text_color(rgb(color)).child(mark))
                .child(
                    div()
                        .text_size(ui_text_md(cx))
                        .text_color(rgb(t.text_primary))
                        .child(step.id.label()),
                )
                .children(step.summary.clone().map(|s| {
                    div()
                        .text_size(ui_text_sm(cx))
                        .text_color(rgb(t.text_muted))
                        .child(s)
                }));
            let log = (open && !step.log.is_empty()).then(|| {
                // The last lines; the whole log is in `okena machine join`.
                let tail: Vec<String> = step.log.iter().rev().take(40).rev().cloned().collect();
                div()
                    .id(SharedString::from(format!("machine-step-log-{id:?}")))
                    .ml(px(20.0))
                    .max_h(px(180.0))
                    .overflow_y_scroll()
                    .bg(rgb(t.bg_secondary))
                    .border_1()
                    .border_color(rgb(t.border))
                    .rounded(px(4.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .flex()
                    .flex_col()
                    .children(tail.into_iter().map(|line| {
                        div()
                            .text_size(ui_text_sm(cx))
                            .text_color(rgb(t.text_secondary))
                            .child(line)
                    }))
            });
            list = list.child(header).children(log);
        }
        list
    }
}

impl Render for MachineJoinDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let focus_handle = self.focus_handle.clone();

        if !self.initial_focus_done {
            self.initial_focus_done = true;
            self.destination_input.update(cx, |input, cx| {
                input.focus(window, cx);
            });
        }

        let body = match &self.stage {
            Stage::Form { error } => {
                let error = error.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(labeled_input("SSH destination:", &t).child(
                        input_container(&t, None).child(
                            SimpleInput::new(&self.destination_input).text_size(ui_text_md(cx)),
                        ),
                    ))
                    .child(
                        labeled_input("Name:", &t).child(
                            input_container(&t, None).child(
                                SimpleInput::new(&self.name_input).text_size(ui_text_md(cx)),
                            ),
                        ),
                    )
                    .child(
                        labeled_input("Reach:", &t).child(segmented_control(
                            "machine-join-reach",
                            &[
                                Segment {
                                    id: "tunnel".into(),
                                    label: "SSH tunnel",
                                    selected: !self.direct,
                                    disabled: false,
                                    tooltip: None,
                                },
                                Segment {
                                    id: "direct".into(),
                                    label: "Directly (tailnet)",
                                    selected: self.direct,
                                    disabled: false,
                                    tooltip: Some(
                                        "The daemon at the box's own name, for a box on your \
                                         tailnet such as a cmd-twr devbox"
                                            .into(),
                                    ),
                                },
                            ],
                            &t,
                            cx,
                            {
                                let this = cx.entity().downgrade();
                                move |i, _, cx| {
                                    let _ = this.update(cx, |this, cx| {
                                        this.direct = i == 1;
                                        cx.notify();
                                    });
                                }
                            },
                        )),
                    )
                    .child(
                        div()
                            .text_size(ui_text_sm(cx))
                            .text_color(rgb(t.text_muted))
                            .child(
                                "okena connects with your SSH keys and runs its daemon on the \
                                 box (a Linux machine): the one already running there when the \
                                 box has okena installed (a cmd-twr devbox), else a build, which \
                                 takes several minutes the first time. For a cmd-twr devbox, \
                                 join root@devbox-<name>-code directly.",
                            ),
                    )
                    .children(error.map(|e| {
                        div()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.term_red))
                            .child(e)
                    }))
                    .child(
                        div()
                            .id("machine-join-by-address")
                            .text_size(ui_text_sm(cx))
                            .text_color(rgb(t.term_blue))
                            .cursor_pointer()
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(MachineJoinDialogEvent::EnterAddress);
                            }))
                            .child(
                                "No SSH to it, or okena already runs there? Add it with an \
                                 address and a pairing code…",
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .justify_end()
                            .child(
                                button("machine-join-cancel", "Cancel", &t)
                                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                            )
                            .child(
                                button_primary("machine-join-start", "Join", &t)
                                    .on_click(cx.listener(|this, _, _, cx| this.join(cx))),
                            ),
                    )
            }
            Stage::Starting | Stage::Joining { job: None } => div()
                .text_size(ui_text_ms(cx))
                .text_color(rgb(t.text_secondary))
                .child("Starting…"),
            Stage::Joining { job: Some(job) } => {
                let job = job.clone();
                let steps = self.render_steps(&job, cx);
                let status = match (&job.state, &job.error) {
                    (_, Some(e)) => Some((e.clone(), t.term_red)),
                    (JoinState::Done, None) => Some((
                        format!("{} is connected as {}.", job.destination, job.name),
                        t.term_green,
                    )),
                    _ => None,
                };
                let done = job.state == JoinState::Done;
                let has_brief = job
                    .setup_brief
                    .as_deref()
                    .is_some_and(|b| !b.trim().is_empty());
                let running = job.state == JoinState::Running;
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(steps)
                    .children(status.map(|(text, color)| {
                        div()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(color))
                            .child(text)
                    }))
                    .when(done, |el| {
                        el.child(
                            div()
                                .text_size(ui_text_sm(cx))
                                .text_color(rgb(t.text_muted))
                                .child(
                                    "An agent can finish the setup over SSH: git and gh logins, \
                                     agent CLIs, repositories to clone.",
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .justify_end()
                            .child(
                                button(
                                    "machine-join-close",
                                    if running { "Hide" } else { "Close" },
                                    &t,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                            )
                            .when(done && has_brief, |el| {
                                el.child(
                                    button_primary(
                                        "machine-join-agent",
                                        "Set up with an agent",
                                        &t,
                                    )
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.set_up_with_agent(cx)),
                                    ),
                                )
                            }),
                    )
            }
            Stage::AgentStarted => div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.term_green))
                        .child("The setup agent started; it is in your agent sessions."),
                )
                .child(
                    div().flex().justify_end().child(
                        button_primary("machine-join-done", "Close", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    ),
                ),
        };

        modal_backdrop("machine-join-backdrop", &t)
            .track_focus(&focus_handle)
            .key_context("MachineJoinDialog")
            .items_center()
            .on_action(cx.listener(|this, _: &Cancel, _, cx| this.close(cx)))
            .child(
                modal_content("machine-join-modal", &t)
                    .w(px(560.0))
                    .child(modal_header(
                        "Add machine",
                        None::<&str>,
                        &t,
                        cx,
                        cx.listener(|this, _, _, cx| this.close(cx)),
                    ))
                    .child(div().p(px(16.0)).child(body)),
            )
    }
}

okena_ui::impl_focusable!(MachineJoinDialog);
