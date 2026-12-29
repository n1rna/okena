//! Settings → Automations: what the daemon does on its own to keep agents
//! moving — loops, the orchestrator, the Fable-limit fallback — and whether
//! GitHub and Linear answer, for one machine at a time.
//!
//! Schedules and triggers (cron jobs, the Linear label intake, PR
//! auto-approve, Slack) are not here: they live in cmd-twr, which drives
//! okena through the daemon's actions (ADR-0014).
//!
//! The supervisor runs on the machine whose daemon holds it, so the page edits
//! *that* machine's `settings.automations`: this machine's through the
//! settings entity (the desktop mirrors its settings to its own daemon), a
//! remote's through `GetSettings` / `SetSettings` over its connection. A
//! remote patch is the difference from what was read, so a key removed here
//! is removed there, and anything a newer daemon knows that this build does
//! not is left alone.

use super::SettingsPanel;
use super::components::{
    Segment, section_container, section_header, section_note, segmented_control,
    settings_input_row, settings_row, settings_row_with_desc, toggle_switch,
};
use super::render_library::{muted_row, text_input};
use crate::settings::settings_entity;
use crate::theme::theme;
use crate::ui::tokens::{ui_text, ui_text_md, ui_text_ms};
use crate::views::components::{SimpleInput, SimpleInputState};
use crate::views::host_route;
use gpui::prelude::*;
use gpui::*;
use gpui_component::h_flex;
use okena_automations::orchestrator::{Mode, RemoteAccess};
use okena_automations::{AutomationsConfig, LoopGoal, MergeMethod};
use okena_core::api::ActionRequest;
use okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
use okena_transport::remote_action::RemoteActionClient;
use serde_json::Value;

/// The page's state, kept by the settings panel.
pub(super) struct AutomationsPage {
    /// The connection whose automations are shown.
    machine: String,
    /// What was read from it; `None` until the read answers.
    config: Option<AutomationsConfig>,
    /// The machine `config` was read from, so a switch reloads.
    loaded_for: Option<String>,
    integrations: Option<Value>,
    busy: bool,
    /// The last outcome to show: `(is_error, text)`.
    message: Option<(bool, String)>,

    loop_reviewers: Entity<SimpleInputState>,
    loop_stall: Entity<SimpleInputState>,
    loop_nudges: Entity<SimpleInputState>,
    loop_remind: Entity<SimpleInputState>,
    loop_escalate: Entity<SimpleInputState>,
    orchestrator_model: Entity<SimpleInputState>,
}

impl AutomationsPage {
    pub(super) fn new(cx: &mut Context<SettingsPanel>) -> Self {
        Self {
            machine: LOCAL_DAEMON_CONNECTION_ID.to_string(),
            config: None,
            loaded_for: None,
            integrations: None,
            busy: false,
            message: None,
            loop_reviewers: text_input(cx, "GitHub logins asked in turn, comma-separated", None),
            loop_stall: text_input(cx, "20", None),
            loop_nudges: text_input(cx, "8", None),
            loop_remind: text_input(cx, "60", None),
            loop_escalate: text_input(cx, "240", None),
            orchestrator_model: text_input(cx, "fable (empty: the agent's default)", None),
        }
    }
}

// ── Pure helpers ────────────────────────────────────────────────────────────

/// `a, b,, c` → `[a, b, c]`.
fn split_list(text: &str) -> Vec<String> {
    text.split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn opt(text: &str) -> Option<String> {
    let t = text.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// The patch that turns `old` into `new` under `SetSettings`' deep merge:
/// changed values, and `null` for every key `new` dropped.
fn diff_patch(old: &Value, new: &Value) -> Value {
    match (old, new) {
        (Value::Object(o), Value::Object(n)) => {
            let mut out = serde_json::Map::new();
            for (k, nv) in n {
                match o.get(k) {
                    Some(ov) if ov == nv => {}
                    Some(ov) if ov.is_object() && nv.is_object() => {
                        out.insert(k.clone(), diff_patch(ov, nv));
                    }
                    _ => {
                        out.insert(k.clone(), nv.clone());
                    }
                }
            }
            for k in o.keys() {
                if !n.contains_key(k) {
                    out.insert(k.clone(), Value::Null);
                }
            }
            Value::Object(out)
        }
        _ => new.clone(),
    }
}

/// The client for `machine`, from the panel's local one.
fn client_for(
    local: &Option<RemoteActionClient>,
    machine: &str,
    cx: &App,
) -> Result<RemoteActionClient, String> {
    let local = local.as_ref().ok_or("okena's daemon is not connected")?;
    host_route::client_for_host(local, machine, cx)
}

fn post(client: &RemoteActionClient, action: ActionRequest) -> Result<Value, String> {
    client.post_action(action).map(|v| v.unwrap_or(Value::Null))
}

// ── Loading and saving ──────────────────────────────────────────────────────

impl SettingsPanel {
    fn automations_is_local(&self) -> bool {
        self.automations.machine == LOCAL_DAEMON_CONNECTION_ID
    }

    /// Read the machine's configuration and its integrations.
    pub(super) fn load_automations(&mut self, cx: &mut Context<Self>) {
        let machine = self.automations.machine.clone();
        let client = match client_for(&self.action_client, &machine, cx) {
            Ok(c) => c,
            Err(e) => {
                // This machine's configuration is in the settings entity;
                // only its status needs the daemon.
                if self.automations_is_local() {
                    let config = settings_entity(cx).read(cx).settings.automations.clone();
                    self.fill_automation_inputs(&config, cx);
                    self.automations.config = Some(config);
                }
                self.automations.message = Some((true, e));
                self.automations.loaded_for = Some(machine);
                cx.notify();
                return;
            }
        };
        let local = self
            .automations_is_local()
            .then(|| settings_entity(cx).read(cx).settings.automations.clone());
        self.automations.busy = true;
        self.automations.loaded_for = Some(machine.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                let config = match local {
                    Some(c) => c,
                    None => {
                        let settings = post(&client, ActionRequest::GetSettings)?;
                        serde_json::from_value(settings["automations"].clone()).unwrap_or_default()
                    }
                };
                let integrations = post(&client, ActionRequest::AutomationsIntegrations).ok();
                Ok::<_, String>((config, integrations))
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.automations.machine != machine {
                        return;
                    }
                    this.automations.busy = false;
                    match result {
                        Ok((config, integrations)) => {
                            this.automations.integrations = integrations;
                            this.fill_automation_inputs(&config, cx);
                            this.automations.config = Some(config);
                        }
                        Err(e) => this.automations.message = Some((true, e)),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn set_automation_input(
        input: &Entity<SimpleInputState>,
        value: String,
        cx: &mut Context<Self>,
    ) {
        input.update(cx, |i, cx| i.set_value(value, cx));
    }

    fn fill_automation_inputs(&mut self, config: &AutomationsConfig, cx: &mut Context<Self>) {
        let p = &self.automations;
        let pairs = [
            (
                p.loop_reviewers.clone(),
                config.loops.merge.reviewers.join(", "),
            ),
            (p.loop_stall.clone(), config.loops.stall_minutes.to_string()),
            (p.loop_nudges.clone(), config.loops.max_nudges.to_string()),
            (
                p.loop_remind.clone(),
                config.loops.merge.remind_minutes.to_string(),
            ),
            (
                p.loop_escalate.clone(),
                config.loops.merge.escalate_minutes.to_string(),
            ),
            (
                p.orchestrator_model.clone(),
                config.orchestrator.model.clone().unwrap_or_default(),
            ),
        ];
        for (input, value) in pairs {
            Self::set_automation_input(&input, value, cx);
        }
    }

    /// Write `config` to the machine shown, then check its integrations again.
    fn apply_automations(&mut self, config: AutomationsConfig, note: &str, cx: &mut Context<Self>) {
        let Some(old) = self.automations.config.clone() else {
            return;
        };
        self.automations.config = Some(config.clone());
        if self.automations_is_local() {
            settings_entity(cx).update(cx, |s, cx| s.set_automations(config, cx));
            self.automations.message = Some((false, note.to_string()));
            self.refresh_automation_status(cx);
            cx.notify();
            return;
        }
        let client = match client_for(&self.action_client, &self.automations.machine, cx) {
            Ok(c) => c,
            Err(e) => {
                self.automations.message = Some((true, e));
                cx.notify();
                return;
            }
        };
        let old = serde_json::to_value(&old).unwrap_or_default();
        let new = serde_json::to_value(&config).unwrap_or_default();
        let patch = serde_json::json!({ "automations": diff_patch(&old, &new) });
        let note = note.to_string();
        self.automations.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result =
                crate::blocking::unblock(move || post(&client, ActionRequest::SetSettings { patch })).await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.automations.busy = false;
                    this.automations.message = Some(match result {
                        Ok(_) => (false, note),
                        Err(e) => (true, format!("Not saved: {e}")),
                    });
                    this.refresh_automation_status(cx);
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn refresh_automation_status(&mut self, cx: &mut Context<Self>) {
        let machine = self.automations.machine.clone();
        let Ok(client) = client_for(&self.action_client, &machine, cx) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let integrations = crate::blocking::unblock(move || {
                post(&client, ActionRequest::AutomationsIntegrations).ok()
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.automations.machine == machine {
                        this.automations.integrations = integrations;
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }

    /// Send `action` to the machine shown and show what `describe` makes of
    /// the reply.
    fn automation_action(
        &mut self,
        action: ActionRequest,
        describe: fn(&Value) -> String,
        cx: &mut Context<Self>,
    ) {
        let client = match client_for(&self.action_client, &self.automations.machine, cx) {
            Ok(c) => c,
            Err(e) => {
                self.automations.message = Some((true, e));
                cx.notify();
                return;
            }
        };
        self.automations.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || post(&client, action)).await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.automations.busy = false;
                    this.automations.message = Some(match result {
                        Ok(v) => (false, describe(&v)),
                        Err(e) => (true, e),
                    });
                    this.refresh_automation_status(cx);
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn select_automation_machine(&mut self, machine: String, cx: &mut Context<Self>) {
        if self.automations.machine == machine {
            return;
        }
        let page = &mut self.automations;
        page.machine = machine;
        page.config = None;
        page.loaded_for = None;
        page.integrations = None;
        page.message = None;
        cx.notify();
    }

    /// Everything in the text fields of the loops and orchestrator
    /// sections, over the configuration read.
    fn automations_from_inputs(&self, cx: &App) -> Option<AutomationsConfig> {
        let mut config = self.automations.config.clone()?;
        let p = &self.automations;
        let v = |e: &Entity<SimpleInputState>| e.read(cx).value().to_string();
        config.loops.merge.reviewers = split_list(&v(&p.loop_reviewers));
        let number = |e: &Entity<SimpleInputState>, keep: u32| v(e).trim().parse().unwrap_or(keep);
        config.loops.stall_minutes = number(&p.loop_stall, config.loops.stall_minutes);
        config.loops.max_nudges = number(&p.loop_nudges, config.loops.max_nudges);
        config.loops.merge.remind_minutes =
            number(&p.loop_remind, config.loops.merge.remind_minutes);
        config.loops.merge.escalate_minutes =
            number(&p.loop_escalate, config.loops.merge.escalate_minutes);
        config.orchestrator.model = opt(&v(&p.orchestrator_model));
        Some(config)
    }

    fn save_automation_fields(&mut self, cx: &mut Context<Self>) {
        if let Some(config) = self.automations_from_inputs(cx) {
            self.apply_automations(config, "Saved", cx);
        }
    }

    /// Flip one switch in the configuration and save it.
    fn toggle_automation(&mut self, flip: fn(&mut AutomationsConfig), cx: &mut Context<Self>) {
        if let Some(mut config) = self.automations.config.clone() {
            flip(&mut config);
            self.apply_automations(config, "Saved", cx);
        }
    }
}

// ── Rendering ──────────────────────────────────────────────────────────────

fn button(
    id: impl Into<SharedString>,
    label: &str,
    primary: bool,
    cx: &mut Context<SettingsPanel>,
    on_click: impl Fn(&mut SettingsPanel, &mut Context<SettingsPanel>) + 'static,
) -> AnyElement {
    let t = theme(cx);
    div()
        .id(ElementId::Name(id.into()))
        .cursor_pointer()
        .flex_shrink_0()
        .px(px(10.0))
        .py(px(3.0))
        .rounded(px(4.0))
        .when(primary, |d| {
            d.bg(rgb(t.button_primary_bg))
                .hover(|s| s.bg(rgb(t.button_primary_hover)))
                .text_color(rgb(t.button_primary_fg))
        })
        .when(!primary, |d| {
            d.border_1()
                .border_color(rgb(t.border))
                .hover(|s| s.bg(rgb(t.bg_hover)))
                .text_color(rgb(t.text_secondary))
        })
        .text_size(ui_text_ms(cx))
        .child(label.to_string())
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _window, cx| on_click(this, cx)),
        )
        .into_any_element()
}

fn input_field(input: &Entity<SimpleInputState>, cx: &App) -> AnyElement {
    let t = theme(cx);
    okena_ui::input::input_container(&t, None)
        .w_full()
        .px(px(8.0))
        .py(px(5.0))
        .child(SimpleInput::new(input).text_size(ui_text(13.0, cx)))
        .into_any_element()
}

/// A labelled input row.
fn field(
    id: &str,
    label: &str,
    desc: &str,
    input: &Entity<SimpleInputState>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    settings_input_row(id.to_string(), label, desc, &t, cx, true)
        .child(input_field(input, cx))
        .into_any_element()
}

impl SettingsPanel {
    fn toggle_row(
        &self,
        id: &str,
        label: &str,
        desc: &str,
        on: bool,
        flip: fn(&mut AutomationsConfig),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        settings_row_with_desc(id.to_string(), label, desc, &t, cx, true)
            .child(
                toggle_switch(format!("{id}-switch"), on, &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_automation(flip, cx))),
            )
            .into_any_element()
    }

    fn render_machine_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let mut machines = vec![(
            LOCAL_DAEMON_CONNECTION_ID.to_string(),
            "This machine".to_string(),
        )];
        machines.extend(host_route::connected_remotes(cx));
        let current = self.automations.machine.clone();
        let segments: Vec<Segment<'_>> = machines
            .iter()
            .map(|(id, name)| Segment {
                id: id.clone().into(),
                label: name.as_str(),
                selected: *id == current,
                disabled: false,
                tooltip: None,
            })
            .collect();
        let ids: Vec<String> = machines.iter().map(|(id, _)| id.clone()).collect();
        let panel = cx.entity().downgrade();
        settings_row_with_desc(
            "automations-machine",
            "Machine",
            "Loops and the orchestrator run on the machine that holds them. Pick the one to configure.",
            &t,
            cx,
            false,
        )
        .child(segmented_control(
            "automations-machine-pick",
            &segments,
            &t,
            cx,
            move |index, _window, cx| {
                if let Some(id) = ids.get(index).cloned() {
                    let _ = panel.update(cx, |this, cx| this.select_automation_machine(id, cx));
                }
            },
        ))
        .into_any_element()
    }

    fn render_integrations(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let mut container = section_container(&t);
        let Some(info) = &self.automations.integrations else {
            return container
                .child(muted_row("Checking…", &t, cx))
                .into_any_element();
        };
        for (key, label) in [("github", "GitHub"), ("linear", "Linear")] {
            let ok = info[key]["ok"].as_bool().unwrap_or(false);
            let detail = info[key]["detail"].as_str().unwrap_or("").to_string();
            let color = if ok { t.term_green } else { t.term_red };
            container = container.child(
                settings_row(format!("automations-int-{key}"), label, &t, cx, true).child(
                    div()
                        .max_w(px(360.0))
                        .truncate()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(color))
                        .child(detail),
                ),
            );
        }
        container.into_any_element()
    }

    fn render_loops(&self, config: &AutomationsConfig, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let p = &self.automations;
        let panel = cx.entity().downgrade();
        let goal_segments = [
            (LoopGoal::Reviewed, "Reviewed"),
            (LoopGoal::Merged, "Merged"),
        ]
        .iter()
        .map(|(g, label)| Segment {
            id: label.to_lowercase().into(),
            label,
            selected: *g == config.loops.default_goal,
            disabled: false,
            tooltip: None,
        })
        .collect::<Vec<_>>();
        let methods = [
            (MergeMethod::Squash, "Squash"),
            (MergeMethod::Merge, "Merge"),
            (MergeMethod::Rebase, "Rebase"),
        ];
        let method_segments = methods
            .iter()
            .map(|(m, label)| Segment {
                id: label.to_lowercase().into(),
                label,
                selected: *m == config.loops.merge.method,
                disabled: false,
                tooltip: None,
            })
            .collect::<Vec<_>>();
        let on_goal = {
            let panel = panel.clone();
            move |index: usize, _: &mut Window, cx: &mut App| {
                let _ = panel.update(cx, |this, cx| {
                    if let Some(mut config) = this.automations.config.clone() {
                        config.loops.default_goal = if index == 0 {
                            LoopGoal::Reviewed
                        } else {
                            LoopGoal::Merged
                        };
                        this.apply_automations(config, "Saved", cx);
                    }
                });
            }
        };
        let on_method = move |index: usize, _: &mut Window, cx: &mut App| {
            let method =
                [MergeMethod::Squash, MergeMethod::Merge, MergeMethod::Rebase][index.min(2)];
            let _ = panel.update(cx, |this, cx| {
                if let Some(mut config) = this.automations.config.clone() {
                    config.loops.merge.method = method;
                    this.apply_automations(config, "Saved", cx);
                }
            });
        };
        section_container(&t)
            .child(self.toggle_row(
                "automations-loops",
                "Run loops",
                "Off pauses every loop on this machine without forgetting them.",
                config.loops.enabled,
                |c| c.loops.enabled = !c.loops.enabled,
                cx,
            ))
            .child(
                settings_row_with_desc(
                    "automations-loops-goal",
                    "Default goal",
                    "Reviewed: approved, green, no open threads. Merged: auto-merge armed and reviewers chased until it merges.",
                    &t,
                    cx,
                    true,
                )
                .child(segmented_control("automations-loops-goal-pick", &goal_segments, &t, cx, on_goal)),
            )
            .child(
                settings_row("automations-loops-method", "Merge method", &t, cx, true)
                    .child(segmented_control("automations-loops-method-pick", &method_segments, &t, cx, on_method)),
            )
            .child(field("automations-loops-reviewers", "Reviewers", "Asked in turn once CI is green.", &p.loop_reviewers, cx))
            .child(field("automations-loops-remind", "Remind a reviewer after (minutes)", "", &p.loop_remind, cx))
            .child(field("automations-loops-escalate", "Tell me after (minutes)", "", &p.loop_escalate, cx))
            .child(field("automations-loops-stall", "Nudge an idle agent after (minutes)", "", &p.loop_stall, cx))
            .child(field("automations-loops-nudges", "Nudges before a loop gives up", "Waiting on a reviewer never spends one.", &p.loop_nudges, cx))
            .into_any_element()
    }

    fn render_orchestrator(&self, config: &AutomationsConfig, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let p = &self.automations;
        let panel = cx.entity().downgrade();
        let segments = Mode::ALL
            .iter()
            .map(|m| Segment {
                id: m.id().into(),
                label: m.label(),
                selected: *m == config.orchestrator.mode,
                disabled: false,
                tooltip: None,
            })
            .collect::<Vec<_>>();
        let on_mode = move |index: usize, _: &mut Window, cx: &mut App| {
            let mode = Mode::ALL[index.min(Mode::ALL.len() - 1)];
            let _ = panel.update(cx, |this, cx| {
                if let Some(mut config) = this.automations.config.clone() {
                    config.orchestrator.mode = mode;
                    this.apply_automations(config, "Saved", cx);
                }
            });
        };
        let remote_panel = cx.entity().downgrade();
        let remote_segments = RemoteAccess::ALL
            .iter()
            .map(|r| Segment {
                id: r.id().into(),
                label: r.label(),
                selected: *r == config.orchestrator.remote_access,
                disabled: false,
                tooltip: None,
            })
            .collect::<Vec<_>>();
        let on_remote_access = move |index: usize, _: &mut Window, cx: &mut App| {
            let access = RemoteAccess::ALL[index.min(RemoteAccess::ALL.len() - 1)];
            let _ = remote_panel.update(cx, |this, cx| {
                if let Some(mut config) = this.automations.config.clone() {
                    config.orchestrator.remote_access = access;
                    this.apply_automations(config, "Saved", cx);
                }
            });
        };
        section_container(&t)
            .child(self.toggle_row(
                "automations-orchestrator",
                "Orchestrator",
                "Off: it cannot be opened here, and its session keeps only the read tools.",
                config.orchestrator.enabled,
                |c| c.orchestrator.enabled = !c.orchestrator.enabled,
                cx,
            ))
            .child(
                settings_row_with_desc(
                    "automations-orchestrator-mode",
                    "Autonomy",
                    config.orchestrator.mode.rule(),
                    &t,
                    cx,
                    true,
                )
                .child(segmented_control(
                    "automations-orchestrator-mode-pick",
                    &segments,
                    &t,
                    cx,
                    on_mode,
                )),
            )
            .child(self.toggle_row(
                "automations-factory",
                "Software factory",
                "Lines of specs and their agents, spec revisions, and orchestrators you start yourself.",
                config.factory.enabled,
                |c| c.factory.enabled = !c.factory.enabled,
                cx,
            ))
            .children(config.factory.enabled.then(|| self.toggle_row(
                "automations-orchestrator-self-promote",
                "Agents may become orchestrators",
                "Off: only you make an agent an orchestrator, in its menu.",
                config.orchestrator.self_promote,
                |c| c.orchestrator.self_promote = !c.orchestrator.self_promote,
                cx,
            )))
            .child(
                settings_row_with_desc(
                    "automations-orchestrator-remote-access",
                    "From other machines",
                    config.orchestrator.remote_access.rule(),
                    &t,
                    cx,
                    true,
                )
                .child(segmented_control(
                    "automations-orchestrator-remote-access-pick",
                    &remote_segments,
                    &t,
                    cx,
                    on_remote_access,
                )),
            )
            .child(field(
                "automations-orchestrator-model",
                "Model",
                "Used when its session starts.",
                &p.orchestrator_model,
                cx,
            ))
            .child(
                h_flex().px(px(12.0)).py(px(8.0)).child(button(
                    "automations-orchestrator-open",
                    "Open",
                    false,
                    cx,
                    |this, cx| {
                        this.automation_action(
                            ActionRequest::OrchestratorOpen,
                            |v| {
                                if v["started"].as_bool() == Some(true) {
                                    "Started; find it in the sidebar as Orchestrator".into()
                                } else {
                                    "Already open; find it in the sidebar as Orchestrator".into()
                                }
                            },
                            cx,
                        )
                    },
                )),
            )
            .into_any_element()
    }

    pub(super) fn render_automations(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        if self.automations.loaded_for.as_deref() != Some(self.automations.machine.as_str())
            && !self.automations.busy
        {
            self.load_automations(cx);
        }
        let t = theme(cx);
        let mut page = div().child(section_container(&t).child(self.render_machine_picker(cx)));

        if let Some((error, text)) = &self.automations.message {
            page = page.child(
                div()
                    .px(px(16.0))
                    .py(px(6.0))
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(if *error { t.term_red } else { t.term_green }))
                    .child(text.clone()),
            );
        }
        let Some(config) = self.automations.config.clone() else {
            return page
                .child(section_container(&t).child(muted_row(
                    if self.automations.busy {
                        "Reading…"
                    } else {
                        "Could not read this machine's automations."
                    },
                    &t,
                    cx,
                )))
                .into_any_element();
        };

        page = page
            .child(section_note(
                "Schedules and triggers (cron jobs, the Linear label intake, PR auto-approve, Slack) live in cmd-twr, which starts work here through the daemon. What okena does on its own is below.",
                &t,
                cx,
            ))
            .child(
                section_container(&t).child(self.toggle_row(
                    "automations-fable",
                    "Carry on past the Fable limit",
                    "When Claude stops on its Fable-limit dialog, choose its switch-models-and-continue row, so an agent nobody watches keeps going.",
                    config.fable_fallback,
                    |c| c.fable_fallback = !c.fable_fallback,
                    cx,
                )),
            )
            .child(section_header("Integrations", &t, cx))
            .child(self.render_integrations(cx))
            .child(section_header("Loops", &t, cx))
            .child(section_note(
                "A looped agent is woken whenever its PR has something new for it (CI failed, review comments, conflicts) until the PR reaches its goal. Loop a session from its panel, with `okena project loop`, or from outside with the loop_set action.",
                &t,
                cx,
            ))
            .child(self.render_loops(&config, cx))
            .child(section_header("Orchestrator", &t, cx))
            .child(section_note(
                "One agent session on this machine that sees every other session and, as far as its autonomy allows, messages, answers, starts, loops and stops them. The daemon enforces the autonomy on every tool call.",
                &t,
                cx,
            ))
            .child(self.render_orchestrator(&config, cx))
            .child(
                h_flex()
                    .gap(px(8.0))
                    .px(px(16.0))
                    .py(px(10.0))
                    .child(button("automations-save", "Save changes", true, cx, |this, cx| {
                        this.save_automation_fields(cx)
                    }))
                    .child(
                        div()
                            .text_size(ui_text_md(cx))
                            .text_color(rgb(t.text_muted))
                            .child("Saves the text fields above. Switches save as you flip them."),
                    ),
            );
        page.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Value, diff_patch, split_list};

    fn json(text: &str) -> Value {
        serde_json::from_str(text).expect("json")
    }

    #[test]
    fn a_patch_removes_what_was_dropped_and_keeps_what_did_not_change() {
        let old = json(
            r#"{"loops": {"merge": {"reviewers": ["a"], "method": "squash"}, "enabled": true}, "fable_fallback": true}"#,
        );
        let new = json(
            r#"{"loops": {"merge": {"reviewers": ["a", "b"]}, "enabled": true}, "fable_fallback": true}"#,
        );
        assert_eq!(
            diff_patch(&old, &new),
            json(r#"{"loops": {"merge": {"reviewers": ["a", "b"], "method": null}}}"#)
        );
    }

    #[test]
    fn lists_read_leniently() {
        assert_eq!(split_list(" a, b,,c\nd "), ["a", "b", "c", "d"]);
    }
}
