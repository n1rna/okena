//! What the automations need from outside, set and checked from Settings:
//! secrets written into `<profile>/automations_secrets.json` (never into
//! settings, which every client is sent), and whether GitHub, Linear and
//! Slack answer on this machine. Blocking: call from the blocking pool.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::slack;

/// The secrets Settings may write. A closed set, so a typo is refused rather
/// than kept in a file nothing reads.
pub const SECRET_NAMES: &[&str] = &["slack_bot_token", ONEPASSWORD_TOKEN];

/// The 1Password service-account token secret files are fetched with
/// (`crate::secret_files`).
pub const ONEPASSWORD_TOKEN: &str = "onepassword_token";

/// Write `name`, or remove it when `value` is empty. Replies with which
/// secrets are set, never their values.
pub fn set_secret(name: &str, value: &str) -> Result<Value, String> {
    if !SECRET_NAMES.contains(&name) {
        return Err(format!("unknown secret `{name}`"));
    }
    let profile = okena_core::profiles::try_current().ok_or("no profile")?;
    let path = profile.root.join(slack::SECRETS_FILE);
    let mut secrets = read(&path);
    let value = value.trim();
    if value.is_empty() {
        secrets.remove(name);
    } else {
        secrets.insert(name.to_string(), value.into());
    }
    write_private(
        &path,
        &serde_json::to_vec_pretty(&Value::Object(secrets)).map_err(|e| e.to_string())?,
    )?;
    Ok(json!({ "secrets": secrets_set() }))
}

/// The value of the secret `name`, when it is set. For the daemon's own use:
/// never put it in a reply, a log line or an argument list.
pub fn secret(name: &str) -> Option<String> {
    let profile = okena_core::profiles::try_current()?;
    read(&profile.root.join(slack::SECRETS_FILE))
        .get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Which secrets have a value.
pub fn secrets_set() -> Value {
    let secrets = okena_core::profiles::try_current()
        .map(|p| read(&p.root.join(slack::SECRETS_FILE)))
        .unwrap_or_default();
    let set: Map<String, Value> = SECRET_NAMES
        .iter()
        .map(|n| {
            let has = secrets
                .get(*n)
                .and_then(Value::as_str)
                .is_some_and(|v| !v.trim().is_empty());
            (n.to_string(), has.into())
        })
        .collect();
    Value::Object(set)
}

/// Whether each integration answers here: `{ok, detail}` per service.
pub fn check(intake_connection: &str) -> Value {
    json!({
        "github": github(),
        "linear": linear(intake_connection),
        "slack": slack_check(),
        "secrets": secrets_set(),
    })
}

fn github() -> Value {
    match super::gh::run(&["api", "user", "--jq", ".login"], None) {
        Ok(login) => json!({ "ok": true, "detail": format!("signed in as {}", login.trim()) }),
        Err(e) => json!({ "ok": false, "detail": e }),
    }
}

fn linear(configured: &str) -> Value {
    let connections = okena_tasks::store::connections();
    let found = if configured.trim().is_empty() {
        connections.iter().find(|c| c.kind == "linear")
    } else {
        connections.iter().find(|c| c.id == configured.trim())
    };
    match found {
        Some(c) if okena_tasks::provider_for(&c.id).is_some() => {
            json!({ "ok": true, "detail": format!("connection `{}`", c.name) })
        }
        Some(c) => json!({ "ok": false, "detail": format!("`{}` has no credential", c.name) }),
        None => {
            json!({ "ok": false, "detail": "no Linear connection: add one in Settings → Tasks" })
        }
    }
}

fn slack_check() -> Value {
    if !slack::has_token() {
        return json!({ "ok": false, "detail": "no bot token" });
    }
    match slack::auth_test() {
        Ok(who) => json!({ "ok": true, "detail": who }),
        Err(e) => json!({ "ok": false, "detail": e }),
    }
}

fn read(path: &Path) -> Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// Write through a temporary file and a rename, readable by this user only.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_known_secrets_are_written() {
        assert!(
            super::set_secret("aws_key", "x")
                .unwrap_err()
                .contains("unknown")
        );
    }

    #[cfg(unix)]
    #[test]
    fn secrets_are_written_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("s.json");
        super::write_private(&path, b"{}").expect("write");
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
