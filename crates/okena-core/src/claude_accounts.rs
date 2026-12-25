//! Wire contract for sharing the AI proxy's Claude accounts between machines:
//! signing in once in the browser, copying the token to every connected
//! machine's proxy, choosing the account each one uses, and telling the agents
//! that stopped at a usage limit to continue. See `docs/reference/ai-proxy.md`.

use crate::ai_proxy::{AiAccount, AiAccountRule, AiRoutingPolicy, Secret};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum ClaudeAccountsCommand {
    /// The accounts here and, with `peers`, on every connected machine.
    Status {
        #[serde(default)]
        peers: bool,
    },
    /// Sign in to an account in the browser on this machine, and save the
    /// long-lived token that makes here and on every connected machine.
    /// Answers at once; `Status` tells how it goes. Replaces a sign-in still
    /// waiting.
    SignIn {
        /// Without one the account gets a numbered name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// Give this long-lived account a new token instead, on the machines
        /// that have it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_id: Option<String>,
    },
    /// Give up the sign-in, or put away the result of the last one.
    CancelSignIn,
    /// Save a long-lived token. `share` also saves it on every connected
    /// machine, under the same `id`.
    AddToken {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        label: String,
        token: Secret,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        made_ms: Option<i64>,
        #[serde(default)]
        share: bool,
    },
    /// Save every long-lived token on every connected machine.
    ShareAll,
    /// Save one long-lived token of this machine on `machine`.
    Share { account_id: String, machine: String },
    /// Say how far `machine`, else this one, may use an account. Terminals of
    /// a project with its own policy follow that instead, except for `paused`.
    SetAccess {
        /// `None` for the accounts added later: `allow` or `never`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_id: Option<String>,
        access: ClaudeAccountAccess,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<String>,
    },
    /// Give an account another name on every machine that has it.
    Rename { account_id: String, label: String },
    /// Remove an account on `machine`, else here, and with `everywhere` on
    /// every connected machine too, also when it is not here.
    Remove {
        account_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<String>,
        #[serde(default)]
        everywhere: bool,
    },
    /// Move `claude` to this account now: on `machine`, else here, and with
    /// `everywhere` on every connected machine too.
    Use {
        account_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<String>,
        #[serde(default)]
        everywhere: bool,
    },
    /// Turn the AI proxy on or off for new terminals on `machine`, else here.
    Route {
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<String>,
    },
}

/// How far a machine may use an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeAccountAccess {
    /// Before the other accounts, while it has room. One account at a time.
    First,
    Allow,
    Never,
    /// By no terminal, also not of a project with its own policy.
    Paused,
}

impl ClaudeAccountAccess {
    /// What `policy`, the machine's default one, says about `account`.
    pub fn of(account: &AiAccount, policy: &AiRoutingPolicy) -> Self {
        match policy.rule(&account.id) {
            _ if !account.enabled => Self::Paused,
            AiAccountRule::Prefer => Self::First,
            AiAccountRule::Allow => Self::Allow,
            AiAccountRule::Forbid => Self::Never,
        }
    }
}

/// How far a sign-in in the browser is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum ClaudeSignIn {
    /// `claude` is starting.
    Starting,
    /// Waiting for the person. `url` is the page to sign in on; it works in
    /// any browser on this machine. `None` when `claude` opened it itself.
    Waiting {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    /// Signed in; saving the account here and on the connected machines.
    Saving,
    /// Done: what was saved, and which machines could not be reached.
    Saved {
        messages: Vec<String>,
    },
    Failed {
        error: String,
    },
}

impl ClaudeSignIn {
    pub fn running(&self) -> bool {
        matches!(self, Self::Starting | Self::Waiting { .. } | Self::Saving)
    }
}

/// The accounts of a connected machine, or why they could not be read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClaudeAccountsPeer {
    pub connection_id: String,
    pub name: String,
    #[serde(default)]
    pub accounts: Vec<AiAccount>,
    #[serde(default)]
    pub preferred: Vec<String>,
    /// Its default policy.
    #[serde(default)]
    pub policy: AiRoutingPolicy,
    #[serde(default)]
    pub routed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The reply to every command.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClaudeAccountsState {
    /// The accounts of this machine's AI proxy.
    pub accounts: Vec<AiAccount>,
    /// The accounts the default policy prefers: what `Use` sets.
    #[serde(default)]
    pub preferred: Vec<String>,
    /// New terminals here go through the AI proxy.
    #[serde(default)]
    pub routed: bool,
    /// The connected machines the command was about; all of them for a
    /// `Status` with `peers`.
    #[serde(default)]
    pub peers: Vec<ClaudeAccountsPeer>,
    /// The sign-in going on, or how the last one ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<ClaudeSignIn>,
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
}
