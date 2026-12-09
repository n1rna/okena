//! Applying a [`WorktreeSetup`] to a fresh worktree: files from the main
//! checkout, secret files, ports. GPUI-free; the daemon calls it between the
//! checkout and the `on_worktree_create` hook. See
//! `docs/reference/worktrees.md`.
//!
//! Nothing here fails the worktree. Every item ends as one [`SetupItem`] in a
//! [`SetupReport`], and the caller decides how to show it.

use okena_core::worktree_setup::{
    AssignedPort, PortRange, PortSpec, SecretFile, WorktreeSetup, validate_port_spec,
    validate_relative_path,
};
use okena_state::{ProjectData, WorkspaceData};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// How one item of a setup ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemState {
    Done,
    Skipped,
    Failed,
}

/// One item of a setup and what happened to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SetupItem {
    /// `copy`, `symlink`, `hardlink`, `port`, `secret_file` or `okena.yaml`.
    pub kind: &'static str,
    /// The path, or the port's name.
    pub target: String,
    pub state: ItemState,
    /// Why it was skipped or failed; for a port, its number.
    pub detail: String,
}

impl SetupItem {
    fn new(kind: &'static str, target: &str, state: ItemState, detail: impl Into<String>) -> Self {
        Self {
            kind,
            target: target.to_string(),
            state,
            detail: detail.into(),
        }
    }

    /// A failure that belongs to no single item, such as an `okena.yaml` that
    /// does not parse.
    pub fn failed(kind: &'static str, target: &str, detail: impl Into<String>) -> Self {
        Self::new(kind, target, ItemState::Failed, detail)
    }

    fn line(&self) -> String {
        if self.detail.is_empty() {
            format!("{} {}", self.kind, self.target)
        } else {
            format!("{} {}: {}", self.kind, self.target, self.detail)
        }
    }
}

/// What applying a setup did, item by item.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SetupReport {
    pub items: Vec<SetupItem>,
}

impl SetupReport {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn extend(&mut self, items: impl IntoIterator<Item = SetupItem>) {
        self.items.extend(items);
    }

    pub fn with_state(&self, state: ItemState) -> impl Iterator<Item = &SetupItem> {
        self.items.iter().filter(move |item| item.state == state)
    }

    /// One line per failed item, for a toast. `None` when nothing failed.
    pub fn failure_summary(&self) -> Option<String> {
        let lines: Vec<String> = self
            .with_state(ItemState::Failed)
            .map(SetupItem::line)
            .collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// Write every item to the log: failures as warnings, the rest as info.
    pub fn log(&self, worktree: &str) {
        for item in &self.items {
            let line = item.line();
            match item.state {
                ItemState::Done => log::info!("worktree-setup [{worktree}]: done: {line}"),
                ItemState::Skipped => log::info!("worktree-setup [{worktree}]: skipped: {line}"),
                ItemState::Failed => log::warn!("worktree-setup [{worktree}]: failed: {line}"),
            }
        }
    }
}

// ── Secret files ─────────────────────────────────────────────────────────

/// How fetching one secret file ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretFetch {
    /// The provider wrote the file.
    Written,
    /// Nothing was written, and that is not an error (the reason): the file
    /// already holds the secret, or nothing here can fetch it.
    NotFetched(String),
    /// The provider tried and failed (the reason).
    Failed(String),
}

/// The seam secret-file fetching plugs into. [`apply_files`] calls it once per
/// `secret_files` entry whose `dest` is valid, with the absolute destination
/// inside the checkout; the parent directory may not exist yet. The daemon's
/// provider reads 1Password (`okena-daemon-core/src/secret_files.rs`).
pub trait SecretFileProvider: Send + Sync {
    fn fetch(&self, secret: &SecretFile, dest: &Path) -> SecretFetch;
}

/// A provider that fetches nothing, for callers with no secret store.
pub struct NoSecretProvider;

/// What [`NoSecretProvider`] reports for every secret file.
pub const NO_SECRET_PROVIDER: &str = "not fetched: no secret provider";

impl SecretFileProvider for NoSecretProvider {
    fn fetch(&self, _secret: &SecretFile, _dest: &Path) -> SecretFetch {
        SecretFetch::NotFetched(NO_SECRET_PROVIDER.to_string())
    }
}

// ── Files ────────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
enum FileOp {
    Copy,
    Symlink,
    Hardlink,
}

impl FileOp {
    fn kind(self) -> &'static str {
        match self {
            FileOp::Copy => "copy",
            FileOp::Symlink => "symlink",
            FileOp::Hardlink => "hardlink",
        }
    }
}

/// Apply the file part of `setup`: bring `copy` / `symlink` / `hardlink` paths
/// over from `main_root` to the same relative path under `worktree_root`, then
/// hand each secret file to `secrets`. A missing source is skipped, an existing
/// destination is left alone, so a second run changes nothing; what happens to
/// an existing secret file is the provider's to decide.
pub fn apply_files(
    setup: &WorktreeSetup,
    main_root: &Path,
    worktree_root: &Path,
    secrets: &dyn SecretFileProvider,
) -> SetupReport {
    let mut report = SetupReport::default();
    let lists = [
        (FileOp::Copy, &setup.copy),
        (FileOp::Symlink, &setup.symlink),
        (FileOp::Hardlink, &setup.hardlink),
    ];
    for (op, paths) in lists {
        for path in paths {
            let (state, detail) = match apply_path(op, path, main_root, worktree_root) {
                Ok(None) => (ItemState::Done, String::new()),
                Ok(Some(reason)) => (ItemState::Skipped, reason),
                Err(reason) => (ItemState::Failed, reason),
            };
            report
                .items
                .push(SetupItem::new(op.kind(), path, state, detail));
        }
    }
    for secret in &setup.secret_files {
        let (state, detail) = match validate_relative_path(&secret.dest)
            .and_then(|()| contained_destination(worktree_root, &secret.dest, false))
        {
            Err(reason) => (ItemState::Failed, reason),
            Ok(dest) => match secrets.fetch(secret, &dest) {
                SecretFetch::Written => (ItemState::Done, String::new()),
                SecretFetch::NotFetched(reason) => (ItemState::Skipped, reason),
                SecretFetch::Failed(reason) => (ItemState::Failed, reason),
            },
        };
        report
            .items
            .push(SetupItem::new("secret_file", &secret.dest, state, detail));
    }
    report
}

/// `Ok(None)` done, `Ok(Some(reason))` skipped, `Err(reason)` failed.
fn apply_path(
    op: FileOp,
    relative: &str,
    main_root: &Path,
    worktree_root: &Path,
) -> Result<Option<String>, String> {
    validate_relative_path(relative)?;
    let source = main_root.join(relative);
    if std::fs::symlink_metadata(&source).is_err() {
        return Ok(Some("not in the main checkout".to_string()));
    }
    let dest = worktree_root.join(relative);
    if matches!(op, FileOp::Copy | FileOp::Hardlink) && source.is_dir() {
        // A directory is merged: what the checkout already has stays.
        let dest = contained_destination(worktree_root, relative, true)?;
        let mut created = 0usize;
        transfer_dir(op, &source, &dest, &mut created)?;
        return Ok((created == 0).then(|| "already there".to_string()));
    }
    if std::fs::symlink_metadata(&dest).is_ok() {
        return Ok(Some("already there".to_string()));
    }
    let dest = contained_destination(worktree_root, relative, true)?;
    match op {
        FileOp::Copy => std::fs::copy(&source, &dest).map(drop),
        FileOp::Hardlink => std::fs::hard_link(&source, &dest),
        FileOp::Symlink => symlink(&source, &dest),
    }
    .map_err(|e| e.to_string())?;
    Ok(None)
}

/// The absolute destination for `relative`, refused when a link inside the
/// worktree would carry it outside. With `create_parent` the parent directory
/// is made first.
fn contained_destination(
    worktree_root: &Path,
    relative: &str,
    create_parent: bool,
) -> Result<PathBuf, String> {
    let dest = worktree_root.join(relative);
    let parent = dest.parent().unwrap_or(worktree_root);
    if create_parent {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // Check the deepest directory that exists: nothing below it can be a link.
    let mut existing = parent;
    while std::fs::symlink_metadata(existing).is_err() {
        match existing.parent() {
            Some(up) => existing = up,
            None => break,
        }
    }
    let root = std::fs::canonicalize(worktree_root).map_err(|e| e.to_string())?;
    let resolved = std::fs::canonicalize(existing).map_err(|e| e.to_string())?;
    if !resolved.starts_with(&root) {
        return Err(format!("'{relative}' leaves the worktree through a link"));
    }
    Ok(dest)
}

/// Copy or hardlink `source` into `dest`, file by file. Existing files stay;
/// links inside the tree are recreated as links.
fn transfer_dir(op: FileOp, source: &Path, dest: &Path, created: &mut usize) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let entries = std::fs::read_dir(source).map_err(|e| format!("{}: {e}", source.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let from = entry.path();
        let to = dest.join(entry.file_name());
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        if file_type.is_dir() {
            transfer_dir(op, &from, &to, created)?;
            continue;
        }
        if std::fs::symlink_metadata(&to).is_ok() {
            continue;
        }
        let result = if file_type.is_symlink() {
            std::fs::read_link(&from).and_then(|target| symlink_as(&target, &from, &to))
        } else {
            match op {
                FileOp::Hardlink => std::fs::hard_link(&from, &to),
                _ => std::fs::copy(&from, &to).map(drop),
            }
        };
        result.map_err(|e| format!("{}: {e}", to.display()))?;
        *created += 1;
    }
    Ok(())
}

#[cfg(unix)]
fn symlink(source: &Path, dest: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, dest)
}

#[cfg(windows)]
fn symlink(source: &Path, dest: &Path) -> std::io::Result<()> {
    if source.is_dir() {
        std::os::windows::fs::symlink_dir(source, dest)
    } else {
        std::os::windows::fs::symlink_file(source, dest)
    }
}

/// Recreate the link `original` (pointing at `target`) as `dest`.
#[cfg(unix)]
fn symlink_as(target: &Path, _original: &Path, dest: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, dest)
}

#[cfg(windows)]
fn symlink_as(target: &Path, original: &Path, dest: &Path) -> std::io::Result<()> {
    if original.is_dir() {
        std::os::windows::fs::symlink_dir(target, dest)
    } else {
        std::os::windows::fs::symlink_file(target, dest)
    }
}

// ── Ports ────────────────────────────────────────────────────────────────

/// Whether `port` can be bound on loopback right now.
pub fn port_is_free(port: u16) -> bool {
    std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).is_ok()
}

/// Give each of `specs` a port. A name in `existing` keeps its port (under the
/// spec's current `env`); a new name gets the lowest port of `range` that is
/// not in `taken`, not handed out earlier in this call, and `is_free`.
/// Returns the worktree's ports and one item per spec.
pub fn assign_ports(
    specs: &[PortSpec],
    existing: &[AssignedPort],
    taken: &HashSet<u16>,
    range: PortRange,
    is_free: impl Fn(u16) -> bool,
) -> (Vec<AssignedPort>, Vec<SetupItem>) {
    let mut assigned: Vec<AssignedPort> = Vec::new();
    let mut items = Vec::new();
    let mut used: HashSet<u16> = taken.clone();
    used.extend(existing.iter().map(|port| port.port));
    for spec in specs {
        if let Err(reason) = validate_port_spec(spec) {
            items.push(SetupItem::failed("port", &spec.name, reason));
            continue;
        }
        if assigned
            .iter()
            .any(|port| port.name == spec.name || port.env == spec.env)
        {
            items.push(SetupItem::failed(
                "port",
                &spec.name,
                format!(
                    "'{}' or {} is already used by another port",
                    spec.name, spec.env
                ),
            ));
            continue;
        }
        if let Some(kept) = existing.iter().find(|port| port.name == spec.name) {
            assigned.push(AssignedPort {
                name: spec.name.clone(),
                env: spec.env.clone(),
                port: kept.port,
            });
            items.push(SetupItem::new(
                "port",
                &spec.name,
                ItemState::Skipped,
                format!("already {}={}", spec.env, kept.port),
            ));
            continue;
        }
        if range.start == 0 || range.start > range.end {
            items.push(SetupItem::failed(
                "port",
                &spec.name,
                format!(
                    "worktree_ports {}-{} is not a port range",
                    range.start, range.end
                ),
            ));
            continue;
        }
        match (range.start..=range.end).find(|port| !used.contains(port) && is_free(*port)) {
            Some(port) => {
                used.insert(port);
                assigned.push(AssignedPort {
                    name: spec.name.clone(),
                    env: spec.env.clone(),
                    port,
                });
                items.push(SetupItem::new(
                    "port",
                    &spec.name,
                    ItemState::Done,
                    format!("{}={port}", spec.env),
                ));
            }
            None => items.push(SetupItem::failed(
                "port",
                &spec.name,
                format!("no free port in {}-{}", range.start, range.end),
            )),
        }
    }
    (assigned, items)
}

/// The variables a worktree's ports are exported as.
pub fn port_env(ports: &[AssignedPort]) -> Vec<(String, String)> {
    ports
        .iter()
        .map(|port| (port.env.clone(), port.port.to_string()))
        .collect()
}

/// Tell every launcher (terminals, services, hooks) the variables of this
/// project's checkout. No ports forgets the checkout.
pub fn publish_checkout_env(project: &ProjectData) {
    okena_terminal::checkout_env::set(
        crate::persistence::worktree_checkout_path(project),
        port_env(&project.worktree_ports),
    );
}

/// Keeps [`okena_terminal::checkout_env`] in step with the workspace: every
/// project that holds ports is published, and a checkout this published
/// earlier is forgotten once its project is gone or holds none.
#[derive(Default)]
pub struct CheckoutEnvSync {
    published: HashMap<PathBuf, Vec<(String, String)>>,
}

impl CheckoutEnvSync {
    pub fn sync(&mut self, data: &WorkspaceData) {
        let mut wanted: HashMap<PathBuf, Vec<(String, String)>> = HashMap::new();
        for project in &data.projects {
            if !project.worktree_ports.is_empty() {
                wanted.insert(
                    crate::persistence::worktree_checkout_path(project).to_path_buf(),
                    port_env(&project.worktree_ports),
                );
            }
        }
        for root in self.published.keys() {
            if !wanted.contains_key(root) {
                okena_terminal::checkout_env::clear(root);
            }
        }
        for (root, vars) in &wanted {
            if self.published.get(root) != Some(vars) {
                okena_terminal::checkout_env::set(root, vars.clone());
            }
        }
        self.published = wanted;
    }
}

impl crate::state::Workspace {
    /// The project a worktree's setup is read from: its parent, or the
    /// project itself when it is not a worktree.
    pub fn worktree_setup_owner(&self, project_id: &str) -> Option<&ProjectData> {
        let project = self.project(project_id)?;
        match &project.worktree_info {
            Some(info) => self.project(&info.parent_project_id).or(Some(project)),
            None => Some(project),
        }
    }

    /// Give the worktree `project_id` its ports, keep them on its row and
    /// publish them to launchers. Runs under the workspace lock, which is what
    /// keeps two worktrees created at once from getting the same port.
    pub fn assign_worktree_ports(
        &mut self,
        project_id: &str,
        specs: &[PortSpec],
        range: PortRange,
        is_free: impl Fn(u16) -> bool,
        cx: &mut impl crate::context::WorkspaceCx,
    ) -> Vec<SetupItem> {
        let Some(project) = self.project(project_id) else {
            return Vec::new();
        };
        let existing = project.worktree_ports.clone();
        if specs.is_empty() && existing.is_empty() {
            return Vec::new();
        }
        let taken: HashSet<u16> = self
            .data
            .projects
            .iter()
            .filter(|other| other.id != project_id)
            .flat_map(|other| other.worktree_ports.iter().map(|port| port.port))
            .collect();
        let (assigned, items) = assign_ports(specs, &existing, &taken, range, is_free);
        if assigned != existing {
            if let Some(project) = self.data.projects.iter_mut().find(|p| p.id == project_id) {
                project.worktree_ports = assigned;
            }
            self.notify_data(cx);
        }
        if let Some(project) = self.project(project_id) {
            publish_checkout_env(project);
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn spec(name: &str, env: &str) -> PortSpec {
        PortSpec {
            name: name.into(),
            env: env.into(),
        }
    }

    struct Roots {
        _dir: tempfile::TempDir,
        main: PathBuf,
        worktree: PathBuf,
    }

    fn roots() -> Roots {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main");
        let worktree = dir.path().join("wt");
        fs::create_dir_all(&main).unwrap();
        fs::create_dir_all(&worktree).unwrap();
        Roots {
            _dir: dir,
            main,
            worktree,
        }
    }

    fn states(report: &SetupReport) -> Vec<(&str, &str, ItemState)> {
        report
            .items
            .iter()
            .map(|item| (item.kind, item.target.as_str(), item.state))
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn copy_symlink_and_hardlink_land_and_a_second_run_changes_nothing() {
        use std::os::unix::fs::MetadataExt;
        let r = roots();
        fs::write(r.main.join(".env"), "A=1").unwrap();
        fs::create_dir_all(r.main.join("config/nested")).unwrap();
        fs::write(r.main.join("config/a.json"), "{}").unwrap();
        fs::write(r.main.join("config/nested/b.json"), "[]").unwrap();
        fs::create_dir_all(r.main.join("node_modules/pkg")).unwrap();
        fs::write(r.main.join("node_modules/pkg/index.js"), "x").unwrap();
        fs::create_dir_all(r.main.join("vendor/lib")).unwrap();
        fs::write(r.main.join("vendor/lib/big.bin"), "bin").unwrap();
        fs::write(r.main.join("cache.db"), "db").unwrap();

        let setup = WorktreeSetup {
            copy: vec![".env".into(), "config".into(), "missing.txt".into()],
            symlink: vec!["node_modules".into()],
            hardlink: vec!["cache.db".into(), "vendor".into()],
            ..Default::default()
        };
        let report = apply_files(&setup, &r.main, &r.worktree, &NoSecretProvider);
        assert_eq!(
            states(&report),
            vec![
                ("copy", ".env", ItemState::Done),
                ("copy", "config", ItemState::Done),
                ("copy", "missing.txt", ItemState::Skipped),
                ("symlink", "node_modules", ItemState::Done),
                ("hardlink", "cache.db", ItemState::Done),
                ("hardlink", "vendor", ItemState::Done),
            ]
        );
        assert_eq!(report.items[2].detail, "not in the main checkout");
        assert!(report.failure_summary().is_none());

        // Copies are independent files.
        assert_eq!(fs::read_to_string(r.worktree.join(".env")).unwrap(), "A=1");
        assert_ne!(
            fs::metadata(r.worktree.join(".env")).unwrap().ino(),
            fs::metadata(r.main.join(".env")).unwrap().ino()
        );
        assert_eq!(
            fs::read_to_string(r.worktree.join("config/nested/b.json")).unwrap(),
            "[]"
        );
        // A directory is one link to the main checkout's.
        let link = r.worktree.join("node_modules");
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_link(&link).unwrap(), r.main.join("node_modules"));
        assert!(link.join("pkg/index.js").exists());
        // Hardlinks share the inode; a directory is real, its files linked.
        assert_eq!(
            fs::metadata(r.worktree.join("cache.db")).unwrap().ino(),
            fs::metadata(r.main.join("cache.db")).unwrap().ino()
        );
        let vendor = r.worktree.join("vendor");
        assert!(fs::symlink_metadata(&vendor).unwrap().file_type().is_dir());
        assert_eq!(
            fs::metadata(vendor.join("lib/big.bin")).unwrap().ino(),
            fs::metadata(r.main.join("vendor/lib/big.bin"))
                .unwrap()
                .ino()
        );

        // What the worktree holds now is left alone on a second run.
        fs::write(r.worktree.join(".env"), "A=changed").unwrap();
        let again = apply_files(&setup, &r.main, &r.worktree, &NoSecretProvider);
        assert!(
            again
                .items
                .iter()
                .all(|item| item.state == ItemState::Skipped),
            "{again:?}"
        );
        assert_eq!(
            fs::read_to_string(r.worktree.join(".env")).unwrap(),
            "A=changed"
        );
    }

    #[test]
    fn a_path_that_escapes_the_repository_is_refused_and_the_rest_still_runs() {
        let r = roots();
        let outside = r.main.parent().unwrap().join("outside.txt");
        fs::write(&outside, "secret").unwrap();
        fs::write(r.main.join("ok.txt"), "ok").unwrap();

        let absolute = outside.to_string_lossy().into_owned();
        let setup = WorktreeSetup {
            copy: vec!["../outside.txt".into(), absolute.clone(), "ok.txt".into()],
            symlink: vec!["a/../../outside.txt".into()],
            hardlink: vec!["..".into()],
            ..Default::default()
        };
        let report = apply_files(&setup, &r.main, &r.worktree, &NoSecretProvider);
        assert_eq!(
            states(&report),
            vec![
                ("copy", "../outside.txt", ItemState::Failed),
                ("copy", absolute.as_str(), ItemState::Failed),
                ("copy", "ok.txt", ItemState::Done),
                ("symlink", "a/../../outside.txt", ItemState::Failed),
                ("hardlink", "..", ItemState::Failed),
            ]
        );
        let summary = report.failure_summary().unwrap();
        assert!(summary.contains("leaves the repository"), "{summary}");
        assert!(summary.contains("is an absolute path"), "{summary}");
        // Nothing was written beside the worktree.
        let mut siblings: Vec<String> = fs::read_dir(r.main.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        siblings.sort();
        assert_eq!(siblings, vec!["main", "outside.txt", "wt"]);
        assert_eq!(fs::read_dir(&r.worktree).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_destination_behind_a_link_out_of_the_worktree_is_refused() {
        let r = roots();
        let elsewhere = r.main.parent().unwrap().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::create_dir_all(r.main.join("conf")).unwrap();
        fs::write(r.main.join("conf/app.env"), "A=1").unwrap();
        std::os::unix::fs::symlink(&elsewhere, r.worktree.join("conf")).unwrap();

        let setup = WorktreeSetup {
            copy: vec!["conf/app.env".into()],
            ..Default::default()
        };
        let report = apply_files(&setup, &r.main, &r.worktree, &NoSecretProvider);
        assert_eq!(report.items[0].state, ItemState::Failed);
        assert!(report.items[0].detail.contains("leaves the worktree"));
        assert!(!elsewhere.join("app.env").exists());
    }

    #[test]
    fn a_secret_file_is_reported_as_not_fetched_and_a_bad_destination_fails() {
        let r = roots();
        let secret = |dest: &str| SecretFile {
            vault: "team".into(),
            item: "api".into(),
            field: "env".into(),
            dest: dest.into(),
        };
        let setup = WorktreeSetup {
            secret_files: vec![secret("apps/api/.env"), secret("../.env")],
            ..Default::default()
        };
        let report = apply_files(&setup, &r.main, &r.worktree, &NoSecretProvider);
        assert_eq!(
            states(&report),
            vec![
                ("secret_file", "apps/api/.env", ItemState::Skipped),
                ("secret_file", "../.env", ItemState::Failed),
            ]
        );
        assert_eq!(report.items[0].detail, "not fetched: no secret provider");
        assert!(!r.worktree.join("apps").exists());
    }

    #[test]
    fn a_provider_is_called_with_the_destination_inside_the_worktree() {
        struct Writes;
        impl SecretFileProvider for Writes {
            fn fetch(&self, secret: &SecretFile, dest: &Path) -> SecretFetch {
                if secret.item == "broken" {
                    return SecretFetch::Failed("item 'broken' not found".into());
                }
                std::fs::write(dest, "TOKEN=fixture").unwrap();
                SecretFetch::Written
            }
        }
        let r = roots();
        let setup = WorktreeSetup {
            secret_files: vec![
                SecretFile {
                    vault: "team".into(),
                    item: "api".into(),
                    field: "env".into(),
                    dest: ".env.secret".into(),
                },
                SecretFile {
                    vault: "team".into(),
                    item: "broken".into(),
                    field: "env".into(),
                    dest: ".env.other".into(),
                },
            ],
            ..Default::default()
        };
        let report = apply_files(&setup, &r.main, &r.worktree, &Writes);
        assert_eq!(report.items[0].state, ItemState::Done);
        assert_eq!(report.items[1].state, ItemState::Failed);
        assert_eq!(report.items[1].detail, "item 'broken' not found");
        assert_eq!(
            fs::read_to_string(r.worktree.join(".env.secret")).unwrap(),
            "TOKEN=fixture"
        );
    }

    #[test]
    fn ports_skip_taken_and_busy_ones_and_keep_what_a_worktree_has() {
        let range = PortRange {
            start: 41000,
            end: 41005,
        };
        let taken: HashSet<u16> = [41000].into_iter().collect();
        let busy = |port: u16| port != 41001;
        let specs = [spec("web", "PORT"), spec("api", "API_PORT")];

        let (ports, items) = assign_ports(&specs, &[], &taken, range, busy);
        assert_eq!(
            ports
                .iter()
                .map(|p| (p.env.as_str(), p.port))
                .collect::<Vec<_>>(),
            vec![("PORT", 41002), ("API_PORT", 41003)]
        );
        assert!(items.iter().all(|item| item.state == ItemState::Done));
        assert_eq!(items[0].detail, "PORT=41002");

        // A second run keeps them, even if the port is busy now (it is the
        // worktree's own service listening), and follows a renamed variable.
        let renamed = [spec("web", "WEB_PORT"), spec("api", "API_PORT")];
        let (again, items) = assign_ports(&renamed, &ports, &taken, range, |_| false);
        assert_eq!(again[0].port, 41002);
        assert_eq!(again[0].env, "WEB_PORT");
        assert_eq!(again[1], ports[1]);
        assert!(items.iter().all(|item| item.state == ItemState::Skipped));
    }

    #[test]
    fn a_full_or_broken_range_fails_the_port_only() {
        let full = PortRange {
            start: 41000,
            end: 41000,
        };
        let (ports, items) = assign_ports(
            &[
                spec("web", "PORT"),
                spec("api", "API_PORT"),
                spec("bad", "1X"),
            ],
            &[],
            &HashSet::new(),
            full,
            |_| true,
        );
        assert_eq!(ports.len(), 1);
        assert_eq!(items[0].state, ItemState::Done);
        assert_eq!(items[1].state, ItemState::Failed);
        assert_eq!(items[1].detail, "no free port in 41000-41000");
        assert_eq!(items[2].state, ItemState::Failed);

        let inverted = PortRange { start: 5, end: 1 };
        let (ports, items) = assign_ports(
            &[spec("web", "PORT")],
            &[],
            &HashSet::new(),
            inverted,
            |_| true,
        );
        assert!(ports.is_empty());
        assert!(items[0].detail.contains("is not a port range"));
    }

    struct TestCx;

    impl crate::context::WorkspaceCx for TestCx {
        fn notify(&mut self) {}
        fn refresh_views(&mut self) {}
        fn hook_runner(&self) -> Option<okena_hooks::HookRunner> {
            None
        }
        fn hook_monitor(&self) -> Option<okena_hooks::HookMonitor> {
            None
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

    fn workspace(projects: Vec<ProjectData>) -> crate::state::Workspace {
        let mut data = WorkspaceData::empty();
        data.project_order = projects.iter().map(|p| p.id.clone()).collect();
        data.projects = projects;
        crate::state::Workspace::new(data)
    }

    fn ports_of(ws: &crate::state::Workspace, id: &str) -> Vec<u16> {
        ws.project(id)
            .unwrap()
            .worktree_ports
            .iter()
            .map(|port| port.port)
            .collect()
    }

    #[test]
    fn worktree_ports_are_unique_survive_a_restart_and_are_released_on_removal() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        let mut ws = workspace(vec![
            project("main", &path("main"), None),
            project("wt-a", &path("wt-a"), Some("main")),
            project("wt-b", &path("wt-b"), Some("main")),
        ]);
        let range = PortRange {
            start: 42000,
            end: 42010,
        };
        let specs = [spec("web", "PORT"), spec("api", "API_PORT")];
        let mut cx = TestCx;

        let items = ws.assign_worktree_ports("wt-a", &specs, range, |_| true, &mut cx);
        assert!(items.iter().all(|item| item.state == ItemState::Done));
        ws.assign_worktree_ports("wt-b", &specs, range, |_| true, &mut cx);
        assert_eq!(ports_of(&ws, "wt-a"), vec![42000, 42001]);
        assert_eq!(ports_of(&ws, "wt-b"), vec![42002, 42003]);
        // Every launcher in the checkout sees them.
        assert_eq!(
            okena_terminal::checkout_env::for_cwd(&path("wt-b").join("apps/web")),
            vec![
                ("PORT".to_string(), "42002".to_string()),
                ("API_PORT".to_string(), "42003".to_string()),
            ]
        );

        // A restart: what was saved is loaded into a process that knows nothing.
        let saved = serde_json::to_string(ws.data()).unwrap();
        okena_terminal::checkout_env::clear(&path("wt-a"));
        okena_terminal::checkout_env::clear(&path("wt-b"));
        let mut ws = crate::state::Workspace::new(serde_json::from_str(&saved).unwrap());
        assert_eq!(ports_of(&ws, "wt-a"), vec![42000, 42001]);
        let mut sync = CheckoutEnvSync::default();
        sync.sync(ws.data());
        assert_eq!(
            okena_terminal::checkout_env::for_cwd(&path("wt-a")),
            vec![
                ("PORT".to_string(), "42000".to_string()),
                ("API_PORT".to_string(), "42001".to_string()),
            ]
        );
        // Applying again keeps them.
        let items = ws.assign_worktree_ports("wt-a", &specs, range, |_| true, &mut cx);
        assert!(items.iter().all(|item| item.state == ItemState::Skipped));
        assert_eq!(ports_of(&ws, "wt-a"), vec![42000, 42001]);

        // Removing a worktree frees its ports and its variables.
        ws.data.projects.retain(|project| project.id != "wt-a");
        sync.sync(ws.data());
        assert!(okena_terminal::checkout_env::for_cwd(&path("wt-a")).is_empty());
        let mut wt_c = project("wt-c", &path("wt-c"), Some("main"));
        wt_c.worktree_ports.clear();
        ws.data.projects.push(wt_c);
        ws.assign_worktree_ports("wt-c", &specs, range, |_| true, &mut cx);
        assert_eq!(ports_of(&ws, "wt-c"), vec![42000, 42001]);
        assert_eq!(ports_of(&ws, "wt-b"), vec![42002, 42003]);

        sync.sync(ws.data());
        ws.data.projects.clear();
        sync.sync(ws.data());
        assert!(okena_terminal::checkout_env::for_cwd(&path("wt-b")).is_empty());
        assert!(okena_terminal::checkout_env::for_cwd(&path("wt-c")).is_empty());
    }

    #[test]
    fn a_worktree_reads_its_setup_from_its_parent() {
        let dir = tempfile::tempdir().unwrap();
        let mut main = project("main", &dir.path().join("main"), None);
        main.worktree_setup.copy = vec![".env".into()];
        let ws = workspace(vec![
            main,
            project("wt", &dir.path().join("wt"), Some("main")),
        ]);
        assert_eq!(ws.worktree_setup_owner("wt").unwrap().id, "main");
        assert_eq!(ws.worktree_setup_owner("main").unwrap().id, "main");
        assert!(ws.worktree_setup_owner("gone").is_none());
    }

    #[test]
    fn a_bound_loopback_port_is_not_free() {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(!port_is_free(port));
        drop(listener);
        assert!(port_is_free(port));
    }
}
