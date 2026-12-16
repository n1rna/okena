//! What the chat view shows, worked out from the daemon's Claude transcript
//! and session: pure, so every rule here is tested without a window.

use okena_core::claude_remote::{
    ApiClaudeDialog, ApiClaudeEntry, ApiClaudePromptOrigin, ApiClaudeSession,
    ApiClaudeTranscriptPage,
};

/// The transcript as the view holds it: what the daemon has sent so far, and
/// where to ask for more.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Transcript {
    pub entries: Vec<ApiClaudeEntry>,
    pub session_id: Option<String>,
    /// Byte offset to pass back for the next page.
    pub cursor: u64,
    /// Whether a page has arrived yet.
    pub loaded: bool,
}

impl Transcript {
    /// Take a page in. A reset or another session replaces what is held:
    /// the cursor counted from a file that is no longer the one being read.
    /// Returns whether anything changed.
    pub fn apply(&mut self, page: ApiClaudeTranscriptPage) -> bool {
        let replace = page.reset || page.session_id != self.session_id;
        let changed = replace || !page.entries.is_empty() || !self.loaded;
        if replace {
            self.entries = page.entries;
        } else {
            self.entries.extend(page.entries);
        }
        self.session_id = page.session_id;
        self.cursor = page.cursor;
        self.loaded = true;
        changed
    }

    /// The query for the next poll: new entries after the cursor, or the
    /// first page while nothing is held.
    pub fn query(&self) -> Vec<(&'static str, String)> {
        match (&self.session_id, self.loaded) {
            (Some(session), true) => vec![
                ("cursor", self.cursor.to_string()),
                ("session_id", session.clone()),
            ],
            _ => Vec::new(),
        }
    }
}

/// One tool call and, once it has come back, its result.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ToolCall {
    /// The transcript's `tool_use_id`, which its result names.
    pub id: String,
    pub name: String,
    pub summary: String,
    pub result: Option<ToolResult>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ToolResult {
    pub text: String,
    pub is_error: bool,
}

/// One row of the chat.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ChatRow {
    /// Something the user sent, typed in the terminal or sent from a client.
    User { key: String, text: String, from_client: bool },
    /// Claude's own words.
    Assistant { key: String, text: String },
    /// A run of tool calls with nothing said between them, folded into one
    /// line the user can open.
    Tools { key: String, calls: Vec<ToolCall> },
}

impl ChatRow {
    pub fn key(&self) -> &str {
        match self {
            Self::User { key, .. } | Self::Assistant { key, .. } | Self::Tools { key, .. } => key,
        }
    }
}

/// Transcript entries → chat rows. Consecutive tool calls share a row, each
/// result folded into its call. Keys come from the entries, not positions,
/// so a row keeps its key (and whether it is open) as the transcript grows.
pub(crate) fn chat_rows(entries: &[ApiClaudeEntry]) -> Vec<ChatRow> {
    let mut rows: Vec<ChatRow> = Vec::new();
    for entry in entries {
        match entry {
            ApiClaudeEntry::User { uuid, text, origin, .. } => {
                if text.trim().is_empty() {
                    continue;
                }
                rows.push(ChatRow::User {
                    key: format!("u:{uuid}:{}", rows.len()),
                    text: text.clone(),
                    from_client: *origin == ApiClaudePromptOrigin::Channel,
                });
            }
            ApiClaudeEntry::Assistant { uuid, text, .. } => {
                if text.trim().is_empty() {
                    continue;
                }
                rows.push(ChatRow::Assistant {
                    key: format!("a:{uuid}:{}", rows.len()),
                    text: text.clone(),
                });
            }
            ApiClaudeEntry::ToolUse { tool_use_id, name, summary, .. } => {
                push_call(
                    &mut rows,
                    ToolCall {
                        id: tool_use_id.clone(),
                        name: name.clone(),
                        summary: summary.clone(),
                        result: None,
                    },
                );
            }
            ApiClaudeEntry::ToolResult { tool_use_id, text, is_error, .. } => {
                let result = ToolResult { text: text.clone(), is_error: *is_error };
                let call = rows
                    .iter_mut()
                    .rev()
                    .filter_map(|row| match row {
                        ChatRow::Tools { calls, .. } => Some(calls),
                        _ => None,
                    })
                    .flat_map(|calls| calls.iter_mut().rev())
                    .find(|call| call.id == *tool_use_id && call.result.is_none());
                match call {
                    Some(call) => call.result = Some(result),
                    // Its call fell off the front of the first page.
                    None => push_call(
                        &mut rows,
                        ToolCall {
                            id: tool_use_id.clone(),
                            name: "Tool".to_string(),
                            summary: String::new(),
                            result: Some(result),
                        },
                    ),
                }
            }
        }
    }
    rows
}

/// Add a call to the tool row at the end, or start one.
fn push_call(rows: &mut Vec<ChatRow>, call: ToolCall) {
    match rows.last_mut() {
        Some(ChatRow::Tools { calls, .. }) => calls.push(call),
        _ => rows.push(ChatRow::Tools { key: format!("t:{}", call.id), calls: vec![call] }),
    }
}

/// One line for a run of tool calls: "Read 4 files, searched 2 patterns,
/// ran 1 command", in the order each kind first appears.
pub(crate) fn tools_summary(calls: &[ToolCall]) -> String {
    let mut counts: Vec<(&'static str, &'static str, &'static str, usize)> = Vec::new();
    for call in calls {
        let (verb, one, many) = tool_kind(&call.name);
        match counts.iter_mut().find(|(v, o, _, _)| *v == verb && *o == one) {
            Some(entry) => entry.3 += 1,
            None => counts.push((verb, one, many, 1)),
        }
    }
    let phrase = counts
        .iter()
        .map(|(verb, one, many, n)| {
            let noun = if *n == 1 { one } else { many };
            if noun.is_empty() {
                format!("{verb} {n}×")
            } else {
                format!("{verb} {n} {noun}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut chars = phrase.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The verb and nouns a tool's calls are counted under.
fn tool_kind(name: &str) -> (&'static str, &'static str, &'static str) {
    match name {
        "Read" | "NotebookRead" => ("read", "file", "files"),
        "Grep" | "Glob" | "LS" => ("searched", "pattern", "patterns"),
        "Bash" | "BashOutput" | "KillShell" => ("ran", "command", "commands"),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => ("edited", "file", "files"),
        "Task" | "Agent" => ("started", "subagent", "subagents"),
        "WebFetch" | "WebSearch" => ("looked up", "page", "pages"),
        "TodoWrite" => ("updated", "todo list", "todo lists"),
        _ if name.starts_with("mcp__") => ("called", "tool", "tools"),
        _ => ("used", "tool", "tools"),
    }
}

/// What the agent is doing, for the chat's status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChatActivity {
    Loading,
    NeedsYou,
    Working,
    Ready,
    /// Claude runs without okena's hooks, so busy and dialogs are unknown.
    Unhooked,
}

impl ChatActivity {
    /// From the daemon's Claude session and the activity okena tracks for
    /// the pane (`ApiProject::agent_activity`). The second is what says an
    /// agent without okena's hooks is working; a waiting dialog comes first.
    pub fn of(
        session: Option<&ApiClaudeSession>,
        pane: Option<okena_core::agent_activity::AgentActivity>,
    ) -> Self {
        use okena_core::agent_activity::AgentActivity as A;
        match (session, pane) {
            (None, _) => Self::Loading,
            (Some(s), _) if !s.dialogs.is_empty() => Self::NeedsYou,
            (Some(s), _) if s.busy == Some(true) => Self::Working,
            (Some(_), Some(A::Working)) => Self::Working,
            (Some(_), Some(A::NeedsInput | A::Blocked)) => Self::NeedsYou,
            (Some(s), Some(_)) if s.hooks_attached || s.busy.is_some() => Self::Ready,
            (Some(_), Some(A::Waiting | A::Done | A::ReadyForReview)) => Self::Ready,
            (Some(s), _) if !s.hooks_attached && s.busy.is_none() => Self::Unhooked,
            (Some(_), _) => Self::Ready,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Loading => "Connecting…",
            Self::NeedsYou => "Waiting for you",
            Self::Working => "Working",
            Self::Ready => "Ready",
            Self::Unhooked => "Running",
        }
    }
}

/// What a working agent is doing right now, for the working row: the tool
/// call still waiting for its result, else thinking.
pub(crate) fn current_step(rows: &[ChatRow]) -> String {
    if let Some(ChatRow::Tools { calls, .. }) = rows.last()
        && let Some(call) = calls.last().filter(|c| c.result.is_none())
    {
        let summary = call.summary.trim();
        let (verb, _, _) = tool_kind(&call.name);
        let verb = match verb {
            "ran" => "Running",
            "read" => "Reading",
            "searched" => "Searching",
            "edited" => "Editing",
            "started" => "Running a subagent",
            "looked up" => "Looking up",
            _ => "Using",
        };
        return if summary.is_empty() || summary == call.name {
            format!("{verb} {}", call.name)
        } else {
            format!("{verb} · {summary}")
        };
    }
    "Thinking…".to_string()
}

/// Whether the transcript already holds `sent` as the user's message after
/// the first `after` rows, so its pending bubble can go.
pub(crate) fn has_user_message(rows: &[ChatRow], after: usize, sent: &str) -> bool {
    rows.iter().skip(after).any(|row| matches!(row, ChatRow::User { text, .. } if text.trim() == sent.trim()))
}

/// "12s", "3m 04s": how long the agent has been at it.
pub(crate) fn elapsed_label(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

/// One question of an `AskUserQuestion` dialog.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Question {
    pub question: String,
    pub header: Option<String>,
    pub multi_select: bool,
    pub options: Vec<QuestionOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct QuestionOption {
    pub label: String,
    pub description: Option<String>,
}

/// The questions a dialog asks, or `None` when it is not an
/// `AskUserQuestion` of the expected shape (it is then a permission prompt).
pub(crate) fn dialog_questions(dialog: &ApiClaudeDialog) -> Option<Vec<Question>> {
    if dialog.tool_name != "AskUserQuestion" {
        return None;
    }
    let questions = dialog.tool_input.get("questions")?.as_array()?;
    let parsed: Option<Vec<Question>> = questions
        .iter()
        .map(|q| {
            Some(Question {
                question: q.get("question")?.as_str()?.to_string(),
                header: q.get("header").and_then(|h| h.as_str()).map(str::to_string),
                multi_select: q.get("multiSelect").and_then(|m| m.as_bool()).unwrap_or(false),
                options: q
                    .get("options")?
                    .as_array()?
                    .iter()
                    .map(|o| {
                        Some(QuestionOption {
                            label: o.get("label")?.as_str()?.to_string(),
                            description: o
                                .get("description")
                                .and_then(|d| d.as_str())
                                .map(str::to_string),
                        })
                    })
                    .collect::<Option<Vec<_>>>()?,
            })
        })
        .collect();
    parsed.filter(|qs| !qs.is_empty())
}

/// What a permission dialog asks to do, in one line: the tool and its most
/// telling argument.
pub(crate) fn dialog_summary(dialog: &ApiClaudeDialog) -> String {
    if dialog.tool_name == "ExitPlanMode" {
        let heading = dialog
            .tool_input
            .get("plan")
            .and_then(|p| p.as_str())
            .and_then(|plan| {
                plan.lines()
                    .map(|line| line.trim_start_matches('#').trim())
                    .find(|line| !line.is_empty())
            });
        return match heading {
            Some(heading) => format!("Plan: {heading}"),
            None => "Plan ready to approve".to_string(),
        };
    }
    const FIELDS: [&str; 7] = ["command", "file_path", "path", "url", "pattern", "query", "description"];
    let detail = FIELDS
        .iter()
        .find_map(|field| dialog.tool_input.get(*field).and_then(|v| v.as_str()))
        .filter(|v| !v.is_empty())
        .map(|v| v.split_whitespace().collect::<Vec<_>>().join(" "));
    match detail {
        Some(detail) => format!("{}: {detail}", dialog.tool_name),
        None => dialog.tool_name.clone(),
    }
}

/// A slash command the message box offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SlashCommand {
    /// Without the slash.
    pub name: String,
    pub description: String,
    /// It opens a picker or a screen in Claude's terminal, so the chat says
    /// to look there.
    pub in_terminal: bool,
}

/// Claude Code's own commands that make sense from a chat.
const BUILTIN_COMMANDS: &[(&str, &str, bool)] = &[
    ("clear", "Start a new conversation", false),
    ("compact", "Summarise the conversation to free context", false),
    ("context", "Show how much context is used", false),
    ("review", "Review a pull request", false),
    ("init", "Write a CLAUDE.md for this project", false),
    ("todos", "List the current todo items", false),
    ("usage", "Show plan usage limits", false),
    ("export", "Export the conversation", false),
    ("model", "Pick the model", true),
    ("permissions", "Allow or deny tools", true),
    ("agents", "Manage subagents", true),
    ("mcp", "Manage MCP servers", true),
    ("memory", "Edit memory files", true),
    ("resume", "Resume an earlier conversation", true),
    ("rewind", "Go back to an earlier point", true),
    ("status", "Show version, model and account", true),
    ("config", "Open settings", true),
    ("help", "List every command", true),
];

pub(crate) fn builtin_commands() -> Vec<SlashCommand> {
    BUILTIN_COMMANDS
        .iter()
        .map(|(name, description, in_terminal)| SlashCommand {
            name: name.to_string(),
            description: description.to_string(),
            in_terminal: *in_terminal,
        })
        .collect()
}

/// The commands to offer for what is typed: only while the message is a
/// lone `/word`, those whose name starts with the word, custom commands
/// first. At most `limit`.
pub(crate) fn slash_suggestions<'a>(
    input: &str,
    commands: &'a [SlashCommand],
    limit: usize,
) -> Vec<&'a SlashCommand> {
    let Some(word) = input.strip_prefix('/') else {
        return Vec::new();
    };
    if word.chars().any(char::is_whitespace) {
        return Vec::new();
    }
    let word = word.to_lowercase();
    commands
        .iter()
        .filter(|c| c.name.to_lowercase().starts_with(&word))
        .take(limit)
        .collect()
}

/// Custom commands in Claude's `commands` folders: each `*.md` is a command
/// named after the file, a subfolder adds `folder:` in front. The
/// description is the front matter's `description:`, else the first line.
pub(crate) fn read_custom_commands(dirs: &[std::path::PathBuf]) -> Vec<SlashCommand> {
    fn walk(dir: &std::path::Path, prefix: &str, out: &mut Vec<SlashCommand>, depth: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            if path.is_dir() {
                if depth < 2 {
                    walk(&path, &format!("{prefix}{stem}:"), out, depth + 1);
                }
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let name = format!("{prefix}{stem}");
            if out.iter().any(|c| c.name == name) {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            out.push(SlashCommand { name, description: command_description(&text), in_terminal: false });
        }
    }
    let mut out = Vec::new();
    for dir in dirs {
        walk(dir, "", &mut out, 0);
    }
    out
}

fn command_description(text: &str) -> String {
    let mut lines = text.lines();
    if text.starts_with("---") {
        lines.next();
        for line in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
            if let Some(value) = line.strip_prefix("description:") {
                return value.trim().trim_matches('"').to_string();
            }
        }
    }
    lines
        .map(|l| l.trim().trim_start_matches('#').trim())
        .find(|l| !l.is_empty())
        .unwrap_or("Custom command")
        .chars()
        .take(90)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user(uuid: &str, text: &str) -> ApiClaudeEntry {
        ApiClaudeEntry::User {
            uuid: uuid.into(),
            timestamp: None,
            text: text.into(),
            origin: ApiClaudePromptOrigin::Terminal,
        }
    }
    fn said(uuid: &str, text: &str) -> ApiClaudeEntry {
        ApiClaudeEntry::Assistant { uuid: uuid.into(), timestamp: None, text: text.into() }
    }
    fn tool(id: &str, name: &str) -> ApiClaudeEntry {
        ApiClaudeEntry::ToolUse {
            uuid: format!("u{id}"),
            timestamp: None,
            tool_use_id: id.into(),
            name: name.into(),
            summary: format!("{name} {id}"),
        }
    }
    fn result(id: &str, text: &str) -> ApiClaudeEntry {
        ApiClaudeEntry::ToolResult {
            uuid: format!("r{id}"),
            timestamp: None,
            tool_use_id: id.into(),
            text: text.into(),
            is_error: false,
        }
    }
    fn page(session: &str, entries: Vec<ApiClaudeEntry>, cursor: u64, reset: bool) -> ApiClaudeTranscriptPage {
        ApiClaudeTranscriptPage {
            session_id: Some(session.into()),
            entries,
            cursor,
            start: 0,
            reset,
        }
    }

    #[test]
    fn tool_calls_between_words_fold_into_one_row_with_their_results() {
        let rows = chat_rows(&[
            user("1", "fix it"),
            said("2", "Looking"),
            tool("a", "Read"),
            result("a", "ok"),
            tool("b", "Grep"),
            tool("c", "Read"),
            result("c", "ok c"),
            result("b", "found"),
            said("3", "Found it"),
            tool("d", "Bash"),
        ]);
        assert_eq!(rows.len(), 5);
        let ChatRow::Tools { calls, key } = &rows[2] else { panic!("tools row") };
        assert_eq!(key, "t:a");
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[1].result.as_ref().map(|r| r.text.as_str()), Some("found"));
        assert_eq!(calls[2].result.as_ref().map(|r| r.text.as_str()), Some("ok c"));
        assert!(matches!(&rows[4], ChatRow::Tools { calls, .. } if calls[0].result.is_none()));
    }

    #[test]
    fn a_result_whose_call_was_cut_off_still_shows() {
        let rows = chat_rows(&[result("gone", "late"), said("1", "next")]);
        let ChatRow::Tools { calls, .. } = &rows[0] else { panic!("tools row") };
        assert_eq!(calls[0].result.as_ref().map(|r| r.text.as_str()), Some("late"));
    }

    #[test]
    fn blank_words_make_no_row() {
        assert!(chat_rows(&[said("1", "  "), user("2", "")]).is_empty());
    }

    #[test]
    fn the_summary_counts_each_kind_in_order() {
        let rows = chat_rows(&[
            tool("a", "Read"),
            tool("b", "Read"),
            tool("c", "Grep"),
            tool("d", "Bash"),
            tool("e", "Read"),
        ]);
        let ChatRow::Tools { calls, .. } = &rows[0] else { panic!() };
        assert_eq!(tools_summary(calls), "Read 3 files, searched 1 pattern, ran 1 command");
    }

    #[test]
    fn a_page_appends_until_the_session_changes_or_resets() {
        let mut t = Transcript::default();
        assert!(t.query().is_empty(), "first poll asks for the first page");
        assert!(t.apply(page("s", vec![said("1", "a")], 10, true)));
        assert_eq!(t.query(), vec![("cursor", "10".into()), ("session_id", "s".into())]);
        assert!(!t.apply(page("s", vec![], 10, false)), "an empty page changes nothing");
        t.apply(page("s", vec![said("2", "b")], 20, false));
        assert_eq!(t.entries.len(), 2);
        t.apply(page("s2", vec![said("3", "c")], 5, false));
        assert_eq!(t.entries.len(), 1, "another session starts over");
        t.apply(page("s2", vec![said("4", "d")], 7, true));
        assert_eq!(t.entries.len(), 1, "a reset starts over");
    }

    fn dialog(tool_name: &str, input: serde_json::Value) -> ApiClaudeDialog {
        ApiClaudeDialog {
            id: "d1".into(),
            tool_name: tool_name.into(),
            tool_input: input,
            permission_suggestions: vec![],
            created_at_ms: 0,
        }
    }

    #[test]
    fn an_ask_dialog_reads_as_questions_and_anything_else_as_a_permission() {
        let ask = dialog(
            "AskUserQuestion",
            json!({"questions": [{"question": "Which?", "header": "Pick", "multiSelect": false,
                "options": [{"label": "A", "description": "first"}, {"label": "B"}]}]}),
        );
        let qs = dialog_questions(&ask).expect("questions");
        assert_eq!(qs[0].options[1].label, "B");
        assert_eq!(qs[0].options[0].description.as_deref(), Some("first"));

        let bash = dialog("Bash", json!({"command": "cargo   test\n-p x"}));
        assert_eq!(dialog_questions(&bash), None);
        assert_eq!(dialog_summary(&bash), "Bash: cargo test -p x");
        let plan = dialog("ExitPlanMode", json!({"plan": "\n## Ship it\nsteps"}));
        assert_eq!(dialog_summary(&plan), "Plan: Ship it");
    }

    #[test]
    fn activity_puts_a_waiting_dialog_first() {
        let mut s: ApiClaudeSession = serde_json::from_value(json!({
            "terminal_id": "t", "has_transcript": true, "hooks_attached": true,
            "channel_attached": false, "queued_prompts": 0, "dialogs": [], "busy": true,
        }))
        .unwrap();
        assert_eq!(ChatActivity::of(Some(&s), None), ChatActivity::Working);
        s.dialogs.push(dialog("Bash", json!({})));
        assert_eq!(ChatActivity::of(Some(&s), None), ChatActivity::NeedsYou);
        assert_eq!(ChatActivity::of(None, None), ChatActivity::Loading);
    }

    #[test]
    fn an_unhooked_agent_reads_by_its_pane_activity() {
        use okena_core::agent_activity::AgentActivity as A;
        let s: ApiClaudeSession = serde_json::from_value(json!({
            "terminal_id": "t", "has_transcript": true, "hooks_attached": false,
            "channel_attached": false, "queued_prompts": 0, "dialogs": [],
        }))
        .unwrap();
        assert_eq!(ChatActivity::of(Some(&s), Some(A::Working)), ChatActivity::Working);
        assert_eq!(ChatActivity::of(Some(&s), Some(A::NeedsInput)), ChatActivity::NeedsYou);
        assert_eq!(ChatActivity::of(Some(&s), Some(A::Waiting)), ChatActivity::Ready);
        assert_eq!(ChatActivity::of(Some(&s), None), ChatActivity::Unhooked);
    }

    #[test]
    fn the_step_is_the_call_still_running_else_thinking() {
        let mut rows = chat_rows(&[said("1", "ok"), tool("a", "Bash")]);
        assert_eq!(current_step(&rows), "Running · Bash a");
        rows = chat_rows(&[tool("a", "Bash"), result("a", "done")]);
        assert_eq!(current_step(&rows), "Thinking…");
        assert_eq!(elapsed_label(7), "7s");
        assert_eq!(elapsed_label(184), "3m 04s");
        let rows = chat_rows(&[user("1", "old"), said("2", "x"), user("3", "go on")]);
        assert!(has_user_message(&rows, 2, "go on "));
        assert!(!has_user_message(&rows, 3, "go on"));
    }

    #[test]
    fn suggestions_follow_a_lone_slash_word() {
        let commands = builtin_commands();
        let names = |input: &str| {
            slash_suggestions(input, &commands, 8).iter().map(|c| c.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(names("/com"), ["compact"]);
        assert!(names("/").len() == 8, "a bare slash offers the first few");
        assert!(names("/compact now").is_empty(), "arguments end the offer");
        assert!(names("compact").is_empty());
        assert_eq!(names("/MO"), ["model"]);
    }

    #[test]
    fn custom_commands_are_read_with_their_descriptions() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("ship.md"), "---\ndescription: \"Ship it\"\n---\nBody").unwrap();
        std::fs::create_dir(dir.path().join("git")).unwrap();
        std::fs::write(dir.path().join("git/sync.md"), "# Sync the branch\nmore").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "not a command").unwrap();
        let found = read_custom_commands(&[dir.path().to_path_buf()]);
        let pairs: Vec<_> = found.iter().map(|c| (c.name.as_str(), c.description.as_str())).collect();
        assert_eq!(pairs, [("git:sync", "Sync the branch"), ("ship", "Ship it")]);
    }
}
