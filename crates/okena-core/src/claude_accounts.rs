//! Wire contract of the Claude account switcher: saved logins of a machine,
//! and which one `claude` there runs on. See `docs/reference/claude-accounts.md`.

use serde::{Deserialize, Serialize};

/// A credential on the wire. Its `Debug` never shows it, so an action that is
/// logged does not leak it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

/// How an account's login works.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeAccountKind {
    /// A long-lived token (`claude setup-token`). Nothing renews it, so the
    /// same one works on every machine.
    Token,
    /// A normal `claude` login. Its refresh token changes with every use, so
    /// it stays on the machine it was made on.
    Login,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaudeAccount {
    /// The same on every machine a token is shared with.
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub kind: ClaudeAccountKind,
    /// `claude` on this machine runs on it.
    pub active: bool,
    /// When it was saved, Unix millis.
    pub added_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum ClaudeAccountsCommand {
    /// The accounts here and, with `peers`, on every connected machine.
    Status {
        #[serde(default)]
        peers: bool,
    },
    /// Save a long-lived token. `share` also saves it on every connected
    /// machine, under the same `id`.
    AddToken {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        label: String,
        token: Secret,
        #[serde(default)]
        share: bool,
    },
    /// Save the login `claude` uses here now.
    SaveCurrent { label: String },
    /// Save every token account on every connected machine.
    ShareAll,
    /// Forget a saved account. Refused for the one in use.
    Remove {
        account_id: String,
        #[serde(default)]
        everywhere: bool,
    },
    /// Make `claude` run on this account: on `machine`, else here, and with
    /// `everywhere` on every connected machine too.
    Use {
        account_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<String>,
        #[serde(default)]
        everywhere: bool,
        /// Tell the agents that stopped at the usage limit to continue.
        #[serde(default)]
        continue_agents: bool,
    },
}

/// The accounts of a connected machine, or why they could not be read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaudeAccountsPeer {
    pub connection_id: String,
    pub name: String,
    #[serde(default)]
    pub accounts: Vec<ClaudeAccount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The reply to every command.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaudeAccountsState {
    pub accounts: Vec<ClaudeAccount>,
    /// `claude` is signed in with a login that is not saved.
    #[serde(default)]
    pub unsaved_login: bool,
    /// New terminals here go through the AI proxy, whose pool decides the
    /// account; a switch does not reach them.
    #[serde(default)]
    pub proxied: bool,
    /// Agents that will be told to continue.
    #[serde(default)]
    pub continuing: usize,
    #[serde(default)]
    pub peers: Vec<ClaudeAccountsPeer>,
    /// What happened, and what did not work, for a person.
    #[serde(default)]
    pub messages: Vec<String>,
}

/// Whether a terminal shows `claude` stopped at a usage limit with nothing
/// typed at its prompt. Wording checked on Claude Code 2.1.358.
pub fn stopped_at_limit(screen: &str) -> bool {
    let blank = |c: char| c.is_whitespace() || c == '\u{a0}';
    let lines: Vec<&str> = screen
        .lines()
        .map(|l| l.trim_matches(blank))
        .filter(|l| !l.is_empty())
        .collect();
    // The last prompt marker is the input box; an earlier one is a message
    // already sent. Text in the box is a draft that must not be sent for them.
    let Some(input) = lines.iter().rposition(|l| l.starts_with('❯')) else {
        return false;
    };
    if !lines[input]
        .trim_start_matches('❯')
        .trim_matches(blank)
        .is_empty()
        || lines.iter().any(|l| l.contains("esc to interrupt"))
    {
        return false;
    }
    let Some(limit) = lines[..input]
        .iter()
        .rposition(|l| l.contains("You've hit your") && l.contains("limit"))
    else {
        return false;
    };
    // The message stays on screen when the session goes on: only one with no
    // message or answer after it is where the agent stands now.
    !lines[limit + 1..input]
        .iter()
        .any(|l| l.starts_with(['❯', '⏺']))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: &str = "❯ more work\n  ⎿  You've hit your 5-hour limit · resets 3:22pm (Europe/Amsterdam)\n\n────\n❯\u{a0}\n────\n  ⚠ Usage limit reached · limit resets 3:22pm\n  Continuing automatically at 3:22pm · esc to cancel";

    #[test]
    fn an_agent_at_the_limit_is_recognized_only_while_it_waits() {
        assert!(stopped_at_limit(LIMIT));
        assert!(!stopped_at_limit("❯ hello\n⏺ done\n❯ "));
        assert!(!stopped_at_limit(
            &LIMIT.replace("esc to cancel", "esc to interrupt")
        ));
        // It went on since; the message is still on screen.
        let later = LIMIT.replace("────\n❯\u{a0}", "❯ continue\n⏺ done\n────\n❯\u{a0}");
        assert_ne!(later, LIMIT);
        assert!(!stopped_at_limit(&later));
        // `cat`ing a transcript in a shell shows no prompt marker.
        assert!(!stopped_at_limit("You've hit your 5-hour limit\n$ "));
    }

    #[test]
    fn a_draft_at_the_prompt_is_left_alone() {
        assert!(!stopped_at_limit(
            &LIMIT.replace("❯\u{a0}", "❯ half a thought")
        ));
    }

    #[test]
    fn a_token_is_sent_but_never_printed() {
        let add = ClaudeAccountsCommand::AddToken {
            id: None,
            label: "Work".into(),
            token: Secret("sk-ant-oat01-hidden".into()),
            share: true,
        };
        assert!(!format!("{add:?}").contains("hidden"));
        let json = serde_json::to_string(&add).unwrap();
        assert!(json.contains("sk-ant-oat01-hidden"));
        assert_eq!(
            serde_json::from_str::<ClaudeAccountsCommand>(&json).unwrap(),
            add
        );
    }
}
