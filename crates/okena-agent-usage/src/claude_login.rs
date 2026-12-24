//! The login `claude` uses on this machine, and the saved ones it can be
//! swapped for.
//!
//! A running `claude` reads its login again while it runs, so replacing it
//! moves every session to another account without a restart: at once for the
//! credentials file, within [`KEYCHAIN_SETTLE`] for the macOS Keychain, which
//! it caches. (Checked on Claude Code 2.1.358.)
//!
//! Saved accounts live next to the login they replace, in
//! `<claude dir>/okena-accounts.json` (0600), so every okena profile that
//! shares a Claude directory shares them too: two copies of one normal login
//! would each go stale when the other is refreshed.

use okena_core::claude_accounts::{ClaudeAccount, ClaudeAccountKind};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// How long a running `claude` may keep using the login it cached from the
/// Keychain. Measured: a session had moved after this wait.
pub const KEYCHAIN_SETTLE: Duration = Duration::from_secs(35);
const LOCK_WAIT: Duration = Duration::from_secs(15);
/// `claude` touches a lock it holds every few seconds; one this old was left
/// by a process that died.
const LOCK_DEAD: Duration = Duration::from_secs(60);
const TOKEN_PREFIX: &str = "sk-ant-oat01-";
/// A `claude setup-token` token lasts a year.
const TOKEN_LIFETIME_MS: i64 = 365 * 24 * 60 * 60 * 1000;

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    id: String,
    label: String,
    kind: ClaudeAccountKind,
    added_ms: i64,
    /// `claudeAiOauth`, as `claude` stores it.
    oauth: Value,
    /// `oauthAccount` of `.claude.json`: who the login belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<Value>,
}

#[derive(Default, Serialize, Deserialize)]
struct Store {
    accounts: Vec<Saved>,
}

/// Where `claude` keeps its login for one config directory.
#[derive(Clone)]
pub struct ClaudeLoginStore {
    dir: PathBuf,
    config: PathBuf,
    keychain: bool,
}

/// What `claude` uses now.
struct Live {
    /// The whole credentials document; it can hold more than the login.
    document: Map<String, Value>,
    profile: Option<Value>,
}

impl Live {
    fn oauth(&self) -> Option<&Value> {
        self.document
            .get("claudeAiOauth")
            .filter(|o| text(o, "accessToken").is_some())
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|s| !s.is_empty())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Replace `path` with `bytes` in one step, readable only by the owner. The
/// directory is the user's own, so its mode is left as it is.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut name = path.clone().into_os_string();
    name.push(format!(".okena-{}", std::process::id()));
    let temp = PathBuf::from(name);
    let _ = std::fs::remove_file(&temp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let result = options.open(&temp).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temp, &path)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// A lock `claude` honours: a directory, held while it exists.
struct Lock(PathBuf);

impl Lock {
    fn take(path: PathBuf) -> Result<Self, String> {
        let start = Instant::now();
        loop {
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("could not lock {}: {e}", path.display())),
            }
            let dead = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > LOCK_DEAD));
            if dead {
                // Only an empty directory goes; anything else is not a lock.
                let _ = std::fs::remove_dir(&path);
            } else if start.elapsed() > LOCK_WAIT {
                return Err("claude is busy renewing its login; try again in a moment".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.0);
    }
}

impl ClaudeLoginStore {
    pub fn new(claude_dir: &Path) -> Self {
        let home = dirs::home_dir();
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let default = home
            .as_ref()
            .is_some_and(|h| real(&h.join(".claude")) == real(claude_dir));
        let config = match home.filter(|_| default) {
            Some(home) => home.join(".claude.json"),
            None => claude_dir.join(".claude.json"),
        };
        Self {
            dir: claude_dir.to_path_buf(),
            config,
            keychain: cfg!(target_os = "macos"),
        }
    }

    /// Whether running sessions take [`KEYCHAIN_SETTLE`] to notice a switch.
    pub fn settles_slowly(&self) -> bool {
        self.keychain
    }

    fn credentials_file(&self) -> PathBuf {
        self.dir.join(".credentials.json")
    }

    fn accounts_file(&self) -> PathBuf {
        self.dir.join("okena-accounts.json")
    }

    /// The saved accounts. A corrupt file is an error, never an empty list:
    /// it can hold the only copy of a login.
    fn load(&self) -> Result<Store, String> {
        let path = self.accounts_file();
        match std::fs::read(&path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| format!("{} is corrupt", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
            Err(e) => Err(format!("could not read {}: {e}", path.display())),
        }
    }

    fn save(&self, store: &Store) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(store).map_err(|e| e.to_string())?;
        write_private(&self.accounts_file(), &bytes)
            .map_err(|e| format!("could not save the accounts: {e}"))
    }

    fn read_live(&self) -> Result<Live, String> {
        let mut document = None;
        #[cfg(target_os = "macos")]
        if self.keychain {
            document = keychain::read(&self.dir)?;
        }
        if document.is_none() {
            let path = self.credentials_file();
            document = match std::fs::read_to_string(&path) {
                Ok(content) => Some(content),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(format!("could not read {}: {e}", path.display())),
            };
        }
        let document = match document {
            Some(content) => serde_json::from_str(&content)
                .map_err(|_| "claude's stored login is not readable".to_string())?,
            None => Map::new(),
        };
        let profile = std::fs::read(&self.config)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|config| config.get("oauthAccount").cloned())
            .filter(Value::is_object);
        Ok(Live { document, profile })
    }

    fn write_live(&self, live: &Live) -> Result<(), String> {
        let content = serde_json::to_string(&live.document).map_err(|e| e.to_string())?;
        #[cfg(target_os = "macos")]
        if self.keychain {
            keychain::write(&self.dir, &content)?;
            // The Keychain wins over a file; one left behind must agree.
            if !self.credentials_file().exists() {
                return Ok(());
            }
        }
        write_private(&self.credentials_file(), content.as_bytes())
            .map_err(|e| format!("could not write claude's login: {e}"))
    }

    /// Name the account in `.claude.json`, or clear a name that is not this
    /// account's: `claude` shows it and sends it along with requests.
    fn write_profile(&self, profile: Option<&Value>) -> Result<(), String> {
        let mut lock = self.config.clone().into_os_string();
        lock.push(".lock");
        let _lock = Lock::take(lock.into())?;
        let bytes = match std::fs::read(&self.config) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("could not read {}: {e}", self.config.display())),
        };
        let mut config: Map<String, Value> = serde_json::from_slice(&bytes)
            .map_err(|_| format!("{} is not readable", self.config.display()))?;
        match profile {
            Some(profile) => config.insert("oauthAccount".into(), profile.clone()),
            None => config.remove("oauthAccount"),
        };
        let bytes = serde_json::to_vec_pretty(&config).map_err(|e| e.to_string())?;
        // A symlinked config (dotfiles) stays a link.
        let target = self.config.canonicalize().unwrap_or(self.config.clone());
        let mut name = target.clone().into_os_string();
        name.push(".okena-tmp");
        let temp = PathBuf::from(name);
        let result = std::fs::copy(&target, &temp)
            .and_then(|_| std::fs::write(&temp, bytes))
            .and_then(|()| std::fs::rename(&temp, &target));
        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result.map_err(|e| format!("could not write {}: {e}", target.display()))
    }

    /// The accounts, and whether `claude` uses a login that is not saved.
    pub fn list(&self) -> Result<(Vec<ClaudeAccount>, bool), String> {
        let store = self.load()?;
        let live = self.read_live()?;
        let active = active(&store, &live);
        let accounts = store
            .accounts
            .iter()
            .enumerate()
            .map(|(index, saved)| ClaudeAccount {
                id: saved.id.clone(),
                label: saved.label.clone(),
                email: saved
                    .profile
                    .as_ref()
                    .and_then(|p| text(p, "emailAddress"))
                    .map(str::to_string),
                kind: saved.kind,
                active: active == Some(index),
                added_ms: saved.added_ms,
            })
            .collect();
        Ok((accounts, active.is_none() && live.oauth().is_some()))
    }

    /// Save a long-lived token, replacing the account `id` names. Returns the
    /// account's id. When `claude` runs on the replaced one, it moves along.
    pub fn add_token(&self, id: Option<&str>, label: &str, token: &str) -> Result<String, String> {
        let label = label.trim();
        // A token copied from a terminal can be wrapped over lines.
        let token: String = token.chars().filter(|c| !c.is_whitespace()).collect();
        if label.is_empty() {
            return Err("give the account a name".into());
        }
        if !token.starts_with(TOKEN_PREFIX)
            || !token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
        {
            return Err(format!(
                "that is not a long-lived Claude token; run `claude setup-token` and paste \
                 what it prints ({TOKEN_PREFIX}…)"
            ));
        }
        let _lock = self.lock()?;
        let mut store = self.load()?;
        let live = self.read_live()?;
        let same_token = |s: &Saved| text(&s.oauth, "accessToken") == Some(token.as_str());
        let index = store
            .accounts
            .iter()
            .position(|s| Some(s.id.as_str()) == id || same_token(s));
        if store
            .accounts
            .iter()
            .enumerate()
            .any(|(i, s)| Some(i) != index && s.label.eq_ignore_ascii_case(label))
        {
            return Err(format!("there is already an account named `{label}`"));
        }
        let was_active = index.is_some() && active(&store, &live) == index;
        let now = now_ms();
        let saved = Saved {
            id: match (id, index) {
                (Some(id), _) => id.to_string(),
                (None, Some(i)) => store.accounts[i].id.clone(),
                (None, None) => okena_core::ai_proxy::random_token().map_err(|e| e.to_string())?,
            },
            label: label.to_string(),
            kind: ClaudeAccountKind::Token,
            added_ms: now,
            oauth: json!({
                "accessToken": token,
                "refreshToken": null,
                "expiresAt": now + TOKEN_LIFETIME_MS,
                "scopes": ["user:inference"],
                "subscriptionType": null,
            }),
            profile: None,
        };
        let id = saved.id.clone();
        match index {
            Some(i) => store.accounts[i] = saved.clone(),
            None => store.accounts.push(saved.clone()),
        }
        self.save(&store)?;
        if was_active {
            self.apply(live, &saved)?;
        }
        Ok(id)
    }

    /// Save the login `claude` uses now under `label`, or rename it.
    pub fn save_current(&self, label: &str) -> Result<(), String> {
        let label = label.trim();
        if label.is_empty() {
            return Err("give the account a name".into());
        }
        let _lock = self.lock()?;
        let mut store = self.load()?;
        let live = self.read_live()?;
        if live.oauth().is_none() {
            return Err("claude is not signed in here".into());
        }
        let index = keep_live(&mut store, &live)?;
        if let Some(index) = index {
            let taken = store
                .accounts
                .iter()
                .enumerate()
                .any(|(i, s)| i != index && s.label.eq_ignore_ascii_case(label));
            if taken {
                return Err(format!("there is already an account named `{label}`"));
            }
            store.accounts[index].label = label.to_string();
        }
        self.save(&store)
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let _lock = self.lock()?;
        let mut store = self.load()?;
        let index = find(&store, id)?;
        if active(&store, &self.read_live()?) == Some(index) {
            return Err("claude is using that account; switch to another one first".into());
        }
        store.accounts.remove(index);
        self.save(&store)
    }

    /// The tokens other machines can use: id, label, token.
    pub fn tokens(&self) -> Result<Vec<(String, String, String)>, String> {
        Ok(self
            .load()?
            .accounts
            .into_iter()
            .filter(|s| s.kind == ClaudeAccountKind::Token)
            .filter_map(|s| {
                let token = text(&s.oauth, "accessToken")?.to_string();
                Some((s.id, s.label, token))
            })
            .collect())
    }

    /// Make `claude` run on account `id`. The login it leaves is saved first,
    /// with the tokens `claude` last renewed, so switching never loses one.
    /// Returns false when it already ran on it.
    pub fn switch(&self, id: &str) -> Result<bool, String> {
        let _lock = self.lock()?;
        let mut store = self.load()?;
        let live = self.read_live()?;
        let target = find(&store, id)?;
        // The saved copy of a login in use is older than the live one:
        // writing it back would undo a renewal and sign it out.
        if active(&store, &live) == Some(target) {
            return Ok(false);
        }
        let target = store.accounts[target].clone();
        if keep_live(&mut store, &live)?.is_some() {
            self.save(&store)?;
        }
        self.apply(live, &target)?;
        Ok(true)
    }

    fn apply(&self, mut live: Live, account: &Saved) -> Result<(), String> {
        live.document
            .insert("claudeAiOauth".into(), account.oauth.clone());
        self.write_live(&live)?;
        // The switch is done; a wrong name in the config is not worth
        // reporting it as failed.
        if let Err(e) = self.write_profile(account.profile.as_ref()) {
            log::warn!("[claude-accounts] {e}");
        }
        Ok(())
    }

    /// The lock `claude` holds while it renews its login.
    fn lock(&self) -> Result<Lock, String> {
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| format!("could not create {}: {e}", self.dir.display()))?;
        Lock::take(self.dir.join(".oauth_refresh.lock"))
    }
}

fn find(store: &Store, id: &str) -> Result<usize, String> {
    let position = |f: &dyn Fn(&Saved) -> bool| store.accounts.iter().position(f);
    position(&|s| s.id == id)
        .or_else(|| position(&|s| s.label.eq_ignore_ascii_case(id.trim())))
        .ok_or_else(|| format!("no saved Claude account `{id}`"))
}

/// Which saved account the live login is.
fn active(store: &Store, live: &Live) -> Option<usize> {
    let oauth = live.oauth()?;
    let same = |key: &str| {
        text(oauth, key).and_then(|value| {
            store
                .accounts
                .iter()
                .position(|s| text(&s.oauth, key) == Some(value))
        })
    };
    if let Some(index) = same("accessToken").or_else(|| same("refreshToken")) {
        return Some(index);
    }
    // Renewed since it was saved: neither token matches any more.
    text(oauth, "refreshToken")?;
    let uuid = |profile: &Option<Value>| {
        let p = profile.as_ref()?;
        Some((
            text(p, "accountUuid")?.to_string(),
            text(p, "organizationUuid").map(str::to_string),
        ))
    };
    let live_uuid = uuid(&live.profile)?;
    store.accounts.iter().position(|s| {
        s.kind == ClaudeAccountKind::Login && uuid(&s.profile).as_ref() == Some(&live_uuid)
    })
}

/// Bring the saved copy of the live login up to date, adding one if there is
/// none. `None` when `claude` is not signed in.
fn keep_live(store: &mut Store, live: &Live) -> Result<Option<usize>, String> {
    let Some(oauth) = live.oauth() else {
        return Ok(None);
    };
    if let Some(index) = active(store, live) {
        let saved = &mut store.accounts[index];
        if saved.kind == ClaudeAccountKind::Login {
            saved.oauth = oauth.clone();
            if live.profile.is_some() {
                saved.profile = live.profile.clone();
            }
        }
        return Ok(Some(index));
    }
    let base = live
        .profile
        .as_ref()
        .and_then(|p| text(p, "emailAddress"))
        .unwrap_or("Previous login");
    let taken = |label: &str| {
        store
            .accounts
            .iter()
            .any(|s| s.label.eq_ignore_ascii_case(label))
    };
    let mut label = base.to_string();
    let mut n = 2;
    while taken(&label) {
        label = format!("{base} ({n})");
        n += 1;
    }
    store.accounts.push(Saved {
        id: okena_core::ai_proxy::random_token().map_err(|e| e.to_string())?,
        label,
        kind: ClaudeAccountKind::Login,
        added_ms: now_ms(),
        oauth: oauth.clone(),
        profile: live.profile.clone(),
    });
    Ok(Some(store.accounts.len() - 1))
}

/// `claude`'s Keychain items, through `security` as `claude` itself does it.
#[cfg(target_os = "macos")]
mod keychain {
    use std::io::Write;
    use std::path::Path;
    use std::process::Stdio;
    use std::time::Duration;

    const TIMEOUT: Duration = Duration::from_secs(5);
    /// `security -i` cuts a command line off at 4096 bytes.
    const MAX_LINE: usize = 4000;

    fn user() -> Result<String, String> {
        std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .ok()
            .filter(|u| {
                !u.is_empty()
                    && u.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            })
            .ok_or_else(|| "could not tell whose Keychain to use ($USER)".into())
    }

    /// The content of one item; `None` when it does not exist. Any other
    /// failure is an error, so a locked Keychain never reads as signed out.
    fn read_item(service: &str, user: &str) -> Result<Option<String>, String> {
        let mut command = okena_core::process::command("security");
        command.args(["find-generic-password", "-a", user, "-w", "-s", service]);
        let output = okena_core::process::safe_output_with_timeout(&mut command, TIMEOUT)
            .map_err(|e| format!("could not read the Keychain: {e}"))?;
        match output.status.code() {
            Some(0) => {
                let content = String::from_utf8_lossy(&output.stdout).trim().to_string();
                Ok(Some(unhex(&content).unwrap_or(content)))
            }
            Some(44) => Ok(None),
            code => Err(format!(
                "the Keychain refused access (security exit {}); unlock it with `security \
                 unlock-keychain` and try again",
                code.map_or("?".into(), |c| c.to_string())
            )),
        }
    }

    /// `security` prints a value holding other than plain text as hex.
    pub(super) fn unhex(content: &str) -> Option<String> {
        if content.is_empty() || content.starts_with('{') || !content.len().is_multiple_of(2) {
            return None;
        }
        let bytes: Option<Vec<u8>> = (0..content.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(content.get(i..i + 2)?, 16).ok())
            .collect();
        String::from_utf8(bytes?).ok()
    }

    fn services(dir: &Path) -> Vec<String> {
        crate::claude::keychain_service_names(dir)
    }

    pub(super) fn read(dir: &Path) -> Result<Option<String>, String> {
        let user = user()?;
        for service in services(dir) {
            if let Some(content) = read_item(&service, &user)? {
                return Ok(Some(content));
            }
        }
        Ok(None)
    }

    /// Replace the login in every item `claude` made for `dir`, or make its
    /// first one.
    pub(super) fn write(dir: &Path, content: &str) -> Result<(), String> {
        let user = user()?;
        let services = services(dir);
        let mut targets = Vec::new();
        for service in &services {
            if read_item(service, &user)?.is_some() {
                targets.push(service);
            }
        }
        if targets.is_empty() {
            targets.extend(services.first());
        }
        for service in targets {
            write_item(service, &user, content)?;
            if read_item(service, &user)?.as_deref() != Some(content) {
                return Err("the Keychain did not keep the new login".into());
            }
        }
        Ok(())
    }

    /// The login goes in over stdin, so it never shows in the process list.
    fn write_item(service: &str, user: &str, content: &str) -> Result<(), String> {
        let hex: String = content.bytes().map(|b| format!("{b:02x}")).collect();
        let line = format!("add-generic-password -U -a \"{user}\" -s \"{service}\" -X \"{hex}\"\n");
        if line.len() > MAX_LINE {
            return Err(
                "claude's Keychain item is too large to replace safely; remove MCP logins you \
                 no longer use (`/mcp` in claude) and try again"
                    .into(),
            );
        }
        let mut child = okena_core::process::command("security")
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("could not run `security`: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(line.as_bytes())
                .map_err(|e| format!("could not write to the Keychain: {e}"))?;
        }
        let start = std::time::Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(_)) => return Err("the Keychain refused the new login".into()),
                Ok(None) if start.elapsed() > TIMEOUT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("the Keychain did not answer (is it locked?)".into());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                Err(e) => return Err(format!("could not run `security`: {e}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "sk-ant-oat01-test_TOKEN-1";

    fn fixture() -> (tempfile::TempDir, ClaudeLoginStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ClaudeLoginStore {
            dir: dir.path().join("claude"),
            config: dir.path().join("claude.json"),
            keychain: false,
        };
        std::fs::create_dir_all(&store.dir).unwrap();
        (dir, store)
    }

    fn sign_in(store: &ClaudeLoginStore, who: &str, generation: u32) {
        let document = json!({
            "claudeAiOauth": {
                "accessToken": format!("access-{who}-{generation}"),
                "refreshToken": format!("refresh-{who}-{generation}"),
                "expiresAt": 1,
                "scopes": ["user:inference", "user:profile"],
            },
            "mcpOAuth": { "linear": { "accessToken": "keep-me" } },
        });
        std::fs::write(store.credentials_file(), document.to_string()).unwrap();
        let config = json!({
            "numStartups": 7,
            "oauthAccount": { "accountUuid": who, "emailAddress": format!("{who}@example.com") },
        });
        std::fs::write(&store.config, config.to_string()).unwrap();
    }

    fn live(store: &ClaudeLoginStore) -> Value {
        serde_json::from_slice(&std::fs::read(store.credentials_file()).unwrap()).unwrap()
    }

    fn config(store: &ClaudeLoginStore) -> Value {
        serde_json::from_slice(&std::fs::read(&store.config).unwrap()).unwrap()
    }

    #[test]
    fn switching_to_a_token_keeps_the_login_it_replaces() {
        let (_dir, store) = fixture();
        sign_in(&store, "ann", 1);
        let id = store.add_token(None, "Work", TOKEN).unwrap();
        assert!(store.list().unwrap().1, "ann's login is not saved yet");

        assert!(store.switch(&id).unwrap());
        let now = live(&store);
        assert_eq!(now["claudeAiOauth"]["accessToken"], TOKEN);
        assert_eq!(now["mcpOAuth"]["linear"]["accessToken"], "keep-me");
        // Whose token it is is unknown, so ann's name must not stay on it.
        assert!(config(&store).get("oauthAccount").is_none());
        assert_eq!(config(&store)["numStartups"], 7);

        let (accounts, unsaved) = store.list().unwrap();
        assert!(!unsaved);
        assert_eq!(accounts.iter().filter(|a| a.active).count(), 1);
        assert!(
            accounts
                .iter()
                .any(|a| a.label == "ann@example.com" && !a.active)
        );

        store.switch("ann@example.com").unwrap();
        assert_eq!(
            live(&store)["claudeAiOauth"]["refreshToken"],
            "refresh-ann-1"
        );
        assert_eq!(config(&store)["oauthAccount"]["accountUuid"], "ann");
    }

    #[test]
    fn a_login_claude_renewed_is_saved_renewed() {
        let (_dir, store) = fixture();
        sign_in(&store, "ann", 1);
        store.save_current("Ann").unwrap();
        let id = store.add_token(None, "Work", TOKEN).unwrap();
        // claude renewed it: the saved tokens are spent.
        sign_in(&store, "ann", 2);
        assert!(
            !store.switch("Ann").unwrap(),
            "already on it: nothing written"
        );
        assert_eq!(
            live(&store)["claudeAiOauth"]["refreshToken"],
            "refresh-ann-2"
        );
        store.switch(&id).unwrap();
        store.switch("Ann").unwrap();
        assert_eq!(
            live(&store)["claudeAiOauth"]["refreshToken"],
            "refresh-ann-2"
        );
        assert_eq!(store.list().unwrap().0.len(), 2, "no duplicate");
    }

    #[test]
    fn a_new_login_is_kept_apart_from_the_saved_ones() {
        let (_dir, store) = fixture();
        sign_in(&store, "ann", 1);
        store.save_current("Ann").unwrap();
        sign_in(&store, "bob", 1);
        assert!(store.list().unwrap().1);
        store.switch("Ann").unwrap();
        store.switch("bob@example.com").unwrap();
        assert_eq!(
            live(&store)["claudeAiOauth"]["refreshToken"],
            "refresh-bob-1"
        );
    }

    #[test]
    fn replacing_the_token_in_use_moves_claude_to_the_new_one() {
        let (_dir, store) = fixture();
        let id = store.add_token(None, "Work", TOKEN).unwrap();
        store.switch(&id).unwrap();
        store
            .add_token(Some(&id), "Work", "sk-ant-oat01-second\n")
            .unwrap();
        assert_eq!(
            live(&store)["claudeAiOauth"]["accessToken"],
            "sk-ant-oat01-second"
        );
        assert_eq!(store.list().unwrap().0.len(), 1);
    }

    #[test]
    fn what_is_not_a_token_and_a_taken_name_are_refused() {
        let (_dir, store) = fixture();
        assert!(store.add_token(None, "Work", "sk-ant-api03-key").is_err());
        assert!(store.add_token(None, " ", TOKEN).is_err());
        store.add_token(None, "Work", TOKEN).unwrap();
        assert!(store.add_token(None, "work", "sk-ant-oat01-other").is_err());
    }

    #[test]
    fn the_account_in_use_and_a_corrupt_file_are_protected() {
        let (_dir, store) = fixture();
        let id = store.add_token(None, "Work", TOKEN).unwrap();
        store.switch(&id).unwrap();
        assert!(store.remove(&id).is_err());
        std::fs::write(store.accounts_file(), "{").unwrap();
        assert!(
            store
                .add_token(None, "Other", "sk-ant-oat01-other")
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(store.accounts_file()).unwrap(), "{");
    }

    #[cfg(unix)]
    #[test]
    fn logins_are_readable_by_the_owner_only_and_the_lock_is_released() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, store) = fixture();
        sign_in(&store, "ann", 1);
        let id = store.add_token(None, "Work", TOKEN).unwrap();
        store.switch(&id).unwrap();
        for path in [store.accounts_file(), store.credentials_file()] {
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", path.display());
        }
        assert!(!store.dir.join(".oauth_refresh.lock").exists());
    }

    #[test]
    fn a_switch_waits_for_claude_to_finish_renewing() {
        let (_dir, store) = fixture();
        sign_in(&store, "ann", 1);
        let id = store.add_token(None, "Work", TOKEN).unwrap();
        let lock = store.dir.join(".oauth_refresh.lock");
        std::fs::create_dir(&lock).unwrap();
        std::thread::scope(|s| {
            let switching = s.spawn(|| store.switch(&id));
            std::thread::sleep(Duration::from_millis(300));
            sign_in(&store, "ann", 2);
            std::fs::remove_dir(&lock).unwrap();
            assert!(switching.join().unwrap().unwrap());
        });
        store.switch("ann@example.com").unwrap();
        assert_eq!(
            live(&store)["claudeAiOauth"]["refreshToken"],
            "refresh-ann-2"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_keychain_value_printed_as_hex_is_read() {
        assert_eq!(keychain::unhex("7b7d").as_deref(), Some("{}"));
        assert_eq!(keychain::unhex("{\"a\":1}"), None);
    }
}
