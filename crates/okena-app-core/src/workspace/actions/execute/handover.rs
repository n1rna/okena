//! The receiving end of a handover: the part that needs the workspace.
//!
//! The daemon's handover module has already fetched the snapshot and made the
//! branch; this cuts the worktree of it (the repository's creation hooks run,
//! as for any worktree), lays the uncommitted changes over it, puts the
//! conversation where the agent looks for it, and starts the session resuming
//! that conversation with a note on what moved.

use std::path::{Path, PathBuf};
use std::process::Command;

use okena_core::handover::HandoverBundle;
use okena_terminal::shell_config::ShellType;

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn attach(
    ws: &mut Workspace,
    window_id: WindowId,
    _focus_manager: &mut FocusManager,
    bundle: &HandoverBundle,
    repo_project_id: &str,
    branch: &str,
    backend: &dyn TerminalBackend,
    terminals: &TerminalsRegistry,
    settings: &AppSettings,
    cx: &mut impl WorkspaceCx,
) -> ActionResult {
    if ws.project(repo_project_id).is_none() {
        return ActionResult::Err(format!("project not found: {repo_project_id}"));
    }
    let created = super::project::create_worktree(
        ws,
        window_id,
        repo_project_id.to_string(),
        branch.to_string(),
        false,
        None,
        None,
        false,
        None,
        backend,
        terminals,
        settings,
        cx,
    );
    let (worktree_id, worktree_path) = match created {
        ActionResult::Ok(Some(payload)) => {
            let id = payload.get("project_id").and_then(|v| v.as_str());
            let path = payload.get("path").and_then(|v| v.as_str());
            match (id, path) {
                (Some(id), Some(path)) => (id.to_string(), path.to_string()),
                _ => return ActionResult::Err("the worktree was created without an id".into()),
            }
        }
        ActionResult::Ok(None) => return ActionResult::Err("no worktree was created".into()),
        ActionResult::Err(e) => {
            return ActionResult::Err(format!("could not cut the worktree: {e}"));
        }
    };
    let top = match git(Path::new(&worktree_path), &["rev-parse", "--show-toplevel"]) {
        Ok(top) => top,
        Err(e) => return ActionResult::Err(e),
    };
    if let Some(snapshot) = &bundle.repo.snapshot {
        // The index stays at the branch's commit, so the changes show as the
        // uncommitted (and untracked) changes they were.
        let source = format!("--source={snapshot}");
        if let Err(e) = git(
            Path::new(&top),
            &["restore", &source, "--worktree", "--", "."],
        ) {
            return ActionResult::Err(format!("could not lay the uncommitted changes over: {e}"));
        }
    }
    let new_root = match bundle.repo.subdir.trim_matches('/') {
        "" => top.clone(),
        sub => format!("{top}/{sub}"),
    };
    if let Err(e) = place_conversation(bundle, &top, &new_root) {
        return ActionResult::Err(format!("could not place the conversation: {e}"));
    }

    // ── The session ──────────────────────────────────────────────────────────
    let s = &bundle.session;
    let name = if s.name.trim().is_empty() {
        branch.to_string()
    } else {
        s.name.clone()
    };
    let session_id = match ws.add_project(
        name.clone(),
        new_root.clone(),
        true,
        &settings.hooks,
        window_id,
        cx,
    ) {
        Ok(id) => id,
        Err(e) => return ActionResult::Err(format!("could not create the session: {e}")),
    };
    ws.place_in_space_of(&session_id, &[repo_project_id.to_string()]);
    if let Some(task) = &s.task_ref
        && let Some(p) = ws.data.projects.iter_mut().find(|p| p.id == worktree_id)
    {
        p.task_ref = Some(task.clone());
        p.also_tasks = s.also_tasks.clone();
    }
    let command = agent_command(settings, &bundle.agent.program);
    let mut launch = vec![
        "--session-id".to_string(),
        bundle.agent.conversation.clone(),
    ];
    if let Some(model) = &bundle.agent.model {
        launch.extend(["--model".to_string(), model.clone()]);
    }
    let launch = ShellType::Custom {
        path: command.clone(),
        args: launch,
    };
    if let Some(p) = ws.data.projects.iter_mut().find(|p| p.id == session_id) {
        p.task_ref = s.task_ref.clone();
        p.also_tasks = s.also_tasks.clone();
        // Something has to say this is an agent session; a free-form one
        // says it with its goal.
        p.custom_session = s.custom_session.clone().or_else(|| {
            s.task_ref
                .is_none()
                .then(|| format!("Moved from {}: {name}", bundle.from))
        });
        p.agent_purpose = s.purpose.clone();
        p.agent = s.state.clone();
        // Still the sub-agent of whoever started it, on whichever machine
        // (`started_by_machine`, `None` when that is this one).
        p.started_by = s.started_by.clone();
        p.started_by_machine = s.started_by_machine.clone();
        p.default_shell = Some(launch.clone());
        if let Some(layout) = p.layout.as_mut() {
            let first = layout.find_first_terminal_path();
            if let Some(LayoutNode::Terminal { agent, .. }) = layout.get_at_path_mut(&first) {
                *agent = true;
            }
        }
    }
    // The client's options came with the session's state.
    let options = s.state.as_ref().and_then(|a| a.launch.as_ref());
    let Some(mut resume) = super::agent_resume::resume_shell(&launch, settings, options) else {
        return ActionResult::Err(format!("okena cannot resume {command} here"));
    };
    let to = okena_core::handover::machine_name();
    let note = okena_core::handover::arrival_note(bundle, &to, &new_root, branch);
    if let ShellType::Custom { args, .. } = &mut resume {
        args.extend(super::briefs::brief_args(&command, &note));
    }
    let agent_path = ws
        .project(&session_id)
        .and_then(|p| p.layout.as_ref())
        .and_then(|l| l.agent_terminal_path());
    match agent_path {
        Some(path) => ws.set_terminal_shell(&session_id, &path, resume, cx),
        None => return ActionResult::Err("the session has no pane for its agent".into()),
    }
    let spawned = super::spawn_session_terminals(ws, &session_id, backend, terminals, settings, cx);
    ws.notify_data(cx);
    if let ActionResult::Err(e) = spawned {
        return ActionResult::Err(format!("the agent did not start: {e}"));
    }
    if let Some(dir) = okena_core::handover::upload_dir(&bundle.transfer) {
        let _ = std::fs::remove_dir_all(dir);
    }
    ActionResult::Ok(Some(serde_json::json!({
        "project_id": session_id,
        "worktree_id": worktree_id,
        "root": new_root,
        "branch": branch,
        "machine": to,
    })))
}

/// The agent command to run here for `program`: this machine's configured
/// one when it is the same program (its path may differ), else the bare name.
fn agent_command(settings: &AppSettings, program: &str) -> String {
    settings
        .harness
        .agent_command
        .as_deref()
        .map(str::trim)
        .filter(|c| super::agent_resume::program(c) == program)
        .map(str::to_string)
        .unwrap_or_else(|| program.to_string())
}

/// Copy the uploaded conversation to where Claude looks for conversations
/// held in `new_root`, with the sender's checkout path rewritten to this one.
fn place_conversation(
    bundle: &HandoverBundle,
    new_top: &str,
    new_root: &str,
) -> Result<(), String> {
    let uploads = okena_core::handover::upload_dir(&bundle.transfer)
        .ok_or("no profile to read the upload from")?;
    let home = okena_core::handover::claude_home().ok_or("no home directory")?;
    let dir = home
        .join("projects")
        .join(okena_core::handover::claude_project_dir(new_root));
    let old_top = old_top(&bundle.old_root, &bundle.repo.subdir);
    for name in &bundle.files {
        if !okena_core::handover::safe_relative(name) {
            return Err(format!("refused a file named {name}"));
        }
        let from = uploads.join(name);
        let to: PathBuf = dir.join(name);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let bytes = std::fs::read(&from).map_err(|e| format!("{}: {e}", from.display()))?;
        let bytes = match String::from_utf8(bytes) {
            Ok(text) if !old_top.is_empty() => text.replace(&old_top, new_top).into_bytes(),
            Ok(text) => text.into_bytes(),
            Err(e) => e.into_bytes(),
        };
        std::fs::write(&to, bytes).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    Ok(())
}

/// The sender's checkout top: its session directory without the subdir.
fn old_top(old_root: &str, subdir: &str) -> String {
    let root = old_root.trim_end_matches('/');
    match subdir.trim_matches('/') {
        "" => root.to_string(),
        sub => root
            .strip_suffix(sub)
            .map(|r| r.trim_end_matches('/').to_string())
            .unwrap_or_else(|| root.to_string()),
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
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
    #[test]
    fn the_checkout_top_is_the_root_without_its_subdir() {
        assert_eq!(super::old_top("/w/app/web", "web"), "/w/app");
        assert_eq!(super::old_top("/w/app/", ""), "/w/app");
    }
}
