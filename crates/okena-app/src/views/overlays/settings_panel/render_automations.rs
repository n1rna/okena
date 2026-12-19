//! Settings → Automations: jobs, the Linear intake, PR auto-approve, Slack,
//! their secrets and whether their integrations answer — for one machine at a
//! time.
//!
//! Automations run on the machine whose daemon holds them, so the page edits
//! *that* machine's `settings.automations`: this machine's through the
//! settings entity (the desktop mirrors its settings to its own daemon), a
//! remote's through `GetSettings` / `SetSettings` over its connection. A
//! remote patch is the difference from what was read, so a key removed here
//! (a team's project) is removed there, and anything a newer daemon knows
//! that this build does not is left alone.
//!
//! Secrets never pass through settings, which every client is sent: they are
//! written by `AutomationsSetSecret` into the machine's own secrets file and
//! read back only as set or not set.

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
use gpui_component::{h_flex, v_flex};
use okena_automations::orchestrator::{Mode, RemoteAccess};
use okena_automations::{
    AutomationsConfig, GithubWatch, IntakeTrigger, Job, JobRun, LoopGoal, MergeMethod, OnConflict,
    Trigger,
};
use okena_core::api::ActionRequest;
use okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
use okena_transport::remote_action::RemoteActionClient;
use serde_json::Value;
use std::collections::BTreeMap;

/// Which job the editor holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Editing {
    Job(usize),
    New,
}

/// The page's state, kept by the settings panel.
pub(super) struct AutomationsPage {
    /// The connection whose automations are shown.
    machine: String,
    /// What was read from it; `None` until the read answers.
    config: Option<AutomationsConfig>,
    /// The machine `config` was read from, so a switch reloads.
    loaded_for: Option<String>,
    status: Option<Value>,
    integrations: Option<Value>,
    busy: bool,
    /// The last outcome to show: `(is_error, text)`.
    message: Option<(bool, String)>,
    editing: Option<Editing>,
    draft: Option<Job>,

    job_name: Entity<SimpleInputState>,
    job_project: Entity<SimpleInputState>,
    job_cron: Entity<SimpleInputState>,
    job_timezone: Entity<SimpleInputState>,
    job_text: Entity<SimpleInputState>,
    job_model: Entity<SimpleInputState>,
    job_append: Entity<SimpleInputState>,
    gh_workflow: Entity<SimpleInputState>,
    gh_branch: Entity<SimpleInputState>,
    gh_conclusions: Entity<SimpleInputState>,
    gh_require: Entity<SimpleInputState>,
    gh_report: Entity<SimpleInputState>,

    intake_teams: Entity<SimpleInputState>,
    intake_projects: Entity<SimpleInputState>,
    intake_prefix: Entity<SimpleInputState>,
    intake_note: Entity<SimpleInputState>,
    intake_aliases: Entity<SimpleInputState>,
    approve_authors: Entity<SimpleInputState>,
    slack_channel: Entity<SimpleInputState>,
    slack_dm: Entity<SimpleInputState>,
    slack_token: Entity<SimpleInputState>,
    loop_reviewers: Entity<SimpleInputState>,
    loop_stall: Entity<SimpleInputState>,
    loop_nudges: Entity<SimpleInputState>,
    loop_remind: Entity<SimpleInputState>,
    loop_escalate: Entity<SimpleInputState>,
    orchestrator_model: Entity<SimpleInputState>,
}

fn multiline_input(
    cx: &mut Context<SettingsPanel>,
    placeholder: &'static str,
) -> Entity<SimpleInputState> {
    cx.new(|cx| {
        SimpleInputState::new(cx)
            .placeholder(placeholder)
            .multiline()
    })
}

impl AutomationsPage {
    pub(super) fn new(cx: &mut Context<SettingsPanel>) -> Self {
        Self {
            machine: LOCAL_DAEMON_CONNECTION_ID.to_string(),
            config: None,
            loaded_for: None,
            status: None,
            integrations: None,
            busy: false,
            message: None,
            editing: None,
            draft: None,
            job_name: text_input(cx, "Morning brief", None),
            job_project: text_input(cx, "Project name, id or path on that machine", None),
            job_cron: text_input(cx, "30 8 * * mon-fri", None),
            job_timezone: text_input(cx, "Europe/Amsterdam (empty: the machine's)", None),
            job_text: multiline_input(
                cx,
                "What the agent is told. {>partial} pulls a partial from knowledge",
            ),
            job_model: text_input(cx, "sonnet (empty: the agent's default)", None),
            job_append: multiline_input(cx, "Empty: the automation-append partial"),
            gh_workflow: text_input(cx, "main.yml", None),
            gh_branch: text_input(cx, "main (empty: any branch)", None),
            gh_conclusions: text_input(cx, "failure, cancelled (empty: any)", None),
            gh_require: text_input(cx, "Jobs that must have succeeded, comma-separated", None),
            gh_report: text_input(cx, "Jobs whose outcome goes into the event", None),
            intake_teams: text_input(cx, "NAN, NAC (empty: every team)", None),
            intake_projects: multiline_input(cx, "NAN = nance\n* = nance"),
            intake_prefix: text_input(cx, "okena", None),
            intake_note: multiline_input(
                cx,
                "More for the agent's brief. {>partial} works here too",
            ),
            intake_aliases: multiline_input(cx, "opus-5 = opus"),
            approve_authors: text_input(cx, "GitHub logins, comma-separated", None),
            slack_channel: text_input(cx, "Channel id (C…); empty DMs the user below", None),
            slack_dm: text_input(cx, "Member id (U…) or email", None),
            slack_token: text_input(cx, "xoxb-… (write-only)", None),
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

/// `key = value` lines → a map. Lines without `=` are skipped.
fn parse_pairs(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect()
}

fn format_pairs(map: &BTreeMap<String, String>) -> String {
    map.iter()
        .map(|(k, v)| format!("{k} = {v}"))
        .collect::<Vec<_>>()
        .join("\n")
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

    /// Read the machine's configuration, its status and its integrations.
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
                let status = post(&client, ActionRequest::AutomationsStatus).ok();
                let integrations = post(&client, ActionRequest::AutomationsIntegrations).ok();
                Ok::<_, String>((config, status, integrations))
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.automations.machine != machine {
                        return;
                    }
                    this.automations.busy = false;
                    match result {
                        Ok((config, status, integrations)) => {
                            this.automations.status = status;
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
        let intake = &config.intake;
        let note = intake
            .triggers
            .first()
            .map(|t| t.note.clone())
            .unwrap_or_default();
        let pairs = [
            (p.intake_teams.clone(), intake.teams.join(", ")),
            (p.intake_projects.clone(), format_pairs(&intake.projects)),
            (p.intake_prefix.clone(), intake.label_prefix.clone()),
            (p.intake_note.clone(), note),
            (
                p.intake_aliases.clone(),
                format_pairs(&intake.model_aliases),
            ),
            (
                p.approve_authors.clone(),
                config.auto_approve.authors.join(", "),
            ),
            (p.slack_channel.clone(), config.slack.channel.clone()),
            (p.slack_dm.clone(), config.slack.dm_user.clone()),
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

    /// Write `config` to the machine shown, then read its status again.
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
            let (status, integrations) = crate::blocking::unblock(move || {
                (
                    post(&client, ActionRequest::AutomationsStatus).ok(),
                    post(&client, ActionRequest::AutomationsIntegrations).ok(),
                )
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.automations.machine == machine {
                        this.automations.status = status;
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
        page.status = None;
        page.integrations = None;
        page.message = None;
        page.editing = None;
        page.draft = None;
        cx.notify();
    }

    /// Everything in the text fields of the intake, approve and Slack
    /// sections, over the configuration read.
    fn automations_from_inputs(&self, cx: &App) -> Option<AutomationsConfig> {
        let mut config = self.automations.config.clone()?;
        let p = &self.automations;
        let v = |e: &Entity<SimpleInputState>| e.read(cx).value().to_string();
        config.intake.teams = split_list(&v(&p.intake_teams));
        config.intake.projects = parse_pairs(&v(&p.intake_projects));
        config.intake.model_aliases = parse_pairs(&v(&p.intake_aliases));
        let prefix = v(&p.intake_prefix);
        if !prefix.trim().is_empty() {
            config.intake.label_prefix = prefix.trim().to_string();
        }
        let note = v(&p.intake_note);
        match config.intake.triggers.first_mut() {
            Some(t) => t.note = note.trim().to_string(),
            None if !note.trim().is_empty() => config.intake.triggers.push(IntakeTrigger {
                name: "build".into(),
                note: note.trim().to_string(),
                ..IntakeTrigger::default()
            }),
            None => {}
        }
        config.auto_approve.authors = split_list(&v(&p.approve_authors));
        config.slack.channel = v(&p.slack_channel).trim().to_string();
        config.slack.dm_user = v(&p.slack_dm).trim().to_string();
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

    // ── The job editor ──────────────────────────────────────────────────────

    fn edit_job(&mut self, editing: Editing, cx: &mut Context<Self>) {
        let Some(config) = &self.automations.config else {
            return;
        };
        let job = match editing {
            Editing::Job(i) => match config.jobs.get(i) {
                Some(j) => j.clone(),
                None => return,
            },
            Editing::New => Job::default(),
        };
        let p = &self.automations;
        let (cron, timezone) = match &job.trigger {
            Trigger::Schedule { cron, timezone } => {
                (cron.clone(), timezone.clone().unwrap_or_default())
            }
            _ => (String::new(), String::new()),
        };
        let watch = match &job.trigger {
            Trigger::GithubRuns { watches, .. } => watches.first().cloned().unwrap_or_default(),
            _ => GithubWatch::default(),
        };
        let text = match &job.run {
            JobRun::Prompt { prompt } => prompt.clone(),
            JobRun::Skill { name } | JobRun::Command { name } => name.clone(),
        };
        let values = [
            (p.job_name.clone(), job.name.clone()),
            (p.job_project.clone(), job.project.clone()),
            (p.job_cron.clone(), cron),
            (p.job_timezone.clone(), timezone),
            (p.job_text.clone(), text),
            (p.job_model.clone(), job.model.clone().unwrap_or_default()),
            (p.job_append.clone(), job.append_prompt.clone()),
            (p.gh_workflow.clone(), watch.workflow.clone()),
            (p.gh_branch.clone(), watch.branch.clone()),
            (p.gh_conclusions.clone(), watch.conclusions.join(", ")),
            (p.gh_require.clone(), watch.require_jobs.join(", ")),
            (p.gh_report.clone(), watch.report_jobs.join(", ")),
        ];
        for (input, value) in values {
            Self::set_automation_input(&input, value, cx);
        }
        self.automations.editing = Some(editing);
        self.automations.draft = Some(job);
        cx.notify();
    }

    /// The draft with the editor's fields read into it.
    fn job_from_editor(&self, cx: &App) -> Option<Job> {
        let mut job = self.automations.draft.clone()?;
        let p = &self.automations;
        let v = |e: &Entity<SimpleInputState>| e.read(cx).value().to_string();
        job.name = v(&p.job_name).trim().to_string();
        job.project = v(&p.job_project).trim().to_string();
        job.model = opt(&v(&p.job_model));
        job.append_prompt = v(&p.job_append).trim().to_string();
        let text = v(&p.job_text);
        job.run = match job.run {
            JobRun::Prompt { .. } => JobRun::Prompt {
                prompt: text.trim().to_string(),
            },
            JobRun::Skill { .. } => JobRun::Skill {
                name: text.trim().to_string(),
            },
            JobRun::Command { .. } => JobRun::Command {
                name: text.trim().to_string(),
            },
        };
        job.trigger = match job.trigger {
            Trigger::Schedule { .. } => Trigger::Schedule {
                cron: v(&p.job_cron).trim().to_string(),
                timezone: opt(&v(&p.job_timezone)),
            },
            Trigger::GithubRuns {
                repo,
                mut watches,
                poll_minutes,
            } => {
                let first = GithubWatch {
                    workflow: v(&p.gh_workflow).trim().to_string(),
                    branch: v(&p.gh_branch).trim().to_string(),
                    conclusions: split_list(&v(&p.gh_conclusions)),
                    require_jobs: split_list(&v(&p.gh_require)),
                    report_jobs: split_list(&v(&p.gh_report)),
                    label: watches.first().map(|w| w.label.clone()).unwrap_or_default(),
                };
                if watches.is_empty() {
                    watches.push(first);
                } else {
                    watches[0] = first;
                }
                Trigger::GithubRuns {
                    repo,
                    watches,
                    poll_minutes,
                }
            }
            Trigger::Manual => Trigger::Manual,
        };
        Some(job)
    }

    fn save_job(&mut self, cx: &mut Context<Self>) {
        let (Some(job), Some(editing), Some(mut config)) = (
            self.job_from_editor(cx),
            self.automations.editing,
            self.automations.config.clone(),
        ) else {
            return;
        };
        if let Some(problem) = job.problem() {
            self.automations.message = Some((true, problem));
            cx.notify();
            return;
        }
        match editing {
            Editing::Job(i) if i < config.jobs.len() => config.jobs[i] = job,
            _ => config.jobs.push(job),
        }
        self.automations.editing = None;
        self.automations.draft = None;
        self.apply_automations(config, "Job saved", cx);
    }

    fn delete_job(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(mut config) = self.automations.config.clone() else {
            return;
        };
        if index < config.jobs.len() {
            config.jobs.remove(index);
        }
        self.automations.editing = None;
        self.automations.draft = None;
        self.apply_automations(config, "Job deleted", cx);
    }

    /// Change the draft's trigger or run kind, keeping what the fields hold.
    fn reshape_draft(&mut self, change: impl FnOnce(&mut Job), cx: &mut Context<Self>) {
        if let Some(mut job) = self.job_from_editor(cx) {
            change(&mut job);
            self.automations.draft = Some(job);
            cx.notify();
        }
    }

    fn save_slack_token(&mut self, remove: bool, cx: &mut Context<Self>) {
        let value = if remove {
            String::new()
        } else {
            self.automations
                .slack_token
                .read(cx)
                .value()
                .trim()
                .to_string()
        };
        if !remove && value.is_empty() {
            self.automations.message = Some((true, "Paste the bot token first".into()));
            cx.notify();
            return;
        }
        Self::set_automation_input(&self.automations.slack_token.clone(), String::new(), cx);
        self.automation_action(
            ActionRequest::AutomationsSetSecret {
                name: "slack_bot_token".into(),
                value,
            },
            |_| "Slack token updated".to_string(),
            cx,
        );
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
            "Automations run on the machine that holds them. Pick the one to configure.",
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
        for (key, label) in [
            ("github", "GitHub"),
            ("linear", "Linear"),
            ("slack", "Slack"),
        ] {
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
        let token_set = info["secrets"]["slack_bot_token"]
            .as_bool()
            .unwrap_or(false);
        container = container.child(
            settings_input_row(
                "automations-slack-token",
                "Slack bot token",
                if token_set {
                    "Set. Paste a new one to replace it. Kept in the machine's automations_secrets.json, never in settings."
                } else {
                    "Not set. A bot token with chat:write (users:read.email and im:write to DM by email)."
                },
                &t,
                cx,
                false,
            )
            .child(
                h_flex()
                    .gap(px(8.0))
                    .child(div().flex_1().child(input_field(&self.automations.slack_token, cx)))
                    .child(button("automations-token-save", "Save token", true, cx, |this, cx| {
                        this.save_slack_token(false, cx)
                    }))
                    .when(token_set, |row| {
                        row.child(button("automations-token-remove", "Remove", false, cx, |this, cx| {
                            this.save_slack_token(true, cx)
                        }))
                    }),
            ),
        );
        container.into_any_element()
    }

    fn render_jobs(&self, config: &AutomationsConfig, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let status_jobs = self
            .automations
            .status
            .as_ref()
            .and_then(|s| s["jobs"].as_array().cloned())
            .unwrap_or_default();
        let mut container = section_container(&t);
        if config.jobs.is_empty() {
            container = container.child(muted_row(
                "No jobs yet. A job starts an agent on a schedule, when a GitHub workflow run finishes, or only when you run it.",
                &t,
                cx,
            ));
        }
        for (index, job) in config.jobs.iter().enumerate() {
            let key = job.key();
            let status = status_jobs
                .iter()
                .find(|s| s["id"].as_str() == Some(key.as_str()));
            let trigger = match &job.trigger {
                Trigger::Schedule { cron, .. } => format!("schedule {cron}"),
                Trigger::GithubRuns { watches, .. } => format!(
                    "GitHub {}",
                    watches
                        .iter()
                        .map(|w| w.workflow.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                Trigger::Manual => "manual".to_string(),
            };
            let last = status
                .and_then(|s| s["runs"].as_array())
                .and_then(|r| r.last())
                .map(|r| {
                    format!(
                        " · last {} {}",
                        r["status"].as_str().unwrap_or(""),
                        r["started_at"]
                            .as_str()
                            .unwrap_or("")
                            .get(..16)
                            .unwrap_or("")
                    )
                })
                .unwrap_or_default();
            let next = status
                .and_then(|s| s["next_run"].as_str())
                .map(|n| format!(" · next {}", n.get(..16).unwrap_or(n)))
                .unwrap_or_default();
            let problem = job.problem();
            let desc = match &problem {
                Some(p) => p.clone(),
                None => format!("{} · {trigger}{next}{last}", job.project),
            };
            let job_key = key.clone();
            container = container.child(
                h_flex()
                    .id(SharedString::from(format!("automations-job-{index}")))
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(rgb(t.border))
                    .child(
                        toggle_switch(format!("automations-job-on-{index}"), job.enabled, &t)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(mut config) = this.automations.config.clone()
                                    && let Some(job) = config.jobs.get_mut(index)
                                {
                                    job.enabled = !job.enabled;
                                    this.apply_automations(config, "Saved", cx);
                                }
                            })),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(ui_text(13.0, cx))
                                    .text_color(rgb(t.text_primary))
                                    .child(job.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(ui_text_ms(cx))
                                    .text_color(rgb(if problem.is_some() {
                                        t.term_red
                                    } else {
                                        t.text_muted
                                    }))
                                    .child(desc),
                            ),
                    )
                    .child(button(
                        format!("automations-job-run-{index}"),
                        "Run now",
                        false,
                        cx,
                        move |this, cx| {
                            this.automation_action(
                                ActionRequest::AutomationsRun {
                                    job: job_key.clone(),
                                },
                                |v| format!("Ran: {}", v["status"].as_str().unwrap_or("started")),
                                cx,
                            )
                        },
                    ))
                    .child(button(
                        format!("automations-job-edit-{index}"),
                        "Edit",
                        false,
                        cx,
                        move |this, cx| this.edit_job(Editing::Job(index), cx),
                    )),
            );
        }
        container = container.child(h_flex().px(px(12.0)).py(px(8.0)).child(button(
            "automations-job-new",
            "New job",
            true,
            cx,
            |this, cx| this.edit_job(Editing::New, cx),
        )));
        container.into_any_element()
    }

    fn render_job_editor(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.automations.draft.as_ref()?;
        let editing = self.automations.editing?;
        let t = theme(cx);
        let p = &self.automations;
        let panel = cx.entity().downgrade();

        let trigger_index = match draft.trigger {
            Trigger::Schedule { .. } => 0,
            Trigger::GithubRuns { .. } => 1,
            Trigger::Manual => 2,
        };
        let trigger_segments = [
            ("schedule", "Schedule"),
            ("github", "GitHub run"),
            ("manual", "Manual"),
        ]
        .iter()
        .enumerate()
        .map(|(i, (id, label))| Segment {
            id: (*id).into(),
            label,
            selected: i == trigger_index,
            disabled: false,
            tooltip: None,
        })
        .collect::<Vec<_>>();
        let run_index = match draft.run {
            JobRun::Prompt { .. } => 0,
            JobRun::Skill { .. } => 1,
            JobRun::Command { .. } => 2,
        };
        let run_segments = [
            ("prompt", "Prompt"),
            ("skill", "Skill"),
            ("command", "Command"),
        ]
        .iter()
        .enumerate()
        .map(|(i, (id, label))| Segment {
            id: (*id).into(),
            label,
            selected: i == run_index,
            disabled: false,
            tooltip: None,
        })
        .collect::<Vec<_>>();
        let conflicts = [
            (OnConflict::Skip, "Skip"),
            (OnConflict::Restart, "Restart"),
            (OnConflict::Stack, "Stack"),
            (OnConflict::Append, "Append"),
        ];
        let conflict_segments = conflicts
            .iter()
            .map(|(c, label)| Segment {
                id: format!("{c:?}").to_lowercase().into(),
                label,
                selected: *c == draft.on_conflict,
                disabled: false,
                tooltip: None,
            })
            .collect::<Vec<_>>();

        let on_trigger = {
            let panel = panel.clone();
            move |index: usize, _: &mut Window, cx: &mut App| {
                let _ = panel.update(cx, |this, cx| {
                    this.reshape_draft(
                        |job| {
                            job.trigger = match index {
                                0 => Trigger::default(),
                                1 => Trigger::GithubRuns {
                                    repo: String::new(),
                                    watches: vec![GithubWatch::default()],
                                    poll_minutes: 2,
                                },
                                _ => Trigger::Manual,
                            }
                        },
                        cx,
                    )
                });
            }
        };
        let on_run = {
            let panel = panel.clone();
            move |index: usize, _: &mut Window, cx: &mut App| {
                let _ = panel.update(cx, |this, cx| {
                    this.reshape_draft(
                        |job| {
                            let text = match &job.run {
                                JobRun::Prompt { prompt } => prompt.clone(),
                                JobRun::Skill { name } | JobRun::Command { name } => name.clone(),
                            };
                            job.run = match index {
                                0 => JobRun::Prompt { prompt: text },
                                1 => JobRun::Skill { name: text },
                                _ => JobRun::Command { name: text },
                            }
                        },
                        cx,
                    )
                });
            }
        };
        let on_conflict = {
            let panel = panel.clone();
            move |index: usize, _: &mut Window, cx: &mut App| {
                let choice = [
                    OnConflict::Skip,
                    OnConflict::Restart,
                    OnConflict::Stack,
                    OnConflict::Append,
                ][index.min(3)];
                let _ = panel.update(cx, |this, cx| {
                    this.reshape_draft(|job| job.on_conflict = choice, cx)
                });
            }
        };

        let mut editor = section_container(&t)
            .child(field("automations-job-name", "Name", "", &p.job_name, cx))
            .child(field(
                "automations-job-project",
                "Project",
                "The project the agent runs in, on this machine: its name, id or path.",
                &p.job_project,
                cx,
            ))
            .child(
                settings_row("automations-job-trigger", "Trigger", &t, cx, true).child(
                    segmented_control(
                        "automations-job-trigger-pick",
                        &trigger_segments,
                        &t,
                        cx,
                        on_trigger,
                    ),
                ),
            );
        editor = match &draft.trigger {
            Trigger::Schedule { .. } => editor
                .child(field(
                    "automations-job-cron",
                    "Cron",
                    "Five fields: minute hour day month weekday. `30 8 * * mon-fri` is 08:30 on weekdays.",
                    &p.job_cron,
                    cx,
                ))
                .child(field("automations-job-tz", "Time zone", "", &p.job_timezone, cx)),
            Trigger::GithubRuns { watches, .. } => {
                let editor = editor
                    .child(field("automations-gh-workflow", "Workflow", "File name or id.", &p.gh_workflow, cx))
                    .child(field("automations-gh-branch", "Branch", "", &p.gh_branch, cx))
                    .child(field("automations-gh-conclusions", "Conclusions", "", &p.gh_conclusions, cx))
                    .child(field("automations-gh-require", "Required jobs", "", &p.gh_require, cx))
                    .child(field("automations-gh-report", "Reported jobs", "", &p.gh_report, cx));
                if watches.len() > 1 {
                    editor.child(muted_row(
                        format!("This job watches {} workflows; the fields above are the first. Edit the others in the machine's settings.json.", watches.len()),
                        &t,
                        cx,
                    ))
                } else {
                    editor
                }
            }
            Trigger::Manual => editor.child(muted_row(
                "Runs only from Run now or `okena automations run`.",
                &t,
                cx,
            )),
        };
        let text_label = match draft.run {
            JobRun::Prompt { .. } => (
                "Prompt",
                "What the agent is told. `{>name}` pulls the partial templates/partials/<name>.md from the machine's knowledge stores; `{job}` and `{project}` are filled in.",
            ),
            JobRun::Skill { .. } => ("Skill", "Sent as /<name>: a skill the agent has."),
            JobRun::Command { .. } => (
                "Command",
                "The body of the project's .claude/commands/<name>.md.",
            ),
        };
        editor = editor
            .child(
                settings_row("automations-job-run", "Runs", &t, cx, true)
                    .child(segmented_control("automations-job-run-pick", &run_segments, &t, cx, on_run)),
            )
            .child(field("automations-job-text", text_label.0, text_label.1, &p.job_text, cx))
            .child(field("automations-job-model", "Model", "", &p.job_model, cx))
            .child(
                settings_row_with_desc(
                    "automations-job-conflict",
                    "While the last run is open",
                    "Skip this firing, restart the session, start another beside it, or tell the open one once it is idle.",
                    &t,
                    cx,
                    true,
                )
                .child(segmented_control("automations-job-conflict-pick", &conflict_segments, &t, cx, on_conflict)),
            );
        if draft.on_conflict == OnConflict::Append {
            editor = editor.child(field(
                "automations-job-append",
                "Told when it fires again",
                "Empty sends the automation-append partial, which a knowledge store can override.",
                &p.job_append,
                cx,
            ));
        }
        let notify = draft.notify;
        editor = editor
            .child(
                settings_row_with_desc(
                    "automations-job-notify",
                    "Post to Slack when it starts",
                    "",
                    &t,
                    cx,
                    true,
                )
                .child(
                    toggle_switch("automations-job-notify-switch", notify, &t).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.reshape_draft(|job| job.notify = !job.notify, cx)
                        }),
                    ),
                ),
            )
            .child(
                h_flex()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .child(button(
                        "automations-job-save",
                        "Save job",
                        true,
                        cx,
                        |this, cx| this.save_job(cx),
                    ))
                    .child(button(
                        "automations-job-cancel",
                        "Cancel",
                        false,
                        cx,
                        |this, cx| {
                            this.automations.editing = None;
                            this.automations.draft = None;
                            cx.notify();
                        },
                    ))
                    .when_some(
                        match editing {
                            Editing::Job(i) => Some(i),
                            Editing::New => None,
                        },
                        |row, index| {
                            row.child(button(
                                "automations-job-delete",
                                "Delete",
                                false,
                                cx,
                                move |this, cx| this.delete_job(index, cx),
                            ))
                        },
                    ),
            );
        let title = match editing {
            Editing::New => "New job".to_string(),
            Editing::Job(_) => format!("Edit {}", draft.name),
        };
        Some(
            div()
                .child(section_header(&title, &t, cx))
                .child(editor)
                .into_any_element(),
        )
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
            .child(section_container(&t).child(self.toggle_row(
                "automations-enabled",
                "Automations",
                "Master switch: off stops every job, the intake and auto-approve on this machine, keeping their setup.",
                config.enabled,
                |c| c.enabled = !c.enabled,
                cx,
            )))
            .child(
                section_container(&t)
                    .child(self.toggle_row(
                        "automations-fable",
                        "Carry on past the Fable limit",
                        "When Claude stops on its Fable-limit dialog, choose its switch-models-and-continue row, so an agent nobody watches keeps going.",
                        config.fable_fallback,
                        |c| c.fable_fallback = !c.fable_fallback,
                        cx,
                    ))
                    .child(self.toggle_row(
                        "automations-main-pull",
                        "Keep main checkouts current",
                        "Every 30 minutes, fast-forward each project's default branch from origin. A checkout with local changes on it is left alone.",
                        config.main_pull.enabled,
                        |c| c.main_pull.enabled = !c.main_pull.enabled,
                        cx,
                    )),
            )
            .child(section_header("Integrations", &t, cx))
            .child(self.render_integrations(cx))
            .child(section_header("Jobs", &t, cx))
            .child(self.render_jobs(&config, cx));
        if let Some(editor) = self.render_job_editor(cx) {
            page = page.child(editor);
        }

        let p = &self.automations;
        page = page
            .child(section_header("Linear intake", &t, cx))
            .child(section_note(
                format!(
                    "A ticket labelled {} starts an agent on it here, and its outcome is written back.",
                    config.intake.label(config.intake.triggers.first().map(|t| t.name.as_str()).unwrap_or("build"))
                ),
                &t,
                cx,
            ))
            .child(
                section_container(&t)
                    .child(self.toggle_row(
                        "automations-intake",
                        "Pick up labelled tickets",
                        "",
                        config.intake.enabled,
                        |c| c.intake.enabled = !c.intake.enabled,
                        cx,
                    ))
                    .child(self.toggle_row(
                        "automations-intake-mine",
                        "Only tickets assigned to me",
                        "",
                        config.intake.require_assigned_to_me,
                        |c| c.intake.require_assigned_to_me = !c.intake.require_assigned_to_me,
                        cx,
                    ))
                    .child(field("automations-intake-teams", "Teams", "", &p.intake_teams, cx))
                    .child(field(
                        "automations-intake-projects",
                        "Projects",
                        "One `TEAM = project` per line; `*` for any other team.",
                        &p.intake_projects,
                        cx,
                    ))
                    .child(field("automations-intake-prefix", "Label prefix", "", &p.intake_prefix, cx))
                    .child(field(
                        "automations-intake-note",
                        "Note for the agent",
                        "Added to the task brief. `{>partial}`, `{key}`, `{title}`, `{url}` work here.",
                        &p.intake_note,
                        cx,
                    ))
                    .child(field(
                        "automations-intake-aliases",
                        "Model labels",
                        "One `label = model` per line, for a model:<label> the agent CLI does not know.",
                        &p.intake_aliases,
                        cx,
                    ))
                    .child(
                        h_flex().px(px(12.0)).py(px(8.0)).child(button(
                            "automations-intake-dry",
                            "Dry run",
                            false,
                            cx,
                            |this, cx| {
                                this.automation_action(
                                    ActionRequest::AutomationsIntakeRun { dry_run: true },
                                    |v| format!("Would start {} ticket(s)", v["started"].as_array().map_or(0, |a| a.len())),
                                    cx,
                                )
                            },
                        )),
                    ),
            )
            .child(section_header("PR auto-approve", &t, cx))
            .child(
                section_container(&t)
                    .child(self.toggle_row(
                        "automations-approve",
                        "Approve trusted authors' PRs",
                        "Review requests to you from these authors are approved once their checks pass.",
                        config.auto_approve.enabled,
                        |c| c.auto_approve.enabled = !c.auto_approve.enabled,
                        cx,
                    ))
                    .child(field("automations-approve-authors", "Authors", "", &p.approve_authors, cx))
                    .child(
                        h_flex().px(px(12.0)).py(px(8.0)).child(button(
                            "automations-approve-dry",
                            "Dry run",
                            false,
                            cx,
                            |this, cx| {
                                this.automation_action(
                                    ActionRequest::AutomationsApproveRun { dry_run: true },
                                    |v| {
                                        let items = v["items"].as_array().cloned().unwrap_or_default();
                                        let would = items
                                            .iter()
                                            .filter(|i| i["outcome"].as_str() == Some("would_approve"))
                                            .count();
                                        format!("{} PR(s) asked of you; {would} would be approved", items.len())
                                    },
                                    cx,
                                )
                            },
                        )),
                    ),
            )
            .child(section_header("Loops", &t, cx))
            .child(section_note(
                "A looped agent is woken whenever its PR has something new for it (CI failed, review comments, conflicts) until the PR reaches its goal. Loop a session from its panel, or with `loop` on an intake trigger or a job.",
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
            .child(section_header("Slack", &t, cx))
            .child(
                section_container(&t)
                    .child(field("automations-slack-channel", "Channel", "", &p.slack_channel, cx))
                    .child(field("automations-slack-dm", "DM", "", &p.slack_dm, cx))
                    .child(self.toggle_row("automations-slack-job", "A job starts", "", config.slack.events.job_started, |c| c.slack.events.job_started = !c.slack.events.job_started, cx))
                    .child(self.toggle_row("automations-slack-intake", "The intake starts a ticket", "", config.slack.events.intake_started, |c| c.slack.events.intake_started = !c.slack.events.intake_started, cx))
                    .child(self.toggle_row("automations-slack-finished", "A ticket finishes", "", config.slack.events.intake_finished, |c| c.slack.events.intake_finished = !c.slack.events.intake_finished, cx))
                    .child(self.toggle_row("automations-slack-approved", "A PR is approved", "", config.slack.events.approved, |c| c.slack.events.approved = !c.slack.events.approved, cx))
                    .child(self.toggle_row("automations-slack-errors", "Something fails", "", config.slack.events.errors, |c| c.slack.events.errors = !c.slack.events.errors, cx))
                    .child(self.toggle_row("automations-slack-loops", "A loop needs you", "A reviewer has not answered past the escalation time, or a loop ran out of nudges.", config.slack.events.loop_escalations, |c| c.slack.events.loop_escalations = !c.slack.events.loop_escalations, cx))
                    .child(self.toggle_row("automations-slack-orchestrator", "The orchestrator notifies", "", config.slack.events.orchestrator, |c| c.slack.events.orchestrator = !c.slack.events.orchestrator, cx)),
            )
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
    use super::{Value, diff_patch, format_pairs, parse_pairs, split_list};

    fn json(text: &str) -> Value {
        serde_json::from_str(text).expect("json")
    }

    #[test]
    fn a_patch_removes_what_was_dropped_and_keeps_what_did_not_change() {
        let old = json(
            r#"{"intake": {"projects": {"NAN": "nance", "*": "nance"}, "teams": ["NAN"]}, "enabled": true}"#,
        );
        let new = json(
            r#"{"intake": {"projects": {"NAN": "nance"}, "teams": ["NAN", "NAC"]}, "enabled": true}"#,
        );
        assert_eq!(
            diff_patch(&old, &new),
            json(r#"{"intake": {"projects": {"*": null}, "teams": ["NAN", "NAC"]}}"#)
        );
    }

    #[test]
    fn pairs_and_lists_read_leniently() {
        let map = parse_pairs("NAN = nance\n\n bad line \n* =  web ");
        assert_eq!(map.get("NAN").map(String::as_str), Some("nance"));
        assert_eq!(map.get("*").map(String::as_str), Some("web"));
        assert_eq!(map.len(), 2);
        assert_eq!(format_pairs(&map), "* = web\nNAN = nance");
        assert_eq!(split_list(" a, b,,c\nd "), ["a", "b", "c", "d"]);
    }
}
