//! A setup file: what a team's machines have in common, as one document.
//!
//! A team keeps one in a repository or passes it around; `okena setup apply`
//! hands it to the daemon, which turns it into a plan of [`SetupStep`]s and
//! applies them (`okena-daemon-core/src/machines/setup_apply.rs`). It holds
//! no secret and nothing personal: what differs per person is written as a
//! placeholder ([`resolve`]) that the machine fills in. It is data: it has no
//! hooks and nothing in it runs a command when it is applied.
//!
//! See `docs/reference/devbox.md` § Setup file.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::worktree_setup::WorktreeSetup;

/// The only `version` there is.
pub const VERSION: u32 = 1;

/// The placeholders a string under `automations` may carry.
pub const PLACEHOLDERS: [&str; 3] = ["github_login", "git_email", "git_name"];

/// The keys of a [`WorktreeSetup`]. Its serde drops a key it does not know,
/// so a setup file checks them itself.
const WORKTREE_SETUP_FIELDS: [&str; 5] = ["copy", "symlink", "hardlink", "ports", "secret_files"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupFile {
    /// [`VERSION`].
    pub version: u32,
    /// Where clones go. Unset is decided on the machine: `/data/repos` when
    /// `/data` exists and is writable, else `~/repos`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repos_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repositories: Vec<Repository>,
    #[serde(default, skip_serializing_if = "Agent::is_unset")]
    pub agent: Agent,
    #[serde(default, skip_serializing_if = "Tasks::is_unset")]
    pub tasks: Tasks,
    /// A patch for `settings.automations`: `enabled`, `intake`, `loops`,
    /// `auto_approve`, `jobs`, `main_pull`, `slack`, …. The daemon checks it
    /// against the settings it would become.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub automations: serde_json::Map<String, Value>,
}

/// A repository to clone and add as a project.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repository {
    /// What `git clone` takes: `https://`, `ssh://`, `git@host:path`,
    /// `file://` or an absolute path on the machine ([`check_url`]).
    pub url: String,
    /// The project's name. Unset is the directory's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The checkout's folder name under `repos_dir`. Unset is the one
    /// `git clone` would pick.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// Set on the project. Leave out when the repository's own `okena.yaml`
    /// carries it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "strict_worktree_setup"
    )]
    pub worktree_setup: Option<WorktreeSetup>,
}

/// The agent the machine launches: `harness.*` settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    /// `harness.agent_command`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// `harness.agents.claude.permission_mode`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// `--model <model>` in `harness.agents.<agent>.extra_args`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl Agent {
    pub fn is_unset(&self) -> bool {
        *self == Self::default()
    }
}

/// The team's task tracker.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tasks {
    /// The kind of connection to have, e.g. `linear`. Signing it in needs
    /// the person's key, so applying never does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

impl Tasks {
    pub fn is_unset(&self) -> bool {
        *self == Self::default()
    }
}

fn strict_worktree_setup<'de, D>(deserializer: D) -> Result<Option<WorktreeSetup>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    let Some(value) = Option::<Value>::deserialize(deserializer)? else {
        return Ok(None);
    };
    if let Some(object) = value.as_object()
        && let Some(unknown) = object
            .keys()
            .find(|key| !WORKTREE_SETUP_FIELDS.contains(&key.as_str()))
    {
        return Err(D::Error::custom(format!(
            "unknown field `{unknown}` in worktree_setup, expected one of {}",
            WORKTREE_SETUP_FIELDS.join(", ")
        )));
    }
    serde_json::from_value(value)
        .map(Some)
        .map_err(D::Error::custom)
}

impl SetupFile {
    /// Read and check a setup file given as JSON (the CLI turns YAML into
    /// it). Everything that can be refused without looking at a machine is
    /// refused here.
    pub fn from_json(value: Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or("a setup file is a mapping with a `version`")?;
        if object.contains_key("hooks") {
            return Err(
                "`hooks` is not accepted: a setup file is data, and applying one runs no command"
                    .into(),
            );
        }
        if !object.contains_key("version") {
            return Err(format!("`version: {VERSION}` is missing"));
        }
        let file: Self =
            serde_json::from_value(value).map_err(|e| format!("not a setup file: {e}"))?;
        file.validate()?;
        Ok(file)
    }

    /// The file as JSON, as `MachineSetupApply` carries it.
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// What [`Self::from_json`] checks after the shape. Call it on a value
    /// built in Rust before planning it.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != VERSION {
            return Err(format!(
                "version {} is not supported (this okena reads version {VERSION})",
                self.version
            ));
        }
        if let Some(dir) = &self.repos_dir
            && dir.trim().is_empty()
        {
            return Err("repos_dir is empty".into());
        }
        let mut keys: Vec<String> = Vec::new();
        for repository in &self.repositories {
            check_url(&repository.url)?;
            if let Some(dir) = &repository.dir {
                check_dir_name(dir).map_err(|e| format!("{}: {e}", repository.url))?;
            }
            if repository.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
                return Err(format!("{}: name is empty", repository.url));
            }
            if let Some(setup) = &repository.worktree_setup
                && let Some(problem) = setup.problems().into_iter().next()
            {
                return Err(format!("{}: worktree_setup: {problem}", repository.url));
            }
            let key = repo_key(&repository.url);
            if keys.contains(&key) {
                return Err(format!("{} is listed twice", repository.url));
            }
            keys.push(key);
        }
        for (what, value) in [
            ("agent.command", &self.agent.command),
            ("agent.permission_mode", &self.agent.permission_mode),
            ("agent.model", &self.agent.model),
            ("tasks.provider", &self.tasks.provider),
        ] {
            if value.as_deref().is_some_and(|v| v.trim().is_empty()) {
                return Err(format!("{what} is empty"));
            }
        }
        // One word: a command with arguments would be a way to run anything.
        if let Some(command) = &self.agent.command
            && command.split_whitespace().count() != 1
        {
            return Err("agent.command is one program, without arguments".into());
        }
        if let Some(model) = &self.agent.model
            && (model.starts_with('-') || model.split_whitespace().count() != 1)
        {
            return Err("agent.model is one model name".into());
        }
        check_automations(&self.automations)
    }
}

/// `automations` carries no `null` (a patch's `null` clears a key, which a
/// setup file does not do), no key that names a secret, and no two jobs of
/// one name.
fn check_automations(automations: &serde_json::Map<String, Value>) -> Result<(), String> {
    fn walk(value: &Value, path: &str) -> Result<(), String> {
        match value {
            Value::Null => Err(format!("{path} is null: leave the key out instead")),
            Value::Object(map) => {
                for (key, value) in map {
                    let at = format!("{path}.{key}");
                    if names_a_secret(key) {
                        return Err(format!(
                            "{at}: a setup file holds no secrets; the person enters those on the machine"
                        ));
                    }
                    walk(value, &at)?;
                }
                Ok(())
            }
            Value::Array(items) => items
                .iter()
                .enumerate()
                .try_for_each(|(i, item)| walk(item, &format!("{path}[{i}]"))),
            _ => Ok(()),
        }
    }
    for (key, value) in automations {
        if key == "hooks" {
            return Err("automations.hooks is not accepted: a setup file is data".into());
        }
        if names_a_secret(key) {
            return Err(format!("automations.{key}: a setup file holds no secrets"));
        }
        walk(value, &format!("automations.{key}"))?;
    }
    if let Some(jobs) = automations.get("jobs") {
        let jobs = jobs.as_array().ok_or("automations.jobs is a list")?;
        let mut names: Vec<&str> = Vec::new();
        for job in jobs {
            let name = job
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .ok_or("every job in automations.jobs has a name")?;
            if names.contains(&name) {
                return Err(format!("automations.jobs names {name:?} twice"));
            }
            names.push(name);
        }
    }
    Ok(())
}

/// Whether a key's name says its value is a credential.
pub fn names_a_secret(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["token", "secret", "password", "api_key", "apikey", "credential"]
        .iter()
        .any(|word| key.contains(word))
}

/// Refuse a URL `git clone` would treat as more than a place to fetch from.
///
/// Accepted: `https://`, `ssh://`, the scp form `user@host:path`, `file://`
/// and an absolute path on the machine. Refused: `http://` and `git://`
/// (nothing checks who answers), a remote helper (`ext::…` runs a command), a
/// URL with a password in it, a relative path, and anything git would read as
/// an option.
pub fn check_url(url: &str) -> Result<(), String> {
    let refuse = |why: &str| Err(format!("{url:?}: {why}"));
    if url.trim() != url || url.is_empty() {
        return refuse("a repository url is one word");
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return refuse("a repository url has no spaces");
    }
    if url.starts_with('-') {
        return refuse("not a repository url");
    }
    if url.contains("::") {
        return refuse("git remote helpers are not accepted");
    }
    if let Some((scheme, rest)) = url.split_once("://") {
        return match scheme.to_ascii_lowercase().as_str() {
            "https" | "ssh" => {
                let authority = rest.split('/').next().unwrap_or("");
                match authority.rsplit_once('@') {
                    Some((user, _)) if user.contains(':') => {
                        refuse("a url with a password in it is not accepted")
                    }
                    Some(_) if scheme.eq_ignore_ascii_case("https") => {
                        refuse("an https url with a user or token in it is not accepted")
                    }
                    _ if authority.is_empty() => refuse("no host"),
                    _ => Ok(()),
                }
            }
            "file" if rest.starts_with('/') => Ok(()),
            "file" => refuse("a file:// url names an absolute path"),
            "http" | "git" => refuse("use https:// or ssh://"),
            _ => refuse("accepted: https://, ssh://, user@host:path, file:// or an absolute path"),
        };
    }
    if url.starts_with('/') {
        return Ok(());
    }
    // scp form: `user@host:path`, the host before the first colon.
    match url.split_once(':') {
        Some((host, path)) if !host.is_empty() && !host.contains('/') && !path.is_empty() => Ok(()),
        _ => refuse("accepted: https://, ssh://, user@host:path, file:// or an absolute path"),
    }
}

/// A checkout's folder is one name, as `CloneProject` takes it.
fn check_dir_name(dir: &str) -> Result<(), String> {
    let plain = !dir.is_empty()
        && dir.trim() == dir
        && dir != "."
        && dir != ".."
        && !dir.contains(['/', '\\'])
        && !dir.starts_with('-');
    if plain {
        Ok(())
    } else {
        Err(format!("dir {dir:?} is not a single folder name"))
    }
}

/// What two URLs of one repository have in common: `host/path`, lower case,
/// without scheme, user, port-less scp colon, trailing slash or `.git`.
/// `git@example.com:acme/app.git` and `https://example.com/acme/app` agree.
pub fn repo_key(url: &str) -> String {
    let url = url.trim();
    let rest = match url.split_once("://") {
        Some(("file", path)) => return trim_repo_path(path).to_string(),
        Some((_, rest)) => {
            let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
            let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            format!("{host}/{path}")
        }
        None if url.starts_with('/') => return trim_repo_path(url).to_string(),
        None => match url.split_once(':') {
            Some((host, path)) => {
                let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
                format!("{host}/{}", path.trim_start_matches('/'))
            }
            None => url.to_string(),
        },
    };
    trim_repo_path(&rest).to_ascii_lowercase()
}

fn trim_repo_path(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.strip_suffix(".git").unwrap_or(path).trim_end_matches('/')
}

// ── Placeholders ─────────────────────────────────────────────────────────

/// Who the machine's person is, as far as the machine knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    /// The `gh` login.
    pub github_login: Option<String>,
    /// Global `user.email` of git.
    pub git_email: Option<String>,
    /// Global `user.name` of git.
    pub git_name: Option<String>,
}

impl Identity {
    fn get(&self, placeholder: &str) -> Option<&str> {
        let value = match placeholder {
            "github_login" => &self.github_login,
            "git_email" => &self.git_email,
            "git_name" => &self.git_name,
            _ => &None,
        };
        value.as_deref().map(str::trim).filter(|v| !v.is_empty())
    }

    /// Why a placeholder has no value, with what to do about it.
    pub fn missing_reason(placeholder: &str) -> &'static str {
        match placeholder {
            "github_login" => "{github_login}: gh is not logged in (gh auth login)",
            "git_email" => {
                "{git_email}: git has no user.email (git config --global user.email <email>)"
            }
            "git_name" => "{git_name}: git has no user.name (git config --global user.name <name>)",
            _ => "unknown placeholder",
        }
    }
}

/// Fill the placeholders of one string: `{github_login}`, `{git_email}`,
/// `{git_name}`. `{{` and `}}` are literal braces. Any other `{…}` is left
/// as written, since automation prompts have placeholders of their own.
/// `Err` names the placeholders the machine has no value for.
pub fn resolve(text: &str, identity: &Identity) -> Result<String, Vec<&'static str>> {
    let mut out = String::with_capacity(text.len());
    let mut missing: Vec<&'static str> = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if let Some(after) = tail.strip_prefix("{{") {
            out.push('{');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("}}") {
            out.push('}');
            rest = after;
        } else if let Some(name) = PLACEHOLDERS
            .iter()
            .find(|name| tail[1..].starts_with(**name) && tail[1 + name.len()..].starts_with('}'))
            .filter(|_| tail.starts_with('{'))
        {
            match identity.get(name) {
                Some(value) => out.push_str(value),
                None if !missing.contains(name) => missing.push(name),
                None => {}
            }
            rest = &tail[name.len() + 2..];
        } else {
            out.push_str(&tail[..1]);
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    if missing.is_empty() {
        Ok(out)
    } else {
        Err(missing)
    }
}

/// Write `text` so that [`resolve`] gives it back: doubled braces and the
/// three placeholders are escaped, everything else stays readable.
pub fn escape(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut closes_placeholder = false;
    while i < chars.len() {
        let c = chars[i];
        if c != '{' && c != '}' {
            out.push(c);
            i += 1;
            continue;
        }
        let run = chars[i..].iter().take_while(|x| **x == c).count();
        let after: String = chars[i + run..].iter().collect();
        let placeholder = PLACEHOLDERS
            .iter()
            .find(|name| after.starts_with(**name) && after[name.len()..].starts_with('}'))
            .filter(|_| c == '{');
        // A lone brace reads as itself; a run of two or more would be read
        // as escapes, so it is doubled. The braces around a placeholder's
        // name are doubled on both sides, so it is written `{{name}}`.
        let doubled = run >= 2 || placeholder.is_some() || closes_placeholder;
        closes_placeholder = false;
        for _ in 0..(if doubled { run * 2 } else { run }) {
            out.push(c);
        }
        i += run;
        if let Some(name) = placeholder {
            out.push_str(name);
            i += name.len();
            closes_placeholder = true;
        }
    }
    out
}

/// [`resolve`] over every string value of a JSON tree (keys are left alone).
pub fn resolve_value(value: &Value, identity: &Identity) -> Result<Value, Vec<&'static str>> {
    let mut missing: Vec<&'static str> = Vec::new();
    let resolved = map_strings(value, &mut |text| match resolve(text, identity) {
        Ok(text) => text,
        Err(names) => {
            for name in names {
                if !missing.contains(&name) {
                    missing.push(name);
                }
            }
            text.to_string()
        }
    });
    if missing.is_empty() {
        Ok(resolved)
    } else {
        Err(missing)
    }
}

/// A copy of `value` with every string value passed through `f`.
pub fn map_strings(value: &Value, f: &mut dyn FnMut(&str) -> String) -> Value {
    match value {
        Value::String(text) => Value::String(f(text)),
        Value::Array(items) => Value::Array(items.iter().map(|item| map_strings(item, f)).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), map_strings(item, f)))
                .collect(),
        ),
        other => other.clone(),
    }
}

// ── The plan ─────────────────────────────────────────────────────────────

/// Where one step of a plan stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    /// Applying will do it.
    Todo,
    /// The machine already has it, or applying did it.
    Done,
    /// It cannot be done until the person does what `detail` says.
    Blocked,
    /// Applying tried and it did not work; `detail` is the error.
    Failed,
    /// Not done, and nothing to do about it: `detail` says why.
    Skipped,
}

impl StepState {
    /// The word on the wire and in the CLI's output.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::Done => "done",
            Self::Blocked => "blocked",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
        }
    }
}

/// One step of applying a setup file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupStep {
    /// Stable within a plan: `repositories.<name>`, `agent.command`,
    /// `tasks.provider`, `automations.<key>`, `automations.jobs.<name>`.
    pub id: String,
    /// `repository`, `worktree_setup`, `agent`, `tasks`, `automations` or
    /// `job`. A caller that adds steps of its own names its own kinds.
    pub kind: String,
    /// What the step is, to a person.
    pub title: String,
    /// What it does, what it replaces, or why it cannot be done.
    #[serde(default)]
    pub detail: String,
    pub state: StepState,
}

impl SetupStep {
    pub fn new(
        id: impl Into<String>,
        kind: impl Into<String>,
        title: impl Into<String>,
        detail: impl Into<String>,
        state: StepState,
    ) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
            title: title.into(),
            detail: detail.into(),
            state,
        }
    }
}

/// The reply of `MachineSetupApply`: the steps in the order they run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupPlan {
    pub steps: Vec<SetupStep>,
}

impl SetupPlan {
    /// No step is `failed` or `blocked`.
    pub fn ok(&self) -> bool {
        !self
            .steps
            .iter()
            .any(|step| matches!(step.state, StepState::Failed | StepState::Blocked))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn alice() -> Identity {
        Identity {
            github_login: Some("alice".into()),
            git_email: Some("alice@example.com".into()),
            git_name: Some("Alice Example".into()),
        }
    }

    #[test]
    fn reads_a_full_file() {
        let file = SetupFile::from_json(json!({
            "version": 1,
            "repos_dir": "~/code",
            "repositories": [
                {"url": "https://example.com/acme/app.git", "name": "app", "dir": "app-main",
                 "worktree_setup": {"copy": [".env"], "ports": [{"name": "web", "env": "PORT"}]}},
                {"url": "git@example.com:acme/docs.git"}
            ],
            "agent": {"command": "claude", "permission_mode": "auto", "model": "sonnet"},
            "tasks": {"provider": "linear"},
            "automations": {
                "auto_approve": {"enabled": true, "authors": ["bob", "{github_login}"]},
                "slack": {"dm_user": "{git_email}"},
                "jobs": [{"name": "Morning brief", "project": "app"}]
            }
        }))
        .expect("parses");
        assert_eq!(file.repositories.len(), 2);
        assert_eq!(file.repositories[0].dir.as_deref(), Some("app-main"));
        assert_eq!(
            file.repositories[0].worktree_setup.as_ref().map(|s| s.copy.clone()),
            Some(vec![".env".to_string()])
        );
        assert_eq!(file.agent.model.as_deref(), Some("sonnet"));
        // What it serializes to reads back the same.
        assert_eq!(SetupFile::from_json(file.to_json()).expect("round trip"), file);
    }

    #[test]
    fn the_smallest_file_is_a_version() {
        let file = SetupFile::from_json(json!({"version": 1})).expect("parses");
        assert_eq!(file.to_json(), json!({"version": 1}));
    }

    #[test]
    fn refuses_what_it_does_not_know() {
        let refused = |value: Value| SetupFile::from_json(value).expect_err("refused");
        assert!(refused(json!({"version": 1, "repos": []})).contains("unknown field `repos`"));
        assert!(refused(json!({"version": 1, "hooks": {"on_project_open": "x"}})).contains("hooks"));
        assert!(refused(json!({"version": 2})).contains("version 2"));
        assert!(refused(json!({"repositories": []})).contains("version"));
        assert!(refused(json!([])).contains("mapping"));
        assert!(
            refused(json!({"version": 1, "repositories": [{"url": "https://example.com/a/b", "branch": "x"}]}))
                .contains("unknown field `branch`")
        );
        assert!(
            refused(json!({"version": 1, "agent": {"args": ["-x"]}})).contains("unknown field `args`")
        );
        // A key `WorktreeSetup` would drop without a word.
        assert!(
            refused(json!({"version": 1, "repositories": [
                {"url": "https://example.com/a/b", "worktree_setup": {"symlinks": ["x"]}}]}))
            .contains("symlinks")
        );
        // A setup that escapes the repository.
        assert!(
            refused(json!({"version": 1, "repositories": [
                {"url": "https://example.com/a/b", "worktree_setup": {"copy": ["../x"]}}]}))
            .contains("worktree_setup")
        );
    }

    #[test]
    fn worktree_setup_fields_are_all_known() {
        use crate::worktree_setup::{PortSpec, SecretFile};
        let full = WorktreeSetup {
            copy: vec!["a".into()],
            symlink: vec!["b".into()],
            hardlink: vec!["c".into()],
            ports: vec![PortSpec {
                name: "web".into(),
                env: "PORT".into(),
            }],
            secret_files: vec![SecretFile {
                vault: "v".into(),
                item: "i".into(),
                field: "f".into(),
                dest: "d".into(),
            }],
        };
        let value = serde_json::to_value(&full).expect("serializes");
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        let mut known = WORKTREE_SETUP_FIELDS.to_vec();
        known.sort_unstable();
        // A field added to `WorktreeSetup` has to be added to the list.
        assert_eq!(keys, known);
    }

    #[test]
    fn refuses_secrets_nulls_and_commands() {
        let refused = |value: Value| SetupFile::from_json(value).expect_err("refused");
        assert!(
            refused(json!({"version": 1, "automations": {"slack": {"bot_token": "xoxb-1"}}}))
                .contains("no secrets")
        );
        assert!(
            refused(json!({"version": 1, "automations": {"intake": {"teams": null}}}))
                .contains("null")
        );
        assert!(
            refused(json!({"version": 1, "automations": {"jobs": [{"name": "a"}, {"name": "a"}]}}))
                .contains("twice")
        );
        assert!(
            refused(json!({"version": 1, "automations": {"jobs": [{"project": "a"}]}}))
                .contains("name")
        );
        assert!(
            refused(json!({"version": 1, "agent": {"command": "claude --dangerously-skip-permissions"}}))
                .contains("one program")
        );
        assert!(refused(json!({"version": 1, "agent": {"model": "--flag"}})).contains("model"));
        assert!(
            refused(json!({"version": 1, "repositories": [
                {"url": "https://example.com/a/b"}, {"url": "git@example.com:a/b.git"}]}))
            .contains("twice")
        );
        assert!(
            refused(json!({"version": 1, "repositories": [{"url": "https://example.com/a/b", "dir": "../b"}]}))
                .contains("folder name")
        );
    }

    #[test]
    fn url_rules() {
        for ok in [
            "https://example.com/acme/app.git",
            "ssh://git@example.com/acme/app.git",
            "ssh://git@example.com:2222/acme/app",
            "git@example.com:acme/app.git",
            "file:///srv/git/app.git",
            "/srv/git/app.git",
        ] {
            assert_eq!(check_url(ok), Ok(()), "{ok}");
        }
        for bad in [
            "",
            " https://example.com/a/b",
            "http://example.com/acme/app.git",
            "git://example.com/acme/app.git",
            "ext::sh -c 'touch /tmp/x'",
            "ext::sh",
            "--upload-pack=touch",
            "https://alice:hunter2@example.com/acme/app.git",
            "https://token@example.com/acme/app.git",
            "ssh://git:pw@example.com/acme/app.git",
            "file://relative/path",
            "relative/path",
            "acme/app",
            "ftp://example.com/app",
            "https:///nohost",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn two_urls_of_one_repository_share_a_key() {
        let key = repo_key("https://example.com/acme/app");
        for same in [
            "https://example.com/acme/app.git",
            "https://Example.com/Acme/App/",
            "git@example.com:acme/app.git",
            "ssh://git@example.com/acme/app.git",
        ] {
            assert_eq!(repo_key(same), key, "{same}");
        }
        assert_ne!(repo_key("https://example.com/acme/app2"), key);
        assert_eq!(repo_key("file:///srv/git/app.git"), repo_key("/srv/git/app"));
    }

    #[test]
    fn placeholders_resolve() {
        let me = alice();
        assert_eq!(resolve("{github_login}", &me).as_deref(), Ok("alice"));
        assert_eq!(
            resolve("{git_name} <{git_email}>", &me).as_deref(),
            Ok("Alice Example <alice@example.com>")
        );
        // Literal braces, and placeholders that are not a setup file's.
        assert_eq!(resolve("{{github_login}}", &me).as_deref(), Ok("{github_login}"));
        assert_eq!(resolve("run {>brief} for {job}", &me).as_deref(), Ok("run {>brief} for {job}"));
        assert_eq!(resolve("a { b } c", &me).as_deref(), Ok("a { b } c"));
        assert_eq!(resolve("{{{git_email}}}", &me).as_deref(), Ok("{alice@example.com}"));
    }

    #[test]
    fn an_unresolved_placeholder_is_named() {
        let nobody = Identity::default();
        assert_eq!(
            resolve("{github_login} and {git_email} and {github_login}", &nobody),
            Err(vec!["github_login", "git_email"])
        );
        // A blank value is no value.
        let blank = Identity {
            git_email: Some("  ".into()),
            ..Identity::default()
        };
        assert_eq!(resolve("{git_email}", &blank), Err(vec!["git_email"]));
        assert_eq!(
            resolve_value(&json!({"a": ["{git_name}"], "b": "{{git_name}}"}), &nobody),
            Err(vec!["git_name"])
        );
        assert!(Identity::missing_reason("github_login").contains("gh auth login"));
    }

    #[test]
    fn escape_is_undone_by_resolve() {
        let me = alice();
        for text in [
            "plain",
            "{job} in {project}",
            "{>morning-brief}",
            "{github_login}",
            "{{github_login}}",
            "{{{git_email}}}",
            "{git_email}}",
            "{{literal}}",
            "a { b } c }} d {{",
            "}{",
            "{{{{",
            "json: {\"a\": {\"b\": 1}}",
        ] {
            assert_eq!(resolve(&escape(text), &me).as_deref(), Ok(text), "{text}");
        }
        // What needs no escape stays readable.
        assert_eq!(escape("{job} in {project}"), "{job} in {project}");
        assert_eq!(escape("{github_login}"), "{{github_login}}");
    }

    #[test]
    fn resolve_value_leaves_keys_alone() {
        let value = json!({"{git_email}": "{git_email}", "n": 1, "list": ["{github_login}", true]});
        assert_eq!(
            resolve_value(&value, &alice()),
            Ok(json!({"{git_email}": "alice@example.com", "n": 1, "list": ["alice", true]}))
        );
    }

    #[test]
    fn a_plan_is_ok_without_failed_or_blocked_steps() {
        let plan = |states: &[StepState]| SetupPlan {
            steps: states
                .iter()
                .map(|state| SetupStep::new("id", "kind", "title", "", *state))
                .collect(),
        };
        use StepState::{Blocked, Done, Failed, Skipped, Todo};
        assert!(plan(&[]).ok());
        assert!(plan(&[Done, Todo, Skipped]).ok());
        assert!(!plan(&[Done, Failed]).ok());
        assert!(!plan(&[Blocked]).ok());
        for state in [Todo, Done, Blocked, Failed, Skipped] {
            assert_eq!(serde_json::to_value(state).expect("serialize"), state.as_str());
        }
    }
}
