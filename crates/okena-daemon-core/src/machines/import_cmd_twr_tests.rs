//! Tests of the cmd-twr import over an invented installation: a config
//! directory, a checkout and a worktree in a temporary folder, okena as a
//! fake that keeps what it is told. Every name, key and id here is made up.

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
        let root = okena_core::fs::canonical(dir.path());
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
                 main_repo = '{}'\n\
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
                 base_dir = '{}'\n\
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

fn options(dry_run: bool) -> Options {
    Options {
        dry_run,
        stamp: "20261209-141500".into(),
    }
}

fn run(fixture: &Fixture, okena: &Fake, options: &Options) -> SetupPlan {
    import(&fixture.roots, &fixture.read(), okena, options)
}

fn step<'a>(plan: &'a SetupPlan, id: &str) -> &'a SetupStep {
    plan.steps
        .iter()
        .find(|s| s.id == id)
        .unwrap_or_else(|| panic!("no step {id} in {:#?}", plan.steps))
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
    });
    assert!(source.projects.is_empty() && source.problems.is_empty());
}

// ── The plan ─────────────────────────────────────────────────────────────

#[test]
fn the_plan_maps_every_part() {
    let fixture = Fixture::new();
    let okena = Fake::default();
    let plan = run(&fixture, &okena, &options(true));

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
    assert!(plan.steps.iter().all(|s| s.id != "credentials.slack_bot_token"));
    assert_eq!(
        step(&plan, "credentials.onepassword_token").state,
        StepState::Todo
    );
    assert_eq!(files.last().expect("file")["tasks"]["provider"], "linear");

    // Automations stay cmd-twr's.
    assert_eq!(
        step(&plan, "skipped.automations").state,
        StepState::Skipped
    );

    // What okena has no place for, each with its reason.
    for id in [
        "skipped.port_pool",
        "skipped.app.plain_triage",
        "skipped.app.environments",
        "skipped.app.service_commands",
        "skipped.app.bootstrap_script",
        "skipped.app.ports",
    ] {
        let skipped = step(&plan, id);
        assert_eq!(skipped.state, StepState::Skipped, "{id}");
        assert!(!skipped.detail.is_empty(), "{id}");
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
    for dry in [true, false] {
        let plan = run(&fixture, &okena, &options(dry));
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
    // Slack is cmd-twr's: its token stays there.
    assert!(!okena.secrets.borrow().contains_key("slack_bot_token"));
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
        &options(false),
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
    let plan = run(&fixture, &okena, &options(false));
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
    let first = run(&fixture, &okena, &options(false));
    assert!(first.ok(), "{:#?}", first.steps);
    let writes = okena.writes();
    let projects = okena.projects().len();
    // Repository, worktree, session.
    assert_eq!(projects, 3);
    assert_eq!(
        step(&first, "sessions.app/feat-login").state,
        StepState::Done
    );

    let second = run(&fixture, &okena, &options(false));
    assert!(second.ok());
    // Only the marker is written again.
    let again: Vec<String> = okena.writes.borrow()[writes..].to_vec();
    assert_eq!(again, ["marker"]);
    assert_eq!(okena.projects().len(), projects);
    for s in &second.steps {
        assert!(
            matches!(s.state, StepState::Done | StepState::Skipped),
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
    let plan = run(&fixture, &okena, &options(true));
    assert!(plan.steps.iter().any(|s| s.state == StepState::Todo));
    assert_eq!(fixture.snapshot(), before);
    assert_eq!(okena.writes(), 0);
    assert!(okena.marker().is_none());
}

// ── cmd-twr's automations ────────────────────────────────────────────────

#[test]
fn cmd_twr_keeps_its_automations_and_nothing_is_switched_off() {
    let fixture = Fixture::new();
    let okena = Fake::default();
    let before = fixture.snapshot();
    let plan = run(&fixture, &okena, &options(false));
    // Not one automation reaches okena's settings.
    for file in okena.files.borrow().iter() {
        let automations = &file["automations"];
        assert!(
            automations.is_null() || automations.as_object().is_some_and(|a| a.is_empty()),
            "{file}"
        );
    }
    let note = step(&plan, "skipped.automations");
    assert_eq!(note.state, StepState::Skipped);
    for what in ["auto-approve", "the Linear intake", "loops", "main pull", "jobs", "its orchestrator"] {
        assert!(note.detail.contains(what), "{what} in {}", note.detail);
    }
    assert!(plan.steps.iter().all(|s| !s.id.starts_with("cmd_twr.off.")));
    // cmd-twr's own files are left alone.
    assert_eq!(fixture.snapshot(), before);
}

#[test]
fn disable_source_only_says_there_is_nothing_to_switch_off() {
    let note = disable_source_note();
    assert_eq!(note.state, StepState::Skipped);
    assert!(note.detail.contains("nothing to switch off"));
}

// ── The checklist ────────────────────────────────────────────────────────

#[test]
fn a_completed_import_leaves_a_marker_the_checklist_reads() {
    let fixture = Fixture::new();
    let okena = Fake::default();
    run(&fixture, &okena, &options(false));
    let marker = okena.marker().expect("marker");
    assert!(marker.complete());
    assert_eq!(marker.imported_at, "20261209-141500");

    let profile = tempfile::tempdir().expect("profile");
    marker.write(profile.path()).expect("written");
    assert_eq!(Marker::read(profile.path()), Some(marker));
    let text = std::fs::read_to_string(profile.path().join(MARKER_FILE)).expect("marker file");
    for secret in [LINEAR_KEY, SLACK_TOKEN, OP_TOKEN] {
        assert!(!text.contains(secret));
    }
}
