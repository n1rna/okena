//! Options one launch of an agent runs with, given by the client that starts
//! it (`agent_start_session` / `task_start_work`'s `launch`).
//!
//! Without them every agent okena starts gets the same flags: the harness
//! settings (`harness.agents.claude`), okena's own hook settings and okena's
//! MCP config. A client that starts agents for its own purposes (cmd-twr's
//! automations) needs one session in plan mode, another with a tool denied or
//! an MCP server of its own, so these say it per launch. They are kept on the
//! session (`ProjectData::agent_launch`) and given again to every restart,
//! reopen and handover of it.
//!
//! Only the Claude harness reads them; another agent ignores what it cannot
//! express ([`AgentLaunchOptions::set_names`] names what that was).
//!
//! Unknown fields are ignored rather than refused, so a newer client still
//! starts agents on an older daemon.

use serde::{Deserialize, Serialize};

/// The `permission_mode` values a launch accepts: Claude Code's
/// `--permission-mode` choices (`default` is the CLI's older name for
/// `manual`, which it still takes), and `dangerously_skip_permissions` for
/// `--dangerously-skip-permissions`.
pub const PERMISSION_MODES: &[&str] = &[
    "default",
    "manual",
    "acceptEdits",
    "plan",
    "auto",
    "dontAsk",
    "bypassPermissions",
    SKIP_PERMISSIONS,
];

/// The `permission_mode` that launches with `--dangerously-skip-permissions`.
pub const SKIP_PERMISSIONS: &str = "dangerously_skip_permissions";

/// What one launch of an agent runs with, on top of okena's own flags.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AgentLaunchOptions {
    /// One of [`PERMISSION_MODES`]. Replaces the harness's permission
    /// settings for this launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// `--allowed-tools`, one value each (`"Bash(git:*)"`, `"Edit"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_tools: Vec<String>,
    /// `--disallowed-tools`, one value each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disallowed_tools: Vec<String>,
    /// `--effort` (`low`, `medium`, `high`, `xhigh`, `max`), passed as given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// `--append-system-prompt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append_system_prompt: Option<String>,
    /// More `--mcp-config` values — files or inline JSON — beside okena's own,
    /// which stays.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_config: Vec<String>,
}

impl AgentLaunchOptions {
    /// Whether nothing is set: such a launch is like one without options.
    pub fn is_empty(&self) -> bool {
        self.permission_mode().is_none()
            && self.effort().is_none()
            && self.append_system_prompt().is_none()
            && non_blank(&self.allowed_tools).next().is_none()
            && non_blank(&self.disallowed_tools).next().is_none()
            && non_blank(&self.mcp_config).next().is_none()
    }

    /// Refuse what no agent could be launched with: a `permission_mode`
    /// outside [`PERMISSION_MODES`].
    pub fn validate(&self) -> Result<(), String> {
        if let Some(mode) = self.permission_mode()
            && !PERMISSION_MODES.contains(&mode)
        {
            return Err(format!(
                "launch.permission_mode {mode:?} is not one of {}",
                PERMISSION_MODES.join(", ")
            ));
        }
        Ok(())
    }

    /// The permission mode, trimmed; `None` when blank.
    pub fn permission_mode(&self) -> Option<&str> {
        trimmed(&self.permission_mode)
    }

    /// The effort, trimmed; `None` when blank.
    pub fn effort(&self) -> Option<&str> {
        trimmed(&self.effort)
    }

    /// The system prompt addition; `None` when blank.
    pub fn append_system_prompt(&self) -> Option<&str> {
        self.append_system_prompt
            .as_deref()
            .filter(|p| !p.trim().is_empty())
    }

    /// Claude Code's flags that take one value, placed with okena's options
    /// before the prompt: the permission mode, effort and system prompt.
    pub fn claude_flags(&self) -> Vec<String> {
        let mut args = Vec::new();
        match self.permission_mode() {
            Some(SKIP_PERMISSIONS) => args.push("--dangerously-skip-permissions".into()),
            Some(mode) => args.extend(["--permission-mode".into(), mode.into()]),
            None => {}
        }
        if let Some(effort) = self.effort() {
            args.extend(["--effort".into(), effort.into()]);
        }
        if let Some(prompt) = self.append_system_prompt() {
            args.extend(["--append-system-prompt".into(), prompt.into()]);
        }
        args
    }

    /// Claude Code's flags that take a list (`<tools...>`, `<configs...>`).
    /// They go after the prompt: a positional prompt after one is read as one
    /// more value, and the agent starts without its brief. One flag per value,
    /// which the CLI adds up.
    pub fn claude_list_flags(&self) -> Vec<String> {
        let mut args = Vec::new();
        for (flag, values) in [
            ("--allowed-tools", &self.allowed_tools),
            ("--disallowed-tools", &self.disallowed_tools),
            ("--mcp-config", &self.mcp_config),
        ] {
            for value in non_blank(values) {
                args.extend([flag.to_string(), value.to_string()]);
            }
        }
        args
    }

    /// The fields that are set, by their names on the wire: what an agent
    /// that reads none of them ignored.
    pub fn set_names(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if self.permission_mode().is_some() {
            names.push("permission_mode");
        }
        if non_blank(&self.allowed_tools).next().is_some() {
            names.push("allowed_tools");
        }
        if non_blank(&self.disallowed_tools).next().is_some() {
            names.push("disallowed_tools");
        }
        if self.effort().is_some() {
            names.push("effort");
        }
        if self.append_system_prompt().is_some() {
            names.push("append_system_prompt");
        }
        if non_blank(&self.mcp_config).next().is_some() {
            names.push("mcp_config");
        }
        names
    }
}

/// `launch` with nothing in it read as no options at all, so a session started
/// with `"launch": {}` is stored like one started without.
pub fn normalized(launch: Option<AgentLaunchOptions>) -> Option<AgentLaunchOptions> {
    launch.filter(|l| !l.is_empty())
}

fn trimmed(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

fn non_blank(values: &[String]) -> impl Iterator<Item = &str> {
    values.iter().map(|v| v.trim()).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn every_field_reads_from_snake_case_and_round_trips() {
        let launch: AgentLaunchOptions = serde_json::from_value(serde_json::json!({
            "permission_mode": "plan",
            "allowed_tools": ["Edit", "Bash(git:*)"],
            "disallowed_tools": ["WebFetch"],
            "effort": "high",
            "append_system_prompt": "Be brief.",
            "mcp_config": ["/etc/mcp.json", "{\"mcpServers\":{}}"],
        }))
        .unwrap();
        assert_eq!(launch.permission_mode.as_deref(), Some("plan"));
        assert_eq!(launch.allowed_tools, s(&["Edit", "Bash(git:*)"]));
        assert_eq!(launch.mcp_config.len(), 2);
        let wire = serde_json::to_value(&launch).unwrap();
        let back: AgentLaunchOptions = serde_json::from_value(wire).unwrap();
        assert_eq!(back, launch);
    }

    #[test]
    fn an_empty_object_and_unknown_fields_are_accepted() {
        // A newer client's field must not break an older daemon.
        let launch: AgentLaunchOptions =
            serde_json::from_value(serde_json::json!({"sandbox": "strict"})).unwrap();
        assert!(launch.is_empty());
        assert_eq!(
            serde_json::to_value(&launch).unwrap(),
            serde_json::json!({})
        );
        assert!(normalized(Some(launch)).is_none());
    }

    #[test]
    fn an_unknown_permission_mode_is_refused_by_name() {
        for mode in PERMISSION_MODES {
            let launch = AgentLaunchOptions {
                permission_mode: Some(mode.to_string()),
                ..Default::default()
            };
            assert!(launch.validate().is_ok(), "{mode}");
        }
        let wrong = AgentLaunchOptions {
            permission_mode: Some("yolo".into()),
            ..Default::default()
        };
        let err = wrong.validate().unwrap_err();
        assert!(
            err.contains("launch.permission_mode") && err.contains("yolo"),
            "{err}"
        );
        assert!(err.contains("bypassPermissions"), "{err}");
    }

    #[test]
    fn single_value_flags_follow_cmd_twr() {
        let launch = AgentLaunchOptions {
            permission_mode: Some("acceptEdits".into()),
            effort: Some("max".into()),
            append_system_prompt: Some("Answer in French.".into()),
            ..Default::default()
        };
        assert_eq!(
            launch.claude_flags(),
            s(&[
                "--permission-mode",
                "acceptEdits",
                "--effort",
                "max",
                "--append-system-prompt",
                "Answer in French."
            ])
        );
        let skip = AgentLaunchOptions {
            permission_mode: Some(SKIP_PERMISSIONS.into()),
            ..Default::default()
        };
        assert_eq!(skip.claude_flags(), s(&["--dangerously-skip-permissions"]));
    }

    #[test]
    fn list_flags_take_one_value_each_and_skip_blanks() {
        let launch = AgentLaunchOptions {
            allowed_tools: s(&["Edit", " "]),
            disallowed_tools: s(&["Bash(rm:*)"]),
            mcp_config: s(&["/a.json", "/b.json"]),
            ..Default::default()
        };
        assert_eq!(
            launch.claude_list_flags(),
            s(&[
                "--allowed-tools",
                "Edit",
                "--disallowed-tools",
                "Bash(rm:*)",
                "--mcp-config",
                "/a.json",
                "--mcp-config",
                "/b.json"
            ])
        );
        assert!(launch.claude_flags().is_empty());
        assert_eq!(
            launch.set_names(),
            ["allowed_tools", "disallowed_tools", "mcp_config"]
        );
    }
}
