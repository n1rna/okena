//! Secret files (`docs/reference/worktrees.md` § Secret files): the provider
//! behind `okena_workspace::worktree_setup::SecretFileProvider`. It reads one
//! field of a 1Password item with a service-account token and writes it to a
//! file in a checkout.
//!
//! The token is the daemon secret `onepassword_token`
//! (`automations_secrets.json`). It reaches a child process through its
//! environment only, and neither it nor a secret's contents are ever logged or
//! put in a reply. Two ways to read, the first available used: the `op` CLI
//! when it is on `PATH`, else the 1Password Python SDK through the embedded
//! `secret_file_read.py`. Everything here blocks: call it from the blocking
//! pool.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use okena_core::worktree_setup::SecretFile;
use okena_workspace::settings::SecretsSettings;
use okena_workspace::worktree_setup::{SecretFetch, SecretFileProvider};

use crate::automations::integrations::{self, ONEPASSWORD_TOKEN};

/// The variable both the `op` CLI and the helper read the token from.
const TOKEN_ENV: &str = "OP_SERVICE_ACCOUNT_TOKEN";

/// The field read when a secret file names none: the item's note body.
pub const DEFAULT_FIELD: &str = "notesPlain";

/// The interpreter of the venv a cmd-twr devbox image ships.
const VENV_PYTHON: &str = "/app/.venv/bin/python";

/// The interpreter looked up on `PATH` last.
const PATH_PYTHON: &str = "python3";

/// One secret may take this long to arrive.
const FETCH_TIMEOUT: Duration = Duration::from_secs(15);

/// An interpreter has this long to import the SDK.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

const PROBE_SCRIPT: &str = "import onepassword.client";

const HELPER: &str = include_str!("secret_file_read.py");
const HELPER_FILE: &str = "secret_file_read.py";

/// How a person sets the token. They run it themselves: the token never goes
/// through an agent's conversation.
pub const SET_TOKEN_HINT: &str = r#"okena action '{"action":"automations_set_secret","name":"onepassword_token","value":"<token>"}'"#;

/// How a person gets a provider.
pub const PROVIDER_HINT: &str = "install the 1Password CLI (`op`) on PATH, or `pip install onepassword-sdk` and name that interpreter: okena settings set secrets.python <path>";

/// What was reported for an existing file that already holds the secret.
pub const UNCHANGED: &str = "unchanged";

/// Everything the provider depends on, so tests run it on fake executables.
#[derive(Clone, Debug)]
pub struct Config {
    /// The service-account token, when one is set.
    token: Option<String>,
    /// `settings.secrets.python`.
    pub python: Option<String>,
    /// The `PATH` that `op` and `python3` are looked up on.
    pub path: Option<OsString>,
    pub venv_python: PathBuf,
    /// Where the embedded helper is written before it is run.
    pub helper_dir: PathBuf,
    pub fetch_timeout: Duration,
    pub probe_timeout: Duration,
}

impl Config {
    /// This machine: the token from the profile's secrets, the daemon's
    /// `PATH`. Reads a file.
    pub fn system(settings: &SecretsSettings) -> Self {
        let helper_dir = okena_core::profiles::try_current()
            .map(|profile| profile.root.clone())
            .unwrap_or_else(std::env::temp_dir);
        Self {
            token: integrations::secret(ONEPASSWORD_TOKEN),
            python: settings
                .python
                .as_deref()
                .map(str::trim)
                .filter(|python| !python.is_empty())
                .map(str::to_string),
            path: std::env::var_os("PATH"),
            venv_python: PathBuf::from(VENV_PYTHON),
            helper_dir,
            fetch_timeout: FETCH_TIMEOUT,
            probe_timeout: PROBE_TIMEOUT,
        }
    }

    pub fn has_token(&self) -> bool {
        self.token.is_some()
    }

    /// Only the Unix-only secret sync test uses it.
    #[cfg(all(test, unix))]
    pub(crate) fn without_token(mut config: Self) -> Self {
        config.token = None;
        config
    }
}

/// What reads a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Backend {
    /// The `op` CLI.
    Op(PathBuf),
    /// An interpreter that can import the `onepassword` SDK.
    Python(PathBuf),
}

impl Backend {
    pub fn describe(&self) -> String {
        match self {
            Backend::Op(op) => format!("the op CLI ({})", op.display()),
            Backend::Python(python) => {
                format!("the 1Password Python SDK ({})", python.display())
            }
        }
    }
}

/// The first provider this machine has: `op` on `PATH`, else the first
/// interpreter of `secrets.python`, the devbox venv and `python3` that imports
/// the SDK within the probe timeout. `Err` says what is missing and how to
/// fix it.
pub fn detect(config: &Config) -> Result<Backend, String> {
    if let Some(op) = find_program("op", config.path.as_deref()) {
        return Ok(Backend::Op(op));
    }
    let mut tried = Vec::new();
    for candidate in python_candidates(config) {
        tried.push(candidate.clone());
        let Some(python) = find_program(&candidate, config.path.as_deref()) else {
            continue;
        };
        let mut command = okena_core::process::command(&python.to_string_lossy());
        command.args(["-c", PROBE_SCRIPT]);
        let imported =
            okena_core::process::safe_output_with_timeout(&mut command, config.probe_timeout)
                .is_ok_and(|output| output.status.success());
        if imported {
            return Ok(Backend::Python(python));
        }
    }
    Err(format!(
        "not fetched: no 1Password provider on this machine: `op` is not on PATH, and no Python that imports the `onepassword` SDK was found (tried {}). To fix: {PROVIDER_HINT}",
        tried.join(", ")
    ))
}

/// The interpreters probed, in order.
fn python_candidates(config: &Config) -> Vec<String> {
    let mut candidates: Vec<String> = Vec::new();
    candidates.extend(config.python.clone());
    candidates.push(config.venv_python.to_string_lossy().into_owned());
    candidates.push(PATH_PYTHON.to_string());
    candidates.dedup();
    candidates
}

/// `program` itself when it is a path to an executable, else the first
/// executable of that name on `path`.
fn find_program(program: &str, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    if program.contains(['/', '\\']) {
        let candidate = PathBuf::from(program);
        return is_executable(&candidate).then_some(candidate);
    }
    path.into_iter()
        .flat_map(std::env::split_paths)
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

/// Whether secret files can be fetched here, for the setup checklist.
#[derive(Clone, Debug)]
pub struct Availability {
    pub token: bool,
    /// What fetches ([`Backend::describe`]), or what is missing.
    pub provider: Result<String, String>,
}

/// Blocking: may probe interpreters.
pub fn availability(config: &Config) -> Availability {
    Availability {
        token: config.has_token(),
        provider: detect(config).map(|backend| backend.describe()),
    }
}

/// The 1Password provider. One per setup applied: the provider is looked for
/// once, on the first secret.
pub struct OnePassword {
    config: Config,
    backend: OnceLock<Result<Backend, String>>,
}

impl OnePassword {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            backend: OnceLock::new(),
        }
    }

    /// The provider of this machine. Reads the token from the profile.
    pub fn system(settings: &SecretsSettings) -> Self {
        Self::new(Config::system(settings))
    }

    /// The field's bytes, or why they could not be read. The reason never
    /// holds the token or any output the provider printed on stdout.
    fn read(&self, backend: &Backend, token: &str, secret: &SecretFile) -> Result<Vec<u8>, String> {
        let field = field_of(secret);
        let mut command = match backend {
            Backend::Op(op) => {
                let mut command = okena_core::process::command(&op.to_string_lossy());
                command.args(["read", "--no-newline", &reference(secret)]);
                command
            }
            Backend::Python(python) => {
                let helper = self.ensure_helper()?;
                let mut command = okena_core::process::command(&python.to_string_lossy());
                command
                    .arg(helper)
                    .args([secret.vault.as_str(), secret.item.as_str(), field])
                    .env("OKENA_VERSION", env!("CARGO_PKG_VERSION"));
                command
            }
        };
        // The token travels in the child's environment only: an argument
        // would show in the process list and in the command audit log.
        command.env(TOKEN_ENV, token);
        let timeout = self.config.fetch_timeout;
        match okena_core::process::safe_output_with_timeout(&mut command, timeout) {
            Ok(output) if output.status.success() => {
                if output.stdout.is_empty() {
                    Err("the field is empty".to_string())
                } else {
                    Ok(output.stdout)
                }
            }
            Ok(output) => Err(failure_reason(&output, token)),
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => Err(format!(
                "no answer within {}",
                crate::machines::format_duration(timeout)
            )),
            Err(e) => Err(e.to_string()),
        }
    }

    /// The embedded helper as a file the interpreter can run, rewritten when
    /// it differs from the one this build carries.
    fn ensure_helper(&self) -> Result<PathBuf, String> {
        let path = self.config.helper_dir.join(HELPER_FILE);
        if std::fs::read_to_string(&path).is_ok_and(|text| text == HELPER) {
            return Ok(path);
        }
        write_private_atomic(&path, HELPER.as_bytes())
            .map_err(|e| format!("could not write the helper script: {e}"))?;
        Ok(path)
    }
}

impl SecretFileProvider for OnePassword {
    fn fetch(&self, secret: &SecretFile, dest: &Path) -> SecretFetch {
        if let Err(reason) = validate_reference(secret) {
            return SecretFetch::Failed(reason);
        }
        let Some(token) = self.config.token.as_deref() else {
            return SecretFetch::NotFetched(format!(
                "not fetched: no 1Password service-account token on this machine. Set one yourself: {SET_TOKEN_HINT}"
            ));
        };
        let backend = match self.backend.get_or_init(|| detect(&self.config)) {
            Ok(backend) => backend,
            Err(missing) => return SecretFetch::NotFetched(missing.clone()),
        };
        let reference = reference(secret);
        let bytes = match self.read(backend, token, secret) {
            Ok(bytes) => bytes,
            Err(reason) => return SecretFetch::Failed(format!("{reference}: {reason}")),
        };
        match write_secret(dest, &bytes) {
            Ok(true) => SecretFetch::Written,
            Ok(false) => SecretFetch::NotFetched(UNCHANGED.to_string()),
            Err(reason) => SecretFetch::Failed(format!("{reference}: {reason}")),
        }
    }
}

fn field_of(secret: &SecretFile) -> &str {
    match secret.field.trim() {
        "" => DEFAULT_FIELD,
        field => field,
    }
}

/// `op://<vault>/<item>/<field>`, what both providers resolve.
fn reference(secret: &SecretFile) -> String {
    format!(
        "op://{}/{}/{}",
        secret.vault.trim(),
        secret.item.trim(),
        field_of(secret)
    )
}

/// A reference has three parts split by `/`, so none of them may hold one.
fn validate_reference(secret: &SecretFile) -> Result<(), String> {
    for (part, value) in [
        ("vault", &secret.vault),
        ("item", &secret.item),
        ("field", &secret.field),
    ] {
        if part != "field" && value.trim().is_empty() {
            return Err(format!("the secret file names no {part}"));
        }
        if value.contains('/') {
            return Err(format!(
                "the {part} '{value}' has a '/' in it: use its 1Password ID instead of its name"
            ));
        }
    }
    Ok(())
}

/// Why a provider failed: the last line it printed on stderr, without the
/// token, or its exit status. Never anything from stdout.
fn failure_reason(output: &std::process::Output, token: &str) -> String {
    const LIMIT: usize = 240;
    let stderr = String::from_utf8_lossy(&output.stderr).replace(token, "<token>");
    let line = stderr.lines().rev().map(str::trim).find(|l| !l.is_empty());
    match line {
        Some(line) => line.chars().take(LIMIT).collect(),
        None => match output.status.code() {
            Some(code) => format!("the provider exited with status {code}"),
            None => "the provider was killed".to_string(),
        },
    }
}

/// Write a secret's bytes to `dest`: through a temporary file in the same
/// directory and a rename, readable by this user only, parent directories
/// created. A file that already holds the same bytes is left alone (`false`),
/// so its mtime does not move. A link is never written through.
pub fn write_secret(dest: &Path, bytes: &[u8]) -> Result<bool, String> {
    match std::fs::symlink_metadata(dest) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err("the destination is a symbolic link; remove it first".to_string());
        }
        Ok(meta) if meta.is_dir() => {
            return Err("the destination is a directory".to_string());
        }
        Ok(_) => {
            if std::fs::read(dest).is_ok_and(|existing| existing == bytes) {
                make_private(dest).map_err(|e| e.to_string())?;
                return Ok(false);
            }
        }
        Err(_) => {}
    }
    write_private_atomic(dest, bytes).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Mode 0600, changed only when it is something else.
fn make_private(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)?.permissions().mode() & 0o777;
        if mode != 0o600 {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn write_private_atomic(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = dest
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let name = dest
        .file_name()
        .ok_or_else(|| std::io::Error::other("the destination has no file name"))?
        .to_string_lossy();
    let tmp = parent.join(format!(
        ".{name}.okena-{}-{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options
        .open(&tmp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, dest));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::*;
    use okena_core::worktree_setup::WorktreeSetup;
    use okena_workspace::worktree_setup::{ItemState, apply_files};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    /// Not a token: a marker the tests look for where no token may appear.
    pub(crate) const FAKE_TOKEN: &str = "fixture-token-not-a-secret";

    /// A temp directory with a `bin/` for fake executables, a `record/` they
    /// write what they were run with into, and a `repo/` to write secrets to.
    pub(crate) struct Sandbox {
        pub dir: tempfile::TempDir,
    }

    impl Sandbox {
        pub fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            for sub in ["bin", "record", "repo", "helper"] {
                fs::create_dir_all(dir.path().join(sub)).expect("mkdir");
            }
            Self { dir }
        }

        pub fn path(&self, relative: &str) -> PathBuf {
            self.dir.path().join(relative)
        }

        fn script(&self, relative: &str, body: &str) -> PathBuf {
            let path = self.path(relative);
            fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write script");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
            path
        }

        /// Records its arguments and the token it was given, then runs `then`.
        fn recording(&self, name: &str, then: &str) -> String {
            let record = self.path("record");
            format!(
                "printf '%s\\n' \"$@\" > '{0}/{name}.args'\nprintf '%s' \"${TOKEN_ENV}\" > '{0}/{name}.token'\n{then}",
                record.display()
            )
        }

        /// A fake `op` on the sandbox `PATH`.
        pub fn op(&self, then: &str) -> PathBuf {
            self.script("bin/op", &self.recording("op", then))
        }

        /// A fake interpreter at `relative`: `probe` is what `-c` does, `then`
        /// what a run of the helper does.
        pub fn python(&self, relative: &str, name: &str, probe: &str, then: &str) -> PathBuf {
            let body = format!(
                "if [ \"$1\" = \"-c\" ]; then\n{probe}\nfi\n{}",
                self.recording(name, then)
            );
            self.script(relative, &body)
        }

        pub fn config(&self) -> Config {
            Config {
                token: Some(FAKE_TOKEN.to_string()),
                python: None,
                path: Some(self.path("bin").into_os_string()),
                venv_python: self.path("venv/bin/python"),
                helper_dir: self.path("helper"),
                fetch_timeout: Duration::from_secs(10),
                probe_timeout: Duration::from_secs(5),
            }
        }

        pub fn recorded(&self, file: &str) -> Option<String> {
            fs::read_to_string(self.path("record").join(file)).ok()
        }
    }

    pub(crate) fn secret(field: &str, dest: &str) -> SecretFile {
        SecretFile {
            vault: "team".into(),
            item: "api".into(),
            field: field.into(),
            dest: dest.into(),
        }
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).expect("meta").permissions().mode() & 0o777
    }

    #[test]
    fn op_is_preferred_and_gets_the_token_by_environment_only() {
        let s = Sandbox::new();
        let op = s.op("printf 'A=1\\nB=2\\n'");
        s.python("bin/python3", "py", "exit 0", "printf 'FROM_PYTHON=1\\n'");
        let config = s.config();
        assert_eq!(detect(&config), Ok(Backend::Op(op)));

        let dest = s.path("repo/apps/api/.env");
        let provider = OnePassword::new(config);
        assert_eq!(
            provider.fetch(&secret("env", "apps/api/.env"), &dest),
            SecretFetch::Written
        );
        assert_eq!(fs::read_to_string(&dest).unwrap(), "A=1\nB=2\n");
        assert_eq!(mode(&dest), 0o600);
        let args = s.recorded("op.args").expect("op ran");
        assert_eq!(args, "read\n--no-newline\nop://team/api/env\n");
        assert!(!args.contains(FAKE_TOKEN));
        assert_eq!(s.recorded("op.token").as_deref(), Some(FAKE_TOKEN));
        assert!(s.recorded("py.args").is_none(), "python was not needed");
    }

    #[test]
    fn without_op_the_sdk_helper_runs_and_an_empty_field_means_the_note_body() {
        let s = Sandbox::new();
        let python = s.python("bin/python3", "py", "exit 0", "printf 'FROM_PYTHON=1\\n'");
        let config = s.config();
        assert_eq!(detect(&config), Ok(Backend::Python(python)));

        let dest = s.path("repo/.env.local");
        let provider = OnePassword::new(config);
        assert_eq!(
            provider.fetch(&secret("", ".env.local"), &dest),
            SecretFetch::Written
        );
        assert_eq!(fs::read_to_string(&dest).unwrap(), "FROM_PYTHON=1\n");
        let helper = s.path("helper").join(HELPER_FILE);
        assert_eq!(fs::read_to_string(&helper).unwrap(), HELPER);
        let args = s.recorded("py.args").expect("python ran");
        assert_eq!(
            args,
            format!("{}\nteam\napi\n{DEFAULT_FIELD}\n", helper.display())
        );
        assert!(!args.contains(FAKE_TOKEN));
        assert_eq!(s.recorded("py.token").as_deref(), Some(FAKE_TOKEN));
    }

    #[test]
    fn interpreters_are_probed_in_order_and_one_without_the_sdk_is_passed_over() {
        let s = Sandbox::new();
        let set = s.python("custom/python", "set", "exit 1", "exit 9");
        let venv = s.python("venv/bin/python", "venv", "exit 0", "exit 9");
        s.python("bin/python3", "path", "exit 0", "exit 9");
        let mut config = s.config();
        config.python = Some(set.to_string_lossy().into_owned());

        // The setting has no SDK: the venv is next.
        assert_eq!(detect(&config), Ok(Backend::Python(venv)));

        // With the SDK, the setting wins over the venv and `python3`.
        let set = s.python("custom/python", "set", "exit 0", "exit 9");
        assert_eq!(detect(&config), Ok(Backend::Python(set)));

        // Neither: `python3` from PATH.
        config.python = None;
        fs::remove_file(s.path("venv/bin/python")).unwrap();
        assert_eq!(detect(&config), Ok(Backend::Python(s.path("bin/python3"))));
    }

    #[test]
    fn an_interpreter_that_hangs_on_import_is_passed_over() {
        let s = Sandbox::new();
        s.python("venv/bin/python", "venv", "exec sleep 30", "exit 9");
        let good = s.python("bin/python3", "path", "exit 0", "exit 9");
        let mut config = s.config();
        config.probe_timeout = PROBE_TIMEOUT;
        let started = std::time::Instant::now();
        assert_eq!(detect(&config), Ok(Backend::Python(good)));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn no_provider_says_what_is_missing_and_how_to_fix_it() {
        let s = Sandbox::new();
        s.python("bin/python3", "path", "exit 1", "exit 9");
        let config = s.config();
        let dest = s.path("repo/.env");
        let SecretFetch::NotFetched(reason) =
            OnePassword::new(config.clone()).fetch(&secret("env", ".env"), &dest)
        else {
            panic!("expected nothing fetched");
        };
        assert!(reason.contains("`op` is not on PATH"), "{reason}");
        assert!(reason.contains("python3"), "{reason}");
        assert!(reason.contains("pip install onepassword-sdk"), "{reason}");
        assert!(
            reason.contains("okena settings set secrets.python"),
            "{reason}"
        );
        assert!(!dest.exists());

        let found = availability(&config);
        assert!(found.token);
        assert!(found.provider.is_err());
    }

    #[test]
    fn no_token_says_how_to_set_one_and_runs_nothing() {
        let s = Sandbox::new();
        s.op("printf 'A=1\\n'");
        let mut config = s.config();
        config.token = None;
        let dest = s.path("repo/.env");
        let SecretFetch::NotFetched(reason) =
            OnePassword::new(config.clone()).fetch(&secret("env", ".env"), &dest)
        else {
            panic!("expected nothing fetched");
        };
        assert!(
            reason.contains("no 1Password service-account token"),
            "{reason}"
        );
        assert!(reason.contains("automations_set_secret"), "{reason}");
        assert!(reason.contains("onepassword_token"), "{reason}");
        assert!(!dest.exists());
        assert!(
            s.recorded("op.args").is_none(),
            "op must not run without a token"
        );

        let found = availability(&config);
        assert!(!found.token);
        assert!(found.provider.is_ok_and(|p| p.contains("op CLI")));
    }

    #[test]
    fn a_provider_that_does_not_answer_is_killed_at_the_timeout() {
        let s = Sandbox::new();
        s.op("exec sleep 30");
        let mut config = s.config();
        config.fetch_timeout = Duration::from_secs(1);
        let dest = s.path("repo/.env");
        let started = std::time::Instant::now();
        let SecretFetch::Failed(reason) =
            OnePassword::new(config).fetch(&secret("env", ".env"), &dest)
        else {
            panic!("expected a failure");
        };
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(
            reason.contains("op://team/api/env: no answer within"),
            "{reason}"
        );
        assert!(!dest.exists());
    }

    #[test]
    fn a_failed_read_names_the_reference_and_never_the_token_or_stdout() {
        let s = Sandbox::new();
        s.op(&format!(
            "printf 'SECRET_BODY=1\\n'\necho \"[ERROR] item not found (token {FAKE_TOKEN})\" >&2\nexit 1"
        ));
        let dest = s.path("repo/.env");
        let SecretFetch::Failed(reason) =
            OnePassword::new(s.config()).fetch(&secret("env", ".env"), &dest)
        else {
            panic!("expected a failure");
        };
        assert!(reason.starts_with("op://team/api/env: "), "{reason}");
        assert!(reason.contains("item not found"), "{reason}");
        assert!(!reason.contains(FAKE_TOKEN), "{reason}");
        assert!(!reason.contains("SECRET_BODY"), "{reason}");
        assert!(!dest.exists());

        // An empty answer is a failure too, not an empty file.
        s.op("exit 0");
        let SecretFetch::Failed(reason) =
            OnePassword::new(s.config()).fetch(&secret("env", ".env"), &dest)
        else {
            panic!("expected a failure");
        };
        assert!(reason.contains("the field is empty"), "{reason}");
        assert!(!dest.exists());
    }

    #[test]
    fn a_name_with_a_slash_is_refused_before_anything_runs() {
        let s = Sandbox::new();
        s.op("printf 'A=1\\n'");
        let mut bad = secret("env", ".env");
        bad.item = "api/prod".into();
        let SecretFetch::Failed(reason) =
            OnePassword::new(s.config()).fetch(&bad, &s.path("repo/.env"))
        else {
            panic!("expected a failure");
        };
        assert!(reason.contains("use its 1Password ID"), "{reason}");
        assert!(s.recorded("op.args").is_none());
    }

    #[test]
    fn the_write_is_atomic_private_and_leaves_an_unchanged_file_alone() {
        let s = Sandbox::new();
        let dest = s.path("repo/deep/er/.env");
        assert_eq!(write_secret(&dest, b"A=1\n"), Ok(true));
        assert_eq!(fs::read(&dest).unwrap(), b"A=1\n");
        assert_eq!(mode(&dest), 0o600);
        let names: Vec<String> = fs::read_dir(dest.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![".env".to_string()], "no temporary file is left");

        // Unchanged: not rewritten, so the inode and mtime stay; a loose mode
        // is still tightened.
        use std::os::unix::fs::MetadataExt;
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o644)).unwrap();
        let before = fs::metadata(&dest).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(write_secret(&dest, b"A=1\n"), Ok(false));
        let after = fs::metadata(&dest).unwrap();
        assert_eq!(before.ino(), after.ino());
        assert_eq!(before.modified().unwrap(), after.modified().unwrap());
        assert_eq!(mode(&dest), 0o600);

        // Changed: replaced by a new file, never edited in place.
        assert_eq!(write_secret(&dest, b"A=2\n"), Ok(true));
        assert_eq!(fs::read(&dest).unwrap(), b"A=2\n");
        assert_ne!(fs::metadata(&dest).unwrap().ino(), before.ino());
        assert_eq!(mode(&dest), 0o600);
    }

    #[test]
    fn a_second_fetch_of_the_same_secret_reports_unchanged() {
        let s = Sandbox::new();
        s.op("printf 'A=1\\n'");
        let provider = OnePassword::new(s.config());
        let dest = s.path("repo/.env");
        assert_eq!(
            provider.fetch(&secret("env", ".env"), &dest),
            SecretFetch::Written
        );
        assert_eq!(
            provider.fetch(&secret("env", ".env"), &dest),
            SecretFetch::NotFetched(UNCHANGED.to_string())
        );
    }

    #[test]
    fn a_destination_outside_the_checkout_is_refused() {
        let s = Sandbox::new();
        s.op("printf 'A=1\\n'");
        let repo = s.path("repo");
        let outside = s.path("outside");
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, repo.join("linked")).unwrap();
        fs::write(outside.join("target.env"), "KEEP=1\n").unwrap();
        std::os::unix::fs::symlink(outside.join("target.env"), repo.join("link.env")).unwrap();

        let setup = WorktreeSetup {
            secret_files: vec![
                secret("env", "../escaped.env"),
                secret("env", "/tmp/okena-absolute.env"),
                secret("env", "linked/through.env"),
                secret("env", "link.env"),
                secret("env", "fine.env"),
            ],
            ..Default::default()
        };
        let provider = OnePassword::new(s.config());
        let report = apply_files(&setup, &repo, &repo, &provider);
        let states: Vec<ItemState> = report.items.iter().map(|item| item.state).collect();
        assert_eq!(
            states,
            vec![
                ItemState::Failed,
                ItemState::Failed,
                ItemState::Failed,
                ItemState::Failed,
                ItemState::Done,
            ],
            "{report:?}"
        );
        assert!(report.items[0].detail.contains("leaves the repository"));
        assert!(report.items[1].detail.contains("absolute path"));
        assert!(report.items[2].detail.contains("through a link"));
        assert!(report.items[3].detail.contains("symbolic link"));
        assert!(!s.path("escaped.env").exists());
        assert!(!outside.join("through.env").exists());
        assert_eq!(
            fs::read_to_string(outside.join("target.env")).unwrap(),
            "KEEP=1\n"
        );
        assert_eq!(fs::read_to_string(repo.join("fine.env")).unwrap(), "A=1\n");
    }
}
