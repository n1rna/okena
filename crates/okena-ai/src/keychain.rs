//! Long-lived tokens in the macOS Keychain, through `security` as `claude`
//! keeps its own login. Never used on other systems, where the tokens are in
//! the owner-only `accounts.json`.

use std::path::PathBuf;

/// The token saved for account `id` of the pool at `scope`; `None` when there
/// is none. Any other failure is an error, so a locked Keychain never reads as
/// a lost token.
pub async fn read(scope: PathBuf, id: String) -> anyhow::Result<Option<String>> {
    tokio::task::spawn_blocking(move || imp::read(&scope, &id)).await?
}

pub async fn write(scope: PathBuf, id: String, token: String) -> anyhow::Result<()> {
    tokio::task::spawn_blocking(move || {
        imp::write(&scope, &id, &token)?;
        anyhow::ensure!(
            imp::read(&scope, &id)?.as_deref() == Some(token.as_str()),
            "The Keychain did not keep the token"
        );
        Ok(())
    })
    .await?
}

pub async fn delete(scope: PathBuf, id: String) {
    let deleted = tokio::task::spawn_blocking(move || imp::delete(&scope, &id)).await;
    if !matches!(deleted, Ok(Ok(()))) {
        log::warn!("[ai-proxy] could not delete a removed token: {deleted:?}");
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    use std::path::Path;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    const TIMEOUT: Duration = Duration::from_secs(5);
    /// What `security` exits with when there is no such item.
    const NOT_FOUND: i32 = 44;

    /// Hashed, so an id from another machine cannot add to the `security`
    /// command it ends up in.
    fn service(scope: &Path, id: &str) -> String {
        let mut hash = Sha256::new();
        hash.update(scope.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(id.as_bytes());
        let hex: String = hash.finalize()[..12]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        format!("Okena Claude account {hex}")
    }

    fn user() -> anyhow::Result<String> {
        std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .ok()
            .filter(|user| {
                !user.is_empty()
                    && user
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            })
            .ok_or_else(|| anyhow::anyhow!("Could not tell whose Keychain to use ($USER)"))
    }

    fn run(args: &[&str]) -> anyhow::Result<std::process::Output> {
        let mut command = okena_core::process::command("security");
        command.args(args);
        Ok(okena_core::process::safe_output_with_timeout(
            &mut command,
            TIMEOUT,
        )?)
    }

    pub fn read(scope: &Path, id: &str) -> anyhow::Result<Option<String>> {
        let (service, user) = (service(scope, id), user()?);
        let output = run(&["find-generic-password", "-a", &user, "-w", "-s", &service])?;
        match output.status.code() {
            Some(0) => Ok(Some(
                String::from_utf8_lossy(&output.stdout).trim().to_owned(),
            )),
            Some(NOT_FOUND) => Ok(None),
            code => anyhow::bail!(
                "The Keychain refused access (security exit {}); unlock it with `security \
                 unlock-keychain` and try again",
                code.map_or("?".into(), |code| code.to_string())
            ),
        }
    }

    /// The token goes in over stdin, so it never shows in the process list.
    pub fn write(scope: &Path, id: &str, token: &str) -> anyhow::Result<()> {
        let (service, user) = (service(scope, id), user()?);
        let hex: String = token.bytes().map(|byte| format!("{byte:02x}")).collect();
        let line = format!("add-generic-password -U -a \"{user}\" -s \"{service}\" -X \"{hex}\"\n");
        // `security -i` cuts a line off at 4096 bytes.
        anyhow::ensure!(line.len() < 4000, "The token is too long");
        let mut child = okena_core::process::command("security")
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(line.as_bytes())?;
        }
        let start = Instant::now();
        loop {
            match child.try_wait()? {
                Some(status) => {
                    anyhow::ensure!(status.success(), "The Keychain refused the token");
                    return Ok(());
                }
                None if start.elapsed() > TIMEOUT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    anyhow::bail!("The Keychain did not answer (is it locked?)");
                }
                None => std::thread::sleep(Duration::from_millis(25)),
            }
        }
    }

    pub fn delete(scope: &Path, id: &str) -> anyhow::Result<()> {
        let (service, user) = (service(scope, id), user()?);
        let output = run(&["delete-generic-password", "-a", &user, "-s", &service])?;
        anyhow::ensure!(
            matches!(output.status.code(), Some(0 | NOT_FOUND)),
            "security failed"
        );
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        /// Uses the real Keychain, under an item for a folder that is gone
        /// after the test.
        #[test]
        fn a_token_is_kept_replaced_and_deleted() {
            let dir = tempfile::tempdir().unwrap();
            if let Err(error) = super::write(dir.path(), "id", "sk-ant-oat01-one") {
                assert!(std::env::var_os("CI").is_some(), "{error}");
                return;
            }
            super::write(dir.path(), "id", "sk-ant-oat01-two").unwrap();
            let read = || super::read(dir.path(), "id").unwrap();
            assert_eq!(read().as_deref(), Some("sk-ant-oat01-two"));
            super::delete(dir.path(), "id").unwrap();
            assert_eq!(read(), None);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::path::Path;

    pub fn read(_: &Path, _: &str) -> anyhow::Result<Option<String>> {
        anyhow::bail!("There is no Keychain here")
    }
    pub fn write(_: &Path, _: &str, _: &str) -> anyhow::Result<()> {
        anyhow::bail!("There is no Keychain here")
    }
    pub fn delete(_: &Path, _: &str) -> anyhow::Result<()> {
        Ok(())
    }
}
