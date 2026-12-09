//! Tests of the cmd-twr import over an invented installation: a config
//! directory, a checkout and a worktree in a temporary folder, okena as a
//! fake that keeps what it is told, and cmd-twr's API as a fake or a local
//! HTTP server. Every name, key and id here is made up.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::*;

const LINEAR_KEY: &str = "lin_api_FAKE0000000000000000";
const SLACK_TOKEN: &str = "xoxb-FAKE-0000-slack";
const OP_TOKEN: &str = "ops_FAKE0000000000onepassword";
const CONVERSATION: &str = "0b6c2f0e-5a57-4c0e-9d59-6f1f3a1f2a11";

// ── The fixture ──────────────────────────────────────────────────────────

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    roots: Roots,
    repo: PathBuf,
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical");
        let config = root.join("config");
        let repo = root.join("repos").join("app");
        let worktree = root.join("worktrees").join("app").join("feat-login");
        std::fs::create_dir_all(repo.join(".git")).expect("repo");
        write(&worktree.join(".git"), "gitdir: elsewhere\n");
        write(
            &worktree.join(".twr.json"),
            &serde_json::json!({
                "issue_identifier": "ACME-7",
                "issue_id": "issue-uuid-7",
                "issue_url": "https://example.com/acme/issue/ACME-7",
                "claude_session_id": CONVERSATION,
                "loop": {"goal": "merged", "phase": "ci_and_reviews"},
            })
            .to_string(),
        );
        // Not a worktree: no `.git`.
        std::fs::create_dir_all(root.join("worktrees").join("app").join(".cache")).expect("cache");

        write(
            &config.join("config.toml"),
            &format!(
                "active_project = \"app\"\n\
                 onepassword_token = \"{OP_TOKEN}\"\n\
                 auto_approve_prs_authors = [\"alice\", \"bob\"]\n\
                 fable_limit_fallback = false\n\
                 some_future_key = 3\n\
                 [server]\nport = 8099\n\
                 [port_pool]\nranges = []\n"
            ),
        );
        write(
            &config.join("projects").join("app.toml"),
            &format!(
                "# the person's own comment\n\
                 [project]\n\
                 name = \"app\"\n\
                 main_repo = \"{}\"\n\
                 reviewers = [\"carol\"]\n\
                 auto_pull_enabled = true\n\
                 auto_pull_minutes = 15\n\
                 default_cli = \"claude\"\n\
                 bootstrap = \"scripts/setup.sh\"\n\
                 unknown_key = \"tolerated\"\n\
                 [[project.secret_files]]\n\
                 vault = \"Dev\"\n\
                 item = \"app env\"\n\
                 dest = \".env\"\n\
                 [[project.environments]]\n\
                 name = \"dev\"\n\
                 [worktree]\n\
                 base_dir = \"{}\"\n\
                 copy_files = [\".env.local\"]\n\
                 symlink = [\"node_modules\"]\n\
                 hardlink = [\"vendor\"]\n\
                 [services.web]\n\
                 command = [\"npm\", \"run\", \"dev\"]\n\
                 auto_port = true\n\
                 port_env = \"WEB_PORT\"\n\
                 [services.api]\n\
                 command = [\"make\", \"api\"]\n\
                 auto_port = true\n\
                 [services.worker]\n\
                 command = [\"make\", \"worker\"]\n\
                 auto_port = true\n\
                 [linear]\n\
                 api_key = \"{LINEAR_KEY}\"\n\
                 default_team = \"ACME\"\n\
                 [slack]\n\
                 bot_token = \"{SLACK_TOKEN}\"\n\
                 dm_user_id = \"U0FAKE\"\n\
                 [linear_intake]\n\
                 enabled = true\n\
                 label_prefix = \"twr\"\n\
                 teams = [\"ACME\"]\n\
                 interval_seconds = 120\n\
                 [loops]\n\
                 enabled = true\n\
                 [loops.merge]\n\
                 method = \"rebase\"\n\
                 review_reminder_minutes = 30\n\
                 [plain_triage]\n\
                 enabled = true\n",
                repo.display(),
                root.join("worktrees").display(),
            ),
        );
        write(
            &config.join("crons.json"),
            &serde_json::json!([
                {"id": "c1", "name": "Morning brief", "project": "app", "schedule": "0 8 * * 1-5",
                 "enabled": true, "kind": "prompt", "prompt": "Summarise {yesterday} for {github_login}", "effort": "high"},
                {"id": "c2", "name": "After deploy", "project": "app", "enabled": true,
                 "kind": "skill", "skill_name": "smoke", "trigger": "github_workflow",
                 "github_repo": "acme/app", "github_watches": [{"workflow": "deploy.yml", "branch": "main"}]},
                {"id": "c3", "name": "Nothing", "enabled": true, "kind": "command"},
            ])
            .to_string(),
        );
        write(
            &config.join("tower.json"),
            r#"{"mode": "nudge", "scope": "all", "home_project": "app"}"#,
        );
        let roots = Roots {
            config_dir: config,
            worktrees_dir: None,
            home: root.join("home"),
            api_url: None,
        };
        Self {
            _dir: dir,
            root,
            roots,
            repo,
        }
    }

    fn broken_project(&self) {
        write(
            &self.roots.config_dir.join("projects").join("broken.toml"),
            "[project]\nname = \"broken\"\nmain_repo = \n",
        );
    }

    /// Every file under the fixture with its contents.
    fn snapshot(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    out.insert(path.clone(), Vec::new());
                    walk(&path, out);
                } else {
                    out.insert(path.clone(), std::fs::read(&path).unwrap_or_default());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.root, &mut out);
        out
    }

    fn read(&self) -> Source {
        read(&self.roots)
    }
}

// ── Okena, faked ─────────────────────────────────────────────────────────

#[derive(Default)]
struct Fake {
    projects: RefCell<Vec<OkenaProject>>,
    secrets: RefCell<BTreeMap<String, String>>,
    linear: RefCell<Option<String>>,
    marker: RefCell<Option<Marker>>,
    /// Automations already applied, by key (`jobs.<name>` for a job).
    applied: RefCell<BTreeMap<String, Value>>,
    /// Every setup file handed over, as JSON.
    files: RefCell<Vec<Value>>,
    /// Keys whose setup step fails.
    failing: Vec<String>,
    /// Mutations, in order.
    writes: RefCell<Vec<String>>,
}

impl Fake {
    fn add(&self, name: &str, path: &str, worktree: bool) -> String {
        let id = format!("p{}", self.projects.borrow().len() + 1);
        self.projects.borrow_mut().push(OkenaProject {
            id: id.clone(),
            name: name.to_string(),
            path: path.to_string(),
            worktree,
            ..OkenaProject::default()
        });
        id
    }

    fn writes(&self) -> usize {
        self.writes.borrow().len()
    }
}

/// `have` already says everything `want` does.
fn holds(have: &Value, want: &Value) -> bool {
    match (have, want) {
        (Value::Object(have), Value::Object(want)) => want
            .iter()
            .all(|(key, want)| have.get(key).is_some_and(|have| holds(have, want))),
        _ => have == want,
    }
}

fn merge_into(at: &mut Value, value: &Value) {
    match (at, value) {
        (Value::Object(at), Value::Object(value)) => {
            for (key, value) in value {
                merge_into(at.entry(key.clone()).or_insert(Value::Null), value);
            }
        }
        (at, value) => *at = value.clone(),
    }
}

impl Okena for Fake {
    fn setup(&self, file: &SetupFile, dry_run: bool) -> Result<SetupPlan, String> {
        self.files
            .borrow_mut()
            .push(serde_json::to_value(file).expect("file json"));
        let mut steps = Vec::new();
        let repos_dir = file.repos_dir.clone().unwrap_or_default();
        for repository in &file.repositories {
            let name = repository.name.clone().unwrap_or_default();
            let path = Path::new(&repos_dir)
                .join(repository.dir.clone().unwrap_or_default())
                .to_string_lossy()
                .into_owned();
            let id = format!("repositories.{name}");
            let there = self.projects.borrow().iter().any(|p| p.path == path);
            steps.push(if there {
                SetupStep::new(id, "repository", "", "", StepState::Done)
            } else if dry_run {
                SetupStep::new(id, "repository", "", "add", StepState::Todo)
            } else {
                self.writes.borrow_mut().push(format!("add {path}"));
                self.add(&name, &path, false);
                SetupStep::new(id, "repository", "", "added", StepState::Done)
            });
        }
        if file.tasks.provider.is_some() {
            steps.push(SetupStep::new(
                "tasks.provider",
                "tasks",
                "",
                "",
                StepState::Done,
            ));
        }
        let mut entries: Vec<(String, Value)> = file
            .automations
            .iter()
            .filter(|(key, _)| *key != "jobs")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        for job in file
            .automations
            .get("jobs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let name = job["name"].as_str().unwrap_or("").to_string();
            entries.push((format!("jobs.{name}"), job.clone()));
        }
        for (key, value) in entries {
            let id = format!("automations.{key}");
            let state = if self.failing.contains(&key) {
                StepState::Failed
            } else if self
                .applied
                .borrow()
                .get(&key)
                .is_some_and(|have| holds(have, &value))
            {
                StepState::Done
            } else if dry_run {
                StepState::Todo
            } else {
                // Merged into what is there, as `setup_apply` merges.
                self.writes.borrow_mut().push(format!("set {key}"));
                let mut applied = self.applied.borrow_mut();
                let at = applied.entry(key).or_insert(Value::Null);
                merge_into(at, &value);
                StepState::Done
            };
            steps.push(SetupStep::new(id, "automations", "", "", state));
        }
        Ok(SetupPlan { steps })
    }

    fn projects(&self) -> Vec<OkenaProject> {
        self.projects.borrow().clone()
    }

    fn origin(&self, path: &Path) -> Option<String> {
        path.ends_with("app")
            .then(|| "https://example.com/acme/app.git".to_string())
    }

    fn add_project(&self, name: &str, path: &str, nest: bool) -> Result<Option<String>, String> {
        self.writes.borrow_mut().push(format!("add {path}"));
        self.add(name, path, nest);
        Ok(None)
    }

    fn set_worktree_setup(&self, project_id: &str, setup: &WorktreeSetup) -> Result<(), String> {
        self.writes
            .borrow_mut()
            .push(format!("worktree_setup {project_id}"));
        if let Some(p) = self
            .projects
            .borrow_mut()
            .iter_mut()
            .find(|p| p.id == project_id)
        {
            p.worktree_setup = setup.clone();
        }
        Ok(())
    }

    fn has_conversation(&self, _root: &Path, id: &str) -> bool {
        id == CONVERSATION
    }

    fn adopt(&self, adoption: &Adoption) -> Result<(), String> {
        self.writes
            .borrow_mut()
            .push(format!("adopt {}", adoption.conversation));
        let id = self.add(&adoption.name, &adoption.root, false);
        if let Some(p) = self.projects.borrow_mut().iter_mut().find(|p| p.id == id) {
            p.conversation = Some(adoption.conversation.clone());
        }
        Ok(())
    }

    fn linear_signed_in(&self) -> bool {
        self.linear.borrow().is_some()
    }

    fn connect_linear(&self, key: &Secret) -> Result<(), String> {
        self.writes.borrow_mut().push("linear".into());
        *self.linear.borrow_mut() = Some(key.expose().to_string());
        Ok(())
    }

    fn secret_is_set(&self, name: &str) -> bool {
        self.secrets.borrow().contains_key(name)
    }

    fn set_secret(&self, name: &str, value: &Secret) -> Result<(), String> {
        self.writes.borrow_mut().push(format!("secret {name}"));
        self.secrets
            .borrow_mut()
            .insert(name.to_string(), value.expose().to_string());
        Ok(())
    }

    fn marker(&self) -> Option<Marker> {
        self.marker.borrow().clone()
    }

    fn write_marker(&self, marker: &Marker) -> Result<(), String> {
        self.writes.borrow_mut().push("marker".into());
        *self.marker.borrow_mut() = Some(marker.clone());
        Ok(())
    }
}

/// cmd-twr's API, faked. With `config`, it writes the change to cmd-twr's
/// files, as cmd-twr would.
#[derive(Default)]
struct FakeApi {
    up: bool,
    config: Option<PathBuf>,
    calls: RefCell<Vec<ApiCall>>,
}

impl SourceApi for FakeApi {
    fn alive(&self) -> bool {
        self.up
    }

    fn send(&self, call: &ApiCall) -> Result<(), String> {
        self.calls.borrow_mut().push(call.clone());
        let Some(dir) = &self.config else {
            return Ok(());
        };
        let app = dir.join("projects").join("app.toml");
        let change = match (call.path.as_str(), &call.body) {
            ("/api/settings/config", body) if body.get("auto_approve_prs_enabled").is_some() => {
                FileChange::TomlOff {
                    file: dir.join("config.toml"),
                    table: vec![],
                    key: "auto_approve_prs_enabled",
                }
            }
            ("/api/settings/config", _) => FileChange::TomlOff {
                file: app,
                table: vec!["project"],
                key: "auto_pull_enabled",
            },
            ("/api/linear-intake/schedule", _) => FileChange::TomlOff {
                file: app,
                table: vec!["linear_intake"],
                key: "enabled",
            },
            ("/api/tower/mode", _) => FileChange::TowerMode {
                file: dir.join("tower.json"),
                mode: "observe",
            },
            (path, _) => FileChange::CronOff {
                file: dir.join("crons.json"),
                id: path.rsplit('/').next().unwrap_or("").to_string(),
            },
        };
        apply_change(&change)
    }
}

fn options(dry_run: bool, disable_source: bool) -> Options {
    Options {
        dry_run,
        disable_source,
        stamp: "20261209-141500".into(),
    }
}

fn run(fixture: &Fixture, okena: &Fake, api: &dyn SourceApi, options: &Options) -> SetupPlan {
    import(&fixture.roots, &fixture.read(), okena, api, options)
}

fn step<'a>(plan: &'a SetupPlan, id: &str) -> &'a SetupStep {
    plan.steps
        .iter()
        .find(|s| s.id == id)
        .unwrap_or_else(|| panic!("no step {id} in {:#?}", plan.steps))
}

fn automation(okena: &Fake, key: &str) -> Value {
    okena
        .files
        .borrow()
        .iter()
        .find_map(|file| file["automations"].get(key).cloned())
        .unwrap_or_else(|| panic!("no automations.{key}"))
}

// ── Reading ──────────────────────────────────────────────────────────────

#[test]
fn reads_the_installation_and_tolerates_what_it_does_not_know() {
    let fixture = Fixture::new();
    let source = fixture.read();
    assert!(source.problems.is_empty(), "{:?}", source.problems);
    assert_eq!(source.active_project(), "app");
    assert_eq!(source.global.port, Some(8099));
    let app = &source.projects[0];
    assert_eq!(app.main_repo, fixture.repo.to_string_lossy());
    assert_eq!(app.setup.copy, [".env.local"]);
    assert_eq!(app.setup.symlink, ["node_modules"]);
    assert_eq!(app.setup.hardlink, ["vendor"]);
    // A mapping without a field reads 1Password's note text.
    assert_eq!(app.setup.secret_files[0].field, "notesPlain");
    let ports: Vec<(&str, &str)> = app
        .setup
        .ports
        .iter()
        .map(|p| (p.name.as_str(), p.env.as_str()))
        .collect();
    assert_eq!(ports, [("api", "PORT"), ("web", "WEB_PORT")]);
    // Only the checkout is a worktree, not the shared cache beside it.
    assert_eq!(app.worktrees.len(), 1);
    assert_eq!(app.worktrees[0].conversation.as_deref(), Some(CONVERSATION));
    assert_eq!(app.worktrees[0].issue_identifier, "ACME-7");
    assert_eq!(source.crons.len(), 3);
    assert_eq!(
        source.tower.as_ref().map(|t| t.mode.as_str()),
        Some("nudge")
    );
    // Debug never prints a credential.
    let debug = format!("{source:?}");
    for secret in [LINEAR_KEY, SLACK_TOKEN, OP_TOKEN] {
        assert!(!debug.contains(secret));
    }
}

#[test]
fn a_missing_installation_reads_as_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = read(&Roots {
        config_dir: dir.path().join("nowhere"),
        worktrees_dir: None,
        home: dir.path().to_path_buf(),
        api_url: None,
    });
    assert!(source.projects.is_empty() && source.problems.is_empty());
}

// ── The plan ─────────────────────────────────────────────────────────────

#[test]
fn the_plan_maps_every_part() {
    let fixture = Fixture::new();
    let okena = Fake::default();
    let plan = run(&fixture, &okena, &FakeApi::default(), &options(true, false));

    // The checkout, added where it is, with its worktree setup.
    let files = okena.files.borrow().clone();
    let repository = files
        .iter()
        .flat_map(|f| f["repositories"].as_array().cloned().unwrap_or_default())
        .find(|r| r["name"] == "app")
        .expect("repository app");
    assert_eq!(repository["url"], "https://example.com/acme/app.git");
    assert_eq!(repository["dir"], "app");
    let setup = &repository["worktree_setup"];
    assert_eq!(setup["copy"], serde_json::json!([".env.local"]));
    assert_eq!(setup["symlink"], serde_json::json!(["node_modules"]));
    assert_eq!(setup["hardlink"], serde_json::json!(["vendor"]));
    assert_eq!(setup["ports"][1]["env"], "WEB_PORT");
    assert_eq!(setup["secret_files"][0]["dest"], ".env");
    assert!(
        files
            .iter()
            .any(|f| f["repos_dir"] == fixture.repo.parent().unwrap().to_string_lossy().as_ref())
    );
    assert_eq!(step(&plan, "repositories.app").state, StepState::Todo);

    // The worktree, and its conversation to take over.
    let worktree = step(&plan, "worktrees.app/feat-login");
    assert_eq!(worktree.state, StepState::Todo);
    assert!(worktree.detail.contains("under project app"));
    let session = step(&plan, "sessions.app/feat-login");
    assert_eq!(session.state, StepState::Todo);
    assert!(session.detail.contains("linked to ACME-7"));
    assert!(
        session
            .detail
            .contains(&format!("claude --resume {CONVERSATION}"))
    );
    assert!(session.detail.contains("loop"));

    // Credentials: said where from, never what.
    assert_eq!(step(&plan, "credentials.linear").state, StepState::Todo);
    assert_eq!(
        step(&plan, "credentials.slack_bot_token").state,
        StepState::Todo
    );
    assert_eq!(
        step(&plan, "credentials.onepassword_token").state,
        StepState::Todo
    );
    assert_eq!(files.last().expect("file")["tasks"]["provider"], "linear");

    // Automations.
    let intake = automation(&okena, "intake");
    assert_eq!(intake["label_prefix"], "twr");
    assert_eq!(intake["teams"], serde_json::json!(["ACME"]));
    assert_eq!(intake["projects"]["ACME"], "app");
    assert_eq!(intake["interval_seconds"], 120);
    let approve = automation(&okena, "auto_approve");
    assert_eq!(approve["authors"], serde_json::json!(["alice", "bob"]));
    assert_eq!(approve["enabled"], true);
    let loops = automation(&okena, "loops");
    assert_eq!(loops["enabled"], true);
    assert_eq!(loops["merge"]["method"], "rebase");
    assert_eq!(loops["merge"]["remind_minutes"], 30);
    assert_eq!(loops["merge"]["reviewers"], serde_json::json!(["carol"]));
    let pull = automation(&okena, "main_pull");
    assert_eq!(pull["interval_minutes"], 15);
    assert_eq!(pull["projects"], serde_json::json!(["app"]));
    assert_eq!(automation(&okena, "orchestrator")["mode"], "nudge");
    assert_eq!(automation(&okena, "fable_fallback"), false);
    assert_eq!(automation(&okena, "slack")["dm_user"], "U0FAKE");
    let jobs = automation(&okena, "jobs");
    let brief = &jobs[0];
    assert_eq!(brief["name"], "Morning brief");
    assert_eq!(brief["trigger"]["cron"], "0 8 * * 1-5");
    // A prompt's braces are escaped, not read as a setup file's placeholder.
    assert_eq!(
        brief["run"]["prompt"],
        "Summarise {yesterday} for {{github_login}}"
    );
    let deploy = &jobs[1];
    assert_eq!(deploy["trigger"]["kind"], "github_runs");
    assert_eq!(deploy["trigger"]["repo"], "acme/app");
    assert_eq!(deploy["run"]["name"], "smoke");
    assert_eq!(step(&plan, "skipped.crons.c3").state, StepState::Skipped);
    assert!(
        step(&plan, "skipped.crons.c1.options")
            .detail
            .contains("effort")
    );

    // What okena has no place for, each with its reason.
    for id in [
        "skipped.port_pool",
        "skipped.app.plain_triage",
        "skipped.app.environments",
        "skipped.app.service_commands",
        "skipped.app.bootstrap_script",
        "skipped.app.ports",
        "skipped.linear_intake.analyze",
    ] {
        let skipped = step(&plan, id);
        assert_eq!(skipped.state, StepState::Skipped, "{id}");
        assert!(!skipped.detail.is_empty(), "{id}");
    }

    // cmd-twr stays on, and the plan says what that means.
    let still = step(&plan, "cmd_twr.still_on");
    assert_eq!(still.state, StepState::Todo);
    assert!(still.detail.contains("same tickets and pull requests"));
    for id in [
        "cmd_twr.off.auto_approve",
        "cmd_twr.off.intake.app",
        "cmd_twr.off.loops.app",
        "cmd_twr.off.main_pull.app",
        "cmd_twr.off.orchestrator",
        "cmd_twr.off.crons.c1",
        "cmd_twr.off.crons.c2",
    ] {
        let off = step(&plan, id);
        assert_eq!(off.state, StepState::Todo, "{id}");
        assert!(off.detail.contains("--disable-source"), "{id}");
    }
}

// ── Credentials ──────────────────────────────────────────────────────────

/// Collects what is logged, from every test, to look for credentials.
struct Capture;

static LOGGED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        LOGGED
            .lock()
            .expect("log")
            .push(format!("{}", record.args()));
    }
    fn flush(&self) {}
}

#[test]
fn no_credential_leaves_in_a_plan_a_file_or_a_log() {
    static CAPTURE: Capture = Capture;
    let _ = log::set_logger(&CAPTURE).map(|()| log::set_max_level(log::LevelFilter::Trace));

    let fixture = Fixture::new();
    let okena = Fake::default();
    let mut texts = Vec::new();
    for (dry, disable) in [(true, false), (false, false), (false, true)] {
        let plan = run(
            &fixture,
            &okena,
            &FakeApi::default(),
            &options(dry, disable),
        );
        texts.push(serde_json::to_string(&plan).expect("plan json"));
        texts.push(format!("{plan:?}"));
    }
    texts.extend(okena.files.borrow().iter().map(Value::to_string));
    texts.push(format!("{:?}", okena.marker()));
    texts.extend(LOGGED.lock().expect("log").iter().cloned());
    for text in &texts {
        for secret in [LINEAR_KEY, SLACK_TOKEN, OP_TOKEN] {
            assert!(!text.contains(secret), "a credential in {text}");
        }
    }
    // And yet each reached its store.
    assert_eq!(okena.linear.borrow().as_deref(), Some(LINEAR_KEY));
    assert_eq!(
        okena
            .secrets
            .borrow()
            .get("slack_bot_token")
            .map(String::as_str),
        Some(SLACK_TOKEN)
    );
    assert_eq!(
        okena
            .secrets
            .borrow()
            .get("onepassword_token")
            .map(String::as_str),
        Some(OP_TOKEN)
    );
}

#[test]
fn a_credential_in_an_error_is_cut_out() {
    struct Refusing(Fake);
    impl Okena for Refusing {
        fn setup(&self, f: &SetupFile, d: bool) -> Result<SetupPlan, String> {
            self.0.setup(f, d)
        }
        fn projects(&self) -> Vec<OkenaProject> {
            self.0.projects()
        }
        fn origin(&self, p: &Path) -> Option<String> {
            // A token in the origin is never put in a setup file.
            p.ends_with("app")
                .then(|| "https://deploy:ghp_FAKE0000tokeninurl@example.com/acme/app.git".into())
        }
        fn add_project(&self, n: &str, p: &str, nest: bool) -> Result<Option<String>, String> {
            self.0.add_project(n, p, nest)
        }
        fn set_worktree_setup(&self, id: &str, s: &WorktreeSetup) -> Result<(), String> {
            self.0.set_worktree_setup(id, s)
        }
        fn has_conversation(&self, r: &Path, id: &str) -> bool {
            self.0.has_conversation(r, id)
        }
        fn adopt(&self, a: &Adoption) -> Result<(), String> {
            self.0.adopt(a)
        }
        fn linear_signed_in(&self) -> bool {
            false
        }
        fn connect_linear(&self, key: &Secret) -> Result<(), String> {
            Err(format!("Linear refused {}", key.expose()))
        }
        fn secret_is_set(&self, _: &str) -> bool {
            false
        }
        fn set_secret(&self, name: &str, value: &Secret) -> Result<(), String> {
            Err(format!("{name}: cannot store {}", value.expose()))
        }
        fn marker(&self) -> Option<Marker> {
            self.0.marker()
        }
        fn write_marker(&self, m: &Marker) -> Result<(), String> {
            self.0.write_marker(m)
        }
    }
    let fixture = Fixture::new();
    let okena = Refusing(Fake::default());
    let plan = import(
        &fixture.roots,
        &fixture.read(),
        &okena,
        &FakeApi::default(),
        &options(false, false),
    );
    let text = serde_json::to_string(&plan).expect("json");
    for secret in [LINEAR_KEY, SLACK_TOKEN, OP_TOKEN, "ghp_FAKE0000tokeninurl"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    assert_eq!(step(&plan, "credentials.linear").state, StepState::Failed);
    assert!(step(&plan, "credentials.linear").detail.contains("***"));
    // The checkout is still added, by its path.
    assert_eq!(step(&plan, "projects.app").state, StepState::Done);
    assert!(
        okena
            .0
            .files
            .borrow()
            .iter()
            .all(|f| !f.to_string().contains("ghp_FAKE"))
    );
}

// ── Failing only what is broken ──────────────────────────────────────────

#[test]
fn a_malformed_project_file_fails_only_its_own_steps() {
    let fixture = Fixture::new();
    fixture.broken_project();
    let okena = Fake::default();
    let plan = run(
        &fixture,
        &okena,
        &FakeApi::default(),
        &options(false, false),
    );
    let failed: Vec<&SetupStep> = plan
        .steps
        .iter()
        .filter(|s| s.state == StepState::Failed)
        .collect();
    assert_eq!(failed.len(), 1, "{failed:#?}");
    assert_eq!(failed[0].id, "projects.broken");
    assert!(
        failed[0].detail.contains("broken.toml:3"),
        "{}",
        failed[0].detail
    );
    // The parser's message, which may quote the file, is not repeated.
    assert!(!failed[0].detail.contains("main_repo ="));
    // Everything else went on.
    assert_eq!(step(&plan, "repositories.app").state, StepState::Done);
    assert_eq!(
        step(&plan, "sessions.app/feat-login").state,
        StepState::Done
    );
    assert_eq!(okena.marker().expect("marker").unfinished, 1);
    assert!(!okena.marker().expect("marker").complete());
}

// ── Idempotence and dry runs ─────────────────────────────────────────────

#[test]
fn a_second_import_imports_nothing_twice() {
    let fixture = Fixture::new();
    let okena = Fake::default();
    let first = run(
        &fixture,
        &okena,
        &FakeApi::default(),
        &options(false, false),
    );
    assert!(first.ok(), "{:#?}", first.steps);
    let writes = okena.writes();
    let projects = okena.projects().len();
    // Repository, worktree, session.
    assert_eq!(projects, 3);
    assert_eq!(
        step(&first, "sessions.app/feat-login").state,
        StepState::Done
    );

    let second = run(
        &fixture,
        &okena,
        &FakeApi::default(),
        &options(false, false),
    );
    assert!(second.ok());
    // Only the marker is written again.
    let again: Vec<String> = okena.writes.borrow()[writes..].to_vec();
    assert_eq!(again, ["marker"]);
    assert_eq!(okena.projects().len(), projects);
    for s in &second.steps {
        assert!(
            matches!(s.state, StepState::Done | StepState::Skipped) || s.id.starts_with("cmd_twr."),
            "{s:?}"
        );
    }
    assert!(okena.marker().expect("marker").complete());
}

#[test]
fn a_dry_run_writes_nothing_anywhere() {
    let fixture = Fixture::new();
    let okena = Fake::default();
    let before = fixture.snapshot();
    for disable in [false, true] {
        let plan = run(
            &fixture,
            &okena,
            &FakeApi {
                up: true,
                ..FakeApi::default()
            },
            &options(true, disable),
        );
        assert!(plan.steps.iter().any(|s| s.state == StepState::Todo));
    }
    assert_eq!(fixture.snapshot(), before);
    assert_eq!(okena.writes(), 0);
    assert!(okena.marker().is_none());
}

// ── Switching cmd-twr off ────────────────────────────────────────────────

#[test]
fn disabling_backs_up_first_then_uses_the_api_or_the_config() {
    let fixture = Fixture::new();
    let okena = Fake::default();
    let api = FakeApi {
        up: true,
        config: Some(fixture.roots.config_dir.clone()),
        ..FakeApi::default()
    };
    let plan = run(&fixture, &okena, &api, &options(false, true));
    assert!(plan.ok(), "{:#?}", plan.steps);
    assert!(plan.steps.iter().all(|s| s.id != "cmd_twr.still_on"));

    let backup = fixture
        .roots
        .config_dir
        .with_file_name("config.okena-backup-20261209-141500");
    assert_eq!(step(&plan, "cmd_twr.backup").state, StepState::Done);
    assert!(backup.join("projects").join("app.toml").is_file());
    assert!(backup.join("crons.json").is_file());

    let calls: Vec<String> = api
        .calls
        .borrow()
        .iter()
        .map(|c| format!("{} {}", c.verb.as_str(), c.path))
        .collect();
    assert_eq!(
        calls,
        [
            "PUT /api/settings/config",
            "PUT /api/linear-intake/schedule",
            "PUT /api/settings/config",
            "PUT /api/tower/mode",
            "PATCH /api/crons/c1",
            "PATCH /api/crons/c2",
        ]
    );
    // Loops have no endpoint: the key, with the file's comment kept.
    let loops = step(&plan, "cmd_twr.off.loops.app");
    assert_eq!(loops.state, StepState::Done);
    assert!(loops.detail.contains("loops.enabled = false"));
    assert!(loops.detail.contains("undo"));
    let app = std::fs::read_to_string(fixture.roots.config_dir.join("projects/app.toml"))
        .expect("app.toml");
    assert!(app.starts_with("# the person's own comment"));
    let table: toml::Table = toml::from_str(&app).expect("still TOML");
    assert_eq!(table["loops"]["enabled"].as_bool(), Some(false));
    // Through the API, cmd-twr wrote its file itself.
    assert_eq!(table["linear_intake"]["enabled"].as_bool(), Some(false));

    for id in [
        "cmd_twr.off.auto_approve",
        "cmd_twr.off.intake.app",
        "cmd_twr.off.orchestrator",
        "cmd_twr.off.crons.c1",
    ] {
        let off = step(&plan, id);
        assert_eq!(off.state, StepState::Done, "{id}");
        assert!(off.detail.contains("cmd-twr's API"), "{id}");
        assert!(off.detail.contains(&backup.display().to_string()), "{id}");
    }
    let marker = okena.marker().expect("marker");
    assert_eq!(marker.still_on, 0);
    assert_eq!(marker.backups, [backup.display().to_string()]);
    assert_eq!(marker.switched_off.len(), 7);

    // Again: what was switched off stays done, and okena's side stays on.
    let applied = okena.writes();
    let again = run(&fixture, &okena, &api, &options(false, true));
    assert!(again.ok(), "{:#?}", again.steps);
    assert_eq!(api.calls.borrow().len(), 6);
    assert_eq!(okena.writes.borrow()[applied..], ["marker".to_string()]);
    assert_eq!(step(&again, "cmd_twr.off.loops.app").state, StepState::Done);
}

#[test]
fn without_cmd_twr_running_the_config_keys_are_set() {
    let fixture = Fixture::new();
    let okena = Fake::default();
    let plan = run(&fixture, &okena, &FakeApi::default(), &options(false, true));
    assert!(plan.ok(), "{:#?}", plan.steps);
    let config =
        std::fs::read_to_string(fixture.roots.config_dir.join("config.toml")).expect("config");
    let config: toml::Table = toml::from_str(&config).expect("toml");
    assert_eq!(config["auto_approve_prs_enabled"].as_bool(), Some(false));
    // The key cmd-twr does not know is kept.
    assert_eq!(config["some_future_key"].as_integer(), Some(3));
    let app: toml::Table = toml::from_str(
        &std::fs::read_to_string(fixture.roots.config_dir.join("projects/app.toml")).expect("app"),
    )
    .expect("toml");
    assert_eq!(app["linear_intake"]["enabled"].as_bool(), Some(false));
    assert_eq!(app["project"]["auto_pull_enabled"].as_bool(), Some(false));
    let crons: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture.roots.config_dir.join("crons.json")).expect("crons"),
    )
    .expect("json");
    assert_eq!(crons[0]["enabled"], false);
    assert_eq!(crons[1]["enabled"], false);
    // The job okena could not take over stays on.
    assert_eq!(crons[2]["enabled"], true);
    let tower: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture.roots.config_dir.join("tower.json")).expect("tower"),
    )
    .expect("json");
    assert_eq!(tower["mode"], "observe");
    assert_eq!(tower["home_project"], "app");
    assert!(
        step(&plan, "cmd_twr.off.auto_approve")
            .detail
            .contains("does not answer")
    );

    // A re-import reads the switched-off keys as cmd-twr's doing, not the
    // person's: okena's jobs stay on.
    let again = run(
        &fixture,
        &okena,
        &FakeApi::default(),
        &options(false, false),
    );
    assert!(again.ok(), "{:#?}", again.steps);
    let jobs = okena
        .applied
        .borrow()
        .get("jobs.Morning brief")
        .cloned()
        .expect("job");
    assert_eq!(jobs["enabled"], true);
    assert_eq!(okena.applied.borrow()["orchestrator"]["mode"], "nudge");
}

#[test]
fn what_okena_did_not_take_over_is_left_on() {
    let fixture = Fixture::new();
    let okena = Fake {
        failing: vec!["intake".into(), "jobs.After deploy".into()],
        ..Fake::default()
    };
    let api = FakeApi {
        up: true,
        ..FakeApi::default()
    };
    let before = std::fs::read(fixture.roots.config_dir.join("projects/app.toml")).expect("app");
    let plan = run(&fixture, &okena, &api, &options(false, true));
    for id in ["cmd_twr.off.intake.app", "cmd_twr.off.crons.c2"] {
        let left = step(&plan, id);
        assert_eq!(left.state, StepState::Skipped, "{id}");
        assert!(left.detail.contains("left on"), "{id}");
        assert!(left.detail.contains("failed"), "{id}");
    }
    assert!(
        api.calls
            .borrow()
            .iter()
            .all(|c| c.path != "/api/linear-intake/schedule" && c.path != "/api/crons/c2")
    );
    assert_eq!(step(&plan, "cmd_twr.off.crons.c1").state, StepState::Done);
    // The loops key was set, the intake key was not.
    let app: toml::Table = toml::from_str(
        &std::fs::read_to_string(fixture.roots.config_dir.join("projects/app.toml")).expect("app"),
    )
    .expect("toml");
    assert_ne!(
        std::fs::read(fixture.roots.config_dir.join("projects/app.toml")).expect("app"),
        before
    );
    assert_eq!(app["linear_intake"]["enabled"].as_bool(), Some(true));
    assert_eq!(okena.marker().expect("marker").still_on, 2);
}

/// cmd-twr's API over real HTTP, from a local server that records what it
/// was asked.
#[test]
fn the_http_api_is_probed_then_called() {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            let mut stream = stream.expect("stream");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut request = String::new();
            reader.read_line(&mut request).expect("line");
            let mut length = 0;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).expect("header");
                if header.trim().is_empty() {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("body");
            log.lock().expect("log").push(format!(
                "{} {}",
                request.trim(),
                String::from_utf8_lossy(&body)
            ));
            let reply = r#"{"mode":"act","scope":"all","home_project":""}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .expect("reply");
        }
    });
    let fixture = Fixture::new();
    let source = fixture.read();
    let api = HttpApi::new(
        &Roots {
            api_url: Some(format!("http://127.0.0.1:{port}/")),
            ..fixture.roots.clone()
        },
        &source,
    );
    assert!(api.alive());
    api.send(&ApiCall {
        verb: Verb::Put,
        path: "/api/tower/mode".into(),
        body: serde_json::json!({"mode": "observe"}),
    })
    .expect("sent");
    let seen = seen.lock().expect("seen").clone();
    assert_eq!(seen[0], "GET /api/tower/mode HTTP/1.1 ");
    assert_eq!(
        seen[1],
        r#"PUT /api/tower/mode HTTP/1.1 {"mode":"observe"}"#
    );
}

#[test]
fn a_port_that_is_not_cmd_twr_is_not_called() {
    let dir = tempfile::tempdir().expect("tempdir");
    // Nothing listens there.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let roots = Roots {
        config_dir: dir.path().to_path_buf(),
        worktrees_dir: None,
        home: dir.path().to_path_buf(),
        api_url: Some(format!("http://127.0.0.1:{port}")),
    };
    assert!(!HttpApi::new(&roots, &Source::default()).alive());
}

// ── The checklist ────────────────────────────────────────────────────────

#[test]
fn a_completed_import_leaves_a_marker_the_checklist_reads() {
    let fixture = Fixture::new();
    let okena = Fake::default();
    run(
        &fixture,
        &okena,
        &FakeApi::default(),
        &options(false, false),
    );
    let marker = okena.marker().expect("marker");
    assert!(marker.complete());
    assert_eq!(marker.imported_at, "20261209-141500");
    // Seven automations are on in both tools.
    assert_eq!(marker.still_on, 7);

    let profile = tempfile::tempdir().expect("profile");
    marker.write(profile.path()).expect("written");
    assert_eq!(Marker::read(profile.path()), Some(marker));
    let text = std::fs::read_to_string(profile.path().join(MARKER_FILE)).expect("marker file");
    for secret in [LINEAR_KEY, SLACK_TOKEN, OP_TOKEN] {
        assert!(!text.contains(secret));
    }
}
