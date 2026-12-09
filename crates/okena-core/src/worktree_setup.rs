//! What a fresh git worktree needs before work can start in it: files brought
//! over from the main checkout, a port of its own, secret files.
//!
//! Pure data and the rules over it. Two places hold a [`WorktreeSetup`]: the
//! repository (`worktree_setup:` in `okena.yaml`) and the project
//! (`workspace.json`). [`WorktreeSetup::effective`] merges them per field.
//! Applying one is `okena-workspace`'s `worktree_setup` module. See
//! `docs/reference/worktrees.md`.

use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

/// Declarative setup of a new worktree. Every field defaults to empty.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeSetup {
    /// Paths, relative to the repository root, copied from the main checkout.
    /// A directory is copied recursively.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copy: Vec<String>,
    /// Paths symlinked to the main checkout's. A directory is one link.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symlink: Vec<String>,
    /// Paths hardlinked to the main checkout's. A directory is recreated and
    /// its files linked one by one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hardlink: Vec<String>,
    /// Ports the worktree gets for itself, each exported under its `env`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<PortSpec>,
    /// Files whose content comes from a secret store.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secret_files: Vec<SecretFile>,
}

/// A named port and the environment variable that carries its number.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortSpec {
    pub name: String,
    pub env: String,
}

/// One field of one item of one vault, written to `dest` (relative to the
/// repository root).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretFile {
    pub vault: String,
    pub item: String,
    pub field: String,
    pub dest: String,
}

/// A port handed to one worktree. Kept on the worktree's project, so it
/// survives restarts and is released with the worktree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssignedPort {
    pub name: String,
    pub env: String,
    pub port: u16,
}

/// The ports worktrees are given, both ends included.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortRange {
    #[serde(default = "default_port_start")]
    pub start: u16,
    #[serde(default = "default_port_end")]
    pub end: u16,
}

fn default_port_start() -> u16 {
    41000
}

fn default_port_end() -> u16 {
    49999
}

impl PortRange {
    /// Left out of `settings.json` while it is the default.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for PortRange {
    fn default() -> Self {
        Self {
            start: default_port_start(),
            end: default_port_end(),
        }
    }
}

/// Where a field of the effective setup comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupSource {
    Project,
    Repository,
    /// Neither sets it.
    None,
}

/// The source of each field of an effective setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupSources {
    pub copy: SetupSource,
    pub symlink: SetupSource,
    pub hardlink: SetupSource,
    pub ports: SetupSource,
    pub secret_files: SetupSource,
}

fn pick<T: Clone>(project: &[T], repository: &[T]) -> (Vec<T>, SetupSource) {
    if !project.is_empty() {
        (project.to_vec(), SetupSource::Project)
    } else if !repository.is_empty() {
        (repository.to_vec(), SetupSource::Repository)
    } else {
        (Vec::new(), SetupSource::None)
    }
}

impl WorktreeSetup {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Merge per field: the project's value when it is non-empty, else the
    /// repository's.
    pub fn effective(project: &Self, repository: &Self) -> (Self, SetupSources) {
        let (copy, copy_source) = pick(&project.copy, &repository.copy);
        let (symlink, symlink_source) = pick(&project.symlink, &repository.symlink);
        let (hardlink, hardlink_source) = pick(&project.hardlink, &repository.hardlink);
        let (ports, ports_source) = pick(&project.ports, &repository.ports);
        let (secret_files, secret_files_source) =
            pick(&project.secret_files, &repository.secret_files);
        (
            Self {
                copy,
                symlink,
                hardlink,
                ports,
                secret_files,
            },
            SetupSources {
                copy: copy_source,
                symlink: symlink_source,
                hardlink: hardlink_source,
                ports: ports_source,
                secret_files: secret_files_source,
            },
        )
    }

    /// Every problem in this setup, one line each. Empty when it is valid.
    /// Used to refuse a project's setup outright; a repository's setup is
    /// applied item by item instead, so one bad line does not drop the rest.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let paths = [
            ("copy", &self.copy),
            ("symlink", &self.symlink),
            ("hardlink", &self.hardlink),
        ];
        for (field, list) in paths {
            for path in list {
                if let Err(error) = validate_relative_path(path) {
                    problems.push(format!("{field}: {error}"));
                }
            }
        }
        for secret in &self.secret_files {
            if let Err(error) = validate_relative_path(&secret.dest) {
                problems.push(format!("secret_files: {error}"));
            }
        }
        let mut seen_names: Vec<&str> = Vec::new();
        let mut seen_envs: Vec<&str> = Vec::new();
        for port in &self.ports {
            if let Err(error) = validate_port_spec(port) {
                problems.push(format!("ports: {error}"));
            }
            if seen_names.contains(&port.name.as_str()) {
                problems.push(format!("ports: '{}' is named twice", port.name));
            }
            if seen_envs.contains(&port.env.as_str()) {
                problems.push(format!("ports: {} is exported twice", port.env));
            }
            seen_names.push(&port.name);
            seen_envs.push(&port.env);
        }
        problems
    }
}

/// Accept a path that stays inside the repository: relative, and with no `..`
/// component. Refuses the repository root itself (`""`, `"."`) too, since no
/// item means "the whole checkout".
pub fn validate_relative_path(path: &str) -> Result<(), String> {
    if path.trim().is_empty() {
        return Err("an empty path".to_string());
    }
    // A Windows-style absolute path is refused on every platform, so a setup
    // committed to a repository means the same thing everywhere.
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if drive || path.starts_with('/') || path.starts_with('\\') {
        return Err(format!("'{path}' is an absolute path"));
    }
    let mut named = false;
    for component in Path::new(path).components() {
        match component {
            Component::Normal(_) => named = true,
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(format!("'{path}' leaves the repository ('..')"));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!("'{path}' is an absolute path"));
            }
        }
    }
    if path.split(['/', '\\']).any(|part| part == "..") {
        return Err(format!("'{path}' leaves the repository ('..')"));
    }
    if !named {
        return Err(format!("'{path}' names the repository root"));
    }
    Ok(())
}

/// A port needs a name and an `env` a shell can export.
pub fn validate_port_spec(port: &PortSpec) -> Result<(), String> {
    if port.name.trim().is_empty() {
        return Err("a port without a name".to_string());
    }
    let mut chars = port.env.chars();
    let valid = matches!(chars.next(), Some(first) if first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        return Err(format!(
            "port '{}': '{}' is not a valid environment variable name",
            port.name, port.env
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(name: &str, env: &str) -> PortSpec {
        PortSpec {
            name: name.into(),
            env: env.into(),
        }
    }

    #[test]
    fn paths_that_leave_the_repository_are_refused() {
        for bad in [
            "",
            ".",
            "./",
            "/etc/passwd",
            "../sibling/.env",
            "a/../../b",
            "a/..",
            "..\\up",
            "C:\\Users\\x",
            "\\\\server\\share",
        ] {
            assert!(validate_relative_path(bad).is_err(), "accepted {bad:?}");
        }
        for good in [
            ".env",
            "./.env",
            "apps/web/.env.local",
            "node_modules",
            "a..b",
        ] {
            assert!(validate_relative_path(good).is_ok(), "refused {good:?}");
        }
    }

    #[test]
    fn the_project_value_wins_per_field_when_it_is_set() {
        let repository = WorktreeSetup {
            copy: vec![".env".into()],
            symlink: vec!["node_modules".into()],
            ports: vec![port("web", "PORT")],
            ..Default::default()
        };
        let project = WorktreeSetup {
            copy: vec![".env.local".into()],
            hardlink: vec!["cache".into()],
            ..Default::default()
        };
        let (effective, sources) = WorktreeSetup::effective(&project, &repository);
        assert_eq!(effective.copy, vec![".env.local".to_string()]);
        assert_eq!(effective.symlink, vec!["node_modules".to_string()]);
        assert_eq!(effective.hardlink, vec!["cache".to_string()]);
        assert_eq!(effective.ports, vec![port("web", "PORT")]);
        assert!(effective.secret_files.is_empty());
        assert_eq!(sources.copy, SetupSource::Project);
        assert_eq!(sources.symlink, SetupSource::Repository);
        assert_eq!(sources.hardlink, SetupSource::Project);
        assert_eq!(sources.ports, SetupSource::Repository);
        assert_eq!(sources.secret_files, SetupSource::None);
    }

    #[test]
    fn a_setup_round_trips_and_every_field_is_optional() {
        let empty: WorktreeSetup = serde_json::from_str("{}").unwrap();
        assert!(empty.is_empty());
        assert_eq!(serde_json::to_string(&empty).unwrap(), "{}");

        let json = r#"{
            "copy": [".env"],
            "symlink": ["node_modules"],
            "hardlink": ["vendor"],
            "ports": [{"name": "web", "env": "PORT"}],
            "secret_files": [
                {"vault": "team", "item": "api", "field": "env", "dest": "apps/api/.env"}
            ]
        }"#;
        let setup: WorktreeSetup = serde_json::from_str(json).unwrap();
        assert_eq!(setup.secret_files[0].dest, "apps/api/.env");
        let again: WorktreeSetup =
            serde_json::from_str(&serde_json::to_string(&setup).unwrap()).unwrap();
        assert_eq!(again, setup);
        assert!(setup.problems().is_empty());
    }

    #[test]
    fn problems_name_bad_paths_ports_and_secret_destinations() {
        let setup = WorktreeSetup {
            copy: vec!["../outside".into()],
            ports: vec![
                port("web", "PORT"),
                port("web", "1BAD"),
                port("api", "PORT"),
            ],
            secret_files: vec![SecretFile {
                vault: "team".into(),
                item: "api".into(),
                field: "env".into(),
                dest: "/abs/.env".into(),
            }],
            ..Default::default()
        };
        let problems = setup.problems().join("\n");
        assert!(problems.contains("copy: '../outside' leaves the repository"));
        assert!(problems.contains("secret_files: '/abs/.env' is an absolute path"));
        assert!(problems.contains("'1BAD' is not a valid environment variable name"));
        assert!(problems.contains("'web' is named twice"));
        assert!(problems.contains("PORT is exported twice"));
    }

    #[test]
    fn the_port_range_defaults_when_left_out() {
        let range: PortRange = serde_json::from_str("{}").unwrap();
        assert_eq!((range.start, range.end), (41000, 49999));
    }
}
