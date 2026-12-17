//! The Claude Code session running in a pane, read from the file Claude keeps
//! for each running process: `<config dir>/sessions/<pid>.json`, which names
//! the session and the directory it runs in.
//!
//! The other ways the daemon learns a pane's session (okena's hooks, the
//! plugin's agent status, the status line's transcript) are held in memory
//! and only arrive when Claude next acts, so after a daemon restart an idle
//! agent had no conversation to show. This file is there as long as `claude`
//! runs, on any machine, so the chat can always find it.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use okena_core::agent_session::{AgentSession, is_valid_session_id, is_valid_transcript_path};
use parking_lot::Mutex;

/// How deep below the pane's root process `claude` is looked for: the root
/// itself (a pane okena started an agent in), a shell's child, and one more
/// level for a wrapper such as `npx` or `env`.
const MAX_DEPTH: usize = 3;
/// At most this many processes are checked per pane.
const MAX_PROCESSES: usize = 64;
/// A lookup is reused for this long: a chat asks every 1.2 s.
const REUSE_FOR: Duration = Duration::from_secs(3);

/// The session `claude` runs under the pane whose root process is
/// `root_pid`, looked up in each of `config_dirs` (Claude's configuration
/// directories, first match wins). Blocking: reads `/proc` or libproc and a
/// few small files.
pub(crate) fn pane_session(root_pid: u32, config_dirs: &[PathBuf]) -> Option<AgentSession> {
    let mut queue = VecDeque::from([(root_pid, 0)]);
    let mut checked = 0;
    while let Some((pid, depth)) = queue.pop_front() {
        checked += 1;
        if checked > MAX_PROCESSES {
            break;
        }
        if let Some(session) = config_dirs.iter().find_map(|dir| session_of(pid, dir)) {
            return Some(session);
        }
        if depth < MAX_DEPTH {
            queue.extend(
                okena_terminal::terminal::child_pids(pid)
                    .into_iter()
                    .map(|child| (child, depth + 1)),
            );
        }
    }
    None
}

/// When a pane was looked up, and what was found.
type Lookup = (Instant, Option<AgentSession>);

/// [`pane_session`], reused for a few seconds per terminal.
/// `root_pid` is only asked for when the lookup runs (it may fork `tmux`).
pub(crate) fn cached_pane_session(
    terminal_id: &str,
    root_pid: impl FnOnce() -> Option<u32>,
    config_dirs: &[PathBuf],
) -> Option<AgentSession> {
    static CACHE: OnceLock<Mutex<HashMap<String, Lookup>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((at, session)) = cache.lock().get(terminal_id)
        && at.elapsed() < REUSE_FOR
    {
        return session.clone();
    }
    let session = root_pid().and_then(|pid| pane_session(pid, config_dirs));
    let mut cache = cache.lock();
    cache.retain(|_, (at, _)| at.elapsed() < REUSE_FOR);
    cache.insert(terminal_id.to_string(), (Instant::now(), session.clone()));
    session
}

/// Claude's configuration directories to look in: the one okena resolves
/// for its panes, then the default `~/.claude`.
pub(crate) fn config_dirs(resolved: PathBuf) -> Vec<PathBuf> {
    let mut dirs = vec![resolved];
    if let Some(home) = dirs::home_dir() {
        let default = home.join(".claude");
        if !dirs.contains(&default) {
            dirs.push(default);
        }
    }
    dirs
}

#[derive(serde::Deserialize)]
struct ProcessFile {
    pid: u32,
    #[serde(rename = "sessionId")]
    session_id: String,
    #[serde(default)]
    cwd: Option<String>,
}

/// The session in `<dir>/sessions/<pid>.json`, when that file is about `pid`.
fn session_of(pid: u32, dir: &Path) -> Option<AgentSession> {
    let text = std::fs::read_to_string(dir.join("sessions").join(format!("{pid}.json"))).ok()?;
    parse(&text, pid, dir)
}

fn parse(text: &str, pid: u32, dir: &Path) -> Option<AgentSession> {
    let file: ProcessFile = serde_json::from_str(text).ok()?;
    if file.pid != pid || !is_valid_session_id(&file.session_id) {
        return None;
    }
    let transcript = transcript_path(dir, &file.session_id, file.cwd.as_deref())
        .and_then(|path| path.to_str().map(str::to_string))
        .filter(|path| is_valid_transcript_path(path));
    Some(AgentSession {
        agent: "claude-code".to_string(),
        session_id: file.session_id,
        transcript_path: transcript,
    })
}

/// Where Claude writes the session's transcript: `<dir>/projects/<folder of
/// cwd>/<session>.jsonl`. When it is not there, any project folder holding
/// it (Claude's folder naming may change); when it is nowhere yet (a session
/// with no message), where it will be.
fn transcript_path(dir: &Path, session_id: &str, cwd: Option<&str>) -> Option<PathBuf> {
    let name = format!("{session_id}.jsonl");
    let projects = dir.join("projects");
    let expected = cwd.map(|cwd| projects.join(project_folder(cwd)).join(&name));
    if let Some(path) = &expected
        && path.is_file()
    {
        return expected;
    }
    std::fs::read_dir(&projects)
        .ok()
        .and_then(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path().join(&name))
                .find(|path| path.is_file())
        })
        .or(expected)
}

/// Claude's folder name for a working directory: every character but an
/// ASCII letter or digit becomes `-`.
fn project_folder(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "11111111-2222-3333-4444-555555555555";

    fn file(pid: u32, cwd: &str) -> String {
        serde_json::json!({ "pid": pid, "sessionId": ID, "cwd": cwd, "status": "idle" }).to_string()
    }

    #[test]
    fn a_process_file_names_the_session_and_its_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("projects/-work-my-repo");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("{ID}.jsonl")), "{}\n").unwrap();

        let session = parse(&file(42, "/work/my.repo"), 42, dir.path()).expect("session");
        assert_eq!(session.agent, "claude-code");
        assert_eq!(session.session_id, ID);
        assert_eq!(
            session.transcript_path.as_deref(),
            folder.join(format!("{ID}.jsonl")).to_str()
        );
    }

    #[test]
    fn a_transcript_in_another_folder_is_found_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("projects/named-differently");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("{ID}.jsonl")), "{}\n").unwrap();

        let session = parse(&file(7, "/work/repo"), 7, dir.path()).expect("session");
        assert_eq!(
            session.transcript_path.as_deref(),
            folder.join(format!("{ID}.jsonl")).to_str()
        );
    }

    #[test]
    fn a_session_without_a_transcript_yet_points_where_it_will_be() {
        let dir = tempfile::tempdir().unwrap();
        let session = parse(&file(7, "/work/repo"), 7, dir.path()).expect("session");
        let expected = dir.path().join(format!("projects/-work-repo/{ID}.jsonl"));
        assert_eq!(session.transcript_path.as_deref(), expected.to_str());
    }

    #[test]
    fn a_file_about_another_process_or_without_a_session_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(parse(&file(8, "/w"), 9, dir.path()), None);
        let bad = serde_json::json!({ "pid": 9, "sessionId": "not-a-session" }).to_string();
        assert_eq!(parse(&bad, 9, dir.path()), None);
        assert_eq!(parse("not json", 9, dir.path()), None);
    }

    #[test]
    fn the_pane_root_itself_can_be_claude() {
        let dir = tempfile::tempdir().unwrap();
        let pid = std::process::id();
        std::fs::create_dir_all(dir.path().join("sessions")).unwrap();
        std::fs::write(dir.path().join(format!("sessions/{pid}.json")), file(pid, "/w")).unwrap();

        let session = pane_session(pid, &[dir.path().to_path_buf()]).expect("session");
        assert_eq!(session.session_id, ID);
        assert_eq!(pane_session(pid, &[dir.path().join("elsewhere")]), None);
    }

    #[test]
    fn claude_is_found_below_the_pane_shell() {
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sessions")).unwrap();
        std::fs::write(
            dir.path().join(format!("sessions/{}.json", child.id())),
            file(child.id(), "/w"),
        )
        .unwrap();

        let found = pane_session(std::process::id(), &[dir.path().to_path_buf()]);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(found.map(|s| s.session_id).as_deref(), Some(ID));
    }
}
