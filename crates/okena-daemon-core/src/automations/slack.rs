//! Slack messages, out only: a DM to the user or a post in a channel, with
//! the bot token from `<profile>/automations_secrets.json` (mode 0600; never
//! in settings, which every client is sent). Blocking: call from the
//! blocking pool.

use okena_automations::SlackConfig;
use okena_transport::http::{self, HttpRequest};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub(super) const SECRETS_FILE: &str = "automations_secrets.json";

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Secrets {
    /// `xoxb-…`, with `chat:write` (and `users:read.email` to DM by email,
    /// `im:write` to open the DM).
    pub slack_bot_token: String,
}

pub fn secrets() -> Secrets {
    let Some(profile) = okena_core::profiles::try_current() else {
        return Secrets::default();
    };
    std::fs::read_to_string(profile.root.join(SECRETS_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Whether a post would have anywhere to go.
pub fn configured(config: &SlackConfig) -> bool {
    has_target(config) && has_token()
}

/// Whether `config` names a channel or someone to DM.
pub fn has_target(config: &SlackConfig) -> bool {
    !(config.channel.trim().is_empty() && config.dm_user.trim().is_empty())
}

/// Whether the bot token secret is set.
pub fn has_token() -> bool {
    !secrets().slack_bot_token.trim().is_empty()
}

/// Post `text` (Slack mrkdwn) where `config` says. Best effort: the error is
/// for the log.
pub fn post(config: &SlackConfig, text: &str) -> Result<(), String> {
    let token = secrets().slack_bot_token;
    if token.trim().is_empty() {
        return Err("no Slack bot token in automations_secrets.json".into());
    }
    let channel = if !config.channel.trim().is_empty() {
        config.channel.trim().to_string()
    } else if config.dm_user.contains('@') {
        let method = format!(
            "users.lookupByEmail?email={}",
            encode(config.dm_user.trim())
        );
        let found = call(&token, &method, serde_json::json!({}))?;
        found["user"]["id"]
            .as_str()
            .ok_or("no Slack user with that email")?
            .to_string()
    } else if !config.dm_user.trim().is_empty() {
        config.dm_user.trim().to_string()
    } else {
        return Err("no Slack channel or user to post to".into());
    };
    call(
        &token,
        "chat.postMessage",
        serde_json::json!({ "channel": channel, "text": text, "unfurl_links": false }),
    )
    .map(|_| ())
}

/// Who the bot token signs in as: `bot @ workspace`.
pub fn auth_test() -> Result<String, String> {
    let token = secrets().slack_bot_token;
    let v = call(token.trim(), "auth.test", serde_json::json!({}))?;
    Ok(format!(
        "{} @ {}",
        v["user"].as_str().unwrap_or("bot"),
        v["team"].as_str().unwrap_or("Slack")
    ))
}

fn call(token: &str, method: &str, body: serde_json::Value) -> Result<serde_json::Value, String> {
    let req = HttpRequest::post(format!("https://slack.com/api/{method}"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&body)
        .label("slack")
        .timeout(Duration::from_secs(15));
    let resp = http::send(req).map_err(|e| e.to_string())?;
    let value: serde_json::Value = resp.json().map_err(|e| e.to_string())?;
    if value["ok"].as_bool() == Some(true) {
        Ok(value)
    } else {
        Err(format!(
            "Slack {method}: {}",
            value["error"].as_str().unwrap_or("not ok")
        ))
    }
}

/// Percent-encode a query value.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_email_is_encoded_for_a_query() {
        assert_eq!(super::encode("a.b+c@x.io"), "a.b%2Bc%40x.io");
    }
}
