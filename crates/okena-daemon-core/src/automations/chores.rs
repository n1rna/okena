//! Chores an unattended box does for itself, each minute: answer Claude's
//! Fable-limit dialog so a turn carries on on the fallback model, and keep
//! each main checkout's default branch current. The decisions are in
//! `okena_automations::chores`; this does the I/O.

use std::path::Path;
use std::process::Command;

use okena_automations::{AutomationsConfig, FallbackKey, fable_fallback};

use super::{Engine, now_secs};

/// The terminal each open agent session runs its agent in.
fn agent_terminals(engine: &Engine) -> Vec<(String, String)> {
    let ws = engine.workspace.lock();
    ws.projects()
        .iter()
        .filter(|p| p.is_any_agent_session() && p.closed_at.is_none())
        .filter_map(|p| {
            let layout = p.layout.as_ref()?;
            let path = layout.agent_terminal_path()?;
            match layout.get_at_path(&path)? {
                okena_workspace::state::LayoutNode::Terminal {
                    terminal_id: Some(id),
                    ..
                } => Some((p.name.clone(), id.clone())),
                _ => None,
            }
        })
        .collect()
}

pub async fn fable(engine: &mut Engine) {
    for (session, terminal) in agent_terminals(engine) {
        let screen = engine
            .action(serde_json::json!({ "action": "read_content", "terminal_id": terminal }))
            .await;
        let Ok(Some(screen)) = screen else { continue };
        let Some(key) = fable_fallback(screen["content"].as_str().unwrap_or("")) else {
            continue;
        };
        let press = match key {
            FallbackKey::Digit(d) => serde_json::json!({
                "action": "send_text", "terminal_id": terminal, "text": d.to_string(),
            }),
            FallbackKey::Enter => serde_json::json!({
                "action": "send_special_key", "terminal_id": terminal, "key": "Enter",
            }),
        };
        match engine.action(press).await {
            Ok(_) => log::info!("[automations] {session}: Fable limit, switched models and continued"),
            Err(e) => log::warn!("[automations] {session}: could not answer the Fable dialog: {e}"),
        }
    }
}

/// Fast-forward each main checkout's default branch, every
/// `interval_minutes`.
pub async fn main_pull(engine: &mut Engine, config: &AutomationsConfig) {
    let every = i64::from(config.main_pull.interval_minutes.max(5)) * 60;
    let now = now_secs();
    if now - engine.main_pull_at < every - 5 {
        return;
    }
    engine.main_pull_at = now;
    let paths: Vec<(String, String)> = if config.main_pull.projects.is_empty() {
        let ws = engine.workspace.lock();
        ws.projects()
            .iter()
            .filter(|p| !p.is_any_agent_session() && p.worktree_info.is_none())
            .map(|p| (p.name.clone(), p.path.clone()))
            .collect()
    } else {
        config
            .main_pull
            .projects
            .iter()
            .filter_map(|spec| engine.resolve_project(spec).map(|(_, path)| (spec.clone(), path)))
            .collect()
    };
    let results = tokio::task::spawn_blocking(move || {
        paths
            .into_iter()
            .filter(|(_, path)| Path::new(path).join(".git").exists())
            .map(|(name, path)| (name, pull(Path::new(&path))))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    for (name, result) in results {
        match result {
            Ok(Some(note)) => log::info!("[automations] main pull {name}: {note}"),
            Ok(None) => {}
            Err(e) => log::warn!("[automations] main pull {name}: {e}"),
        }
    }
}

/// Bring the default branch up to its remote, fast-forward only. Checked
/// out, it moves only with a clean working tree; otherwise the local branch
/// is updated in place.
fn pull(repo: &Path) -> Result<Option<String>, String> {
    let default = git(repo, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .ok()
        .and_then(|r| r.strip_prefix("origin/").map(str::to_string))
        .unwrap_or_else(|| "main".to_string());
    let current = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    let before = git(repo, &["rev-parse", &default]).unwrap_or_default();
    if current == default {
        if !git(repo, &["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
            return Ok(Some(format!("{default} has local changes; left alone")));
        }
        git(repo, &["fetch", "--quiet", "origin", &default])?;
        git(repo, &["merge", "--ff-only", "--quiet", &format!("origin/{default}")])?;
    } else {
        git(repo, &["fetch", "--quiet", "origin", &format!("{default}:{default}")])?;
    }
    let after = git(repo, &["rev-parse", &default]).unwrap_or_default();
    Ok((before != after).then(|| format!("{default} moved to {}", after.get(..10).unwrap_or(&after))))
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .expect("git")
            .success();
        assert!(ok, "git {args:?}");
    }

    /// An upstream with one more commit than a clone of it.
    fn behind() -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().expect("tempdir");
        let up = root.path().join("up");
        std::fs::create_dir(&up).expect("mkdir");
        run(&up, &["init", "-q", "-b", "main"]);
        run(&up, &["commit", "-q", "--allow-empty", "-m", "one"]);
        run(root.path(), &["clone", "-q", "up", "clone"]);
        run(&up, &["commit", "-q", "--allow-empty", "-m", "two"]);
        let clone = root.path().join("clone");
        (root, clone)
    }

    #[test]
    fn a_clean_checkout_of_main_fast_forwards() {
        let (_root, clone) = behind();
        let note = pull(&clone).expect("pull");
        assert!(note.is_some_and(|n| n.starts_with("main moved")));
        assert_eq!(git(&clone, &["log", "-1", "--format=%s"]).unwrap(), "two");
    }

    #[test]
    fn main_moves_while_another_branch_is_checked_out() {
        let (_root, clone) = behind();
        run(&clone, &["switch", "-q", "-c", "feature"]);
        pull(&clone).expect("pull");
        assert_eq!(git(&clone, &["log", "-1", "--format=%s", "main"]).unwrap(), "two");
        assert_eq!(git(&clone, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap(), "feature");
    }

    #[test]
    fn local_changes_on_main_are_left_alone() {
        let (_root, clone) = behind();
        std::fs::write(clone.join("tracked"), "x").expect("write");
        run(&clone, &["add", "tracked"]);
        let note = pull(&clone).expect("pull");
        assert!(note.is_some_and(|n| n.contains("local changes")));
        assert_eq!(git(&clone, &["log", "-1", "--format=%s"]).unwrap(), "one");
    }
}
