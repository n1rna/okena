//! Running a script on a box with the system `ssh`.
//!
//! Never interactive: `BatchMode` refuses a password or passphrase prompt
//! instead of hanging on it, and an unknown host key is accepted the first
//! time (`accept-new`) and checked ever after. Scripts go over stdin to
//! `sh -s`, so nothing in them is quoted twice. Blocking: call it on the
//! blocking pool.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Seconds `ssh` waits for the TCP connection.
pub const CONNECT_TIMEOUT_SECS: u64 = 15;

/// The options every `ssh` okena runs takes.
pub fn base_options() -> Vec<String> {
    [
        "-o",
        "BatchMode=yes",
        "-o",
        &format!("ConnectTimeout={CONNECT_TIMEOUT_SECS}"),
        "-o",
        "StrictHostKeyChecking=accept-new",
        "-o",
        "ServerAliveInterval=15",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// The arguments that run a script from stdin on `destination`.
pub fn script_args(destination: &str) -> Vec<String> {
    let mut args = base_options();
    // `--` keeps a destination that starts with `-` from being read as an
    // option.
    args.extend(["--".into(), destination.into(), "sh -s".into()]);
    args
}

/// What a script printed and how it ended.
pub struct ScriptOutput {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl ScriptOutput {
    pub fn success(&self) -> bool {
        self.status == Some(0)
    }

    /// The last non-empty line of stderr, else of stdout: what to show when it
    /// failed.
    pub fn last_line(&self) -> String {
        last_line(&self.stderr)
            .or_else(|| last_line(&self.stdout))
            .unwrap_or_default()
    }
}

fn last_line(text: &str) -> Option<String> {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
}

/// Run `script` on `destination`, handing each output line to `on_line` as it
/// arrives, and kill it past `timeout`.
pub fn run(
    destination: &str,
    script: &str,
    timeout: Duration,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
) -> Result<ScriptOutput, String> {
    let mut child = Command::new("ssh")
        .args(script_args(destination))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run ssh: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        // A script that cannot be written fails below with ssh's own error.
        let _ = stdin.write_all(script.as_bytes());
    }
    let reader = |stream: Option<Box<dyn std::io::Read + Send>>| {
        let on_line = on_line.clone();
        std::thread::spawn(move || {
            let mut all = String::new();
            if let Some(stream) = stream {
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };
                    on_line(&line);
                    all.push_str(&line);
                    all.push('\n');
                }
            }
            all
        })
    };
    let out = reader(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
    );
    let err = reader(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
    );
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "timed out after {}",
                    super::format_duration(timeout)
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("ssh: {e}")),
        }
    };
    Ok(ScriptOutput {
        status: status.code(),
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

/// Run `script` and keep its output to itself.
pub fn run_quiet(
    destination: &str,
    script: &str,
    timeout: Duration,
) -> Result<ScriptOutput, String> {
    run(destination, script, timeout, Arc::new(|_| {}))
}

/// Whether `destination` is something to hand `ssh`: no whitespace or
/// control characters, not an option.
pub fn valid_destination(destination: &str) -> Result<(), String> {
    let d = destination.trim();
    if d.is_empty() {
        return Err("an SSH destination is required (user@host or an ~/.ssh/config alias)".into());
    }
    if d.starts_with('-') {
        return Err(format!("{d:?} is not an SSH destination"));
    }
    if d.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "{d:?} is not an SSH destination: it has a space in it"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_runs_in_batch_mode_from_stdin() {
        let args = script_args("me@box");
        let joined = args.join(" ");
        assert!(joined.contains("BatchMode=yes"));
        assert!(joined.contains("ConnectTimeout=15"));
        assert!(joined.ends_with("-- me@box sh -s"));
    }

    #[test]
    fn destinations_are_checked() {
        assert!(valid_destination("box").is_ok());
        assert!(valid_destination("me@10.0.0.2").is_ok());
        assert!(valid_destination("").is_err());
        assert!(valid_destination("-oProxyCommand=x").is_err());
        assert!(valid_destination("a b").is_err());
    }

    #[test]
    fn the_last_line_prefers_stderr() {
        let out = ScriptOutput {
            status: Some(1),
            stdout: "one\ntwo\n".into(),
            stderr: "bad thing\n\n".into(),
        };
        assert_eq!(out.last_line(), "bad thing");
        let out = ScriptOutput {
            status: Some(1),
            stdout: "one\ntwo\n".into(),
            stderr: String::new(),
        };
        assert_eq!(out.last_line(), "two");
    }
}
