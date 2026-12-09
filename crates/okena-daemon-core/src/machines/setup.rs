//! The setup checklist: what is set up on this machine and what is left
//! (`MachineSetupStatus`, `docs/reference/devbox.md` § Setup checklist).
//!
//! [`status`] is pure over three inputs, so tests run it on a fixture home
//! with no `gh`, no `claude` and no network: [`Facts`] (what the daemon
//! knows: settings, projects, connections, which secrets are set), [`Env`]
//! (the home directory, where a cmd-twr config would be) and a [`Runner`]
//! (finds and runs `gh` and `git`). [`handle`] gathers the real ones and runs
//! the checks on the blocking pool; every subprocess has a timeout.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use okena_agent_usage::claude::ClaudeLogin;
use okena_core::setup::{SetupRow, SetupState, SetupStatus};
use okena_workspace::persistence::AppSettings;
use okena_workspace::state::Workspace;
use parking_lot::Mutex;

/// Where cmd-twr keeps its config on a devbox that ran it.
pub const CMD_TWR_DIR: &str = "/data/.config/cmd-twr";

/// Names another directory to look for a cmd-twr config in.
pub const CMD_TWR_DIR_ENV: &str = "OKENA_CMD_TWR_DIR";

/// The agent checked when `harness.agent_command` names none.
const DEFAULT_AGENT: &str = "claude";

/// `gh auth status` asks GitHub whether the token is good.
const GH_TIMEOUT: Duration = Duration::from_secs(6);
const GIT_TIMEOUT: Duration = Duration::from_secs(3);

const IMPORT_HINT: &str = "okena import cmd-twr --dry-run";
const TASKS_HINT: &str = "Settings → Tasks, or the tasks_connect_api_key action";

/// What a command printed, and whether it exited with success.
#[derive(Clone, Debug, Default)]
pub struct Ran {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Finds and runs the programs the checks need.
pub trait Runner: Send + Sync {
    /// Where `program` is installed, if it is.
    fn find(&self, program: &str) -> Option<PathBuf>;
    /// Run it to the end. `Err` when it could not be run or ran past
    /// `timeout`.
    fn run(&self, program: &Path, args: &[&str], timeout: Duration) -> Result<Ran, String>;
}

/// Where the checks look.
pub struct Env {
    /// The home directory: `~/.claude` and the usual install directories.
    pub home: PathBuf,
    /// A cmd-twr config directory, when the box has one.
    pub cmd_twr_dir: PathBuf,
    /// Also ask the macOS Keychain for Claude's credentials.
    pub claude_keychain: bool,
    pub runner: Arc<dyn Runner>,
}

impl Env {
    /// This machine.
    pub fn system() -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let cmd_twr_dir = std::env::var_os(CMD_TWR_DIR_ENV)
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(CMD_TWR_DIR));
        Self {
            runner: Arc::new(SystemRunner { home: home.clone() }),
            home,
            cmd_twr_dir,
            claude_keychain: true,
        }
    }
}

/// A task connection and whether it holds a credential.
#[derive(Clone, Debug)]
pub struct TaskConnection {
    pub name: String,
    pub signed_in: bool,
}

/// What the daemon knows without running anything.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// `settings.harness.agent_command`; blank is [`DEFAULT_AGENT`].
    pub agent_command: String,
    /// Claude's config directory when settings or the environment name one;
    /// else `~/.claude` of [`Env::home`].
    pub claude_dir: Option<PathBuf>,
    /// Projects on this daemon that are not worktrees, nor the home
    /// directory a new profile starts with ([`counts_as_project`]).
    pub projects: usize,
    pub task_connections: Vec<TaskConnection>,
    pub slack_token: bool,
    pub slack_target: bool,
    pub automations: Automations,
    /// Set when some project's effective worktree setup names secret files.
    pub secret_files: Option<SecretFiles>,
    /// What `okena import cmd-twr` last did, from the profile's marker.
    pub cmd_twr_import: Option<super::import_cmd_twr::Marker>,
}

/// Whether the secret files projects name can be fetched here.
#[derive(Clone, Debug)]
pub struct SecretFiles {
    /// Projects whose effective setup names secret files.
    pub projects: usize,
    /// Whether the `onepassword_token` secret is set.
    pub token: bool,
    /// What fetches them, or what is missing.
    pub provider: Result<String, String>,
}

impl SecretFiles {
    /// Read each project's effective setup (its own, merged with its
    /// repository's `okena.yaml`) and, when one names secret files, look for
    /// the token and a provider. Blocking: may probe Python interpreters.
    pub fn read(
        settings: &AppSettings,
        projects: &[(PathBuf, okena_core::worktree_setup::WorktreeSetup)],
    ) -> Option<Self> {
        use okena_core::worktree_setup::WorktreeSetup;
        let naming = projects
            .iter()
            .filter(|(path, own)| {
                let root = okena_git::resolve_git_root_and_subdir(path).0;
                let repository =
                    okena_services::config::load_worktree_setup(&root).unwrap_or_default();
                !WorktreeSetup::effective(own, &repository)
                    .0
                    .secret_files
                    .is_empty()
            })
            .count();
        if naming == 0 {
            return None;
        }
        let config = crate::secret_files::Config::system(&settings.secrets);
        let found = crate::secret_files::availability(&config);
        Some(Self {
            projects: naming,
            token: found.token,
            provider: found.provider,
        })
    }
}

/// `settings.automations`, as far as the checklist reports it.
#[derive(Clone, Debug, Default)]
pub struct Automations {
    pub enabled: bool,
    pub jobs: usize,
    pub intake: bool,
    pub auto_approve: bool,
    pub loops: bool,
}

impl Facts {
    /// Read the profile's files for what settings do not hold: the task
    /// connections and whether the Slack token is set. Blocking.
    pub fn read(settings: &AppSettings, projects: usize) -> Self {
        use crate::automations::slack;
        let automations = &settings.automations;
        Self {
            agent_command: settings.harness.agent_command.clone().unwrap_or_default(),
            claude_dir: Some(okena_workspace::claude_env::resolve_claude_dir(settings)),
            projects,
            task_connections: okena_tasks::store::connections()
                .into_iter()
                .map(|c| TaskConnection {
                    signed_in: okena_tasks::store::load(&c.id).is_some(),
                    name: c.name,
                })
                .collect(),
            slack_token: slack::has_token(),
            slack_target: slack::has_target(&automations.slack),
            automations: Automations {
                enabled: automations.enabled,
                jobs: automations.jobs.len(),
                intake: automations.intake.enabled,
                auto_approve: automations.auto_approve.enabled,
                loops: automations.loops.enabled,
            },
            secret_files: None,
            cmd_twr_import: okena_core::profiles::try_current()
                .and_then(|profile| super::import_cmd_twr::Marker::read(&profile.root)),
        }
    }
}

/// Answer `MachineSetupStatus`.
pub(super) async fn handle(
    workspace: &Arc<Mutex<Workspace>>,
    settings: &Arc<Mutex<AppSettings>>,
) -> Result<serde_json::Value, String> {
    let settings = settings.lock().clone();
    let home = dirs::home_dir();
    let (projects, setups) = {
        let workspace = workspace.lock();
        let own: Vec<_> = workspace
            .projects()
            .iter()
            .filter(|p| p.worktree_info.is_none() && p.connection_id.is_none())
            .collect();
        let projects = own
            .iter()
            .filter(|p| counts_as_project(&p.path, home.as_deref()))
            .count();
        let setups: Vec<_> = own
            .iter()
            .map(|p| (PathBuf::from(&p.path), p.worktree_setup.clone()))
            .collect();
        (projects, setups)
    };
    let found = tokio::task::spawn_blocking(move || {
        let mut facts = Facts::read(&settings, projects);
        facts.secret_files = SecretFiles::read(&settings, &setups);
        status(&facts, &Env::system())
    })
    .await
    .map_err(|e| e.to_string())?;
    serde_json::to_value(found).map_err(|e| e.to_string())
}

/// Whether a project at `path` is one the person added. A new profile starts
/// with a project at the home directory, which is no repository to work in.
pub(super) fn counts_as_project(path: &str, home: Option<&Path>) -> bool {
    home.is_none_or(|home| Path::new(path) != home)
}

/// Every row, in checklist order. Blocking: runs `gh` and `git`.
pub fn status(facts: &Facts, env: &Env) -> SetupStatus {
    // `gh auth status` waits on the network, so it runs beside the rest.
    let (github, mut rest) = std::thread::scope(|scope| {
        let github = scope.spawn(|| github(env.runner.as_ref()));
        let rest = vec![
            git_identity(env.runner.as_ref()),
            agent(facts, env),
            projects(facts),
            tasks(facts),
            slack(facts),
            automations(facts),
        ];
        let github = github.join().unwrap_or_else(|_| {
            row(
                "github",
                SetupState::Error,
                "the check failed",
                "gh auth status",
            )
        });
        (github, rest)
    });
    let mut rows = vec![github];
    rows.append(&mut rest);
    rows.extend(secret_files(facts));
    rows.extend(cmd_twr(facts, env));
    SetupStatus { rows }
}

fn row(id: &str, state: SetupState, detail: impl Into<String>, hint: &str) -> SetupRow {
    let title = match id {
        "github" => "GitHub",
        "git_identity" => "Git identity",
        "agent" => "Agent CLI",
        "projects" => "Projects",
        "tasks" => "Task tracker",
        "slack" => "Slack",
        "automations" => "Automations",
        "secrets" => "Secret files",
        "cmd_twr" => "Import from cmd-twr",
        other => other,
    };
    SetupRow {
        id: id.to_string(),
        title: title.to_string(),
        state,
        detail: detail.into(),
        hint: hint.to_string(),
    }
}

fn github(runner: &dyn Runner) -> SetupRow {
    const LOGIN_HINT: &str = "gh auth login && gh auth setup-git";
    let Some(gh) = runner.find("gh") else {
        return row(
            "github",
            SetupState::Error,
            "gh is not installed",
            "install the GitHub CLI (https://cli.github.com), then gh auth login",
        );
    };
    match runner.run(&gh, &["auth", "status"], GH_TIMEOUT) {
        Err(e) => row(
            "github",
            SetupState::Error,
            format!("gh auth status: {e}"),
            "gh auth status",
        ),
        Ok(ran) => {
            // Older gh versions print the status on stderr.
            let text = format!("{}\n{}", ran.stdout, ran.stderr);
            if ran.ok {
                let detail = match gh_login(&text) {
                    Some(login) => format!("logged in as {login}"),
                    None => "logged in".to_string(),
                };
                row("github", SetupState::Done, detail, "")
            } else if text.contains("not logged in") {
                row("github", SetupState::Todo, "not logged in", LOGIN_HINT)
            } else {
                row("github", SetupState::Todo, first_line(&text), LOGIN_HINT)
            }
        }
    }
}

/// The account in `gh auth status` output: `Logged in to github.com account
/// alice (keyring)`, or `… as alice (…)` from an older gh.
pub(super) fn gh_login(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let rest = line.split_once("Logged in to ")?.1;
        let after = rest
            .split_once(" account ")
            .or_else(|| rest.split_once(" as "))?
            .1;
        after.split_whitespace().next().map(str::to_string)
    })
}

/// The first line that says something, without gh's leading mark.
fn first_line(text: &str) -> String {
    text.lines()
        .map(|l| l.trim().trim_start_matches(['X', '✓', '!', '-']).trim())
        .find(|l| !l.is_empty())
        .unwrap_or("gh auth status failed")
        .to_string()
}

fn git_identity(runner: &dyn Runner) -> SetupRow {
    let Some(git) = runner.find("git") else {
        return row(
            "git_identity",
            SetupState::Error,
            "git is not installed",
            "install git",
        );
    };
    let read = |key: &str| -> Result<String, String> {
        // `git config` exits 1 for a key that is not set.
        runner
            .run(&git, &["config", "--global", key], GIT_TIMEOUT)
            .map(|ran| ran.stdout.trim().to_string())
    };
    let (name, email) = match (read("user.name"), read("user.email")) {
        (Ok(name), Ok(email)) => (name, email),
        (Err(e), _) | (_, Err(e)) => {
            return row(
                "git_identity",
                SetupState::Error,
                format!("git config: {e}"),
                "git config --global user.name",
            );
        }
    };
    match (name.is_empty(), email.is_empty()) {
        (false, false) => row(
            "git_identity",
            SetupState::Done,
            format!("{name} <{email}>"),
            "",
        ),
        (true, true) => row(
            "git_identity",
            SetupState::Todo,
            "user.name and user.email are not set",
            "git config --global user.name \"<name>\" && git config --global user.email \"<email>\"",
        ),
        (true, false) => row(
            "git_identity",
            SetupState::Todo,
            "user.name is not set",
            "git config --global user.name \"<name>\"",
        ),
        (false, true) => row(
            "git_identity",
            SetupState::Todo,
            "user.email is not set",
            "git config --global user.email \"<email>\"",
        ),
    }
}

fn agent(facts: &Facts, env: &Env) -> SetupRow {
    let program = facts
        .agent_command
        .split_whitespace()
        .next()
        .unwrap_or(DEFAULT_AGENT);
    let name = okena_core::agents::command_name(program);
    if env.runner.find(program).is_none() {
        return row(
            "agent",
            SetupState::Error,
            format!("{name} is not installed"),
            &format!(
                "install {name}, or name another agent: okena settings set harness.agent_command <command>"
            ),
        );
    }
    if name != "claude" {
        return row(
            "agent",
            SetupState::Done,
            format!("{name} is installed; its login was not checked"),
            "",
        );
    }
    let claude_dir = facts
        .claude_dir
        .clone()
        .unwrap_or_else(|| env.home.join(".claude"));
    match okena_agent_usage::claude::login(&claude_dir, env.claude_keychain) {
        ClaudeLogin::SignedIn { plan: Some(plan) } => row(
            "agent",
            SetupState::Done,
            format!("claude is logged in ({plan} plan)"),
            "",
        ),
        ClaudeLogin::SignedIn { plan: None } | ClaudeLogin::Expired => {
            row("agent", SetupState::Done, "claude is logged in", "")
        }
        ClaudeLogin::Missing(_) => row(
            "agent",
            SetupState::Todo,
            "claude is not logged in",
            "run claude in a terminal on this machine and finish its login",
        ),
    }
}

fn projects(facts: &Facts) -> SetupRow {
    match facts.projects {
        0 => row(
            "projects",
            SetupState::Todo,
            "no projects",
            "okena project clone <url> --into <dir>, or okena project add <path>",
        ),
        1 => row("projects", SetupState::Done, "1 project", ""),
        n => row("projects", SetupState::Done, format!("{n} projects"), ""),
    }
}

fn tasks_signed_in(facts: &Facts) -> bool {
    facts.task_connections.iter().any(|c| c.signed_in)
}

fn tasks(facts: &Facts) -> SetupRow {
    let signed_in: Vec<&str> = facts
        .task_connections
        .iter()
        .filter(|c| c.signed_in)
        .map(|c| c.name.as_str())
        .collect();
    if !signed_in.is_empty() {
        return row(
            "tasks",
            SetupState::Done,
            format!("connected: {}", signed_in.join(", ")),
            "",
        );
    }
    match facts.task_connections.first() {
        Some(first) => row(
            "tasks",
            SetupState::Todo,
            format!("{} is not signed in", first.name),
            TASKS_HINT,
        ),
        None => row("tasks", SetupState::Optional, "no connection", TASKS_HINT),
    }
}

fn slack(facts: &Facts) -> SetupRow {
    match (facts.slack_token, facts.slack_target) {
        (true, true) => row(
            "slack",
            SetupState::Done,
            "bot token set, and a channel or DM to post to",
            "",
        ),
        (false, false) => row(
            "slack",
            SetupState::Optional,
            "not set up",
            "Settings → Automations: the bot token, and a channel or a DM user",
        ),
        (true, false) => row(
            "slack",
            SetupState::Todo,
            "bot token set, but no channel or DM user",
            "okena settings set automations.slack '{\"dm_user\":\"<email>\"}'",
        ),
        (false, true) => row(
            "slack",
            SetupState::Todo,
            "no bot token",
            "Settings → Automations, or the automations_set_secret action (slack_bot_token)",
        ),
    }
}

fn automations(facts: &Facts) -> SetupRow {
    let a = &facts.automations;
    if !a.enabled {
        return row(
            "automations",
            SetupState::Optional,
            "off",
            "okena settings set automations.enabled true",
        );
    }
    let on = |flag: bool| if flag { "on" } else { "off" };
    let jobs = match a.jobs {
        1 => "1 job".to_string(),
        n => format!("{n} jobs"),
    };
    let detail = format!(
        "{jobs}, intake {}, auto-approve {}, loops {}",
        on(a.intake),
        on(a.auto_approve),
        on(a.loops)
    );
    // The switch and the loops are on from the start, so they alone do not
    // say anyone set automations up.
    if a.jobs == 0 && !a.intake && !a.auto_approve {
        return row(
            "automations",
            SetupState::Optional,
            detail,
            "okena settings set automations.<key> <json>: jobs, intake, auto_approve",
        );
    }
    row("automations", SetupState::Done, detail, "")
}

/// The secret files row, when a project's setup names secret files.
fn secret_files(facts: &Facts) -> Option<SetupRow> {
    let secrets = facts.secret_files.as_ref()?;
    let projects = match secrets.projects {
        1 => "1 project names secret files".to_string(),
        n => format!("{n} projects name secret files"),
    };
    Some(match (secrets.token, &secrets.provider) {
        (true, Ok(provider)) => row(
            "secrets",
            SetupState::Done,
            format!("{projects}; token set, fetched with {provider}"),
            "",
        ),
        (false, _) => row(
            "secrets",
            SetupState::Todo,
            format!("{projects}, but no 1Password token is set"),
            &format!(
                "set the service-account token yourself: {}",
                crate::secret_files::SET_TOKEN_HINT
            ),
        ),
        (true, Err(_)) => row(
            "secrets",
            SetupState::Todo,
            format!("{projects}; token set, but nothing here can fetch them"),
            crate::secret_files::PROVIDER_HINT,
        ),
    })
}

/// The cmd-twr row, on a box that has a cmd-twr config.
fn cmd_twr(facts: &Facts, env: &Env) -> Option<SetupRow> {
    if !env.cmd_twr_dir.is_dir() {
        return None;
    }
    let files = std::fs::read_dir(env.cmd_twr_dir.join("projects"))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "toml") && path.is_file())
                .count()
        })
        .unwrap_or(0);
    let files = match files {
        1 => "1 project file".to_string(),
        n => format!("{n} project files"),
    };
    let found = format!("{files} in {}", env.cmd_twr_dir.display());
    match &facts.cmd_twr_import {
        // An import that left nothing failed or blocked settles the row,
        // whatever else the machine has or lacks.
        Some(marker) if marker.complete() => {
            let still_on = match marker.still_on {
                0 => String::new(),
                1 => "; 1 cmd-twr automation is still on beside okena's (okena import cmd-twr --disable-source)".to_string(),
                n => format!(
                    "; {n} cmd-twr automations are still on beside okena's (okena import cmd-twr --disable-source)"
                ),
            };
            return Some(row(
                "cmd_twr",
                SetupState::Done,
                format!("imported {}{still_on}", marker.imported_at),
                "",
            ));
        }
        Some(marker) if !marker.imported_at.is_empty() => {
            let left = match marker.unfinished {
                1 => "1 step".to_string(),
                n => format!("{n} steps"),
            };
            return Some(row(
                "cmd_twr",
                SetupState::Todo,
                format!(
                    "{found}; the import of {} left {left} failed or blocked",
                    marker.imported_at
                ),
                "okena import cmd-twr",
            ));
        }
        _ => {}
    }
    // With projects and a task tracker here already, the move has been made
    // some other way; the import is then an offer, not a step.
    let state = if facts.projects > 0 && tasks_signed_in(facts) {
        SetupState::Optional
    } else {
        SetupState::Todo
    };
    Some(row("cmd_twr", state, found, IMPORT_HINT))
}

/// Runs the real programs, found on `PATH` or where they are usually
/// installed.
struct SystemRunner {
    home: PathBuf,
}

impl Runner for SystemRunner {
    fn find(&self, program: &str) -> Option<PathBuf> {
        if program == "gh" {
            // Honours `settings.gh_path`, like every other gh call.
            return okena_git::repository::resolved_gh_path();
        }
        find_program(
            program,
            std::env::var_os("PATH").as_deref(),
            &install_dirs(&self.home),
        )
    }

    fn run(&self, program: &Path, args: &[&str], timeout: Duration) -> Result<Ran, String> {
        let mut command = okena_core::process::command(&program.to_string_lossy());
        command
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null());
        match okena_core::process::safe_output_with_timeout(&mut command, timeout) {
            Ok(output) => Ok(Ran {
                ok: output.status.success(),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            }),
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => Err(format!(
                "no answer within {}",
                super::format_duration(timeout)
            )),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Where an agent CLI lands when its installer does not touch the daemon's
/// `PATH`: a daemon started at boot has not read the person's shell profile.
fn install_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".local/bin"),
        home.join(".claude/local"),
        home.join("bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
    ]
}

/// `program` itself when it is a path to an executable, else the first
/// executable of that name in `path_var`, else in `fallback_dirs`.
fn find_program(
    program: &str,
    path_var: Option<&std::ffi::OsStr>,
    fallback_dirs: &[PathBuf],
) -> Option<PathBuf> {
    if program.contains(['/', '\\']) {
        let path = PathBuf::from(program);
        return is_executable(&path).then_some(path);
    }
    path_var
        .into_iter()
        .flat_map(std::env::split_paths)
        .chain(fallback_dirs.iter().cloned())
        .filter(|dir| !dir.as_os_str().is_empty())
        .flat_map(|dir| {
            let plain = dir.join(program);
            if cfg!(windows) {
                vec![dir.join(format!("{program}.exe")), plain]
            } else {
                vec![plain]
            }
        })
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A box with the named programs installed, answering from a table.
    #[derive(Default)]
    struct FakeRunner {
        installed: Vec<&'static str>,
        answers: HashMap<String, Result<Ran, String>>,
    }

    impl FakeRunner {
        fn with(installed: &[&'static str]) -> Self {
            Self {
                installed: installed.to_vec(),
                answers: HashMap::new(),
            }
        }

        fn answer(mut self, command: &str, ok: bool, stdout: &str) -> Self {
            self.answers.insert(
                command.to_string(),
                Ok(Ran {
                    ok,
                    stdout: stdout.to_string(),
                    stderr: String::new(),
                }),
            );
            self
        }

        fn fails(mut self, command: &str, error: &str) -> Self {
            self.answers
                .insert(command.to_string(), Err(error.to_string()));
            self
        }

        /// git with an identity set.
        fn identity(self) -> Self {
            self.answer("git config --global user.name", true, "Alice Example\n")
                .answer(
                    "git config --global user.email",
                    true,
                    "alice@example.com\n",
                )
        }
    }

    impl Runner for FakeRunner {
        fn find(&self, program: &str) -> Option<PathBuf> {
            self.installed
                .contains(&program)
                .then(|| PathBuf::from(program))
        }

        fn run(&self, program: &Path, args: &[&str], _: Duration) -> Result<Ran, String> {
            let command = format!("{} {}", program.display(), args.join(" "));
            self.answers.get(&command).cloned().unwrap_or(Ok(Ran {
                ok: false,
                ..Ran::default()
            }))
        }
    }

    struct Fixture {
        home: tempfile::TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                home: tempfile::tempdir().expect("tempdir"),
            }
        }

        fn env(&self, runner: FakeRunner) -> Env {
            Env {
                home: self.home.path().to_path_buf(),
                cmd_twr_dir: self.home.path().join(".config/cmd-twr"),
                claude_keychain: false,
                runner: Arc::new(runner),
            }
        }

        fn claude_credentials(&self) {
            let dir = self.home.path().join(".claude");
            std::fs::create_dir_all(&dir).expect("mkdir");
            let credentials = serde_json::json!({
                "claudeAiOauth": { "accessToken": "test-token", "subscriptionType": "max" }
            });
            std::fs::write(dir.join(".credentials.json"), credentials.to_string()).expect("write");
        }

        fn cmd_twr(&self, project_files: &[&str]) {
            let projects = self.home.path().join(".config/cmd-twr/projects");
            std::fs::create_dir_all(&projects).expect("mkdir");
            for name in project_files {
                std::fs::write(projects.join(name), "").expect("write");
            }
        }
    }

    const GH_STATUS: &str = "github.com\n  ✓ Logged in to github.com account alice (keyring)\n  - Active account: true\n";

    fn find<'a>(status: &'a SetupStatus, id: &str) -> &'a SetupRow {
        status
            .rows
            .iter()
            .find(|r| r.id == id)
            .unwrap_or_else(|| panic!("no row {id}"))
    }

    fn ids(status: &SetupStatus) -> Vec<&str> {
        status.rows.iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn an_empty_box_lists_every_row_in_order_and_is_not_finished() {
        let fixture = Fixture::new();
        let status = status(&Facts::default(), &fixture.env(FakeRunner::default()));
        assert_eq!(
            ids(&status),
            [
                "github",
                "git_identity",
                "agent",
                "projects",
                "tasks",
                "slack",
                "automations"
            ]
        );
        assert!(!status.finished());
        for r in &status.rows {
            assert!(!r.title.is_empty(), "{} has a title", r.id);
            assert!(!r.detail.is_empty(), "{} has a detail", r.id);
            assert_eq!(
                r.hint.is_empty(),
                r.state == SetupState::Done,
                "{}: a hint unless done",
                r.id
            );
        }
    }

    #[test]
    fn gh_missing_is_an_error() {
        let fixture = Fixture::new();
        let status = status(&Facts::default(), &fixture.env(FakeRunner::with(&["git"])));
        let github = find(&status, "github");
        assert_eq!(github.state, SetupState::Error);
        assert_eq!(github.detail, "gh is not installed");
    }

    #[test]
    fn gh_logged_in_names_the_login() {
        let fixture = Fixture::new();
        let runner = FakeRunner::with(&["gh"]).answer("gh auth status", true, GH_STATUS);
        let status = status(&Facts::default(), &fixture.env(runner));
        let github = find(&status, "github");
        assert_eq!(github.state, SetupState::Done);
        assert_eq!(github.detail, "logged in as alice");
        assert_eq!(github.hint, "");
    }

    #[test]
    fn gh_logged_out_is_a_todo_and_a_timeout_an_error() {
        let fixture = Fixture::new();
        let runner = FakeRunner::with(&["gh"]).answer(
            "gh auth status",
            false,
            "You are not logged into any GitHub hosts. To log in, run: gh auth login\n",
        );
        let found = status(&Facts::default(), &fixture.env(runner));
        let github = find(&found, "github");
        assert_eq!(github.state, SetupState::Todo);
        assert!(github.hint.contains("gh auth login"));

        let runner = FakeRunner::with(&["gh"]).fails("gh auth status", "no answer within 6 s");
        let found = status(&Facts::default(), &fixture.env(runner));
        let github = find(&found, "github");
        assert_eq!(github.state, SetupState::Error);
        assert!(github.detail.contains("no answer"));
    }

    #[test]
    fn gh_login_reads_both_output_shapes() {
        assert_eq!(gh_login(GH_STATUS).as_deref(), Some("alice"));
        assert_eq!(
            gh_login("✓ Logged in to github.com as alice (oauth_token)").as_deref(),
            Some("alice")
        );
        assert_eq!(gh_login("github.com\n  X Failed to log in"), None);
    }

    #[test]
    fn git_identity_needs_both_name_and_email() {
        let fixture = Fixture::new();
        let found = status(
            &Facts::default(),
            &fixture.env(FakeRunner::with(&["git"]).identity()),
        );
        let identity = find(&found, "git_identity");
        assert_eq!(identity.state, SetupState::Done);
        assert_eq!(identity.detail, "Alice Example <alice@example.com>");

        let runner = FakeRunner::with(&["git"]).answer(
            "git config --global user.name",
            true,
            "Alice Example\n",
        );
        let found = status(&Facts::default(), &fixture.env(runner));
        let identity = find(&found, "git_identity");
        assert_eq!(identity.state, SetupState::Todo);
        assert_eq!(identity.detail, "user.email is not set");
        assert!(identity.hint.contains("user.email"));
        assert!(!identity.hint.contains("user.name"));

        let found = status(&Facts::default(), &fixture.env(FakeRunner::default()));
        assert_eq!(find(&found, "git_identity").state, SetupState::Error);
    }

    #[test]
    fn claude_without_credentials_is_a_todo() {
        let fixture = Fixture::new();
        let found = status(
            &Facts::default(),
            &fixture.env(FakeRunner::with(&["claude"])),
        );
        let agent = find(&found, "agent");
        assert_eq!(agent.state, SetupState::Todo);
        assert_eq!(agent.detail, "claude is not logged in");
    }

    #[test]
    fn claude_with_credentials_is_done_and_shows_no_token() {
        let fixture = Fixture::new();
        fixture.claude_credentials();
        let found = status(
            &Facts::default(),
            &fixture.env(FakeRunner::with(&["claude"])),
        );
        let agent = find(&found, "agent");
        assert_eq!(agent.state, SetupState::Done);
        assert_eq!(agent.detail, "claude is logged in (max plan)");
        let json = serde_json::to_string(&found).expect("serialize");
        assert!(!json.contains("test-token"));
    }

    #[test]
    fn claude_credentials_are_read_from_the_configured_directory() {
        let fixture = Fixture::new();
        fixture.claude_credentials();
        let facts = Facts {
            claude_dir: Some(fixture.home.path().join("elsewhere")),
            ..Facts::default()
        };
        let found = status(&facts, &fixture.env(FakeRunner::with(&["claude"])));
        assert_eq!(find(&found, "agent").state, SetupState::Todo);
    }

    #[test]
    fn a_missing_agent_is_an_error_and_another_agent_is_not_checked_for_login() {
        let fixture = Fixture::new();
        let found = status(&Facts::default(), &fixture.env(FakeRunner::default()));
        let agent = find(&found, "agent");
        assert_eq!(agent.state, SetupState::Error);
        assert_eq!(agent.detail, "claude is not installed");

        let facts = Facts {
            agent_command: "codex --full-auto".into(),
            ..Facts::default()
        };
        let found = status(&facts, &fixture.env(FakeRunner::with(&["codex"])));
        let agent = find(&found, "agent");
        assert_eq!(agent.state, SetupState::Done);
        assert!(agent.detail.contains("login was not checked"));
    }

    #[test]
    fn projects_are_counted() {
        let fixture = Fixture::new();
        let found = status(&Facts::default(), &fixture.env(FakeRunner::default()));
        let projects = find(&found, "projects");
        assert_eq!(projects.state, SetupState::Todo);
        assert_eq!(projects.detail, "no projects");

        let facts = Facts {
            projects: 2,
            ..Facts::default()
        };
        let found = status(&facts, &fixture.env(FakeRunner::default()));
        let projects = find(&found, "projects");
        assert_eq!(projects.state, SetupState::Done);
        assert_eq!(projects.detail, "2 projects");
    }

    #[test]
    fn the_home_directory_a_profile_starts_with_is_not_a_project() {
        let home = Path::new("/home/alice");
        assert!(!counts_as_project("/home/alice", Some(home)));
        assert!(!counts_as_project("/home/alice/", Some(home)));
        assert!(counts_as_project("/home/alice/repos/web", Some(home)));
        assert!(counts_as_project("/home/alice", None));
    }

    fn connection(name: &str, signed_in: bool) -> TaskConnection {
        TaskConnection {
            name: name.into(),
            signed_in,
        }
    }

    #[test]
    fn tasks_are_optional_until_a_connection_exists() {
        let state = |connections: Vec<TaskConnection>| {
            tasks(&Facts {
                task_connections: connections,
                ..Facts::default()
            })
        };
        let none = state(vec![]);
        assert_eq!(none.state, SetupState::Optional);
        assert_eq!(none.detail, "no connection");
        assert_eq!(
            state(vec![connection("Linear", false)]).state,
            SetupState::Todo
        );
        let done = state(vec![connection("Old", false), connection("Linear", true)]);
        assert_eq!(done.state, SetupState::Done);
        assert_eq!(done.detail, "connected: Linear");
    }

    #[test]
    fn slack_is_optional_when_untouched_and_a_todo_when_half_set() {
        let state = |token, target| {
            slack(&Facts {
                slack_token: token,
                slack_target: target,
                ..Facts::default()
            })
            .state
        };
        assert_eq!(state(false, false), SetupState::Optional);
        assert_eq!(state(true, false), SetupState::Todo);
        assert_eq!(state(false, true), SetupState::Todo);
        assert_eq!(state(true, true), SetupState::Done);
    }

    #[test]
    fn automations_report_what_is_on() {
        assert_eq!(automations(&Facts::default()).state, SetupState::Optional);
        // What a new profile has: the switch and the loops on, nothing set.
        let untouched = automations(&Facts {
            automations: Automations {
                enabled: true,
                loops: true,
                ..Automations::default()
            },
            ..Facts::default()
        });
        assert_eq!(untouched.state, SetupState::Optional);
        assert_eq!(
            untouched.detail,
            "0 jobs, intake off, auto-approve off, loops on"
        );
        assert!(!untouched.hint.is_empty());
        let on = automations(&Facts {
            automations: Automations {
                enabled: true,
                jobs: 1,
                intake: true,
                auto_approve: false,
                loops: true,
            },
            ..Facts::default()
        });
        assert_eq!(on.state, SetupState::Done);
        assert_eq!(on.detail, "1 job, intake on, auto-approve off, loops on");
    }

    #[test]
    fn the_secrets_row_exists_only_when_a_project_names_secret_files() {
        let fx = Fixture::new();
        let none = status(&Facts::default(), &fx.env(FakeRunner::default()));
        assert!(!ids(&none).contains(&"secrets"));

        let facts = |token: bool, provider: Result<&str, &str>| Facts {
            secret_files: Some(SecretFiles {
                projects: 2,
                token,
                provider: provider.map(str::to_string).map_err(str::to_string),
            }),
            ..Facts::default()
        };

        let done = secret_files(&facts(true, Ok("the op CLI (/usr/bin/op)"))).expect("row");
        assert_eq!(done.state, SetupState::Done);
        assert_eq!(done.title, "Secret files");
        assert!(done.detail.contains("2 projects name secret files"));
        assert!(done.detail.contains("the op CLI"));
        assert_eq!(done.hint, "");

        let no_token = secret_files(&facts(false, Ok("the op CLI (/usr/bin/op)"))).expect("row");
        assert_eq!(no_token.state, SetupState::Todo);
        assert!(no_token.detail.contains("no 1Password token"));
        assert!(no_token.hint.contains("automations_set_secret"));
        assert!(no_token.hint.contains("onepassword_token"));

        let no_provider = secret_files(&facts(true, Err("nothing"))).expect("row");
        assert_eq!(no_provider.state, SetupState::Todo);
        assert!(no_provider.hint.contains("pip install onepassword-sdk"));
        assert!(no_provider.hint.contains("secrets.python"));

        // The row sits after automations and keeps the box unfinished.
        let status = status(
            &facts(false, Err("nothing")),
            &fx.env(FakeRunner::default()),
        );
        let order = ids(&status);
        let at = order.iter().position(|id| *id == "secrets").expect("row");
        assert_eq!(order[at - 1], "automations");
    }

    #[test]
    fn secret_files_are_counted_from_the_project_and_the_repository() {
        use okena_core::worktree_setup::{SecretFile, WorktreeSetup};
        let dir = tempfile::tempdir().expect("tempdir");
        let from_repo = dir.path().join("from-repo");
        let from_project = dir.path().join("from-project");
        let plain = dir.path().join("plain");
        for path in [&from_repo, &from_project, &plain] {
            std::fs::create_dir_all(path).expect("mkdir");
        }
        std::fs::write(
            from_repo.join("okena.yaml"),
            "worktree_setup:\n  secret_files:\n    - {vault: team, item: api, field: env, dest: .env}\n",
        )
        .expect("okena.yaml");
        let own = WorktreeSetup {
            secret_files: vec![SecretFile {
                vault: "team".into(),
                item: "web".into(),
                field: String::new(),
                dest: ".env.local".into(),
            }],
            ..Default::default()
        };
        let settings = AppSettings::default();

        let none = SecretFiles::read(&settings, &[(plain.clone(), WorktreeSetup::default())]);
        assert!(none.is_none());

        let found = SecretFiles::read(
            &settings,
            &[
                (from_repo, WorktreeSetup::default()),
                (from_project, own),
                (plain, WorktreeSetup::default()),
            ],
        )
        .expect("secret files are named");
        assert_eq!(found.projects, 2);
    }

    #[test]
    fn cmd_twr_row_only_exists_with_a_config_directory() {
        let fixture = Fixture::new();
        let found = status(&Facts::default(), &fixture.env(FakeRunner::default()));
        assert!(!ids(&found).contains(&"cmd_twr"));

        fixture.cmd_twr(&["web.toml", "api.toml", "notes.txt"]);
        let found = status(&Facts::default(), &fixture.env(FakeRunner::default()));
        assert_eq!(ids(&found).last(), Some(&"cmd_twr"));
        let import = find(&found, "cmd_twr");
        assert_eq!(import.state, SetupState::Todo);
        assert!(import.detail.starts_with("2 project files in "));
        assert_eq!(import.hint, "okena import cmd-twr --dry-run");
    }

    #[test]
    fn cmd_twr_is_optional_once_okena_has_projects_and_tasks() {
        let fixture = Fixture::new();
        fixture.cmd_twr(&["web.toml"]);
        let env = fixture.env(FakeRunner::default());
        let moved = Facts {
            projects: 1,
            task_connections: vec![connection("Linear", true)],
            ..Facts::default()
        };
        assert_eq!(
            cmd_twr(&moved, &env).map(|r| r.state),
            Some(SetupState::Optional)
        );
        let half = Facts {
            projects: 1,
            ..Facts::default()
        };
        assert_eq!(
            cmd_twr(&half, &env).map(|r| r.state),
            Some(SetupState::Todo)
        );
    }

    #[test]
    fn cmd_twr_is_done_once_an_import_completed() {
        use crate::machines::import_cmd_twr::Marker;
        let fixture = Fixture::new();
        fixture.cmd_twr(&["web.toml"]);
        let env = fixture.env(FakeRunner::default());
        // No project, no task tracker: only the marker settles the row.
        let with = |marker: Marker| {
            cmd_twr(
                &Facts {
                    cmd_twr_import: Some(marker),
                    ..Facts::default()
                },
                &env,
            )
            .expect("row")
        };
        let done = with(Marker {
            imported_at: "20261209-141500".into(),
            ..Marker::default()
        });
        assert_eq!(done.state, SetupState::Done);
        assert_eq!(done.detail, "imported 20261209-141500");
        assert_eq!(done.hint, "");

        let beside = with(Marker {
            imported_at: "20261209-141500".into(),
            still_on: 3,
            ..Marker::default()
        });
        assert_eq!(beside.state, SetupState::Done);
        assert!(beside.detail.contains("3 cmd-twr automations are still on"));
        assert!(beside.detail.contains("--disable-source"));

        let unfinished = with(Marker {
            imported_at: "20261209-141500".into(),
            unfinished: 2,
            ..Marker::default()
        });
        assert_eq!(unfinished.state, SetupState::Todo);
        assert!(unfinished.detail.contains("left 2 steps failed or blocked"));
        assert_eq!(unfinished.hint, "okena import cmd-twr");
    }

    #[test]
    fn a_box_with_everything_is_finished() {
        let fixture = Fixture::new();
        fixture.claude_credentials();
        let runner = FakeRunner::with(&["gh", "git", "claude"])
            .answer("gh auth status", true, GH_STATUS)
            .identity();
        let facts = Facts {
            projects: 1,
            ..Facts::default()
        };
        let found = status(&facts, &fixture.env(runner));
        assert!(found.finished(), "{found:?}");
    }

    #[cfg(unix)]
    #[test]
    fn programs_are_found_on_path_then_in_install_dirs() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().expect("tempdir");
        let on_path = root.path().join("bin");
        let fallback = root.path().join("local");
        std::fs::create_dir_all(&on_path).expect("mkdir");
        std::fs::create_dir_all(&fallback).expect("mkdir");
        let executable = |path: &Path, mode: u32| {
            std::fs::write(path, "").expect("write");
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
        };
        executable(&fallback.join("claude"), 0o755);
        executable(&on_path.join("notes"), 0o644);
        let path_var = std::env::join_paths([&on_path]).expect("join");
        let dirs = [fallback.clone()];

        assert_eq!(
            find_program("claude", Some(&path_var), &dirs),
            Some(fallback.join("claude"))
        );
        // A file that is not executable is not a program.
        assert_eq!(find_program("notes", Some(&path_var), &dirs), None);
        executable(&on_path.join("claude"), 0o755);
        assert_eq!(
            find_program("claude", Some(&path_var), &dirs),
            Some(on_path.join("claude"))
        );
        // A path is taken as given, never looked up.
        let absolute = fallback.join("claude");
        assert_eq!(
            find_program(&absolute.to_string_lossy(), None, &[]),
            Some(absolute)
        );
        assert_eq!(
            find_program("/nowhere/claude", Some(&path_var), &dirs),
            None
        );
    }
}
