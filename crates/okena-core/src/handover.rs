//! Moving a running agent session to another machine.
//!
//! The daemon that has the session (the sender) stops its agent, snapshots its
//! checkout — the branch's commits and every uncommitted change — into a
//! hidden ref on the repository's own remote, and uploads the agent's
//! conversation to the receiving daemon. The receiver fetches the snapshot,
//! cuts a worktree of the same branch with the same changes, and resumes the
//! same conversation there, told what moved. See
//! `docs/reference/handover.md`.

use serde::{Deserialize, Serialize};

/// Where a snapshot of the checkout is pushed: one ref per transfer, deleted
/// by the sender once the receiver has fetched it.
pub fn snapshot_ref(transfer: &str) -> String {
    format!("refs/okena/handover/{transfer}")
}

/// Everything the receiver needs, beyond the files uploaded under `transfer`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HandoverBundle {
    /// Names the upload directory and the snapshot ref. A UUID.
    pub transfer: String,
    /// The machine it comes from, for the agent's note and the session.
    pub from: String,
    pub session: HandoverSession,
    pub agent: HandoverAgent,
    pub repo: HandoverRepo,
    /// The session's directory on the sender. Paths under the checkout in the
    /// conversation are rewritten to the receiver's.
    pub old_root: String,
    /// The conversation's files, as uploaded: the transcript first, then
    /// whatever the agent kept beside it (sub-agent transcripts), relative to
    /// the conversation's own directory.
    #[serde(default)]
    pub files: Vec<String>,
}

/// The session record carried over, so the receiver lists it as the same
/// work: its name, task and what it has reported.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HandoverSession {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_ref: Option<crate::tasks::TaskRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_tasks: Vec<crate::tasks::TaskRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<crate::harness::AgentPurpose>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<crate::harness::AgentSessionState>,
    /// The agent session that started this one, so it stays its sub-agent
    /// on the other machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<String>,
    /// The machine `started_by` is on, by `machine_id`. The sender fills in
    /// its own when the starter is beside it; the receiver drops it when the
    /// starter is beside it there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by_machine: Option<String>,
}

/// The agent and the conversation to resume.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HandoverAgent {
    /// The program, without the sender's path: `claude`.
    pub program: String,
    /// The conversation id the agent was launched with.
    pub conversation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// The checkout the session works in.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HandoverRepo {
    /// `origin`'s URL on the sender; the receiver finds its own clone of the
    /// same repository by it.
    pub remote_url: String,
    /// The branch checked out, `None` on a detached HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The commit HEAD was on.
    pub head: String,
    /// A commit on top of `head` whose tree is the working tree, uncommitted
    /// and untracked files included. `None` when the checkout was clean.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    /// The session's directory inside the checkout, `""` at its top.
    #[serde(default)]
    pub subdir: String,
}

/// `owner/repo` on its host, whichever way the URL spells it:
/// `git@github.com:a/b.git` and `https://github.com/a/b` are one repository.
pub fn repo_identity(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let rest = match url.split_once("://") {
        Some((_, rest)) => rest,
        // scp-like: user@host:path
        None => url,
    };
    let rest = rest.rsplit_once('@').map(|(_, r)| r).unwrap_or(rest);
    let rest = rest.replacen(':', "/", 1);
    // A port, or the scp colon now a slash: host/owner/repo either way.
    let mut parts = rest.split('/').filter(|s| !s.is_empty());
    let host = parts
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let path: Vec<&str> = parts.filter(|p| p.parse::<u16>().is_err()).collect();
    format!("{host}/{}", path.join("/").to_ascii_lowercase())
}

/// Claude Code's directory name for conversations held in `cwd`: every
/// character that is not an ASCII letter or digit becomes `-`.
pub fn claude_project_dir(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Whether `name` is a relative path that stays inside the directory it is
/// joined to: no root, no `..`, nothing empty.
pub fn safe_relative(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('/')
        && !name.contains('\\')
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Where the files of transfer `transfer` are uploaded on the receiver.
pub fn upload_dir(transfer: &str) -> Option<std::path::PathBuf> {
    crate::profiles::try_current().map(|p| p.root.join("handover").join(transfer))
}

/// Claude Code's own directory for the user this daemon runs as:
/// `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
pub fn claude_home() -> Option<std::path::PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) if !dir.is_empty() => Some(dir.into()),
        _ => dirs::home_dir().map(|h| h.join(".claude")),
    }
}

/// This machine's name, for telling an agent where it now runs.
pub fn machine_name() -> String {
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "this machine".to_string())
}

/// What the agent is told as its conversation resumes on the new machine.
pub fn arrival_note(bundle: &HandoverBundle, to: &str, new_root: &str, branch: &str) -> String {
    let changes = if bundle.repo.snapshot.is_some() {
        "Your uncommitted changes came with you, uncommitted as they were."
    } else {
        "The checkout was clean when you moved; nothing was left behind."
    };
    let renamed = match bundle.repo.branch.as_deref() {
        Some(b) if b != branch => {
            format!(" (`{b}` was taken here, so the branch is now `{branch}`)")
        }
        _ => String::new(),
    };
    format!(
        "[okena handover] This session was moved from {from} to {to}. You are the same agent \
         with the same conversation, continuing on another machine.\n\n\
         - Your working directory is now `{new_root}` (it was `{old_root}`). Paths from earlier \
         in this conversation have been rewritten to it; if you still meet the old path, read \
         it as this one.\n\
         - Branch `{branch}`{renamed}, at the same commit. {changes}\n\
         - Nothing you had running there (dev servers, watchers, background shells) came along, \
         and ports differ here: start again what you need, using this machine's ports.\n\n\
         Check `git status` to confirm the checkout, then carry on with the task where you left \
         off. If you were waiting on the user, keep waiting.",
        from = bundle.from,
        old_root = bundle.old_root,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_and_https_urls_name_one_repository() {
        let a = repo_identity("git@github.com:nance-ai/nance.git");
        assert_eq!(a, "github.com/nance-ai/nance");
        assert_eq!(repo_identity("https://github.com/nance-ai/nance.git"), a);
        assert_eq!(repo_identity("https://github.com/Nance-AI/nance/"), a);
        assert_eq!(repo_identity("ssh://git@github.com:22/nance-ai/nance"), a);
        assert_ne!(repo_identity("git@github.com:nance-ai/other.git"), a);
    }

    #[test]
    fn claude_names_a_directory_after_its_path() {
        assert_eq!(
            claude_project_dir("/Users/nima/p/okena"),
            "-Users-nima-p-okena"
        );
        assert_eq!(
            claude_project_dir("/data/repos/nance-wt/feat.x"),
            "-data-repos-nance-wt-feat-x"
        );
    }

    #[test]
    fn upload_names_stay_inside_their_directory() {
        assert!(safe_relative("abc.jsonl"));
        assert!(safe_relative("abc/subagents/a.jsonl"));
        assert!(!safe_relative("../x"));
        assert!(!safe_relative("/etc/passwd"));
        assert!(!safe_relative("a//b"));
        assert!(!safe_relative(""));
    }
}
