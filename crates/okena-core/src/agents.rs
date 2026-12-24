//! Recognizing which terminal sessions are running a coding agent.
//!
//! A heuristic over the session's launch command and OSC title, so it is
//! labelled as such wherever it surfaces rather than presented as
//! authoritative. An agent that renames its own title, or one launched through
//! a wrapper script, will be missed; nothing here should be read as "these are
//! all the agents".
//!
//! Lives in `okena-core` because the daemon decides agent activity per terminal
//! and has to agree with every client about which terminals are agents.

use crate::shell::ShellType;

/// Commands that identify an AI coding agent okena knows.
///
/// Matched against the session's custom-shell command and its terminal title.
/// Deliberately a short, explicit list: a broad pattern would sweep in ordinary
/// shells and make the view untrustworthy.
pub const AGENT_COMMANDS: &[&str] = &[
    "claude",
    "copilot",
    "codex",
    "opencode",
    "agy",
    "cursor-agent",
];

/// Other names an agent's process goes by, and the command it is known as.
/// Antigravity's `agy` is a launcher that execs the `antigravity` binary, so
/// that is the name in the pane's foreground.
const AGENT_ALIASES: &[(&str, &str)] = &[("antigravity", "agy")];

/// The agent command `name` (a [`command_name`]) is, through its aliases.
pub fn known_agent(name: &str) -> Option<&'static str> {
    AGENT_COMMANDS
        .iter()
        .copied()
        .find(|c| *c == name)
        .or_else(|| {
            AGENT_ALIASES
                .iter()
                .find(|(alias, _)| *alias == name)
                .map(|(_, c)| *c)
        })
}

/// Shells a session can be left on. Launched as a session's command they are
/// a plain shell, not an agent okena does not know.
const PLAIN_SHELLS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "fish",
    "dash",
    "ksh",
    "tcsh",
    "csh",
    "nu",
    "pwsh",
    "powershell",
    "cmd",
    "wsl",
];

/// The lowercase command name of `path`, without directory or `.exe`.
pub fn command_name(path: &str) -> String {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let base = base.to_ascii_lowercase();
    match base.strip_suffix(".exe") {
        Some(stem) => stem.to_string(),
        None => base,
    }
}

/// Identify the agent a session is running, if any.
///
/// Returns the matched command name so the UI can label the row ("claude")
/// rather than asserting a vendor.
pub fn detect_agent(shell: &ShellType, title: Option<&str>) -> Option<String> {
    // A custom shell or direct program records the command okena launched,
    // which is the strongest signal available — it is what okena itself ran,
    // not what the process later claimed via an escape sequence.
    if let ShellType::Custom { path, .. } | ShellType::Program { path, .. } = shell
        && let Some(cmd) = known_agent(&command_name(path))
    {
        return Some(cmd.to_string());
    }
    // Fall back to the OSC title, which most agents set. Weaker: a shell
    // sitting in a directory named "claude" would match, so require the title
    // to start with the command.
    let title = title?.trim().to_ascii_lowercase();
    AGENT_COMMANDS
        .iter()
        .find(|c| title == **c || title.starts_with(&format!("{c} ")))
        .map(|c| (*c).to_string())
}

/// Identify the agent a session's terminal runs, including one okena does not
/// know.
///
/// `session` says the terminal belongs to an agent session, where the command
/// okena launched is the agent whatever it is called — the `agent_command` a
/// user configured. A plain shell there is still a shell.
pub fn detect_session_agent(
    shell: &ShellType,
    title: Option<&str>,
    session: bool,
) -> Option<String> {
    if let Some(agent) = detect_agent(shell, title) {
        return Some(agent);
    }
    match shell {
        ShellType::Custom { path, .. } | ShellType::Program { path, .. } if session => {
            let base = command_name(path);
            (!base.is_empty() && !PLAIN_SHELLS.contains(&base.as_str())).then_some(base)
        }
        _ => None,
    }
}

/// Normalize a harness id an agent reported over `OSC 9001` (such as
/// `"claude-code"`, `"opencode"`, `"codex"`, `"antigravity"`) into the command
/// name okena displays (`"claude"`, `"opencode"`, `"codex"`, `"agy"`).
/// Returns `None` for empty strings or the generic placeholder `"agent"`.
pub fn normalize_reported_agent(agent: &str) -> Option<String> {
    let trimmed = agent.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("claude-code") {
        return Some("claude".to_string());
    }
    let name = command_name(trimmed);
    if name.is_empty() || name == "agent" {
        return None;
    }
    Some(known_agent(&name).map(str::to_string).unwrap_or(name))
}

/// What okena can see of a pane that is not its session's agent pane, to
/// tell whether someone opened an agent there.
#[derive(Clone, Copy, Debug, Default)]
pub struct PaneSignals<'a> {
    /// The agent its launch command or OSC title names ([`detect_agent`]).
    pub by_launch: Option<&'a str>,
    /// The name of the process in the pane's foreground, under its shell.
    pub foreground: Option<&'a str>,
    /// The harness id of an agent that reported a session identity there
    /// (`claude-code`, `codex`, `opencode`, …).
    pub reported_agent: Option<&'a str>,
    /// Whether the pane carries an agent status (`OSC 7501` / `OSC 9001`).
    pub has_status: bool,
}

/// The agent a pane runs, when it is not its session's agent pane: an agent
/// someone opened beside the session's own — a split of the orchestrator
/// running `claude`, OpenCode in a new tab. `None` for a plain shell.
///
/// An agent typed at a prompt runs on the pane's shell and titles itself
/// with its task, so its launch and title rarely say so. Its process does,
/// and so does the status it sets on the pane, which it clears when it exits.
/// The process wins for the name, since it is what runs now; a status alone
/// names the agent by the harness that reported an identity there. Neither a
/// hook event nor an identity counts by itself: both outlive the agent.
pub fn detect_pane_agent(signals: &PaneSignals) -> Option<String> {
    if let Some(cmd) = signals.by_launch {
        return Some(cmd.to_string());
    }
    if let Some(cmd) = signals
        .foreground
        .map(command_name)
        .and_then(|name| known_agent(&name))
    {
        return Some(cmd.to_string());
    }
    if !signals.has_status {
        return None;
    }
    Some(
        signals
            .reported_agent
            .and_then(normalize_reported_agent)
            .unwrap_or_else(|| "agent".to_string()),
    )
}

/// How to name an agent to a reader: "Claude" for `claude`, and an agent
/// okena does not know by its command, capitalised.
pub fn display_name(command: &str) -> String {
    match command {
        "claude" => "Claude".to_string(),
        "codex" => "Codex".to_string(),
        "copilot" => "Copilot".to_string(),
        "opencode" => "OpenCode".to_string(),
        "agy" => "Antigravity".to_string(),
        "cursor-agent" => "Cursor".to_string(),
        other => {
            let mut chars = other.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AGENT_COMMANDS, command_name, detect_agent, detect_session_agent, display_name,
        known_agent, normalize_reported_agent,
    };
    use crate::shell::ShellType;

    fn custom(path: &str) -> ShellType {
        ShellType::Custom {
            path: path.to_string(),
            args: Vec::new(),
        }
    }

    #[test]
    fn a_pane_agent_is_found_by_its_process_or_its_own_reports() {
        use super::{PaneSignals, detect_pane_agent};
        assert_eq!(detect_pane_agent(&PaneSignals::default()), None);
        let by_process = PaneSignals {
            foreground: Some("claude"),
            ..Default::default()
        };
        assert_eq!(detect_pane_agent(&by_process).as_deref(), Some("claude"));
        let vim = PaneSignals {
            foreground: Some("vim"),
            ..Default::default()
        };
        assert_eq!(detect_pane_agent(&vim), None);
        let reported = PaneSignals {
            has_status: true,
            reported_agent: Some("claude-code"),
            ..Default::default()
        };
        assert_eq!(detect_pane_agent(&reported).as_deref(), Some("claude"));
        let status_only = PaneSignals {
            has_status: true,
            ..Default::default()
        };
        assert_eq!(detect_pane_agent(&status_only).as_deref(), Some("agent"));
        // An identity alone is sticky — it outlives the agent — so it does
        // not make a pane an agent by itself.
        let identity_only = PaneSignals {
            reported_agent: Some("codex"),
            ..Default::default()
        };
        assert_eq!(detect_pane_agent(&identity_only), None);
        let launched = PaneSignals {
            by_launch: Some("opencode"),
            ..Default::default()
        };
        assert_eq!(detect_pane_agent(&launched).as_deref(), Some("opencode"));
    }

    #[test]
    fn detects_agent_from_launch_command() {
        assert_eq!(
            detect_agent(&custom("claude"), None).as_deref(),
            Some("claude")
        );
        // An absolute path still resolves to its basename.
        assert_eq!(
            detect_agent(&custom("/opt/homebrew/bin/copilot"), None).as_deref(),
            Some("copilot")
        );
        assert_eq!(
            detect_agent(&custom(r"C:\tools\codex.exe"), None).as_deref(),
            Some("codex")
        );
        assert_eq!(
            detect_agent(&custom("/opt/homebrew/bin/opencode"), None).as_deref(),
            Some("opencode")
        );
    }

    #[test]
    fn plain_shell_is_not_an_agent() {
        assert_eq!(detect_agent(&ShellType::Default, None), None);
        assert_eq!(detect_agent(&custom("/bin/zsh"), None), None);
    }

    #[test]
    fn detects_agent_from_title() {
        assert_eq!(
            detect_agent(&ShellType::Default, Some("claude")).as_deref(),
            Some("claude")
        );
        assert_eq!(
            detect_agent(&ShellType::Default, Some("Copilot working…")).as_deref(),
            Some("copilot")
        );
    }

    #[test]
    fn title_must_start_with_the_command() {
        // A shell sitting in a directory named after an agent must not match —
        // that would fill the view with things that aren't agents.
        assert_eq!(
            detect_agent(&ShellType::Default, Some("~/src/claude")),
            None
        );
        assert_eq!(
            detect_agent(&ShellType::Default, Some("vim claude.rs")),
            None
        );
    }

    #[test]
    fn command_match_is_exact_not_substring() {
        // `claudius` is not `claude`.
        assert_eq!(detect_agent(&custom("claudius"), None), None);
    }

    #[test]
    fn agent_command_list_is_lowercase() {
        // Detection lowercases its input, so an uppercase entry could never match.
        for c in AGENT_COMMANDS {
            assert_eq!(*c, &c.to_ascii_lowercase(), "{c} must be lowercase");
        }
    }

    #[test]
    fn a_sessions_unknown_command_is_its_agent() {
        assert_eq!(
            detect_session_agent(&custom("/usr/local/bin/aider"), None, true).as_deref(),
            Some("aider")
        );
        // Outside a session an unknown command is just a program.
        assert_eq!(detect_session_agent(&custom("aider"), None, false), None);
    }

    #[test]
    fn a_session_left_on_a_shell_has_no_agent() {
        for shell in ["/bin/zsh", "bash", r"C:\Windows\System32\cmd.exe", "pwsh"] {
            assert_eq!(
                detect_session_agent(&custom(shell), None, true),
                None,
                "{shell}"
            );
        }
        assert_eq!(detect_session_agent(&ShellType::Default, None, true), None);
    }

    #[test]
    fn command_names_drop_directory_and_extension() {
        assert_eq!(command_name("/opt/bin/Claude"), "claude");
        assert_eq!(command_name(r"C:\x\codex.EXE"), "codex");
    }

    #[test]
    fn agents_are_named_for_a_reader() {
        assert_eq!(display_name("claude"), "Claude");
        assert_eq!(display_name("codex"), "Codex");
        assert_eq!(display_name("opencode"), "OpenCode");
        assert_eq!(display_name("aider"), "Aider");
        assert_eq!(display_name(""), "");
    }

    #[test]
    fn cursor_is_known_by_the_name_only_it_uses() {
        // Its installer also links the CLI as `agent`, a name too general to
        // recognize, and the one a reported placeholder uses.
        let shell = ShellType::Custom {
            path: "/home/me/.local/bin/cursor-agent".into(),
            args: vec![],
        };
        assert_eq!(detect_agent(&shell, None).as_deref(), Some("cursor-agent"));
        assert_eq!(known_agent("agent"), None);
        assert_eq!(display_name("cursor-agent"), "Cursor");
        assert_eq!(
            normalize_reported_agent("cursor-agent").as_deref(),
            Some("cursor-agent")
        );
    }

    #[test]
    fn antigravity_is_known_by_its_launcher_and_its_process() {
        use super::{PaneSignals, detect_pane_agent, known_agent};
        assert_eq!(known_agent("agy"), Some("agy"));
        assert_eq!(known_agent("antigravity"), Some("agy"));
        assert_eq!(known_agent("bash"), None);
        let shell = ShellType::Custom {
            path: "/usr/local/bin/agy".into(),
            args: vec![],
        };
        assert_eq!(detect_agent(&shell, None).as_deref(), Some("agy"));
        let pane = PaneSignals {
            foreground: Some("antigravity"),
            ..Default::default()
        };
        assert_eq!(detect_pane_agent(&pane).as_deref(), Some("agy"));
        assert_eq!(display_name("agy"), "Antigravity");
    }

    #[test]
    fn normalize_reported_agent_maps_harnesses_and_rejects_generic() {
        use super::normalize_reported_agent;
        assert_eq!(
            normalize_reported_agent("claude-code").as_deref(),
            Some("claude")
        );
        assert_eq!(
            normalize_reported_agent("opencode").as_deref(),
            Some("opencode")
        );
        assert_eq!(
            normalize_reported_agent("antigravity").as_deref(),
            Some("agy")
        );
        assert_eq!(
            normalize_reported_agent("/opt/bin/codex").as_deref(),
            Some("codex")
        );
        assert_eq!(normalize_reported_agent("agent"), None);
        assert_eq!(normalize_reported_agent("  "), None);
    }

    #[test]
    fn detects_agent_from_program_shell() {
        let shell = ShellType::Program {
            path: "/opt/homebrew/bin/opencode".into(),
            args: vec![],
        };
        assert_eq!(detect_agent(&shell, None).as_deref(), Some("opencode"));
        assert_eq!(
            detect_session_agent(&shell, None, true).as_deref(),
            Some("opencode")
        );
    }
}
