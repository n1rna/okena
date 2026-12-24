//! `okena agent-event` — how an agent's own hooks tell okena what it is doing.
//!
//! okena injects these into the agents it launches (Claude Code hooks through
//! `--settings`, Codex's `notify`), so they run inside the agent's terminal and
//! read its identity from `$OKENA_TERMINAL_ID`, like `okena mcp` does.
//!
//! A hook runs in the agent's path, so this never fails it: it always exits 0
//! and never writes to stdout, which Claude Code would add to the conversation
//! for a prompt-submit hook.
//!
//! The one exception is `statusline`, which okena sets as Claude Code's status
//! line to be handed the session's cost: there stdout *is* the status line,
//! and it carries whatever the user's own status line prints.

use okena_core::agent_activity::AgentHookEvent;
use serde_json::Value;
use std::io::{IsTerminal, Read};

/// Run the subcommand. Always returns 0; failures go to stderr.
pub fn run(signal: &str, payload: Option<&str>) -> i32 {
    if signal == "statusline" {
        return status_line();
    }
    if signal == "agy-statusline" {
        return agy_status_line();
    }
    if signal == "cursor-hook" {
        return cursor_hook();
    }
    if signal == "usage" {
        return usage(payload);
    }
    let stdin = matches!(signal, "needs-input" | "tool")
        .then(read_stdin)
        .flatten();
    let Some(event) = interpret(signal, stdin.as_deref(), payload) else {
        return 0;
    };
    let Ok(terminal_id) = std::env::var("OKENA_TERMINAL_ID") else {
        return 0;
    };
    let pushed_from = (signal == "tool")
        .then(|| stdin.as_deref().and_then(pushed_from))
        .flatten();
    if let Err(e) = post(&terminal_id, event, pushed_from) {
        eprintln!("okena agent-event: {e}");
    }
    0
}

/// Claude Code's status line, as okena sets it for the agents it launches.
///
/// Claude hands its status line the session's running cost, which it writes
/// nowhere else while it runs. This passes it on to okena, with where the
/// transcript is. Setting a status line replaces the user's own, so theirs is
/// run first, on the same input, and its output is what Claude shows.
fn status_line() -> i32 {
    let Some(stdin) = read_stdin() else {
        return 0;
    };
    let input: Value = serde_json::from_str(&stdin).unwrap_or(Value::Null);
    if let Some(command) = own_status_line(&settings_files(&input)) {
        run_status_line(&command, &stdin);
    }
    let Ok(terminal_id) = std::env::var("OKENA_TERMINAL_ID") else {
        return 0;
    };
    if let Some(report) = usage_report(&terminal_id, &input)
        && let Err(e) = super::ensure_token()
            .and_then(|token| super::api_action(&token, &report.to_string()).map(|_| ()))
    {
        eprintln!("okena agent-event: {e}");
    }
    0
}

/// What okena last heard from an Antigravity pane's status line, kept between
/// runs so only a change is reported: agy runs its status line on every
/// state change, up to three times a second.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct AgyLast {
    event: Option<AgentHookEvent>,
    conversation: Option<String>,
    cost: Option<f64>,
}

/// One report an Antigravity status line input calls for.
#[derive(Clone, Debug, PartialEq)]
enum AgyReport {
    Event(AgentHookEvent),
    /// The conversation the pane is on, as a `SessionStart`.
    Session {
        id: String,
        transcript: Option<String>,
    },
    Usage {
        cost: f64,
        transcript: Option<String>,
    },
}

/// What agy's status line input says the agent is doing.
///
/// Waiting on you wins: a tool to approve, a question, a sign-in. Then its
/// `agent_state`: `working` / `reviewing` / `initializing` a turn, `tool_use`
/// a tool, `idle` / `error` back at its prompt. Fields per
/// <https://antigravity.google/docs/cli/statusline/>.
fn agy_event(input: &Value) -> Option<AgentHookEvent> {
    let waits = input
        .get("tool_confirmation_pending")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || input
            .get("pending_input_count")
            .and_then(Value::as_u64)
            .is_some_and(|n| n > 0);
    let state = input.get("agent_state").and_then(Value::as_str);
    if waits || state == Some("authenticating") {
        return Some(AgentHookEvent::NeedsInput);
    }
    match state? {
        "working" | "reviewing" | "initializing" => Some(AgentHookEvent::TurnStarted),
        "tool_use" => Some(AgentHookEvent::ToolActivity),
        "idle" | "error" => Some(AgentHookEvent::TurnEnded),
        _ => None,
    }
}

/// The reports an Antigravity status line input makes after `last`, and
/// what to remember for the next one.
///
/// An idle agent that has not done anything yet ends no turn: agy starts at
/// its prompt, and a turn that never began must not read as one that finished.
fn agy_reports(last: &AgyLast, input: &Value) -> (AgyLast, Vec<AgyReport>) {
    let mut next = last.clone();
    let mut reports = Vec::new();
    let transcript = input
        .get("transcript_path")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    if let Some(event) = agy_event(input)
        && last.event != Some(event)
    {
        let first_idle = event == AgentHookEvent::TurnEnded && last.event.is_none();
        if !first_idle {
            reports.push(AgyReport::Event(event));
        }
        next.event = Some(event);
    }
    let conversation = input
        .get("conversation_id")
        .or_else(|| input.get("session_id"))
        .and_then(Value::as_str)
        .filter(|id| okena_core::agent_session::is_uuid_like(id));
    if let Some(id) = conversation
        && last.conversation.as_deref() != Some(id)
    {
        reports.push(AgyReport::Session {
            id: id.to_string(),
            transcript: transcript.clone(),
        });
        next.conversation = Some(id.to_string());
    }
    if let Some(cost) = input
        .pointer("/cost/total_usd")
        .and_then(Value::as_f64)
        .filter(|c| c.is_finite() && *c >= 0.0)
        && last.cost != Some(cost)
    {
        reports.push(AgyReport::Usage { cost, transcript });
        next.cost = Some(cost);
    }
    (next, reports)
}

/// Where what an Antigravity pane last reported is kept.
fn agy_last_file(terminal_id: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("okena-agy-{terminal_id}.json"))
}

/// Antigravity's status line, as okena sets it for the agents it launches
/// (`--settings`, for that session only). agy hands it the conversation, what
/// the agent is doing and its cost on every change; okena passes on what
/// changed. Setting one replaces the user's own, so theirs is run first and
/// its output shown; agy's built-in one stays (`stack_with_default`).
fn agy_status_line() -> i32 {
    let Some(stdin) = read_stdin() else {
        return 0;
    };
    let user_settings = dirs::home_dir().map(|home| {
        home.join(".gemini")
            .join("antigravity-cli")
            .join("settings.json")
    });
    if let Some(command) = own_status_line(user_settings.as_slice()) {
        run_status_line(&command, &stdin);
    }
    let Ok(terminal_id) = std::env::var("OKENA_TERMINAL_ID") else {
        return 0;
    };
    if !okena_core::agent_session::is_uuid_like(&terminal_id) {
        return 0;
    }
    let input: Value = serde_json::from_str(&stdin).unwrap_or(Value::Null);
    let file = agy_last_file(&terminal_id);
    let last: AgyLast = std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let (next, reports) = agy_reports(&last, &input);
    if reports.is_empty() {
        return 0;
    }
    let mut sent = last;
    for report in reports {
        let result = match &report {
            AgyReport::Event(event) => post(&terminal_id, *event, None),
            AgyReport::Session { id, transcript } => post_body(&serde_json::json!({
                "action": "report_agent_session",
                "terminal_id": terminal_id,
                "agent": "agy",
                "event": {
                    "hook_event_name": "SessionStart",
                    "session_id": id,
                    "transcript_path": transcript,
                },
            })),
            AgyReport::Usage { cost, transcript } => {
                let mut body = serde_json::json!({
                    "action": "agent_usage_report",
                    "terminal_id": terminal_id,
                    "cost_usd": cost,
                });
                if let Some(t) = transcript {
                    body["transcript_path"] = t.clone().into();
                }
                post_body(&body)
            }
        };
        match result {
            // Remember only what got through, so a failed report is retried.
            Ok(()) => match report {
                AgyReport::Event(event) => sent.event = Some(event),
                AgyReport::Session { id, .. } => sent.conversation = Some(id),
                AgyReport::Usage { cost, .. } => sent.cost = Some(cost),
            },
            Err(e) => eprintln!("okena agent-event: {e}"),
        }
    }
    // An event left unreported for being the first idle is still the state.
    if sent.event.is_none() {
        sent.event = next.event;
    }
    if let Ok(text) = serde_json::to_string(&sent) {
        let _ = std::fs::write(&file, text);
    }
    0
}

/// What one of Cursor's hooks says the agent is doing. Cursor has no hook for
/// waiting on an approval; okena reads that from the terminal.
fn cursor_event(input: &Value) -> Option<AgentHookEvent> {
    match input.get("hook_event_name")?.as_str()? {
        "beforeSubmitPrompt" => Some(AgentHookEvent::TurnStarted),
        "preToolUse" | "postToolUse" => Some(AgentHookEvent::ToolActivity),
        "stop" => Some(AgentHookEvent::TurnEnded),
        _ => None,
    }
}

/// The chat a Cursor hook names, as the `SessionStart` okena records. Sent
/// when a session starts and with each prompt, since `/new` and `/resume`
/// change the chat inside a running session.
fn cursor_session(terminal_id: &str, input: &Value) -> Option<Value> {
    if !matches!(
        input.get("hook_event_name")?.as_str()?,
        "sessionStart" | "beforeSubmitPrompt"
    ) {
        return None;
    }
    let id = input
        .get("conversation_id")
        .or_else(|| input.get("session_id"))
        .and_then(Value::as_str)
        .filter(|id| okena_core::agent_session::is_uuid_like(id))?;
    Some(serde_json::json!({
        "action": "report_agent_session",
        "terminal_id": terminal_id,
        "agent": "cursor-agent",
        "event": {
            "hook_event_name": "SessionStart",
            "session_id": id,
            "transcript_path": input.get("transcript_path"),
        },
    }))
}

/// A hook of okena's Cursor plugin. Cursor reads a hook's stdout as its
/// answer, so this always gives the one that changes nothing.
fn cursor_hook() -> i32 {
    println!("{{}}");
    let Some(input) = read_stdin().and_then(|s| serde_json::from_str::<Value>(&s).ok()) else {
        return 0;
    };
    let Ok(terminal_id) = std::env::var("OKENA_TERMINAL_ID") else {
        return 0;
    };
    let session = cursor_session(&terminal_id, &input).map(|body| post_body(&body));
    let event = cursor_event(&input).map(|event| post(&terminal_id, event, None));
    for result in [session, event].into_iter().flatten() {
        if let Err(e) = result {
            eprintln!("okena agent-event: {e}");
        }
    }
    0
}

fn post_body(body: &Value) -> Result<(), String> {
    let token = super::ensure_token()?;
    super::api_action(&token, &body.to_string()).map(|_| ())
}

/// `usage <json>`: a session's running cost, from an agent that reports it
/// itself — okena's OpenCode plugin, at the end of each turn, as
/// `{"cost_usd": <number>}`.
fn usage(payload: Option<&str>) -> i32 {
    let Ok(terminal_id) = std::env::var("OKENA_TERMINAL_ID") else {
        return 0;
    };
    let Some(report) = payload.and_then(|p| reported_cost(&terminal_id, p)) else {
        return 0;
    };
    if let Err(e) = super::ensure_token()
        .and_then(|token| super::api_action(&token, &report.to_string()).map(|_| ()))
    {
        eprintln!("okena agent-event: {e}");
    }
    0
}

/// The usage report a `usage` payload makes, or `None` without a finite,
/// non-negative cost.
fn reported_cost(terminal_id: &str, payload: &str) -> Option<Value> {
    let cost = serde_json::from_str::<Value>(payload)
        .ok()?
        .get("cost_usd")?
        .as_f64()
        .filter(|c| c.is_finite() && *c >= 0.0)?;
    Some(serde_json::json!({
        "action": "agent_usage_report",
        "terminal_id": terminal_id,
        "cost_usd": cost,
    }))
}

/// The usage report a status line input makes: the cost Claude has counted
/// and the transcript it writes. `None` when the input holds neither.
fn usage_report(terminal_id: &str, input: &Value) -> Option<Value> {
    let cost = input.pointer("/cost/total_cost_usd").and_then(Value::as_f64);
    let transcript = input.get("transcript_path").and_then(Value::as_str);
    if cost.is_none() && transcript.is_none() {
        return None;
    }
    let mut report = serde_json::json!({
        "action": "agent_usage_report",
        "terminal_id": terminal_id,
    });
    if let Some(cost) = cost {
        report["cost_usd"] = cost.into();
    }
    if let Some(transcript) = transcript {
        report["transcript_path"] = transcript.into();
    }
    Some(report)
}

/// Where the user's own status line could be set, the nearest first: the
/// project's local and shared settings, then their own.
fn settings_files(input: &Value) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    let project = input
        .pointer("/workspace/project_dir")
        .or_else(|| input.get("cwd"))
        .and_then(Value::as_str);
    if let Some(project) = project {
        let dir = std::path::Path::new(project).join(".claude");
        files.push(dir.join("settings.local.json"));
        files.push(dir.join("settings.json"));
    }
    let config = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".claude")));
    if let Some(config) = config {
        files.push(config.join("settings.json"));
    }
    files
}

/// The status line command the first of `files` to set one sets. okena's own
/// is not one: running it from here would never end.
fn own_status_line(files: &[std::path::PathBuf]) -> Option<String> {
    files.iter().find_map(|file| {
        let settings: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
        let line = settings.get("statusLine")?;
        let command = line.get("command").and_then(Value::as_str)?;
        (line.get("type").and_then(Value::as_str) == Some("command")
            && !command.contains("agent-event statusline")
            && !command.contains("agent-event agy-statusline"))
        .then(|| command.to_string())
    })
}

/// Run the user's status line on `stdin`, printing straight to ours.
fn run_status_line(command: &str, stdin: &str) {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut shell = if cfg!(windows) {
        let mut shell = Command::new("cmd");
        shell.args(["/C", command]);
        shell
    } else {
        let mut shell = Command::new("sh");
        shell.args(["-c", command]);
        shell
    };
    let Ok(mut child) = shell
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    if let Some(mut pipe) = child.stdin.take() {
        // A status line that reads nothing closes the pipe; that is its call.
        let _ = pipe.write_all(stdin.as_bytes());
    }
    let _ = child.wait();
}

/// The directory a push just ran in, from Claude Code's `PostToolUse` hook
/// input: a Bash command that runs `git push` or `gh pr create`. `None` for
/// anything else, including the same command before it ran (`PreToolUse`).
fn pushed_from(stdin: &str) -> Option<String> {
    let hook: Value = serde_json::from_str(stdin).ok()?;
    if hook.get("hook_event_name").and_then(Value::as_str) != Some("PostToolUse")
        || hook.get("tool_name").and_then(Value::as_str) != Some("Bash")
    {
        return None;
    }
    let command = hook.pointer("/tool_input/command").and_then(Value::as_str)?;
    let cwd = hook.get("cwd").and_then(Value::as_str)?;
    push_dir(command, cwd)
}

/// Where a shell command pushes from: the working directory of its first
/// `git push` or `gh pr create`, following `cd <dir>` steps before it and a
/// `git -C <dir>`. `None` when it does neither.
///
/// A reading of plain command lines, not a shell: quoting is honoured for
/// paths, but subshells, variables and aliases are not expanded. A push it
/// cannot place is still found by the PR poll's own cadence.
fn push_dir(command: &str, cwd: &str) -> Option<String> {
    let mut dir = std::path::PathBuf::from(cwd);
    for segment in split_segments(command) {
        let words = shell_words(&segment);
        let mut words = words.iter().map(String::as_str).peekable();
        // Leading environment assignments: `GIT_TRACE=1 git push`.
        while words.peek().is_some_and(|w| is_assignment(w)) {
            words.next();
        }
        match words.next() {
            Some("cd") => {
                let target = words.next().unwrap_or("~");
                dir = resolve(&dir, target);
            }
            Some("git") => {
                let mut run_in = dir.clone();
                let mut rest = words.collect::<Vec<_>>().into_iter();
                let mut subcommand = None;
                while let Some(word) = rest.next() {
                    match word {
                        "-C" => {
                            if let Some(target) = rest.next() {
                                run_in = resolve(&run_in, target);
                            }
                        }
                        // Global options that take a value.
                        "-c" | "--git-dir" | "--work-tree" | "--namespace" => {
                            rest.next();
                        }
                        w if w.starts_with('-') => {}
                        w => {
                            subcommand = Some(w);
                            break;
                        }
                    }
                }
                if subcommand == Some("push") {
                    return Some(run_in.to_string_lossy().into_owned());
                }
            }
            Some("gh") => {
                let rest: Vec<&str> = words.filter(|w| !w.starts_with('-')).collect();
                if rest.starts_with(&["pr", "create"]) {
                    return Some(dir.to_string_lossy().into_owned());
                }
            }
            _ => {}
        }
    }
    None
}

/// Split a command line into the commands it chains: `&&`, `||`, `;`, `|`
/// and newlines, outside quotes.
fn split_segments(command: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => {
                quote = None;
                current.push(c);
            }
            (Some(_), c) => current.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                current.push(c);
            }
            (None, '&' | '|') => {
                if chars.peek() == Some(&c) {
                    chars.next();
                }
                segments.push(std::mem::take(&mut current));
            }
            (None, ';' | '\n') => segments.push(std::mem::take(&mut current)),
            (None, c) => current.push(c),
        }
    }
    segments.push(current);
    segments
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// A command's words, with single and double quotes removed.
fn shell_words(segment: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut in_word = false;
    for c in segment.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                in_word = true;
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            (None, c) => {
                current.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(current);
    }
    words
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// `target` taken from `base`, the way `cd` takes it: absolute stays, `~`
/// is home, anything else is relative to `base`.
fn resolve(base: &std::path::Path, target: &str) -> std::path::PathBuf {
    if let Some(rest) = target.strip_prefix('~')
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest.trim_start_matches('/'));
    }
    let path = std::path::Path::new(target);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

/// The JSON a Claude Code hook receives on stdin. Not read from a terminal,
/// where it would wait for a person to type.
fn read_stdin() -> Option<String> {
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        return None;
    }
    let mut buf = String::new();
    stdin.read_to_string(&mut buf).ok()?;
    Some(buf)
}

/// What a hook invocation means, or `None` for one that says nothing about
/// whether the agent needs you.
///
/// * `turn-started`, `tool`, `turn-ended` — Claude Code's `UserPromptSubmit`,
///   `PreToolUse`/`PostToolUse` and `Stop`.
/// * `needs-input` — Claude Code's `Notification`, whose stdin says why. Its
///   idle reminder ("waiting for your input") comes after a turn has already
///   ended and is not a new reason to stop.
/// * `codex-notify` — Codex's `notify`, which passes its event as JSON in the
///   last argument.
fn interpret(signal: &str, stdin: Option<&str>, payload: Option<&str>) -> Option<AgentHookEvent> {
    match signal {
        "turn-started" => Some(AgentHookEvent::TurnStarted),
        "tool" => Some(AgentHookEvent::ToolActivity),
        "turn-ended" => Some(AgentHookEvent::TurnEnded),
        "needs-input" => {
            let notification = stdin.and_then(|s| serde_json::from_str::<Value>(s).ok());
            let is_idle_reminder = notification.as_ref().is_some_and(|n| {
                n.get("notification_type").and_then(Value::as_str) == Some("idle_prompt")
                    || n.get("message")
                        .and_then(Value::as_str)
                        .is_some_and(|m| m.to_ascii_lowercase().contains("waiting for your input"))
            });
            (!is_idle_reminder).then_some(AgentHookEvent::NeedsInput)
        }
        "codex-notify" => {
            let kind = payload
                .and_then(|p| serde_json::from_str::<Value>(p).ok())
                .and_then(|v| v.get("type").and_then(Value::as_str).map(str::to_string))?;
            if kind == "agent-turn-complete" {
                Some(AgentHookEvent::TurnEnded)
            } else if kind.contains("approval") {
                Some(AgentHookEvent::NeedsInput)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn post(
    terminal_id: &str,
    event: AgentHookEvent,
    pushed_from: Option<String>,
) -> Result<(), String> {
    let token = super::ensure_token()?;
    let mut body = serde_json::json!({
        "action": "agent_hook_event",
        "terminal_id": terminal_id,
        "event": event,
    });
    if let Some(dir) = pushed_from {
        body["pushed_from"] = Value::String(dir);
    }
    super::api_action(&token, &body.to_string()).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::{
        interpret, own_status_line, push_dir, pushed_from, reported_cost, settings_files,
        usage_report,
    };

    #[test]
    fn opencodes_plugin_signals_mean_what_claudes_hooks_do() {
        // The plugin sends no hook JSON: an empty stdin is still a question.
        assert_eq!(
            interpret("needs-input", Some(""), None),
            Some(AgentHookEvent::NeedsInput)
        );
        assert_eq!(
            interpret("turn-started", Some(""), None),
            Some(AgentHookEvent::TurnStarted)
        );
        assert_eq!(interpret("tool", Some(""), None), Some(AgentHookEvent::ToolActivity));
        assert_eq!(interpret("turn-ended", Some(""), None), Some(AgentHookEvent::TurnEnded));
    }

    #[test]
    fn a_reported_cost_becomes_a_usage_report() {
        let report = reported_cost("t-1", r#"{"cost_usd":0.25}"#).expect("report");
        assert_eq!(report["action"], "agent_usage_report");
        assert_eq!(report["terminal_id"], "t-1");
        assert_eq!(report["cost_usd"], 0.25);
        for bad in ["", "{}", r#"{"cost_usd":"x"}"#, r#"{"cost_usd":-1}"#, "nope"] {
            assert!(reported_cost("t-1", bad).is_none(), "{bad}");
        }
    }
    use okena_core::agent_activity::AgentHookEvent;
    use serde_json::Value;

    #[test]
    fn a_push_or_pr_create_is_placed_where_it_ran() {
        let cwd = "/work/session";
        // A relative `cd` joins the platform's way, as the shell's own would.
        let under = |rel: &str| std::path::Path::new(cwd).join(rel).to_string_lossy().into_owned();
        let session_repo = under("repo");
        let other = under("../other");
        for (command, expected) in [
            ("git push -u origin feat/x", Some("/work/session")),
            ("gh pr create --fill", Some("/work/session")),
            ("gh pr create -R n1rna/okena --title 'x'", Some("/work/session")),
            (
                "cd /work/okena-wt/feat-x && git push",
                Some("/work/okena-wt/feat-x"),
            ),
            ("cd repo && git add -A && git commit -m 'x; y' && git push", Some(session_repo.as_str())),
            ("git -C ../other push origin HEAD", Some(other.as_str())),
            ("GIT_TRACE=1 git -c core.x=1 push", Some("/work/session")),
            ("cd \"/work/with space\"; gh pr create", Some("/work/with space")),
        ] {
            assert_eq!(push_dir(command, cwd).as_deref(), expected, "{command}");
        }
    }

    #[test]
    fn anything_but_a_push_is_not_a_push() {
        for command in [
            "git status",
            "git log --grep push",
            "echo 'git push'",
            "gh pr view 12",
            "gh pr list",
            "cargo test",
        ] {
            assert_eq!(push_dir(command, "/w"), None, "{command}");
        }
    }

    #[test]
    fn only_a_bash_push_that_has_run_counts() {
        let hook = |event: &str, tool: &str, command: &str| {
            serde_json::json!({
                "hook_event_name": event, "tool_name": tool, "cwd": "/w",
                "tool_input": { "command": command },
            })
            .to_string()
        };
        assert_eq!(
            pushed_from(&hook("PostToolUse", "Bash", "git push")).as_deref(),
            Some("/w")
        );
        assert_eq!(
            pushed_from(&hook("PreToolUse", "Bash", "git push")),
            None,
            "not yet run"
        );
        assert_eq!(pushed_from(&hook("PostToolUse", "Edit", "git push")), None);
        assert_eq!(pushed_from("not json"), None);
    }

    #[test]
    fn claude_lifecycle_hooks_map_to_events() {
        assert_eq!(
            interpret("turn-started", None, None),
            Some(AgentHookEvent::TurnStarted)
        );
        assert_eq!(
            interpret("tool", None, None),
            Some(AgentHookEvent::ToolActivity)
        );
        assert_eq!(
            interpret("turn-ended", None, None),
            Some(AgentHookEvent::TurnEnded)
        );
    }

    #[test]
    fn a_permission_notification_needs_input() {
        let stdin = r#"{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash","notification_type":"permission_prompt"}"#;
        assert_eq!(
            interpret("needs-input", Some(stdin), None),
            Some(AgentHookEvent::NeedsInput)
        );
        // No stdin to say why: a notification is still a reason to look.
        assert_eq!(
            interpret("needs-input", None, None),
            Some(AgentHookEvent::NeedsInput)
        );
    }

    #[test]
    fn the_idle_reminder_is_not_a_new_reason_to_stop() {
        let typed =
            r#"{"message":"Claude is waiting for your input","notification_type":"idle_prompt"}"#;
        assert_eq!(interpret("needs-input", Some(typed), None), None);
        let untyped = r#"{"message":"Claude is waiting for your input"}"#;
        assert_eq!(interpret("needs-input", Some(untyped), None), None);
    }

    #[test]
    fn codex_turn_complete_ends_the_turn() {
        let payload =
            r#"{"type":"agent-turn-complete","turn-id":"1","last-assistant-message":"Done."}"#;
        assert_eq!(
            interpret("codex-notify", None, Some(payload)),
            Some(AgentHookEvent::TurnEnded)
        );
        assert_eq!(
            interpret("codex-notify", None, Some(r#"{"type":"something-else"}"#)),
            None
        );
        assert_eq!(interpret("codex-notify", None, None), None);
    }

    #[test]
    fn a_status_line_reports_claudes_cost_and_transcript() {
        // As Claude Code hands it over, trimmed to what matters here.
        let input = serde_json::json!({
            "session_id": "c1",
            "transcript_path": "/home/u/.claude/projects/-w/c1.jsonl",
            "cwd": "/w",
            "model": { "id": "claude-opus-5-5", "display_name": "Opus" },
            "workspace": { "current_dir": "/w", "project_dir": "/w" },
            "cost": { "total_cost_usd": 1.2345, "total_duration_ms": 45000 },
        });
        assert_eq!(
            usage_report("t1", &input),
            Some(serde_json::json!({
                "action": "agent_usage_report",
                "terminal_id": "t1",
                "cost_usd": 1.2345,
                "transcript_path": "/home/u/.claude/projects/-w/c1.jsonl",
            }))
        );
        // The daemon reads it as the action it is.
        let action: okena_core::api::ActionRequest =
            serde_json::from_value(usage_report("t1", &input).expect("report")).expect("action");
        assert!(matches!(
            action,
            okena_core::api::ActionRequest::AgentUsageReport {
                cost_usd: Some(c), ..
            } if c == 1.2345
        ));

        // A Claude that says no cost still says where it writes.
        let costless = serde_json::json!({ "transcript_path": "/x/c2.jsonl" });
        assert_eq!(
            usage_report("t1", &costless),
            Some(serde_json::json!({
                "action": "agent_usage_report",
                "terminal_id": "t1",
                "transcript_path": "/x/c2.jsonl",
            }))
        );
        assert_eq!(usage_report("t1", &serde_json::json!({})), None);
        assert_eq!(usage_report("t1", &Value::Null), None);
    }

    #[test]
    fn the_users_own_status_line_is_the_nearest_one_set() {
        let dir = tempfile::tempdir().expect("tempdir");
        let write = |name: &str, body: serde_json::Value| {
            let path = dir.path().join(name);
            std::fs::write(&path, body.to_string()).expect("write");
            path
        };
        let command = |c: &str| serde_json::json!({ "statusLine": { "type": "command", "command": c } });
        let local = write("local.json", serde_json::json!({ "permissions": {} }));
        let project = write("project.json", command("project-line"));
        let user = write("user.json", command("~/.claude/statusline.sh"));
        let absent = dir.path().join("absent.json");

        assert_eq!(
            own_status_line(&[absent.clone(), local.clone(), project, user.clone()]).as_deref(),
            Some("project-line")
        );
        assert_eq!(
            own_status_line(&[absent.clone(), local.clone(), user]).as_deref(),
            Some("~/.claude/statusline.sh")
        );
        assert_eq!(own_status_line(&[absent, local]), None);

        // okena's own, were it ever written into a settings file, is skipped
        // rather than run from itself.
        let ours = write("ours.json", command("'/opt/okena' agent-event statusline"));
        let broken = write("broken.json", serde_json::json!({ "statusLine": "nope" }));
        assert_eq!(own_status_line(&[ours, broken]), None);
    }

    #[test]
    fn the_status_line_is_looked_for_in_the_project_then_the_users_settings() {
        let files = settings_files(&serde_json::json!({
            "cwd": "/w/sub", "workspace": { "project_dir": "/w" },
        }));
        assert_eq!(files[0], std::path::Path::new("/w/.claude/settings.local.json"));
        assert_eq!(files[1], std::path::Path::new("/w/.claude/settings.json"));
        assert!(files[2].ends_with("settings.json"));
        // Without a project, only the user's own.
        assert_eq!(settings_files(&Value::Null).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn the_users_status_line_is_run_on_the_same_input() {
        use super::run_status_line;
        let dir = tempfile::tempdir().expect("tempdir");
        let seen = dir.path().join("seen");
        // Its stdout is inherited, so what it was handed is checked on disk.
        run_status_line(&format!("cat > '{}'", seen.display()), r#"{"cwd":"/w"}"#);
        assert_eq!(
            std::fs::read_to_string(&seen).expect("ran"),
            r#"{"cwd":"/w"}"#
        );
        // One that fails, or reads nothing, is not this command's problem.
        run_status_line("exit 3", "{}");
        run_status_line("true", &"x".repeat(1 << 20));
    }

    #[test]
    fn an_unknown_signal_says_nothing() {
        assert_eq!(interpret("compacting", None, None), None);
    }

    #[test]
    fn cursors_hooks_report_the_chat_and_the_turn() {
        use super::{cursor_event, cursor_session};
        let id = "a081bae0-e1e8-496f-b305-6c9cf40827ac";
        let hook = |name: &str| serde_json::json!({"hook_event_name": name, "conversation_id": id});
        for (name, event) in [
            ("sessionStart", None),
            ("beforeSubmitPrompt", Some(AgentHookEvent::TurnStarted)),
            ("preToolUse", Some(AgentHookEvent::ToolActivity)),
            ("stop", Some(AgentHookEvent::TurnEnded)),
        ] {
            assert_eq!(cursor_event(&hook(name)), event, "{name}");
        }
        let report = cursor_session("t1", &hook("sessionStart")).expect("a report");
        assert_eq!(report["agent"], "cursor-agent");
        assert_eq!(report["event"]["session_id"], id);
        assert!(cursor_session("t1", &hook("stop")).is_none());
        let unnamed = serde_json::json!({"hook_event_name": "sessionStart", "conversation_id": "x"});
        assert!(cursor_session("t1", &unnamed).is_none());
    }

    #[test]
    fn antigravitys_status_line_reports_what_changed() {
        use super::{AgyLast, AgyReport, agy_reports};
        use okena_core::agent_activity::AgentHookEvent::*;
        let id = "3c587aa5-f234-4b1e-9d04-3a1f8c2b9e41";
        let input = |v: serde_json::Value| v;

        // At its prompt before anything ran: no turn ended, the conversation
        // is not known yet.
        let (last, reports) = agy_reports(
            &AgyLast::default(),
            &input(serde_json::json!({"agent_state": "idle", "conversation_id": ""})),
        );
        assert!(reports.is_empty());
        assert_eq!(last.event, Some(TurnEnded));

        // A turn starts on a conversation.
        let working = serde_json::json!({
            "agent_state": "working", "conversation_id": id,
            "transcript_path": "/t.jsonl", "cost": {"total_usd": 0.5},
        });
        let (last, reports) = agy_reports(&AgyLast::default(), &working);
        assert_eq!(
            reports,
            vec![
                AgyReport::Event(TurnStarted),
                AgyReport::Session {
                    id: id.into(),
                    transcript: Some("/t.jsonl".into())
                },
                AgyReport::Usage {
                    cost: 0.5,
                    transcript: Some("/t.jsonl".into())
                },
            ]
        );
        // The same again says nothing.
        let (_, again) = agy_reports(&last, &working);
        assert!(again.is_empty());

        // A tool to approve needs you, whatever the state says.
        let mut asks = working.clone();
        asks["tool_confirmation_pending"] = true.into();
        assert_eq!(
            agy_reports(&last, &asks).1,
            vec![AgyReport::Event(NeedsInput)]
        );
        // Back at its prompt after working: the turn ended.
        let mut idle = working.clone();
        idle["agent_state"] = "idle".into();
        assert_eq!(
            agy_reports(&last, &idle).1,
            vec![AgyReport::Event(TurnEnded)]
        );
        // A tool running.
        let mut tool = working;
        tool["agent_state"] = "tool_use".into();
        assert_eq!(
            agy_reports(&last, &tool).1,
            vec![AgyReport::Event(ToolActivity)]
        );
    }
}
