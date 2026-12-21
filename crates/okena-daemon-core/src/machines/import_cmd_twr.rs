//! Import from cmd-twr (`MachineImport`, `okena import cmd-twr`;
//! `docs/reference/devbox.md` § Import from cmd-twr).
//!
//! Three parts, each testable on a directory:
//!
//! - [`read`] parses a cmd-twr config directory and its worktrees into a
//!   [`Source`]. It tolerates missing files and unknown keys; a file that
//!   does not parse becomes a [`Problem`] and the rest is still read.
//! - [`convert`] turns a `Source` into setup files (`okena_core::setup_file`)
//!   plus what a setup file cannot say: worktrees, conversations, credentials
//!   and what okena has no equivalent for. cmd-twr's automations (intake,
//!   loops, jobs, auto-approve, main pull, its orchestrator, Slack) are not
//!   imported and not switched off: cmd-twr keeps running them and drives
//!   okena from outside (ADR-0014).
//! - [`import`] plans or applies all of it through [`Okena`] (the daemon, or
//!   a fake in tests).
//!
//! A credential's value is held in a [`Secret`], whose `Debug` does not print
//! it, and every step's text passes through a [`Redactor`] before it leaves.
//! No parser message is ever reported, since one may quote the file.
//!
//! Nothing here was run against a real cmd-twr installation.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use okena_core::api::ActionRequest;
use okena_core::setup_file::{
    Agent, Repository, SetupFile, SetupPlan, SetupStep, StepState, Tasks, check_url, repo_key,
};
use okena_core::tasks::{TaskId, TaskRef};
use okena_core::worktree_setup::{PortSpec, SecretFile, WorktreeSetup};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::setup::{CMD_TWR_DIR, CMD_TWR_DIR_ENV};

/// Names the directory cmd-twr's worktrees are under, instead of each
/// project's `[worktree] base_dir`. For tests.
pub const WORKTREES_DIR_ENV: &str = "OKENA_CMD_TWR_WORKTREES_DIR";

/// What was imported, in okena's profile directory.
pub const MARKER_FILE: &str = "import_cmd_twr.json";

/// The only source there is.
pub const SOURCE: &str = "cmd-twr";

const DEFAULT_WORKTREES: &str = "~/.cmd-twr/worktrees";
/// 1Password's own name for a note's text: the field a mapping without one
/// reads.
const DEFAULT_SECRET_FIELD: &str = "notesPlain";


// ── Secrets ──────────────────────────────────────────────────────────────

/// A credential read from cmd-twr's config. Its value is only handed to the
/// store that keeps it; `Debug` says whether there is one.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    fn new(value: &str) -> Self {
        Self(value.trim().to_string())
    }

    pub fn is_set(&self) -> bool {
        !self.0.is_empty()
    }

    fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.is_set() {
            "Secret(set)"
        } else {
            "Secret(unset)"
        })
    }
}

/// Takes credential values out of text that is about to leave the daemon.
#[derive(Default)]
pub struct Redactor {
    values: Vec<String>,
}

impl Redactor {
    fn add(&mut self, value: &str) {
        let value = value.trim();
        // Shorter than this is no credential, and would eat ordinary words.
        if value.len() >= 6 && !self.values.iter().any(|v| v == value) {
            self.values.push(value.to_string());
        }
    }

    pub fn clean(&self, text: &str) -> String {
        let mut out = text.to_string();
        for value in &self.values {
            if out.contains(value.as_str()) {
                out = out.replace(value.as_str(), "***");
            }
        }
        out
    }
}

// ── What is read ─────────────────────────────────────────────────────────

/// Where to read from.
#[derive(Clone, Debug)]
pub struct Roots {
    /// cmd-twr's config directory.
    pub config_dir: PathBuf,
    /// Where every project's worktrees are, as `<dir>/<project>/<branch>`.
    /// `None` reads each project's own `[worktree] base_dir`.
    pub worktrees_dir: Option<PathBuf>,
    /// What `~` in cmd-twr's paths stands for.
    pub home: PathBuf,
}

impl Roots {
    /// This machine, with the environment's overrides.
    pub fn system() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        Self {
            config_dir: var(CMD_TWR_DIR_ENV)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(CMD_TWR_DIR)),
            worktrees_dir: var(WORKTREES_DIR_ENV).map(PathBuf::from),
            home: dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
        }
    }

    fn expand(&self, path: &str) -> PathBuf {
        match path.trim() {
            "~" => self.home.clone(),
            other => match other.strip_prefix("~/") {
                Some(rest) => self.home.join(rest),
                None => PathBuf::from(other),
            },
        }
    }
}

/// A file that could not be read. Only where, never what the parser said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub file: PathBuf,
    pub line: Option<usize>,
    /// The project the file describes, when it is a project file.
    pub project: Option<String>,
    pub what: &'static str,
}

/// `config.toml`.
#[derive(Clone, Debug, Default)]
pub struct Global {
    pub active_project: String,
    pub port: Option<u16>,
    pub onepassword_token: Secret,
    /// The key before Linear keys were per project.
    pub legacy_linear_key: Secret,
    pub auto_approve_enabled: Option<bool>,
    pub auto_approve_authors: Option<Vec<String>>,
    pub fable_fallback: Option<bool>,
    /// Things the file sets that okena has no place for, by name.
    pub unsupported: Vec<(&'static str, &'static str)>,
}

/// `[slack]` of a project.
#[derive(Clone, Debug, Default)]
pub struct Slack {
    pub bot_token: Secret,
    pub dm_user_id: String,
    pub dm_user_email: String,
    pub channel_id: String,
    pub bridge: bool,
}

/// `[linear_intake]` of a project.
#[derive(Clone, Debug, Default)]
pub struct Intake {
    pub enabled: bool,
    pub teams: Vec<String>,
    pub label_prefix: String,
    pub require_assigned_to_me: Option<bool>,
    pub interval_seconds: Option<u64>,
    pub max_concurrent: Option<u64>,
    pub model_aliases: BTreeMap<String, String>,
    /// Keys it sets that okena's intake does not have.
    pub extras: Vec<&'static str>,
}

/// `[loops]` and `[loops.merge]` of a project.
#[derive(Clone, Debug, Default)]
pub struct Loops {
    /// cmd-twr runs loops unless the key says otherwise.
    pub enabled: bool,
    pub method: Option<String>,
    pub default_goal: Option<String>,
    pub remind_minutes: Option<u64>,
    pub escalate_minutes: Option<u64>,
    pub wait_for_ci: Option<bool>,
}

/// A worktree directory and what its `.twr.json` records.
#[derive(Clone, Debug, Default)]
pub struct Worktree {
    pub path: PathBuf,
    /// The directory's name: the branch with `/` written `-`.
    pub dir: String,
    pub issue_identifier: String,
    pub issue_id: String,
    pub issue_url: String,
    /// The Claude conversation the worktree's agent is in.
    pub conversation: Option<String>,
    /// `goal, phase` of a loop cmd-twr recorded for it.
    pub loop_note: Option<String>,
}

/// `projects/<name>.toml`.
#[derive(Clone, Debug, Default)]
pub struct Project {
    pub file: PathBuf,
    pub name: String,
    /// Expanded; empty when the project has no checkout.
    pub main_repo: String,
    /// `[project] default_cli`, when the file names one.
    pub default_cli: Option<String>,
    /// `[project] reviewers`. `None` when the key is missing, where cmd-twr
    /// asks its own built-in list.
    pub reviewers: Option<Vec<String>>,
    pub auto_pull: bool,
    pub auto_pull_minutes: Option<u64>,
    pub setup: WorktreeSetup,
    /// Service ports left out because another service exports the same
    /// variable.
    pub dropped_ports: Vec<String>,
    pub linear_key: Secret,
    pub linear_extra_keys: usize,
    pub default_team: String,
    pub slack: Slack,
    pub intake: Option<Intake>,
    pub loops: Loops,
    /// Things the file sets that okena has no place for: what, and why not.
    pub unsupported: Vec<(&'static str, &'static str)>,
    pub worktrees: Vec<Worktree>,
}

/// One entry of `crons.json`.
#[derive(Clone, Debug, Default)]
pub struct Cron {
    pub id: String,
    pub name: String,
    pub project: String,
    pub enabled: bool,
    /// The job as `settings.automations.jobs` takes it, without its name.
    pub job: Option<Value>,
    /// What okena's job cannot carry over.
    pub dropped: Vec<&'static str>,
}

/// `tower.json`.
#[derive(Clone, Debug, Default)]
pub struct Tower {
    pub mode: String,
    pub scope: String,
    pub home_project: String,
}

/// Everything read from one cmd-twr installation.
#[derive(Clone, Debug, Default)]
pub struct Source {
    pub global: Global,
    pub projects: Vec<Project>,
    pub crons: Vec<Cron>,
    pub tower: Option<Tower>,
    pub problems: Vec<Problem>,
    /// State files okena has no equivalent for: what, and why not.
    pub unsupported: Vec<(&'static str, &'static str)>,
}

impl Source {
    /// The project cmd-twr's API acts on: the active one, else the first.
    pub fn active_project(&self) -> &str {
        if self
            .projects
            .iter()
            .any(|p| p.name == self.global.active_project)
        {
            &self.global.active_project
        } else {
            self.projects.first().map_or("", |p| p.name.as_str())
        }
    }

    fn redactor(&self) -> Redactor {
        let mut redactor = Redactor::default();
        redactor.add(self.global.onepassword_token.expose());
        redactor.add(self.global.legacy_linear_key.expose());
        for project in &self.projects {
            redactor.add(project.linear_key.expose());
            redactor.add(project.slack.bot_token.expose());
        }
        redactor
    }
}

// ── Reading ──────────────────────────────────────────────────────────────

fn line_of(text: &str, offset: usize) -> usize {
    text.as_bytes()[..offset.min(text.len())]
        .iter()
        .filter(|b| **b == b'\n')
        .count()
        + 1
}

/// `Ok(None)` when the file is not there.
fn read_toml(path: &Path, project: Option<&str>) -> Result<Option<toml::Table>, Problem> {
    let problem = |line, what| Problem {
        file: path.to_path_buf(),
        line,
        project: project.map(str::to_string),
        what,
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(problem(None, "could not be read")),
    };
    toml::from_str::<toml::Table>(&text).map(Some).map_err(|e| {
        problem(
            e.span().map(|s| line_of(&text, s.start)),
            "is not valid TOML",
        )
    })
}

/// `Ok(None)` when the file is not there.
fn read_json(path: &Path) -> Result<Option<Value>, Problem> {
    let problem = |line, what| Problem {
        file: path.to_path_buf(),
        line,
        project: None,
        what,
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(problem(None, "could not be read")),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| problem(Some(e.line()), "is not valid JSON"))
}

fn sub<'a>(table: Option<&'a toml::Table>, key: &str) -> Option<&'a toml::Table> {
    table?.get(key)?.as_table()
}

fn text(table: Option<&toml::Table>, key: &str) -> String {
    table
        .and_then(|t| t.get(key))
        .and_then(toml::Value::as_str)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn flag(table: Option<&toml::Table>, key: &str) -> Option<bool> {
    table?.get(key)?.as_bool()
}

fn number(table: Option<&toml::Table>, key: &str) -> Option<u64> {
    table?
        .get(key)?
        .as_integer()
        .and_then(|n| u64::try_from(n).ok())
}

fn strings(table: Option<&toml::Table>, key: &str) -> Option<Vec<String>> {
    Some(
        table?
            .get(key)?
            .as_array()?
            .iter()
            .filter_map(toml::Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
    )
}

/// Whether a table sets anything a person would have typed.
fn has_content(table: Option<&toml::Table>) -> bool {
    table.is_some_and(|t| {
        t.values().any(|value| match value {
            toml::Value::String(s) => !s.trim().is_empty(),
            toml::Value::Array(a) => !a.is_empty(),
            toml::Value::Table(t) => !t.is_empty(),
            _ => false,
        })
    })
}

/// Read a cmd-twr installation. Never fails: what cannot be read is in
/// [`Source::problems`].
pub fn read(roots: &Roots) -> Source {
    let mut source = Source::default();
    let dir = &roots.config_dir;

    match read_toml(&dir.join("config.toml"), None) {
        Ok(Some(table)) => source.global = read_global(&table),
        Ok(None) => {}
        Err(problem) => source.problems.push(problem),
    }

    let mut files: Vec<PathBuf> = std::fs::read_dir(dir.join("projects"))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "toml") && path.is_file())
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    for file in files {
        let stem = file
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        match read_toml(&file, Some(&stem)) {
            Ok(Some(table)) => source
                .projects
                .push(read_project(&file, &stem, &table, roots)),
            Ok(None) => {}
            Err(problem) => source.problems.push(problem),
        }
    }

    let active = source.active_project().to_string();
    match read_json(&dir.join("crons.json")) {
        Ok(Some(Value::Array(items))) => {
            source.crons = items
                .iter()
                .filter_map(|item| read_cron(item, &active))
                .collect();
        }
        Ok(_) => {}
        Err(problem) => source.problems.push(problem),
    }

    match read_json(&dir.join("tower.json")) {
        Ok(Some(value)) => {
            let get = |key: &str| {
                value
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string()
            };
            source.tower = Some(Tower {
                mode: get("mode"),
                scope: get("scope"),
                home_project: get("home_project"),
            });
        }
        Ok(None) => {}
        Err(problem) => source.problems.push(problem),
    }

    for (file, what, why) in [
        (
            "push.json",
            "Push devices",
            "okena has no push notifications",
        ),
        (
            "deploy_watches.json",
            "Deploy watches",
            "okena has no deploy watches",
        ),
        (
            "session_titles.json",
            "Session titles",
            "okena names a session after its task or its goal",
        ),
    ] {
        if dir.join(file).is_file() {
            source.unsupported.push((what, why));
        }
    }
    source
}

fn read_global(table: &toml::Table) -> Global {
    let root = Some(table);
    let mut unsupported = Vec::new();
    for (key, what, why) in [
        (
            "oauth_relay",
            "OAuth relay service",
            "run it as a service of a project (okena.yaml)",
        ),
        (
            "ngrok",
            "ngrok service",
            "run it as a service of a project (okena.yaml)",
        ),
    ] {
        if flag(sub(root, key), "enabled") == Some(true) {
            unsupported.push((what, why));
        }
    }
    if sub(root, "port_pool").is_some() {
        unsupported.push((
            "Port pool",
            "okena's range is the setting worktree_ports (41000-49999 unless set)",
        ));
    }
    if flag(root, "gcp_dedicated_home") == Some(true) {
        unsupported.push(("Dedicated gcloud home", "okena does not manage gcloud"));
    }
    if flag(root, "tailscale_serve_dev_ports") == Some(true) {
        unsupported.push((
            "Tailscale serve for dev ports",
            "okena does not front ports",
        ));
    }
    Global {
        active_project: text(root, "active_project"),
        port: number(sub(root, "server"), "port").and_then(|p| u16::try_from(p).ok()),
        onepassword_token: Secret::new(&text(root, "onepassword_token")),
        legacy_linear_key: Secret::new(&text(root, "linear_api_key")),
        auto_approve_enabled: flag(root, "auto_approve_prs_enabled"),
        auto_approve_authors: strings(root, "auto_approve_prs_authors"),
        fable_fallback: flag(root, "fable_limit_fallback"),
        unsupported,
    }
}

fn read_project(file: &Path, stem: &str, table: &toml::Table, roots: &Roots) -> Project {
    let root = Some(table);
    let project = sub(root, "project");
    let name = match text(project, "name") {
        name if name.is_empty() => stem.to_string(),
        name => name,
    };
    let main_repo = match text(project, "main_repo") {
        repo if repo.is_empty() => String::new(),
        repo => roots.expand(&repo).to_string_lossy().into_owned(),
    };

    // Worktree rules, secret files and the ports of services that ask for
    // one of their own.
    let worktree = sub(root, "worktree");
    let mut setup = WorktreeSetup {
        copy: strings(worktree, "copy_files").unwrap_or_default(),
        symlink: strings(worktree, "symlink").unwrap_or_default(),
        hardlink: strings(worktree, "hardlink").unwrap_or_default(),
        ..WorktreeSetup::default()
    };
    if let Some(mappings) = project
        .and_then(|p| p.get("secret_files"))
        .and_then(toml::Value::as_array)
    {
        for mapping in mappings.iter().filter_map(toml::Value::as_table) {
            let mapping = Some(mapping);
            let field = match text(mapping, "field") {
                field if field.is_empty() => DEFAULT_SECRET_FIELD.to_string(),
                field => field,
            };
            setup.secret_files.push(SecretFile {
                vault: text(mapping, "vault"),
                item: text(mapping, "item"),
                field,
                dest: text(mapping, "dest"),
            });
        }
    }
    let mut dropped_ports = Vec::new();
    let mut has_services = false;
    if let Some(services) = sub(root, "services") {
        for (service, config) in services {
            has_services = true;
            let config = config.as_table();
            if flag(config, "auto_port") != Some(true) {
                continue;
            }
            let env = match text(config, "port_env") {
                env if env.is_empty() => "PORT".to_string(),
                env => env,
            };
            if setup.ports.iter().any(|p| p.env == env) {
                dropped_ports.push(service.clone());
            } else {
                setup.ports.push(PortSpec {
                    name: service.clone(),
                    env,
                });
            }
        }
    }

    let linear = sub(root, "linear");
    let slack = sub(root, "slack");
    let loops = sub(root, "loops");
    let merge = sub(loops, "merge");
    let intake = sub(root, "linear_intake").map(|table| {
        let table = Some(table);
        let mut extras = Vec::new();
        if !text(table, "default_model").is_empty() {
            extras.push("default_model");
        }
        if !text(table, "extra").is_empty() {
            extras.push("extra");
        }
        Intake {
            enabled: flag(table, "enabled").unwrap_or(false),
            teams: strings(table, "teams").unwrap_or_default(),
            label_prefix: text(table, "label_prefix"),
            require_assigned_to_me: flag(table, "require_assigned_to_me"),
            interval_seconds: number(table, "interval_seconds"),
            max_concurrent: number(table, "max_concurrent"),
            model_aliases: sub(table, "model_aliases")
                .map(|aliases| {
                    aliases
                        .iter()
                        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                        .collect()
                })
                .unwrap_or_default(),
            extras,
        }
    });

    let mut unsupported: Vec<(&'static str, &'static str)> = Vec::new();
    let on = |key: &str| flag(sub(root, key), "enabled") == Some(true);
    if on("plain_triage") {
        unsupported.push((
            "Plain triage",
            "okena has no Plain triage; it stays on in cmd-twr",
        ));
    } else if has_content(sub(root, "plain")) {
        unsupported.push(("Plain", "okena has no Plain integration"));
    }
    if on("sentry_triage") {
        unsupported.push((
            "Sentry triage",
            "okena has no Sentry triage; it stays on in cmd-twr",
        ));
    } else if !text(sub(root, "sentry"), "auth_token").is_empty() {
        unsupported.push(("Sentry", "okena has no Sentry integration"));
    }
    if !text(sub(root, "hubspot"), "access_token").is_empty() {
        unsupported.push(("HubSpot", "okena has no HubSpot integration"));
    }
    if has_content(sub(root, "google_workspace")) {
        unsupported.push((
            "Google Workspace",
            "okena has no Google Workspace integration",
        ));
    }
    if project
        .and_then(|p| p.get("environments"))
        .and_then(toml::Value::as_array)
        .is_some_and(|a| !a.is_empty())
    {
        unsupported.push((
            "Environments",
            "okena has no named deployment targets; set what a session needs in its environment",
        ));
    }
    if has_services {
        unsupported.push((
            "Service commands",
            "only a service's port is imported, under its port_env (not cmd-twr's cross-service port variables); write the commands in the repository's okena.yaml",
        ));
    }
    if sub(root, "docs_services").is_some_and(|t| !t.is_empty()) {
        unsupported.push(("Docs services", "write them in the repository's okena.yaml"));
    }
    if !text(project, "bootstrap").is_empty() {
        unsupported.push((
            "Bootstrap script",
            "run it from hooks.on_worktree_create, or by hand after a clone",
        ));
    }
    if table
        .get("ides")
        .and_then(toml::Value::as_array)
        .is_some_and(|a| !a.is_empty())
    {
        unsupported.push(("IDEs", "okena opens no IDE"));
    }
    if flag(slack, "bridge_enabled") == Some(true) || !text(slack, "app_token").is_empty() {
        unsupported.push((
            "Slack bridge",
            "okena posts to Slack and reads nothing back from it",
        ));
    }
    let linear_extra_keys = strings(linear, "extra_api_keys").map_or(0, |keys| keys.len());
    if linear_extra_keys > 0 {
        unsupported.push((
            "Extra Linear keys",
            "okena signs a Linear connection in with one key",
        ));
    }
    if !text(linear, "support_team").is_empty() {
        unsupported.push(("Linear support team", "okena has no support lane"));
    }

    let mut read = Project {
        file: file.to_path_buf(),
        name,
        main_repo,
        default_cli: project
            .and_then(|p| p.get("default_cli"))
            .and_then(toml::Value::as_str)
            .map(|cli| cli.trim().to_string())
            .filter(|cli| !cli.is_empty()),
        reviewers: strings(project, "reviewers"),
        auto_pull: flag(project, "auto_pull_enabled").unwrap_or(false),
        auto_pull_minutes: number(project, "auto_pull_minutes"),
        setup,
        dropped_ports,
        linear_key: Secret::new(&text(linear, "api_key")),
        linear_extra_keys,
        default_team: text(linear, "default_team"),
        slack: Slack {
            bot_token: Secret::new(&text(slack, "bot_token")),
            dm_user_id: text(slack, "dm_user_id"),
            dm_user_email: text(slack, "dm_user_email"),
            channel_id: text(slack, "channel_id"),
            bridge: flag(slack, "bridge_enabled").unwrap_or(false),
        },
        intake,
        loops: Loops {
            enabled: flag(loops, "enabled").unwrap_or(true),
            method: Some(text(merge, "method")).filter(|s| !s.is_empty()),
            default_goal: Some(text(merge, "default_goal")).filter(|s| !s.is_empty()),
            remind_minutes: number(merge, "review_reminder_minutes"),
            escalate_minutes: number(merge, "review_escalate_minutes"),
            wait_for_ci: flag(merge, "first_request_waits_for_ci"),
        },
        unsupported,
        worktrees: Vec::new(),
    };

    let base = match &roots.worktrees_dir {
        Some(dir) => dir.clone(),
        None => match text(worktree, "base_dir") {
            base if base.is_empty() => roots.expand(DEFAULT_WORKTREES),
            base => roots.expand(&base),
        },
    };
    read.worktrees = read_worktrees(&base.join(&read.name));
    read
}

/// The checkouts under a project's worktree directory.
fn read_worktrees(dir: &Path) -> Vec<Worktree> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                // A linked worktree has a `.git` file; anything else under
                // here is not one.
                .filter(|path| path.is_dir() && path.join(".git").exists())
                .collect()
        })
        .unwrap_or_default();
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            // A missing or broken `.twr.json` leaves a worktree without a
            // conversation, which is still a worktree.
            let meta = std::fs::read_to_string(path.join(".twr.json"))
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .unwrap_or(Value::Null);
            let get = |key: &str| {
                meta.get(key)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string()
            };
            let loop_note = meta.get("loop").filter(|l| l.is_object()).map(|l| {
                let part = |key: &str| {
                    l.get(key)
                        .and_then(Value::as_str)
                        .unwrap_or("?")
                        .to_string()
                };
                format!("goal {}, phase {}", part("goal"), part("phase"))
            });
            Worktree {
                dir: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                issue_identifier: get("issue_identifier"),
                issue_id: get("issue_id"),
                issue_url: get("issue_url"),
                conversation: Some(get("claude_session_id")).filter(|id| !id.is_empty()),
                loop_note,
                path,
            }
        })
        .collect()
}

fn read_cron(item: &Value, active_project: &str) -> Option<Cron> {
    let item = item.as_object()?;
    let get = |key: &str| {
        item.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let flag = |key: &str| item.get(key).and_then(Value::as_bool);
    let id = get("id");
    let name = match get("name") {
        name if name.is_empty() => format!("cmd-twr job {id}"),
        name => name,
    };
    let project = match get("project") {
        project if project.is_empty() => active_project.to_string(),
        project => project,
    };
    let mut dropped = Vec::new();

    let run = match get("kind").as_str() {
        "prompt" => Some(get("prompt"))
            .filter(|p| !p.is_empty())
            .map(|p| json!({"kind": "prompt", "prompt": p})),
        "command" => Some(get("command_name"))
            .filter(|n| !n.is_empty())
            .map(|n| json!({"kind": "command", "name": n})),
        // The kind a job has when the file names none.
        "skill" | "" => {
            if !get("workflow_name").is_empty() {
                dropped.push("the skill's workflow name");
            }
            Some(get("skill_name"))
                .filter(|n| !n.is_empty())
                .map(|n| json!({"kind": "skill", "name": n}))
        }
        _ => None,
    };
    let trigger = match get("trigger").as_str() {
        "github_workflow" => {
            let watches: Vec<Value> = item
                .get("github_watches")
                .and_then(Value::as_array)
                .map(|watches| {
                    watches
                        .iter()
                        .filter_map(Value::as_object)
                        .map(|watch| {
                            let mut out = Map::new();
                            for key in ["workflow", "branch", "label"] {
                                if let Some(value) = watch.get(key).and_then(Value::as_str) {
                                    out.insert(key.into(), value.into());
                                }
                            }
                            for key in ["conclusions", "require_jobs", "report_jobs"] {
                                if let Some(list) = watch.get(key).and_then(Value::as_array) {
                                    out.insert(key.into(), Value::Array(list.clone()));
                                }
                            }
                            Value::Object(out)
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "kind": "github_runs",
                "repo": get("github_repo"),
                "watches": watches,
                "poll_minutes": item.get("poll_minutes").and_then(Value::as_u64).unwrap_or(2),
            })
        }
        _ => {
            let schedule = get("schedule");
            json!({"kind": "schedule", "cron": if schedule.is_empty() { "0 9 * * *".to_string() } else { schedule }})
        }
    };
    // Before the policy was a word it was a switch.
    let on_conflict = match get("on_conflict").as_str() {
        policy @ ("skip" | "restart" | "stack" | "append") => policy.to_string(),
        _ if flag("skip_if_running") == Some(false) => "stack".to_string(),
        _ => "skip".to_string(),
    };
    if !get("effort").is_empty() {
        dropped.push("effort");
    }
    let enabled = flag("enabled").unwrap_or(true);
    let job = run.map(|run| {
        let mut job = Map::new();
        job.insert("enabled".into(), enabled.into());
        job.insert("project".into(), project.clone().into());
        job.insert("trigger".into(), trigger);
        job.insert("run".into(), run);
        job.insert("on_conflict".into(), on_conflict.into());
        if let Some(cli) = Some(get("cli")).filter(|cli| !cli.is_empty()) {
            job.insert("agent_command".into(), cli.into());
        }
        if let Some(model) = Some(get("model")).filter(|m| !m.is_empty()) {
            job.insert("model".into(), model.into());
        }
        if flag("notify_slack") == Some(true) {
            job.insert("notify".into(), true.into());
        }
        if let Some(text) = Some(get("append_prompt")).filter(|t| !t.is_empty()) {
            job.insert("append_prompt".into(), text.into());
        }
        if let Some(limit) = item
            .get("append_limit")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
        {
            job.insert("append_limit".into(), limit.into());
        }
        Value::Object(job)
    });
    Some(Cron {
        id,
        name,
        project,
        enabled,
        job,
        dropped,
    })
}

// ── Converting ───────────────────────────────────────────────────────────

/// A project added by its path, for one a setup file cannot name.
#[derive(Clone, Debug)]
pub struct OwnProject {
    pub name: String,
    pub path: String,
    pub setup: Option<WorktreeSetup>,
    /// Why it is not in a setup file.
    pub why: &'static str,
}

/// What a [`Source`] becomes.
#[derive(Clone, Debug, Default)]
pub struct Converted {
    /// Setup files, in the order to apply them: the last carries everything
    /// but repositories.
    pub files: Vec<SetupFile>,
    pub own_projects: Vec<OwnProject>,
    /// Steps that are decided by reading alone.
    pub notes: Vec<SetupStep>,
}

fn parent_and_name(path: &str) -> Option<(String, String)> {
    let path = Path::new(path);
    let parent = path.parent()?.to_string_lossy().into_owned();
    let name = path.file_name()?.to_string_lossy().into_owned();
    (!parent.is_empty() && !name.is_empty() && !name.starts_with('-')).then_some((parent, name))
}

/// Turn what was read into setup files and the rest. `origin_of` says where
/// a checkout's `origin` fetches from.
pub fn convert(
    source: &Source,
    origin_of: &dyn Fn(&Path) -> Option<String>,
) -> Converted {
    let mut out = Converted::default();
    let active = source.active_project().to_string();

    // ── Projects ─────────────────────────────────────────────────────────
    let mut groups: Vec<(String, Vec<Repository>)> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for project in &source.projects {
        let name = &project.name;
        if project.main_repo.is_empty() {
            out.notes.push(SetupStep::new(
                format!("projects.{name}"),
                "project",
                format!("Project {name}"),
                "has no main_repo in cmd-twr, so there is no checkout to add",
                StepState::Skipped,
            ));
            continue;
        }
        if !Path::new(&project.main_repo).is_dir() {
            out.notes.push(SetupStep::new(
                format!("projects.{name}"),
                "project",
                format!("Project {name}"),
                format!(
                    "{} does not exist; clone it there, or fix main_repo",
                    project.main_repo
                ),
                StepState::Blocked,
            ));
            continue;
        }
        let setup = match project.setup.problems().into_iter().next() {
            None if project.setup.is_empty() => None,
            None => Some(project.setup.clone()),
            Some(problem) => {
                out.notes.push(SetupStep::new(
                    format!("projects.{name}.worktree_setup"),
                    "worktree_setup",
                    format!("Worktree setup of {name}"),
                    format!(
                        "okena refuses cmd-twr's rules ({problem}); set them with okena project worktree-setup {name} --set"
                    ),
                    StepState::Failed,
                ));
                None
            }
        };
        let own = |why| OwnProject {
            name: name.clone(),
            path: project.main_repo.clone(),
            setup: setup.clone(),
            why,
        };
        let Some(origin) = origin_of(Path::new(&project.main_repo)) else {
            out.own_projects.push(own("its checkout has no origin"));
            continue;
        };
        // An origin with a token in it is refused, and never repeated.
        if check_url(&origin).is_err() {
            out.own_projects
                .push(own("its origin is not a URL a setup file takes"));
            continue;
        }
        let Some((parent, dir)) = parent_and_name(&project.main_repo) else {
            out.own_projects.push(own("its path has no folder name"));
            continue;
        };
        let key = repo_key(&origin);
        if keys.contains(&key) {
            out.own_projects
                .push(own("another project is a checkout of the same repository"));
            continue;
        }
        if names.contains(name) {
            out.own_projects
                .push(own("another project has the same name"));
            continue;
        }
        keys.push(key);
        names.push(name.clone());
        let repository = Repository {
            url: origin,
            name: Some(name.clone()),
            dir: Some(dir),
            worktree_setup: setup,
        };
        match groups.iter_mut().find(|(at, _)| *at == parent) {
            Some((_, list)) => list.push(repository),
            None => groups.push((parent, vec![repository])),
        }
    }
    // The folder most checkouts share carries the rest of the file.
    groups.sort_by_key(|(_, list)| list.len());
    let primary = groups.pop();
    for (parent, repositories) in groups {
        out.files.push(SetupFile {
            version: okena_core::setup_file::VERSION,
            repos_dir: Some(parent),
            repositories,
            ..SetupFile::default()
        });
    }

    // ── Automations ──────────────────────────────────────────────────────
    // cmd-twr keeps its schedules and triggers and drives okena from
    // outside (ADR-0014): nothing of them is imported, and nothing is
    // switched off there.
    let global = &source.global;
    let taking = source
        .projects
        .iter()
        .any(|p| p.intake.as_ref().is_some_and(|i| i.enabled));
    let mut running: Vec<&str> = Vec::new();
    if global.auto_approve_enabled.unwrap_or(true) && !source.projects.is_empty() {
        running.push("auto-approve");
    }
    if taking {
        running.push("the Linear intake");
    }
    if source.projects.iter().any(|p| p.name == active && p.loops.enabled) {
        running.push("loops");
    }
    if source.projects.iter().any(|p| p.name == active && p.auto_pull) {
        running.push("main pull");
    }
    if source.crons.iter().any(|c| c.enabled) {
        running.push("jobs");
    }
    if source
        .tower
        .as_ref()
        .is_some_and(|t| ["nudge", "act"].contains(&t.mode.as_str()))
    {
        running.push("its orchestrator");
    }
    if !running.is_empty() {
        out.notes.push(SetupStep::new(
            "skipped.automations",
            "not_imported",
            "cmd-twr's automations",
            format!(
                "{} stay in cmd-twr, which starts work in okena through the daemon; nothing is imported or switched off",
                running.join(", ")
            ),
            StepState::Skipped,
        ));
    }
    let automations: Map<String, Value> = Map::new();

    // ── The file that carries it ─────────────────────────────────────────
    let cli = source
        .projects
        .iter()
        .find(|p| p.name == active)
        .and_then(|p| p.default_cli.clone());
    let command = match cli.as_deref() {
        Some("claude" | "codex") => cli.clone(),
        Some(other) => {
            out.notes.push(SetupStep::new(
                "skipped.default_cli",
                "not_imported",
                format!("Default agent {other}"),
                "okena's agent is harness.agent_command; set it to the program this machine has",
                StepState::Skipped,
            ));
            None
        }
        None => None,
    };
    let has_linear_key =
        global.legacy_linear_key.is_set() || source.projects.iter().any(|p| p.linear_key.is_set());
    let (repos_dir, repositories) = match primary {
        Some((parent, repositories)) => (Some(parent), repositories),
        None => (None, Vec::new()),
    };
    let last = SetupFile {
        version: okena_core::setup_file::VERSION,
        repos_dir,
        repositories,
        agent: Agent {
            command,
            ..Agent::default()
        },
        tasks: Tasks {
            provider: (has_linear_key || taking).then(|| "linear".to_string()),
        },
        automations,
    };
    if last
        != (SetupFile {
            version: last.version,
            ..SetupFile::default()
        })
    {
        out.files.push(last);
    }

    // ── What okena has no place for ──────────────────────────────────────
    for (what, why) in source.unsupported.iter().chain(&global.unsupported) {
        out.notes.push(SetupStep::new(
            format!("skipped.{}", slug(what)),
            "not_imported",
            *what,
            *why,
            StepState::Skipped,
        ));
    }
    for project in &source.projects {
        for (what, why) in &project.unsupported {
            out.notes.push(SetupStep::new(
                format!("skipped.{}.{}", project.name, slug(what)),
                "not_imported",
                format!("{what} of {}", project.name),
                *why,
                StepState::Skipped,
            ));
        }
        if !project.dropped_ports.is_empty() {
            out.notes.push(SetupStep::new(
                format!("skipped.{}.ports", project.name),
                "not_imported",
                format!("Ports of {}", project.name),
                format!(
                    "{} export a variable another service already has; a worktree gets one port per variable",
                    project.dropped_ports.join(", ")
                ),
                StepState::Skipped,
            ));
        }
    }
    out
}

fn slug(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

// ── The two sides ────────────────────────────────────────────────────────

/// A project of okena, as far as the import looks at it.
#[derive(Clone, Debug, Default)]
pub struct OkenaProject {
    pub id: String,
    pub name: String,
    pub path: String,
    pub worktree: bool,
    pub worktree_setup: WorktreeSetup,
    /// The conversation its launch names, when it is an agent session.
    pub conversation: Option<String>,
}

/// A conversation to take over.
#[derive(Clone, Debug)]
pub struct Adoption {
    pub name: String,
    pub root: String,
    pub conversation: String,
    pub project_ids: Vec<String>,
    pub task: Option<TaskRef>,
}

/// What the import reads from okena and does to it.
pub trait Okena {
    /// Plan a setup file, or apply it (`setup_apply::run`).
    fn setup(&self, file: &SetupFile, dry_run: bool) -> Result<SetupPlan, String>;
    fn projects(&self) -> Vec<OkenaProject>;
    /// Where the checkout's `origin` fetches from.
    fn origin(&self, path: &Path) -> Option<String>;
    /// Add a directory as a project; with `nest` a linked worktree goes
    /// under its repository's project. Replies why it stayed top-level, if
    /// it did.
    fn add_project(&self, name: &str, path: &str, nest: bool) -> Result<Option<String>, String>;
    fn set_worktree_setup(&self, project_id: &str, setup: &WorktreeSetup) -> Result<(), String>;
    /// Whether the agent CLI has a conversation `id` held in `root`.
    fn has_conversation(&self, root: &Path, id: &str) -> bool;
    fn adopt(&self, adoption: &Adoption) -> Result<(), String>;
    fn linear_signed_in(&self) -> bool;
    /// Check the key with Linear and keep it.
    fn connect_linear(&self, key: &Secret) -> Result<(), String>;
    fn secret_is_set(&self, name: &str) -> bool;
    fn set_secret(&self, name: &str, value: &Secret) -> Result<(), String>;
    fn marker(&self) -> Option<Marker>;
    fn write_marker(&self, marker: &Marker) -> Result<(), String>;
}

// ── The marker ───────────────────────────────────────────────────────────

/// What was imported, kept in okena's profile so the checklist and the next
/// run know. It holds no credential.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Marker {
    pub source: String,
    pub config_dir: String,
    /// When the last import was applied.
    pub imported_at: String,
    /// Steps of that import that ended `failed` or `blocked`.
    pub unfinished: usize,
}

impl Marker {
    /// The last import left nothing failed or blocked.
    pub fn complete(&self) -> bool {
        !self.imported_at.is_empty() && self.unfinished == 0
    }

    pub fn read(profile: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(profile.join(MARKER_FILE)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn write(&self, profile: &Path) -> Result<(), String> {
        let path = profile.join(MARKER_FILE);
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }
}

// ── Importing ────────────────────────────────────────────────────────────

/// How to run an import.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Say what would happen; write nothing anywhere.
    pub dry_run: bool,
    /// Now, as it goes into the marker: `20261209-141500`.
    pub stamp: String,
}

fn same_path(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    a == b || real(a) == real(b)
}

fn resume_command(path: &Path, conversation: &str) -> String {
    format!(
        "cd {} && claude --resume {conversation}",
        okena_core::shell::shell_quote(&path.to_string_lossy())
    )
}

/// Plan the import, or apply it. Steps are in the order they run.
pub fn import(
    roots: &Roots,
    source: &Source,
    okena: &dyn Okena,
    options: &Options,
) -> SetupPlan {
    let dry = options.dry_run;
    let redactor = std::cell::RefCell::new(source.redactor());
    let mut steps: Vec<SetupStep> = Vec::new();

    for problem in &source.problems {
        let at = match problem.line {
            Some(line) => format!("{}:{line}", problem.file.display()),
            None => problem.file.display().to_string(),
        };
        let (id, title) = match &problem.project {
            Some(project) => (format!("projects.{project}"), format!("Project {project}")),
            None => {
                let name = problem
                    .file
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                (format!("source.{name}"), format!("cmd-twr's {name}"))
            }
        };
        steps.push(SetupStep::new(
            id,
            "source",
            title,
            format!("{at} {}; nothing of it was imported", problem.what),
            StepState::Failed,
        ));
    }

    let converted = convert(source, &|path| {
        let origin = okena.origin(path)?;
        // A user or token inside an origin is a credential.
        if let Some((_, rest)) = origin.split_once("://")
            && let Some((userinfo, _)) = rest.split('/').next().unwrap_or("").rsplit_once('@')
        {
            for part in userinfo.split(':') {
                redactor.borrow_mut().add(part);
            }
        }
        Some(origin)
    });

    // ── Setup files ──────────────────────────────────────────────────────
    for file in &converted.files {
        match okena.setup(file, dry) {
            Ok(plan) => steps.extend(plan.steps),
            Err(error) => steps.push(SetupStep::new(
                "setup",
                "setup",
                "Converted setup",
                format!("okena refused what cmd-twr's config converts to: {error}"),
                StepState::Failed,
            )),
        }
    }

    // ── Projects a setup file cannot name ────────────────────────────────
    for own in &converted.own_projects {
        let id = format!("projects.{}", own.name);
        let title = format!("Project {}", own.name);
        let known = okena.projects();
        let existing = known
            .iter()
            .find(|p| same_path(Path::new(&p.path), Path::new(&own.path)));
        steps.push(match existing {
            Some(project) => SetupStep::new(
                &id,
                "project",
                &title,
                format!("project {} at {}", project.name, project.path),
                StepState::Done,
            ),
            None if dry => SetupStep::new(
                &id,
                "project",
                &title,
                format!(
                    "add the checkout at {} as a project ({})",
                    own.path, own.why
                ),
                StepState::Todo,
            ),
            None => match okena.add_project(&own.name, &own.path, false) {
                Ok(_) => SetupStep::new(
                    &id,
                    "project",
                    &title,
                    format!("added the checkout at {}", own.path),
                    StepState::Done,
                ),
                Err(error) => SetupStep::new(&id, "project", &title, error, StepState::Failed),
            },
        });
        let Some(setup) = &own.setup else { continue };
        let id = format!("{id}.worktree_setup");
        let title = format!("Worktree setup of {}", own.name);
        let project = okena
            .projects()
            .into_iter()
            .find(|p| same_path(Path::new(&p.path), Path::new(&own.path)));
        steps.push(match project {
            Some(project) if project.worktree_setup == *setup => SetupStep::new(
                &id,
                "worktree_setup",
                &title,
                "already set",
                StepState::Done,
            ),
            Some(_) if dry => {
                SetupStep::new(&id, "worktree_setup", &title, "set it", StepState::Todo)
            }
            Some(project) => match okena.set_worktree_setup(&project.id, setup) {
                Ok(()) => SetupStep::new(&id, "worktree_setup", &title, "set", StepState::Done),
                Err(error) => {
                    SetupStep::new(&id, "worktree_setup", &title, error, StepState::Failed)
                }
            },
            None if dry => SetupStep::new(
                &id,
                "worktree_setup",
                &title,
                "set it, once the checkout is a project",
                StepState::Todo,
            ),
            None => SetupStep::new(
                &id,
                "worktree_setup",
                &title,
                "the project was not added",
                StepState::Skipped,
            ),
        });
    }

    // ── Worktrees and the conversations in them ──────────────────────────
    for project in &source.projects {
        for worktree in &project.worktrees {
            worktree_steps(project, worktree, okena, dry, &mut steps);
        }
    }

    credential_steps(source, okena, dry, &mut steps);
    steps.extend(converted.notes.iter().cloned());

    let redactor = redactor.into_inner();
    for step in &mut steps {
        step.title = redactor.clean(&step.title);
        step.detail = redactor.clean(&step.detail);
    }
    let plan = SetupPlan { steps };

    if !dry {
        let mut marker = okena.marker().unwrap_or_default();
        marker.source = SOURCE.to_string();
        marker.config_dir = roots.config_dir.display().to_string();
        marker.imported_at = options.stamp.clone();
        marker.unfinished = plan
            .steps
            .iter()
            .filter(|s| matches!(s.state, StepState::Failed | StepState::Blocked))
            .count();
        if let Err(error) = okena.write_marker(&marker) {
            log::warn!("[import] could not write {MARKER_FILE}: {error}");
        }
    }
    plan
}

fn worktree_steps(
    project: &Project,
    worktree: &Worktree,
    okena: &dyn Okena,
    dry: bool,
    steps: &mut Vec<SetupStep>,
) {
    let key = format!("{}/{}", project.name, worktree.dir);
    let path = worktree.path.to_string_lossy().into_owned();
    let at = |projects: &[OkenaProject], target: &Path| -> Option<OkenaProject> {
        projects
            .iter()
            .find(|p| p.conversation.is_none() && same_path(Path::new(&p.path), target))
            .cloned()
    };
    let known = okena.projects();
    let id = format!("worktrees.{key}");
    let title = format!("Worktree {key}");
    steps.push(match at(&known, &worktree.path) {
        Some(existing) => SetupStep::new(
            &id,
            "worktree",
            &title,
            format!("project {} at {path}", existing.name),
            StepState::Done,
        ),
        None if dry => SetupStep::new(
            &id,
            "worktree",
            &title,
            format!("add {path} under project {}", project.name),
            StepState::Todo,
        ),
        None if at(&known, Path::new(&project.main_repo)).is_none() => SetupStep::new(
            &id,
            "worktree",
            &title,
            format!(
                "project {} is not in okena, so its worktree was left",
                project.name
            ),
            StepState::Skipped,
        ),
        None => match okena.add_project(&worktree.dir, &path, true) {
            Ok(None) => SetupStep::new(
                &id,
                "worktree",
                &title,
                format!("added {path} under project {}", project.name),
                StepState::Done,
            ),
            Ok(Some(why)) => SetupStep::new(
                &id,
                "worktree",
                &title,
                format!("added {path} as a project of its own ({why})"),
                StepState::Done,
            ),
            Err(error) => SetupStep::new(&id, "worktree", &title, error, StepState::Failed),
        },
    });

    let Some(conversation) = &worktree.conversation else {
        return;
    };
    let id = format!("sessions.{key}");
    let title = format!("Agent session {key}");
    let by_hand = format!("by hand: {}", resume_command(&worktree.path, conversation));
    let task = match (
        worktree.issue_identifier.as_str(),
        worktree.issue_id.as_str(),
    ) {
        ("", _) => None,
        (_, "") => None,
        (identifier, issue_id) => Some(TaskRef {
            id: TaskId::new("linear", issue_id),
            display_key: identifier.to_string(),
            title: String::new(),
            url: worktree.issue_url.clone(),
            parent_id: None,
            parent_key: None,
        }),
    };
    let linked = match (&task, worktree.issue_identifier.as_str()) {
        (Some(task), _) => format!(", linked to {}", task.display_key),
        (None, "") => String::new(),
        (None, identifier) => {
            format!(" ({identifier} is not linked: cmd-twr recorded no issue id)")
        }
    };
    let looped = worktree
        .loop_note
        .as_ref()
        .map(|note| format!("; cmd-twr's loop ({note}) is not carried over, set it again in okena"))
        .unwrap_or_default();
    let known = okena.projects();
    let holder = known
        .iter()
        .find(|p| p.conversation.as_deref() == Some(conversation.as_str()));
    let step = |detail: String, state| SetupStep::new(&id, "session", &title, detail, state);
    steps.push(if let Some(holder) = holder {
        step(
            format!("session {} holds conversation {conversation}; reopen it to resume", holder.name),
            StepState::Done,
        )
    } else if conversation.len() != 36
        || !conversation.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
    {
        step(
            "what cmd-twr recorded is not a conversation id".to_string(),
            StepState::Skipped,
        )
    } else if !okena.has_conversation(&worktree.path, conversation) {
        step(
            format!("Claude has no conversation {conversation} for {path} on this machine, so there is nothing to resume"),
            StepState::Skipped,
        )
    } else if dry {
        step(
            format!(
                "take over conversation {conversation} as a closed session{linked}; reopening it in okena resumes it, once cmd-twr's session is stopped{looped}; {by_hand}"
            ),
            StepState::Todo,
        )
    } else {
        match at(&known, &worktree.path) {
            None => step(
                format!("its worktree is not in okena; {by_hand}"),
                StepState::Skipped,
            ),
            Some(checkout) => match okena.adopt(&Adoption {
                name: if worktree.issue_identifier.is_empty() {
                    worktree.dir.clone()
                } else {
                    worktree.issue_identifier.clone()
                },
                root: path.clone(),
                conversation: conversation.clone(),
                project_ids: vec![checkout.id.clone()],
                task,
            }) {
                Ok(()) => step(
                    format!(
                        "closed session{linked}, not started: stop cmd-twr's session, then reopen this one in okena (Agents, closed sessions) to resume conversation {conversation}{looped}; {by_hand}"
                    ),
                    StepState::Done,
                ),
                Err(error) => step(format!("{error}; {by_hand}"), StepState::Failed),
            },
        }
    });
}

fn credential_steps(source: &Source, okena: &dyn Okena, dry: bool, steps: &mut Vec<SetupStep>) {
    let step = |id: &str, title: &str, detail: String, state| {
        SetupStep::new(
            format!("credentials.{id}"),
            "credential",
            title,
            detail,
            state,
        )
    };
    // Set, already set, or the error: never the value.
    let mut store = |id: &str,
                     title: &str,
                     from: String,
                     already: bool,
                     set: &dyn Fn() -> Result<(), String>| {
        steps.push(if already {
            step(
                id,
                title,
                "already set in okena; kept".to_string(),
                StepState::Done,
            )
        } else if dry {
            step(id, title, format!("set, from {from}"), StepState::Todo)
        } else {
            match set() {
                Ok(()) => step(id, title, format!("set, from {from}"), StepState::Done),
                Err(error) => step(id, title, error, StepState::Failed),
            }
        });
    };

    // Linear: the active project's key first.
    let active = source.active_project().to_string();
    let mut keys: Vec<(String, &Secret)> = Vec::new();
    let mut ordered: Vec<&Project> = source
        .projects
        .iter()
        .filter(|p| p.name == active)
        .collect();
    ordered.extend(source.projects.iter().filter(|p| p.name != active));
    for project in ordered {
        if project.linear_key.is_set() && !keys.iter().any(|(_, key)| **key == project.linear_key) {
            keys.push((format!("project {}", project.name), &project.linear_key));
        }
    }
    if source.global.legacy_linear_key.is_set()
        && !keys
            .iter()
            .any(|(_, key)| **key == source.global.legacy_linear_key)
    {
        keys.push(("config.toml".to_string(), &source.global.legacy_linear_key));
    }
    let mut others = Vec::new();
    if let Some((from, key)) = keys.first() {
        store(
            "linear",
            "Linear API key",
            format!("{from}, into the Linear task connection (checked with Linear first)"),
            okena.linear_signed_in(),
            &|| okena.connect_linear(key),
        );
        others = keys[1..].iter().map(|(from, _)| from.clone()).collect();
    }

    let wants_secrets = source
        .projects
        .iter()
        .any(|p| !p.setup.secret_files.is_empty());
    if source.global.onepassword_token.is_set() {
        store(
            "onepassword_token",
            "1Password token",
            "config.toml".to_string(),
            okena.secret_is_set("onepassword_token"),
            &|| okena.set_secret("onepassword_token", &source.global.onepassword_token),
        );
    } else if wants_secrets {
        steps.push(step(
            "onepassword_token",
            "1Password token",
            "config.toml holds none (cmd-twr may get it from OP_SERVICE_ACCOUNT_TOKEN); set it yourself with the automations_set_secret action".to_string(),
            StepState::Skipped,
        ));
    }
    for from in others {
        steps.push(step(
            &format!("linear.{}", slug(&from)),
            "Another Linear API key",
            format!("{from} has a different key; okena signs its Linear connection in with one"),
            StepState::Skipped,
        ));
    }
}

/// The steps that switch cmd-twr off. Replies how many automations are
/// still on in both tools, what was switched off, and the backup made.
#[allow(clippy::too_many_arguments)]
// ── The daemon ───────────────────────────────────────────────────────────

/// The daemon as the okena side: reads its workspace and stores, and acts by
/// sending itself actions. Blocking; runs on the blocking pool.
struct Daemon {
    ctx: &'static super::Context,
    runtime: tokio::runtime::Handle,
}

impl Daemon {
    fn act(&self, action: ActionRequest) -> Result<Option<Value>, String> {
        super::setup_apply::act(self.ctx, &self.runtime, action)
    }

    fn profile() -> Result<&'static Path, String> {
        okena_core::profiles::try_current()
            .map(|profile| profile.root.as_path())
            .ok_or_else(|| "no profile".to_string())
    }
}

impl Okena for Daemon {
    fn setup(&self, file: &SetupFile, dry_run: bool) -> Result<SetupPlan, String> {
        self.runtime
            .block_on(super::setup_apply::run(file.clone(), dry_run))
    }

    fn projects(&self) -> Vec<OkenaProject> {
        use okena_terminal::shell_config::ShellType;
        let workspace = self.ctx.workspace.lock();
        workspace
            .projects()
            .iter()
            .filter(|p| p.connection_id.is_none())
            .map(|p| OkenaProject {
                id: p.id.clone(),
                name: p.name.clone(),
                path: p.path.clone(),
                worktree: p.worktree_info.is_some(),
                worktree_setup: p.worktree_setup.clone(),
                conversation: match &p.default_shell {
                    Some(ShellType::Custom { args, .. }) if p.is_any_agent_session() => args
                        .windows(2)
                        .find(|pair| pair[0] == "--session-id")
                        .map(|pair| pair[1].clone()),
                    _ => None,
                },
            })
            .collect()
    }

    fn origin(&self, path: &Path) -> Option<String> {
        okena_git::repository::origin_url(path)
    }

    fn add_project(&self, name: &str, path: &str, nest: bool) -> Result<Option<String>, String> {
        let reply = self.act(ActionRequest::AddProject {
            start_page: false,
            name: name.to_string(),
            path: path.to_string(),
            nest_worktree: nest,
        })?;
        Ok(reply
            .as_ref()
            .and_then(|reply| reply.get("not_nested"))
            .and_then(Value::as_str)
            .map(str::to_string))
    }

    fn set_worktree_setup(&self, project_id: &str, setup: &WorktreeSetup) -> Result<(), String> {
        self.act(ActionRequest::SetWorktreeSetup {
            project_id: project_id.to_string(),
            setup: setup.clone(),
        })
        .map(|_| ())
    }

    fn has_conversation(&self, root: &Path, id: &str) -> bool {
        // Where Claude Code files the conversations held in a directory: by
        // the path it was started in, which may or may not be the resolved
        // one when a symlink is on the way.
        let Some(home) = okena_core::handover::claude_home() else {
            return false;
        };
        let real = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        [root.to_path_buf(), real].iter().any(|root| {
            home.join("projects")
                .join(okena_core::handover::claude_project_dir(
                    &root.to_string_lossy(),
                ))
                .join(format!("{id}.jsonl"))
                .is_file()
        })
    }

    fn adopt(&self, adoption: &Adoption) -> Result<(), String> {
        self.act(ActionRequest::AgentAdoptSession {
            name: adoption.name.clone(),
            root: adoption.root.clone(),
            conversation: adoption.conversation.clone(),
            project_ids: adoption.project_ids.clone(),
            // Whatever the machine's agent is, the conversation is Claude's.
            agent_command: Some("claude".to_string()),
            task: adoption.task.clone(),
        })
        .map(|_| ())
    }

    fn linear_signed_in(&self) -> bool {
        okena_tasks::store::connections()
            .iter()
            .any(|c| c.kind == "linear" && okena_tasks::store::load(&c.id).is_some())
    }

    fn connect_linear(&self, key: &Secret) -> Result<(), String> {
        // The connection the setup file just added, or one there was.
        let connection = okena_tasks::store::connections()
            .into_iter()
            .find(|c| c.kind == "linear")
            .map_or_else(|| "linear".to_string(), |c| c.id);
        self.act(ActionRequest::TasksConnectApiKey {
            provider: connection,
            api_key: key.expose().to_string(),
            organization_url: None,
        })
        .map(|_| ())
    }

    fn secret_is_set(&self, name: &str) -> bool {
        crate::integrations::secret(name).is_some()
    }

    fn set_secret(&self, name: &str, value: &Secret) -> Result<(), String> {
        crate::integrations::set_secret(name, value.expose()).map(|_| ())
    }

    fn marker(&self) -> Option<Marker> {
        Marker::read(Self::profile().ok()?)
    }

    fn write_marker(&self, marker: &Marker) -> Result<(), String> {
        marker.write(Self::profile()?)
    }
}

/// Answer `MachineImport`.
pub(super) async fn handle(
    source: String,
    dry_run: bool,
    disable_source: bool,
) -> Result<Value, String> {
    if source.trim() != SOURCE {
        return Err(format!(
            "okena imports from {SOURCE}, not from {:?}",
            source.trim()
        ));
    }
    let ctx = super::CONTEXT
        .get()
        .ok_or("this daemon does not import yet")?;
    // A dry run changes nothing, so it may run beside anything.
    let importing = if dry_run {
        None
    } else {
        Some(
            ctx.importing
                .try_lock()
                .map_err(|_| "an import is running already".to_string())?,
        )
    };
    let runtime = tokio::runtime::Handle::current();
    let plan = tokio::task::spawn_blocking(move || {
        let roots = Roots::system();
        if !roots.config_dir.is_dir() {
            return Err(format!(
                "no cmd-twr config at {}",
                roots.config_dir.display()
            ));
        }
        let read = read(&roots);
        let options = Options {
            dry_run,
            stamp: jiff::Zoned::now().strftime("%Y%m%d-%H%M%S").to_string(),
        };
        let mut plan = import(&roots, &read, &Daemon { ctx, runtime }, &options);
        if disable_source {
            plan.steps.push(disable_source_note());
        }
        Ok(plan)
    })
    .await
    .map_err(|e| format!("import task failed: {e}"))?;
    drop(importing);
    serde_json::to_value(plan?).map_err(|e| e.to_string())
}

/// `disable_source` is kept so an older client's request still parses: there
/// is nothing left to switch off, since cmd-twr keeps its automations and
/// okena takes none of them over (ADR-0014).
pub fn disable_source_note() -> SetupStep {
    SetupStep::new(
        "cmd_twr.disable_source",
        "source",
        "Switch cmd-twr off",
        "nothing to switch off: cmd-twr keeps its intake, loops, jobs, auto-approve and orchestrator, and starts work in okena; --disable-source does nothing any more",
        StepState::Skipped,
    )
}

#[cfg(test)]
#[path = "import_cmd_twr_tests.rs"]
mod tests;
