//! GitHub through the `gh` CLI, under whatever account it is logged in as.
//! Blocking: call from the blocking pool. Shared by the supervisor's loops,
//! ticket claims, test environments and the Home page's pull requests.

use std::path::Path;
use std::process::Command;

fn gh() -> Command {
    let mut cmd = match okena_git::repository::resolved_gh_path() {
        Some(path) => Command::new(path),
        None => Command::new("gh"),
    };
    cmd.env("GH_PROMPT_DISABLED", "1").env("NO_COLOR", "1");
    cmd
}

/// Run gh with `args` in `cwd`, returning stdout, or stderr's gist on failure.
pub fn run(args: &[&str], cwd: Option<&Path>) -> Result<String, String> {
    let mut cmd = gh();
    cmd.args(args);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    let out = cmd.output().map_err(|e| format!("could not run gh: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("gh failed");
        Err(line.trim().to_string())
    }
}

/// The newest PR whose head is `branch`, in the repository at `cwd`.
pub fn pr_for_branch(cwd: &Path, branch: &str) -> Result<Option<(String, String)>, String> {
    let out = run(
        &[
            "pr",
            "list",
            "--head",
            branch,
            "--state",
            "all",
            "--json",
            "state,url",
            "--limit",
            "1",
        ],
        Some(cwd),
    )?;
    let list: Vec<serde_json::Value> =
        serde_json::from_str(&out).map_err(|e| format!("could not read gh's PR list: {e}"))?;
    Ok(list.first().and_then(|pr| {
        Some((
            pr.get("state")?.as_str()?.to_string(),
            pr.get("url")?.as_str()?.to_string(),
        ))
    }))
}
