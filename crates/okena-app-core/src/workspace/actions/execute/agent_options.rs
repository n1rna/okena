//! The permission options and extra arguments configured for an agent.
//!
//! One table for every launch route and for restarts, so an agent started
//! without permission prompts keeps running without them wherever it was
//! started from. These go alongside the brief, never in place of it.

use crate::workspace::persistence::AppSettings;
use okena_core::agent_launch::AgentLaunchOptions;
use okena_core::agent_model;

/// Which model a launch runs on: what its brief's template names, and what the
/// person picked for this launch alone. Also carries the options the client
/// gave this launch, which go wherever the model goes.
#[derive(Clone, Debug, Default)]
pub(super) struct LaunchModel {
    pub(super) models: agent_model::AgentModels,
    /// `None` when nothing was picked, `Some("")` for the CLI's default.
    pub(super) picked: Option<String>,
    /// The client's options for this launch (`launch` on the start).
    pub(super) launch: Option<AgentLaunchOptions>,
}

impl LaunchModel {
    pub(super) fn new(models: agent_model::AgentModels, picked: Option<String>) -> Self {
        Self {
            models,
            picked,
            launch: None,
        }
    }

    /// This launch, with the client's options.
    pub(super) fn with_launch(mut self, launch: Option<AgentLaunchOptions>) -> Self {
        self.launch = launch;
        self
    }

    /// The model `command` is launched with, if any.
    pub(super) fn for_agent(&self, command: &str) -> Option<String> {
        agent_model::resolve(&self.models, command, self.picked.as_deref())
    }
}

/// Arguments from `harness.agents` for the agent `command` runs, and the
/// `model` this launch runs on.
///
/// Matched on the program's file stem like `session_args` and `prompt_args`.
/// Empty for a command okena does not know, and for an agent with nothing
/// set. Flags only: callers place them before the positional prompt.
///
/// `model` is what the launch resolved (see [`okena_core::agent_model`]) and
/// goes in as the CLI's model flag. A model the person put in the extra
/// arguments by hand is theirs: it is left alone and not passed twice.
pub(super) fn option_args(
    command: &str,
    settings: &AppSettings,
    model: Option<&str>,
) -> Vec<String> {
    launch_option_args(command, settings, model, None)
}

/// [`option_args`], with the options the client gave this launch
/// ([`AgentLaunchOptions`]): Claude's permission mode, effort and system prompt
/// addition, flags of one value each. A permission mode given here replaces
/// the harness's permission settings (`permission_mode`, `skip_permissions`).
/// The options that take a list come after the prompt, from [`list_args`].
///
/// Another agent cannot be told them, and one line in the log names what it
/// was not told.
pub(super) fn launch_option_args(
    command: &str,
    settings: &AppSettings,
    model: Option<&str>,
    launch: Option<&AgentLaunchOptions>,
) -> Vec<String> {
    let agents = &settings.harness.agents;
    let mut args: Vec<String> = Vec::new();
    let program = super::agent_resume::program(command);
    if program != "claude"
        && let Some(launch) = launch
        && !launch.is_empty()
    {
        log::info!(
            "[agents] {program} cannot be launched with {}; ignored",
            launch.set_names().join(", ")
        );
    }
    let extra = match program.as_str() {
        "claude" => {
            let o = &agents.claude;
            if launch.and_then(|l| l.permission_mode()).is_none() {
                if let Some(mode) = o.permission_mode {
                    args.push("--permission-mode".into());
                    args.push(mode.cli_value().into());
                }
                if o.skip_permissions {
                    args.push("--dangerously-skip-permissions".into());
                }
            }
            if let Some(launch) = launch {
                args.extend(launch.claude_flags());
            }
            &o.extra_args
        }
        "copilot" => {
            let o = &agents.copilot;
            if let Some(mode) = o.mode {
                args.push("--mode".into());
                args.push(mode.cli_value().into());
            }
            if let Some(tools) = o.tool_permissions {
                args.push(tools.flag().into());
            }
            &o.extra_args
        }
        "codex" => {
            let o = &agents.codex;
            if let Some(approvals) = o.approvals {
                args.extend(approvals.args().iter().map(|a| a.to_string()));
            }
            &o.extra_args
        }
        "opencode" => return opencode_args(settings, model),
        "agy" => {
            let o = &agents.agy;
            if let Some(mode) = o.mode {
                args.push("--mode".into());
                args.push(mode.cli_value().into());
            }
            if o.skip_permissions {
                args.push("--dangerously-skip-permissions".into());
            }
            &o.extra_args
        }
        "cursor-agent" => {
            let o = &agents.cursor;
            if o.force {
                args.push("--force".into());
            }
            &o.extra_args
        }
        _ => return Vec::new(),
    };
    if let (Some(model), Some(flag)) = (
        model.map(str::trim).filter(|m| !m.is_empty()),
        agent_model::flag(command),
    ) && agent_model::model_in(command, extra).is_none()
    {
        args.push(flag.into());
        args.push(model.into());
    }
    args.extend(
        extra
            .iter()
            .map(|a| a.trim())
            .filter(|a| !a.is_empty())
            .map(str::to_string),
    );
    args
}

/// The launch options that take a list — Claude's `--allowed-tools`,
/// `--disallowed-tools` and `--mcp-config`, one flag per value — for the end
/// of the argv. A positional prompt after one of them would be read as one
/// more value, so they go after the prompt and after okena's own MCP config,
/// which stays: Claude adds every `--mcp-config` up. Empty for another agent.
pub(super) fn list_args(command: &str, launch: Option<&AgentLaunchOptions>) -> Vec<String> {
    match launch {
        Some(launch) if super::agent_resume::program(command) == "claude" => {
            launch.claude_list_flags()
        }
        _ => Vec::new(),
    }
}

/// OpenCode's options. Its TUI has no model flag, so the model goes in the
/// inline config it reads from `OPENCODE_CONFIG_CONTENT`, which only a private
/// server reads — hence `--standalone` on every launch. A private server also
/// inherits the pane's environment, which okena's MCP server and status plugin
/// need (`OKENA_TERMINAL_ID`); the shared background service does not.
///
/// The model is the launch's, else the default model in settings. One the
/// person put in the extra arguments is theirs and is left alone.
fn opencode_args(settings: &AppSettings, model: Option<&str>) -> Vec<String> {
    let o = &settings.harness.agents.opencode;
    let extra: Vec<String> = o
        .extra_args
        .iter()
        .map(|a| a.trim())
        .filter(|a| !a.is_empty())
        .map(str::to_string)
        .collect();
    let mut args = vec!["--standalone".to_string()];
    if o.auto_approve {
        args.push("--auto".into());
    }
    let model = model
        .or(o.model.as_deref())
        .map(str::trim)
        .filter(|m| !m.is_empty());
    if let Some(model) = model
        && okena_core::opencode::model_in(&extra).is_none()
    {
        args.push(okena_core::opencode::model_arg(model));
    }
    args.extend(extra.into_iter().filter(|a| a != "--standalone"));
    args
}

#[cfg(test)]
mod tests {
    use super::option_args;
    use crate::workspace::persistence::AppSettings;
    use okena_workspace::settings::{
        ClaudePermissionMode, CodexApprovals, CopilotMode, CopilotToolPermissions,
    };

    #[test]
    fn nothing_set_adds_nothing() {
        let s = AppSettings::default();
        for agent in ["claude", "copilot", "codex"] {
            assert!(option_args(agent, &s, None).is_empty(), "{agent}");
        }
    }

    #[test]
    fn every_claude_permission_mode_is_passed_by_its_cli_name() {
        let mut s = AppSettings::default();
        for (mode, value) in [
            (ClaudePermissionMode::Manual, "manual"),
            (ClaudePermissionMode::AcceptEdits, "acceptEdits"),
            (ClaudePermissionMode::Auto, "auto"),
            (ClaudePermissionMode::Plan, "plan"),
            (ClaudePermissionMode::DontAsk, "dontAsk"),
            (ClaudePermissionMode::BypassPermissions, "bypassPermissions"),
        ] {
            s.harness.agents.claude.permission_mode = Some(mode);
            assert_eq!(
                option_args("claude", &s, None),
                ["--permission-mode", value]
            );
        }
    }

    #[test]
    fn claude_options_combine_in_a_fixed_order_and_match_a_path() {
        let mut s = AppSettings::default();
        s.harness.agents.claude.skip_permissions = true;
        assert_eq!(
            option_args("/usr/local/bin/claude", &s, None),
            ["--dangerously-skip-permissions"]
        );
        s.harness.agents.claude.permission_mode = Some(ClaudePermissionMode::Plan);
        s.harness.agents.claude.extra_args = vec!["--verbose".into(), "  ".into()];
        assert_eq!(
            option_args("claude", &s, None),
            [
                "--permission-mode",
                "plan",
                "--dangerously-skip-permissions",
                "--verbose"
            ]
        );
    }

    #[test]
    fn copilot_mode_and_tool_permissions() {
        let mut s = AppSettings::default();
        for (mode, value) in [
            (CopilotMode::Interactive, "interactive"),
            (CopilotMode::Plan, "plan"),
            (CopilotMode::Autopilot, "autopilot"),
        ] {
            s.harness.agents.copilot.mode = Some(mode);
            assert_eq!(option_args("copilot", &s, None), ["--mode", value]);
        }
        s.harness.agents.copilot.mode = None;
        s.harness.agents.copilot.tool_permissions = Some(CopilotToolPermissions::AllowAllTools);
        assert_eq!(option_args("copilot", &s, None), ["--allow-all-tools"]);
        s.harness.agents.copilot.tool_permissions = Some(CopilotToolPermissions::AllowAll);
        s.harness.agents.copilot.extra_args = vec!["--no-ask-user".into()];
        assert_eq!(
            option_args("copilot", &s, None),
            ["--allow-all", "--no-ask-user"]
        );
    }

    #[test]
    fn codex_approvals() {
        let mut s = AppSettings::default();
        s.harness.agents.codex.approvals = Some(CodexApprovals::Auto);
        assert_eq!(
            option_args("codex", &s, None),
            [
                "--sandbox",
                "workspace-write",
                "--ask-for-approval",
                "on-request"
            ]
        );
        s.harness.agents.codex.approvals = Some(CodexApprovals::Bypass);
        assert_eq!(
            option_args("codex", &s, None),
            ["--dangerously-bypass-approvals-and-sandbox"]
        );
    }

    #[test]
    fn an_agent_gets_only_its_own_options() {
        let mut s = AppSettings::default();
        s.harness.agents.claude.skip_permissions = true;
        s.harness.agents.claude.extra_args = vec!["--verbose".into()];
        assert!(option_args("codex", &s, None).is_empty());
        assert!(option_args("copilot", &s, None).is_empty());
    }

    #[test]
    fn a_model_is_passed_by_each_clis_flag_after_its_options() {
        let mut s = AppSettings::default();
        for agent in ["claude", "codex", "copilot"] {
            assert_eq!(
                option_args(agent, &s, Some("m1")),
                ["--model", "m1"],
                "{agent}"
            );
        }
        s.harness.agents.claude.skip_permissions = true;
        s.harness.agents.claude.extra_args = vec!["--verbose".into()];
        assert_eq!(
            option_args("claude", &s, Some("opus")),
            [
                "--dangerously-skip-permissions",
                "--model",
                "opus",
                "--verbose"
            ]
        );
        // None resolved, or a blank one: no flag at all.
        assert_eq!(option_args("codex", &s, None), Vec::<String>::new());
        assert_eq!(option_args("codex", &s, Some(" ")), Vec::<String>::new());
        assert!(option_args("aider", &s, Some("opus")).is_empty());
    }

    #[test]
    fn a_model_already_in_extra_args_is_not_passed_twice() {
        let mut s = AppSettings::default();
        s.harness.agents.claude.extra_args = vec!["--model".into(), "haiku".into()];
        assert_eq!(
            option_args("claude", &s, Some("opus")),
            ["--model", "haiku"]
        );
        s.harness.agents.codex.extra_args = vec!["-m".into(), "o3".into()];
        assert_eq!(option_args("codex", &s, Some("gpt-5")), ["-m", "o3"]);
        s.harness.agents.copilot.extra_args = vec!["--model=gpt-5".into()];
        assert_eq!(option_args("copilot", &s, Some("x")), ["--model=gpt-5"]);
    }

    #[test]
    fn opencode_runs_on_a_private_server_with_its_options() {
        let mut s = AppSettings::default();
        assert_eq!(option_args("opencode", &s, None), ["--standalone"]);
        s.harness.agents.opencode.auto_approve = true;
        s.harness.agents.opencode.extra_args = vec!["--standalone".into(), "--x".into()];
        assert_eq!(
            option_args("/opt/homebrew/bin/opencode", &s, None),
            ["--standalone", "--auto", "--x"]
        );
    }

    #[test]
    fn opencode_gets_its_model_through_its_config() {
        let mut s = AppSettings::default();
        let args = option_args("opencode", &s, Some("openai/gpt-5"));
        assert_eq!(args[0], "--standalone");
        assert_eq!(
            okena_core::env_arg::parse(&args[1]),
            Some(("OPENCODE_CONFIG_CONTENT", r#"{"model":"openai/gpt-5"}"#))
        );
        assert!(!args.iter().any(|a| a == "--model"), "{args:?}");
        // The default model in settings, when the launch names none.
        s.harness.agents.opencode.model = Some("anthropic/claude-x".into());
        let args = option_args("opencode", &s, None);
        assert_eq!(
            okena_core::opencode::model_in(&args).as_deref(),
            Some("anthropic/claude-x")
        );
        // The launch's model wins over the default.
        let args = option_args("opencode", &s, Some("openai/gpt-5"));
        assert_eq!(
            okena_core::opencode::model_in(&args).as_deref(),
            Some("openai/gpt-5")
        );
        // A model in the extra arguments is the person's.
        s.harness.agents.opencode.extra_args = vec!["--model".into(), "x/y".into()];
        let args = option_args("opencode", &s, Some("openai/gpt-5"));
        assert_eq!(args, ["--standalone", "--model", "x/y"]);
    }

    fn launch(v: serde_json::Value) -> okena_core::agent_launch::AgentLaunchOptions {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_launch_permission_mode_replaces_the_harness_settings() {
        use super::launch_option_args;
        let mut s = AppSettings::default();
        s.harness.agents.claude.permission_mode = Some(ClaudePermissionMode::AcceptEdits);
        s.harness.agents.claude.skip_permissions = true;
        let plan = launch(serde_json::json!({"permission_mode": "plan"}));
        assert_eq!(
            launch_option_args("claude", &s, None, Some(&plan)),
            ["--permission-mode", "plan"]
        );
        let skip = launch(serde_json::json!({"permission_mode": "dangerously_skip_permissions"}));
        assert_eq!(
            launch_option_args("claude", &s, None, Some(&skip)),
            ["--dangerously-skip-permissions"]
        );
        // Without one, the harness's stay.
        let effort = launch(serde_json::json!({"effort": "low"}));
        assert_eq!(
            launch_option_args("claude", &s, None, Some(&effort)),
            [
                "--permission-mode",
                "acceptEdits",
                "--dangerously-skip-permissions",
                "--effort",
                "low"
            ]
        );
    }

    #[test]
    fn launch_effort_and_system_prompt_go_before_the_model_and_extra_args() {
        use super::launch_option_args;
        let mut s = AppSettings::default();
        s.harness.agents.claude.extra_args = vec!["--verbose".into()];
        let l = launch(serde_json::json!({
            "effort": "xhigh",
            "append_system_prompt": "Never push.",
            "allowed_tools": ["Edit"],
        }));
        assert_eq!(
            launch_option_args("/usr/local/bin/claude", &s, Some("opus"), Some(&l)),
            [
                "--effort",
                "xhigh",
                "--append-system-prompt",
                "Never push.",
                "--model",
                "opus",
                "--verbose"
            ]
        );
    }

    #[test]
    fn launch_lists_are_one_flag_per_value_for_claude_only() {
        use super::list_args;
        let l = launch(serde_json::json!({
            "allowed_tools": ["Edit", "Bash(git:*)"],
            "disallowed_tools": ["WebFetch"],
            "mcp_config": ["/a.json", "{\"mcpServers\":{}}"],
        }));
        assert_eq!(
            list_args("claude", Some(&l)),
            [
                "--allowed-tools",
                "Edit",
                "--allowed-tools",
                "Bash(git:*)",
                "--disallowed-tools",
                "WebFetch",
                "--mcp-config",
                "/a.json",
                "--mcp-config",
                "{\"mcpServers\":{}}"
            ]
        );
        assert!(list_args("claude", None).is_empty());
        assert!(list_args("codex", Some(&l)).is_empty());
    }

    #[test]
    fn another_agent_ignores_the_launch_options() {
        use super::launch_option_args;
        let mut s = AppSettings::default();
        s.harness.agents.codex.approvals = Some(CodexApprovals::Bypass);
        let l = launch(serde_json::json!({
            "permission_mode": "plan", "effort": "high", "append_system_prompt": "x",
        }));
        assert_eq!(
            launch_option_args("codex", &s, None, Some(&l)),
            option_args("codex", &s, None)
        );
        assert!(launch_option_args("copilot", &s, None, Some(&l)).is_empty());
    }

    #[test]
    fn a_command_okena_does_not_know_gets_nothing() {
        let mut s = AppSettings::default();
        s.harness.agents.claude.skip_permissions = true;
        s.harness.agents.codex.extra_args = vec!["--x".into()];
        assert!(option_args("aider", &s, None).is_empty());
        assert!(option_args("my-claude-wrapper", &s, None).is_empty());
    }
}
