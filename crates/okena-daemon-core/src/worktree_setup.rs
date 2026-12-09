//! Worktree setup, the daemon's half (`docs/reference/worktrees.md`): read the
//! repository's `okena.yaml`, merge it with the project's own setup, apply the
//! result to a new worktree before `on_worktree_create` runs, and answer
//! `GetWorktreeSetup` / `SetWorktreeSetup`.
//!
//! The rules and the file work live in `okena_workspace::worktree_setup`; the
//! types in `okena_core::worktree_setup`.

use std::path::{Path, PathBuf};

use okena_core::worktree_setup::{PortRange, WorktreeSetup};
use okena_workspace::context::WorkspaceCx;
use okena_workspace::state::Workspace;
use okena_workspace::worktree_setup::{
    SetupItem, SetupReport, apply_files, port_is_free, secret_file_provider,
};

/// The repository's setup and the project's, merged. An `okena.yaml` that does
/// not parse counts as empty and is reported as one failed item.
fn effective_setup(
    project_setup: &WorktreeSetup,
    main_root: &Path,
) -> (WorktreeSetup, WorktreeSetup, Option<String>) {
    let (repository, error) = match okena_services::config::load_worktree_setup(main_root) {
        Ok(setup) => (setup, None),
        Err(error) => (WorktreeSetup::default(), Some(error)),
    };
    let (effective, _) = WorktreeSetup::effective(project_setup, &repository);
    (effective, repository, error)
}

/// The file half of applying a setup. Blocking (it reads `okena.yaml` and may
/// copy whole directories): run it on the blocking pool, with no lock held.
/// Returns the effective setup, whose ports [`finish`] still has to assign.
pub(crate) fn apply_files_blocking(
    project_setup: &WorktreeSetup,
    main_root: &Path,
    worktree_root: &Path,
) -> (WorktreeSetup, SetupReport) {
    let (effective, _, error) = effective_setup(project_setup, main_root);
    let mut report = SetupReport::default();
    if let Some(error) = error {
        report.extend([SetupItem::failed("okena.yaml", "worktree_setup", error)]);
    }
    if effective.is_empty() {
        return (effective, report);
    }
    let secrets = secret_file_provider();
    report.extend(apply_files(&effective, main_root, worktree_root, secrets.as_ref()).items);
    (effective, report)
}

/// The second half, under the workspace lock: assign the worktree's ports,
/// then log the whole report and toast what failed. Call it before
/// `fire_worktree_hooks`, so the hook sees the files and the ports.
pub(crate) fn finish(
    ws: &mut Workspace,
    worktree_id: &str,
    effective: &WorktreeSetup,
    mut report: SetupReport,
    range: PortRange,
    cx: &mut impl WorkspaceCx,
) -> SetupReport {
    report.extend(ws.assign_worktree_ports(worktree_id, &effective.ports, range, port_is_free, cx));
    let name = ws
        .project(worktree_id)
        .map(|project| project.name.clone())
        .unwrap_or_else(|| worktree_id.to_string());
    report.log(&name);
    if let Some(failures) = report.failure_summary()
        && let Some(monitor) = cx.hook_monitor()
    {
        monitor.push_toast(
            okena_state::Toast::warning(format!("Worktree setup of '{name}' had problems"))
                .with_detail(failures),
        );
    }
    report
}

/// What `GetWorktreeSetup` needs from the workspace, taken under the lock.
pub(crate) struct SetupQuery {
    owner_id: String,
    main_root: PathBuf,
    project_setup: WorktreeSetup,
    ports: serde_json::Value,
    worktrees: serde_json::Value,
}

pub(crate) fn query(ws: &Workspace, project_id: &str) -> Result<SetupQuery, String> {
    let asked = ws
        .project(project_id)
        .ok_or_else(|| format!("project not found: {project_id}"))?;
    let owner = ws.worktree_setup_owner(project_id).unwrap_or(asked);
    let worktrees: Vec<serde_json::Value> = ws
        .data()
        .projects
        .iter()
        .filter(|project| {
            project
                .worktree_info
                .as_ref()
                .is_some_and(|info| info.parent_project_id == owner.id)
        })
        .map(|project| {
            serde_json::json!({
                "project_id": project.id,
                "name": project.name,
                "path": project.path,
                "ports": project.worktree_ports,
            })
        })
        .collect();
    Ok(SetupQuery {
        owner_id: owner.id.clone(),
        main_root: okena_git::resolve_git_root_and_subdir(Path::new(&owner.path)).0,
        project_setup: owner.worktree_setup.clone(),
        ports: serde_json::json!(asked.worktree_ports),
        worktrees: serde_json::Value::Array(worktrees),
    })
}

/// The reply of `GetWorktreeSetup`. Reads the repository's `okena.yaml`, so
/// call it with the workspace lock released.
pub(crate) fn describe(query: SetupQuery) -> serde_json::Value {
    let (_, repository, error) = effective_setup(&query.project_setup, &query.main_root);
    let (effective, sources) = WorktreeSetup::effective(&query.project_setup, &repository);
    let mut reply = serde_json::json!({
        "project_id": query.owner_id,
        "project": query.project_setup,
        "repository": repository,
        "effective": effective,
        "sources": sources,
        "ports": query.ports,
        "worktrees": query.worktrees,
    });
    if let Some(error) = error {
        reply["repository_error"] = serde_json::Value::String(error);
    }
    reply
}

/// `SetWorktreeSetup`: replace the owning project's setup, refusing one with a
/// path outside the repository or a bad port.
pub(crate) fn set(
    ws: &mut Workspace,
    project_id: &str,
    setup: WorktreeSetup,
    cx: &mut impl WorkspaceCx,
) -> Result<serde_json::Value, String> {
    let problems = setup.problems();
    if !problems.is_empty() {
        return Err(format!("invalid worktree setup: {}", problems.join("; ")));
    }
    let owner_id = ws
        .worktree_setup_owner(project_id)
        .map(|owner| owner.id.clone())
        .ok_or_else(|| format!("project not found: {project_id}"))?;
    ws.with_project(&owner_id, cx, |project| {
        if project.worktree_setup == setup {
            false
        } else {
            project.worktree_setup = setup;
            true
        }
    });
    Ok(serde_json::json!({ "project_id": owner_id }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use okena_hooks::{HookMonitor, HookRunner};
    use okena_state::{ProjectData, WorkspaceData};
    use okena_workspace::worktree_setup::ItemState;
    use std::fs;

    struct TestCx {
        monitor: Option<HookMonitor>,
    }

    impl WorkspaceCx for TestCx {
        fn notify(&mut self) {}
        fn refresh_views(&mut self) {}
        fn hook_runner(&self) -> Option<HookRunner> {
            None
        }
        fn hook_monitor(&self) -> Option<HookMonitor> {
            self.monitor.clone()
        }
    }

    fn project(id: &str, path: &Path, parent: Option<&str>) -> ProjectData {
        let mut value = serde_json::json!({
            "id": id,
            "name": id,
            "path": path.to_string_lossy(),
        });
        if let Some(parent) = parent {
            value["worktree_info"] = serde_json::json!({
                "parent_project_id": parent,
                "worktree_path": path.to_string_lossy(),
            });
        }
        serde_json::from_value(value).unwrap()
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        main: PathBuf,
        worktree: PathBuf,
        ws: Workspace,
    }

    /// A main checkout with an `okena.yaml` and a worktree row beside it.
    fn fixture(yaml: &str) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main");
        let worktree = dir.path().join("wt");
        fs::create_dir_all(&main).unwrap();
        fs::create_dir_all(&worktree).unwrap();
        fs::write(main.join("okena.yaml"), yaml).unwrap();
        let mut data = WorkspaceData::empty();
        data.projects = vec![
            project("main", &main, None),
            project("wt", &worktree, Some("main")),
        ];
        data.project_order = vec!["main".to_string()];
        Fixture {
            _dir: dir,
            main,
            worktree,
            ws: Workspace::new(data),
        }
    }

    const RANGE: PortRange = PortRange {
        start: 43100,
        end: 43199,
    };

    const REPO_YAML: &str = r#"
worktree_setup:
  copy: [".env", "repo-only.txt"]
  symlink: ["node_modules"]
  ports:
    - name: web
      env: FIXTURE_WEB_PORT
  secret_files:
    - vault: team
      item: api
      field: env
      dest: .env.secret
"#;

    #[test]
    fn the_project_setup_beats_the_repository_per_field_when_applied() {
        let mut f = fixture(REPO_YAML);
        fs::write(f.main.join(".env"), "A=1").unwrap();
        fs::write(f.main.join("repo-only.txt"), "repo").unwrap();
        fs::write(f.main.join("mine.txt"), "mine").unwrap();
        fs::create_dir_all(f.main.join("node_modules")).unwrap();
        let mut cx = TestCx { monitor: None };

        // The project sets `copy` only: that field is the project's, the rest
        // stays the repository's.
        let project_setup = WorktreeSetup {
            copy: vec!["mine.txt".into()],
            ..Default::default()
        };
        set(&mut f.ws, "wt", project_setup.clone(), &mut cx).unwrap();
        assert_eq!(f.ws.project("main").unwrap().worktree_setup, project_setup);

        let (effective, report) = apply_files_blocking(&project_setup, &f.main, &f.worktree);
        assert!(f.worktree.join("mine.txt").exists());
        assert!(!f.worktree.join(".env").exists());
        assert!(!f.worktree.join("repo-only.txt").exists());
        assert!(
            fs::symlink_metadata(f.worktree.join("node_modules"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(effective.ports.len(), 1);

        let reply = describe(query(&f.ws, "wt").unwrap());
        assert_eq!(reply["project_id"], "main");
        assert_eq!(reply["sources"]["copy"], "project");
        assert_eq!(reply["sources"]["symlink"], "repository");
        assert_eq!(reply["sources"]["hardlink"], "none");
        assert_eq!(reply["effective"]["copy"], serde_json::json!(["mine.txt"]));
        assert_eq!(
            reply["repository"]["copy"],
            serde_json::json!([".env", "repo-only.txt"])
        );
        assert_eq!(reply["ports"], serde_json::json!([]));

        // The secret file is reported, not fetched, and fails nothing.
        let secret = report
            .items
            .iter()
            .find(|item| item.kind == "secret_file")
            .unwrap();
        assert_eq!(secret.state, ItemState::Skipped);
        assert_eq!(secret.detail, "not fetched: no secret provider");
        assert!(report.failure_summary().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn the_ports_reach_the_on_worktree_create_hook() {
        let mut f = fixture(REPO_YAML);
        fs::write(f.main.join(".env"), "A=1").unwrap();
        let monitor = HookMonitor::new();
        let mut cx = TestCx {
            monitor: Some(monitor.clone()),
        };

        let (effective, report) =
            apply_files_blocking(&WorktreeSetup::default(), &f.main, &f.worktree);
        let report = finish(&mut f.ws, "wt", &effective, report, RANGE, &mut cx);
        assert!(report.failure_summary().is_none(), "{report:?}");
        let ports = f.ws.project("wt").unwrap().worktree_ports.clone();
        assert_eq!(ports.len(), 1);
        assert_eq!(ports[0].env, "FIXTURE_WEB_PORT");
        assert!((RANGE.start..=RANGE.end).contains(&ports[0].port));

        // The hook runs after the setup: it sees the copied file and the port.
        let mut hooks = okena_state::HooksConfig::default();
        hooks.worktree.on_create =
            Some("cat .env > hook.out && echo \"port=$FIXTURE_WEB_PORT\" >> hook.out".to_string());
        f.ws.with_project("wt", &mut cx, |project| {
            project.hooks = hooks;
            true
        });
        f.ws.fire_worktree_hooks("wt", &okena_state::HooksConfig::default(), &mut cx);
        let out = f.worktree.join("hook.out");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let expected = format!("A=1port={}\n", ports[0].port);
        loop {
            if fs::read_to_string(&out).is_ok_and(|text| text == expected) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "hook output: {:?}",
                fs::read_to_string(&out)
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }

        // The reply lists the worktree's ports for scripts.
        let reply = describe(query(&f.ws, "wt").unwrap());
        assert_eq!(reply["ports"][0]["port"], ports[0].port);
        assert_eq!(reply["worktrees"][0]["ports"][0]["env"], "FIXTURE_WEB_PORT");
        okena_terminal::checkout_env::clear(&f.worktree);
    }

    #[test]
    fn a_failed_item_is_toasted_and_the_rest_is_applied() {
        let mut f = fixture(
            r#"
worktree_setup:
  copy: ["../outside.txt", "ok.txt"]
"#,
        );
        fs::write(f.main.join("ok.txt"), "ok").unwrap();
        let monitor = HookMonitor::new();
        let mut cx = TestCx {
            monitor: Some(monitor.clone()),
        };
        let (effective, report) =
            apply_files_blocking(&WorktreeSetup::default(), &f.main, &f.worktree);
        let report = finish(&mut f.ws, "wt", &effective, report, RANGE, &mut cx);
        assert!(f.worktree.join("ok.txt").exists());
        assert_eq!(report.with_state(ItemState::Failed).count(), 1);
        let toasts = monitor.drain_pending_toasts();
        assert_eq!(toasts.len(), 1);
        assert!(toasts[0].message.contains("Worktree setup of 'wt'"));
    }

    #[test]
    fn an_okena_yaml_that_does_not_parse_is_reported_and_the_project_setup_still_applies() {
        let f = fixture("worktree_setup: [not, a, mapping");
        fs::write(f.main.join("mine.txt"), "mine").unwrap();
        let project_setup = WorktreeSetup {
            copy: vec!["mine.txt".into()],
            ..Default::default()
        };
        let (_, report) = apply_files_blocking(&project_setup, &f.main, &f.worktree);
        assert_eq!(report.items[0].kind, "okena.yaml");
        assert_eq!(report.items[0].state, ItemState::Failed);
        assert!(f.worktree.join("mine.txt").exists());
    }

    #[test]
    fn a_setup_that_leaves_the_repository_is_refused_whole() {
        let mut f = fixture("");
        let mut cx = TestCx { monitor: None };
        let bad = WorktreeSetup {
            copy: vec!["fine.txt".into()],
            symlink: vec!["/etc".into()],
            ..Default::default()
        };
        let error = set(&mut f.ws, "main", bad, &mut cx).unwrap_err();
        assert!(
            error.contains("symlink: '/etc' is an absolute path"),
            "{error}"
        );
        assert!(f.ws.project("main").unwrap().worktree_setup.is_empty());
        assert!(set(&mut f.ws, "gone", WorktreeSetup::default(), &mut cx).is_err());
    }
}
