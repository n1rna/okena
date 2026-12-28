//! The orchestrator: one agent session per machine that sees every other
//! session and, as far as its autonomy mode allows, steers them.
//!
//! The pure part: its configuration, which tool each mode allows, and its
//! wake-up timers. The mode is checked here, by the daemon, on every tool
//! call, because a prompt that says "do not stop sessions" is a request,
//! not a limit. See `docs/reference/automations.md#orchestrator`.

use serde::{Deserialize, Serialize};

/// `settings.automations.orchestrator`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrchestratorConfig {
    /// Off: the orchestrator cannot be opened, and a session that was one
    /// keeps only the read tools every session has.
    pub enabled: bool,
    pub mode: Mode,
    /// Model for its session. `None` runs the agent CLI's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Agent CLI to launch. `None` uses `harness.agent_command`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_command: Option<String>,
    /// The project its session runs in: id, name or path. Empty is the first
    /// project that is not a worktree.
    pub project: String,
    /// What agents on other connected machines may do to sessions on this
    /// machine. Default: `Observe`.
    pub remote_access: RemoteAccess,
    /// Any agent may become an orchestrator by itself, by starting agents of
    /// its own. Off: a person makes them one.
    pub self_promote: bool,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        // On by default: being enabled does nothing until someone opens it.
        Self {
            enabled: true,
            mode: Mode::Act,
            model: None,
            agent_command: None,
            project: String::new(),
            remote_access: RemoteAccess::Observe,
            self_promote: true,
        }
    }
}

/// What agents on other connected machines may do to sessions on this machine.
///
/// Ordered: each level allows everything before it. Defaults to `Observe` so
/// connecting machines lets an orchestrator or run lead see what runs here
/// without letting another machine steer agents until opted in.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAccess {
    /// Other machines cannot list, read or steer sessions here.
    Off,
    /// Other machines may list and read sessions here, not steer them.
    #[default]
    Observe,
    /// Also message sessions and start stopped agents.
    Nudge,
    /// Also answer questions and loop sessions.
    Act,
}

impl RemoteAccess {
    pub const ALL: [RemoteAccess; 4] = [
        RemoteAccess::Off,
        RemoteAccess::Observe,
        RemoteAccess::Nudge,
        RemoteAccess::Act,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            RemoteAccess::Off => "off",
            RemoteAccess::Observe => "observe",
            RemoteAccess::Nudge => "nudge",
            RemoteAccess::Act => "act",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            RemoteAccess::Off => "Off",
            RemoteAccess::Observe => "Observe",
            RemoteAccess::Nudge => "Nudge",
            RemoteAccess::Act => "Act",
        }
    }

    pub const fn rule(self) -> &'static str {
        match self {
            RemoteAccess::Off => "other machines cannot see or steer sessions here",
            RemoteAccess::Observe => "other machines may list and read sessions here, not steer them",
            RemoteAccess::Nudge => {
                "other machines may list, read, message sessions and start stopped agents here"
            }
            RemoteAccess::Act => {
                "other machines may list, read, message, start stopped agents, answer questions and loop sessions here"
            }
        }
    }
}

/// How much the orchestrator may do on its own. Ordered: each mode allows
/// everything the ones before it do.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Look only.
    Observe,
    /// Also talk: message sessions, set its own wake, notify the user.
    Nudge,
    /// Also decide: answer questions, start, loop and stop sessions.
    #[default]
    Act,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Observe, Mode::Nudge, Mode::Act];

    pub const fn id(self) -> &'static str {
        match self {
            Mode::Observe => "observe",
            Mode::Nudge => "nudge",
            Mode::Act => "act",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Mode::Observe => "Observe",
            Mode::Nudge => "Nudge",
            Mode::Act => "Act",
        }
    }

    /// What the mode allows, in words for the agent and the user.
    pub const fn rule(self) -> &'static str {
        match self {
            Mode::Observe => {
                "you may look at sessions, but not message, start, answer or stop them"
            }
            Mode::Nudge => {
                "you may look at sessions, message, start stopped agents and settle them, set your \
                 own wake-up and notify the user, but not answer their questions, start new \
                 sessions, loop, stop or close them"
            }
            Mode::Act => {
                "you may use every tool: look, message, start stopped agents, settle, answer, \
                 start, loop, stop and close"
            }
        }
    }
}

/// A tool the orchestrator's MCP offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    ListSessions,
    ReadSession,
    MessageSession,
    StartAgent,
    WakeMe,
    Notify,
    AnswerQuestion,
    StopSession,
    StartSession,
    LoopSession,
    CloseSessions,
    SettleSession,
}

impl Tool {
    pub const ALL: [Tool; 12] = [
        Tool::ListSessions,
        Tool::ReadSession,
        Tool::MessageSession,
        Tool::StartAgent,
        Tool::WakeMe,
        Tool::Notify,
        Tool::AnswerQuestion,
        Tool::StopSession,
        Tool::StartSession,
        Tool::LoopSession,
        Tool::CloseSessions,
        Tool::SettleSession,
    ];

    /// The name on the wire, without the MCP's `okena_` prefix.
    pub const fn name(self) -> &'static str {
        match self {
            Tool::ListSessions => "list_sessions",
            Tool::ReadSession => "read_session",
            Tool::MessageSession => "message_session",
            Tool::StartAgent => "start_agent",
            Tool::WakeMe => "wake_me",
            Tool::Notify => "notify",
            Tool::AnswerQuestion => "answer_question",
            Tool::StopSession => "stop_session",
            Tool::StartSession => "start_session",
            Tool::LoopSession => "loop_session",
            Tool::CloseSessions => "close_sessions",
            Tool::SettleSession => "settle_session",
        }
    }

    /// Read a tool name, with or without the `okena_` prefix.
    pub fn from_name(name: &str) -> Option<Tool> {
        let name = name.trim();
        let name = name.strip_prefix("okena_").unwrap_or(name);
        Tool::ALL.into_iter().find(|t| t.name() == name)
    }

    /// Whether any session may use it on a session it started (or one those
    /// started).
    ///
    /// A parent owns what it started: a coordinator starts an agent per group
    /// of tasks and is briefed to answer their questions, keep the boundaries
    /// it drew, loop their pull requests and close them once they are
    /// finished. The orchestrator's mode limits the orchestrator on sessions
    /// that are not its own, not this. `StartSession` has no session to own
    /// yet, so [`permit`] allows it to any session itself.
    pub const fn for_own_sessions(self) -> bool {
        matches!(
            self,
            Tool::MessageSession
                | Tool::StartAgent
                | Tool::AnswerQuestion
                | Tool::StopSession
                | Tool::LoopSession
                | Tool::CloseSessions
                | Tool::SettleSession
        )
    }

    /// The lowest mode that allows it.
    pub const fn mode(self) -> Mode {
        match self {
            Tool::ListSessions | Tool::ReadSession => Mode::Observe,
            Tool::MessageSession
            | Tool::StartAgent
            | Tool::WakeMe
            | Tool::Notify
            | Tool::SettleSession => Mode::Nudge,
            Tool::AnswerQuestion
            | Tool::StopSession
            | Tool::StartSession
            | Tool::LoopSession
            | Tool::CloseSessions => Mode::Act,
        }
    }

    /// The lowest [`RemoteAccess`] level that allows `self` when called from
    /// another connected machine, or `None` when the tool is local-only.
    pub const fn remote_access(self) -> Option<RemoteAccess> {
        match self {
            Tool::ListSessions | Tool::ReadSession => Some(RemoteAccess::Observe),
            Tool::MessageSession | Tool::StartAgent => Some(RemoteAccess::Nudge),
            Tool::AnswerQuestion | Tool::LoopSession => Some(RemoteAccess::Act),
            Tool::WakeMe
            | Tool::Notify
            | Tool::StopSession
            | Tool::StartSession
            | Tool::CloseSessions
            | Tool::SettleSession => None,
        }
    }
}

/// Whether a caller from another machine may run `tool` on a machine whose
/// cross-machine access setting is `access`.
pub fn permit_remote(access: RemoteAccess, tool: Tool) -> Result<(), String> {
    let Some(needed) = tool.remote_access() else {
        return Err(format!(
            "okena_{} is not allowed from another machine. Nothing was done.",
            tool.name()
        ));
    };
    if access == RemoteAccess::Off {
        return Err(format!(
            "okena_{} from another machine is refused because this machine's cross-machine \
             access is `off`. Nothing was done. The user can raise it in Settings → Automations \
             → Orchestrator.",
            tool.name()
        ));
    }
    if access >= needed {
        Ok(())
    } else {
        Err(format!(
            "okena_{} from another machine needs cross-machine access to be `{}` or higher on \
             this machine; it is `{}`. Nothing was done. The user can raise it in Settings → \
             Automations → Orchestrator.",
            tool.name(),
            needed.id(),
            access.id(),
        ))
    }
}

/// Who is calling a tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    /// This machine's orchestrator session, with the configured mode.
    Orchestrator(Mode),
    /// A session that is an orchestrator of its own agents
    /// (`okena_core::harness::OrchestratorRole`).
    Lead,
    /// Any other session, or the orchestrator while it is turned off.
    Session,
}

/// Whether `caller` may use `tool`; the refusal says which mode it needs.
pub fn permit(caller: Caller, tool: Tool) -> Result<(), String> {
    let needed = tool.mode();
    match caller {
        Caller::Orchestrator(mode) if mode >= needed => Ok(()),
        Caller::Orchestrator(mode) => Err(format!(
            "okena_{} needs the orchestrator's autonomy mode to be `{}` or higher; it is `{}`. \
             Nothing was done. Tell the user what you would have done, and that they can raise \
             the mode in Settings → Automations → Orchestrator.",
            tool.name(),
            needed.id(),
            mode.id(),
        )),
        Caller::Session | Caller::Lead if needed == Mode::Observe => Ok(()),
        // Its reach is the agents under it, whatever the machine's mode.
        Caller::Lead if matches!(tool, Tool::StartSession | Tool::WakeMe | Tool::Notify) => Ok(()),
        // Any session may start one: it is listed under its starter, which
        // may then steer and close it. `okena_start_work` needs a task.
        Caller::Session if tool == Tool::StartSession => Ok(()),
        Caller::Session | Caller::Lead if tool.for_own_sessions() => Err(format!(
            "okena_{} works on the sessions you started (and the ones they started); this \
             one is not among them. Nothing was done.",
            tool.name()
        )),
        Caller::Session | Caller::Lead => Err(format!(
            "okena_{} is only for an orchestrator; other sessions may only list and read \
             sessions, and message, answer, settle, loop, stop and close the sessions they \
             started. okena_become_orchestrator makes this one an orchestrator. Nothing was done.",
            tool.name()
        )),
    }
}

/// Whether `session` was started by `starter`, directly or by a session
/// `starter` started. `started_by` reads a session's starter.
pub fn started_under(
    session: &str,
    starter: &str,
    started_by: impl Fn(&str) -> Option<String>,
) -> bool {
    let mut at = session.to_string();
    // Nesting refuses cycles; the cap only guards a hand-edited workspace.
    for _ in 0..64 {
        match started_by(&at) {
            Some(parent) if parent == starter => return true,
            Some(parent) => at = parent,
            None => return false,
        }
    }
    false
}

/// The shortest and longest a wake may be set for.
pub const WAKE_MIN_MINUTES: i64 = 1;
pub const WAKE_MAX_MINUTES: i64 = 24 * 60;

/// A wake-up a session set for itself: at `at`, once its agent is idle, it
/// is sent a message with `reason`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wake {
    /// The session (project id) to wake.
    pub session: String,
    /// Unix seconds it is due.
    pub at: i64,
    /// Unix seconds it was set.
    pub set_at: i64,
    pub reason: String,
}

/// What the orchestrator keeps in `automations_state.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrchestratorState {
    /// This machine's orchestrator session, once opened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Pending wakes, at most one per session.
    pub wakes: Vec<Wake>,
}

/// When a wake asked for in `in_minutes` or at `at` (unix seconds) falls,
/// clamped to a minute … a day from `now`.
pub fn wake_time(now: i64, in_minutes: Option<f64>, at: Option<i64>) -> Result<i64, String> {
    let wanted = match (in_minutes, at) {
        (Some(m), _) if m.is_finite() => now + (m * 60.0).round() as i64,
        (_, Some(at)) => at,
        _ => return Err("say when: `in_minutes`, or `at` as an RFC 3339 time".into()),
    };
    Ok(wanted.clamp(now + WAKE_MIN_MINUTES * 60, now + WAKE_MAX_MINUTES * 60))
}

impl OrchestratorState {
    /// Set `session`'s wake, replacing any it had: one alarm per session is
    /// also how a session reschedules.
    pub fn set_wake(&mut self, session: &str, now: i64, at: i64, reason: &str) -> Wake {
        let wake = Wake {
            session: session.to_string(),
            at,
            set_at: now,
            // One line, and short: it is pasted into a prompt.
            reason: reason
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(300)
                .collect(),
        };
        self.wakes.retain(|w| w.session != session);
        self.wakes.push(wake.clone());
        wake
    }

    pub fn wake_of(&self, session: &str) -> Option<&Wake> {
        self.wakes.iter().find(|w| w.session == session)
    }

    /// The wakes to deliver now, taken out of the pending list.
    ///
    /// `idle(session)` is `Some(true)` when the session's agent is idle at its
    /// prompt, `Some(false)` while it works or waits on a dialog, `None` when
    /// the session is gone. A due wake of a busy session stays for a later
    /// tick; one of a session that is gone is dropped. Taken out before it is
    /// sent, so a failed delivery is not repeated every minute.
    pub fn take_due(&mut self, now: i64, idle: impl Fn(&str) -> Option<bool>) -> Vec<Wake> {
        let mut due = Vec::new();
        self.wakes.retain(|w| match idle(&w.session) {
            None => false,
            Some(_) if w.at > now => true,
            Some(true) => {
                due.push(w.clone());
                false
            }
            Some(false) => true,
        });
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_above_the_mode_is_refused_and_says_which_mode_it_needs() {
        let nudge = Caller::Orchestrator(Mode::Nudge);
        assert!(permit(nudge, Tool::ListSessions).is_ok());
        assert!(permit(nudge, Tool::MessageSession).is_ok());
        let e = permit(nudge, Tool::StopSession).unwrap_err();
        assert!(
            e.contains("okena_stop_session") && e.contains("`act`"),
            "{e}"
        );
        let e = permit(Caller::Orchestrator(Mode::Observe), Tool::WakeMe).unwrap_err();
        assert!(e.contains("`nudge`"), "{e}");
        for tool in Tool::ALL {
            assert!(
                permit(Caller::Orchestrator(Mode::Act), tool).is_ok(),
                "{tool:?}"
            );
        }
    }

    #[test]
    fn other_sessions_get_only_the_read_tools() {
        for tool in Tool::ALL {
            assert_eq!(
                permit(Caller::Session, tool).is_ok(),
                tool.mode() == Mode::Observe || tool == Tool::StartSession,
                "{tool:?}"
            );
        }
    }

    #[test]
    fn a_session_reaches_the_sessions_it_started_and_their_own() {
        let starter = |id: &str| match id {
            "a" | "b" => Some("lead".to_string()),
            "a1" => Some("a".to_string()),
            "loop1" => Some("loop2".to_string()),
            "loop2" => Some("loop1".to_string()),
            _ => None,
        };
        assert!(started_under("a", "lead", starter));
        assert!(started_under("a1", "lead", starter), "a grandchild");
        assert!(started_under("a1", "a", starter));
        assert!(!started_under("b", "a", starter), "a sibling");
        assert!(!started_under("lead", "a", starter), "its own starter");
        assert!(!started_under("lone", "lead", starter));
        assert!(!started_under("loop1", "lead", starter), "a cycle ends");
    }

    #[test]
    fn a_parent_steers_and_cleans_up_what_it_started_but_starts_nothing_new() {
        let own: Vec<_> = Tool::ALL
            .into_iter()
            .filter(|t| t.for_own_sessions())
            .collect();
        assert_eq!(
            own,
            vec![
                Tool::MessageSession,
                Tool::StartAgent,
                Tool::AnswerQuestion,
                Tool::StopSession,
                Tool::LoopSession,
                Tool::CloseSessions,
                Tool::SettleSession,
            ]
        );
        let refusal = permit(Caller::Session, Tool::MessageSession).unwrap_err();
        assert!(refusal.contains("sessions you started"), "{refusal}");
        assert!(permit(Caller::Orchestrator(Mode::Nudge), Tool::StartAgent).is_ok());
        assert!(permit(Caller::Orchestrator(Mode::Observe), Tool::StartAgent).is_err());
    }

    #[test]
    fn remote_access_defaults_to_observe_and_gates_each_tier() {
        let c: OrchestratorConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(c.remote_access, RemoteAccess::Observe);
        let c: OrchestratorConfig = serde_json::from_str(r#"{"remote_access":"nudge"}"#).unwrap();
        assert_eq!(c.remote_access, RemoteAccess::Nudge);

        assert!(permit_remote(RemoteAccess::Off, Tool::ListSessions).is_err());
        assert!(permit_remote(RemoteAccess::Observe, Tool::ListSessions).is_ok());
        assert!(permit_remote(RemoteAccess::Observe, Tool::ReadSession).is_ok());
        assert!(permit_remote(RemoteAccess::Observe, Tool::MessageSession).is_err());
        assert!(permit_remote(RemoteAccess::Observe, Tool::StartAgent).is_err());

        assert!(permit_remote(RemoteAccess::Nudge, Tool::MessageSession).is_ok());
        assert!(permit_remote(RemoteAccess::Nudge, Tool::StartAgent).is_ok());
        assert!(permit_remote(RemoteAccess::Nudge, Tool::AnswerQuestion).is_err());
        assert!(permit_remote(RemoteAccess::Nudge, Tool::LoopSession).is_err());

        assert!(permit_remote(RemoteAccess::Act, Tool::AnswerQuestion).is_ok());
        assert!(permit_remote(RemoteAccess::Act, Tool::LoopSession).is_ok());
        // Local-only tools are never permitted from another machine.
        assert!(permit_remote(RemoteAccess::Act, Tool::StartSession).is_err());
        assert!(permit_remote(RemoteAccess::Act, Tool::StopSession).is_err());
        assert!(permit_remote(RemoteAccess::Act, Tool::CloseSessions).is_err());
        assert!(permit_remote(RemoteAccess::Act, Tool::SettleSession).is_err());
        assert!(permit_remote(RemoteAccess::Act, Tool::WakeMe).is_err());
        assert!(permit_remote(RemoteAccess::Act, Tool::Notify).is_err());
    }

    #[test]
    fn tool_names_read_with_or_without_the_prefix() {
        for tool in Tool::ALL {
            assert_eq!(Tool::from_name(tool.name()), Some(tool));
            assert_eq!(
                Tool::from_name(&format!("okena_{}", tool.name())),
                Some(tool)
            );
        }
        assert_eq!(Tool::from_name("okena_start_work"), None);
    }

    #[test]
    fn config_defaults_to_act_and_reads_a_mode() {
        let c: OrchestratorConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(c.mode, Mode::Act);
        assert!(c.enabled);
        let c: OrchestratorConfig = serde_json::from_str(r#"{"mode":"observe"}"#).unwrap();
        assert_eq!(c.mode, Mode::Observe);
    }

    #[test]
    fn a_wake_is_clamped_between_a_minute_and_a_day() {
        assert_eq!(wake_time(1000, Some(0.0), None).unwrap(), 1060);
        assert_eq!(wake_time(1000, Some(10.0), None).unwrap(), 1600);
        assert_eq!(wake_time(0, None, Some(10 * 86_400)).unwrap(), 86_400);
        assert!(wake_time(0, None, None).is_err());
    }

    #[test]
    fn a_wake_is_delivered_once_and_only_when_idle() {
        let mut s = OrchestratorState::default();
        s.set_wake("orch", 0, 600, "check CI on #12");
        // Not due yet, even idle.
        assert!(s.take_due(599, |_| Some(true)).is_empty());
        // Due but working: kept.
        assert!(s.take_due(700, |_| Some(false)).is_empty());
        assert_eq!(s.wakes.len(), 1);
        // Due and idle: delivered, and gone.
        let due = s.take_due(760, |_| Some(true));
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].reason, "check CI on #12");
        assert!(s.take_due(820, |_| Some(true)).is_empty());
        assert!(s.wakes.is_empty());
    }

    #[test]
    fn a_wake_of_a_session_that_is_gone_is_dropped() {
        let mut s = OrchestratorState::default();
        s.set_wake("gone", 0, 60, "x");
        assert!(s.take_due(0, |_| None).is_empty());
        assert!(s.wakes.is_empty());
    }

    #[test]
    fn a_new_wake_replaces_the_old_one() {
        let mut s = OrchestratorState::default();
        s.set_wake("orch", 0, 600, "first");
        s.set_wake("other", 0, 900, "theirs");
        s.set_wake("orch", 10, 1200, "second\n  line");
        assert_eq!(s.wakes.len(), 2);
        let w = s.wake_of("orch").unwrap();
        assert_eq!(
            (w.at, w.set_at, w.reason.as_str()),
            (1200, 10, "second line")
        );
        // The first one's time passes without a delivery.
        assert!(s.take_due(700, |id| Some(id == "orch")).is_empty());
    }

    #[test]
    fn a_wake_survives_a_reload_of_the_state() {
        let dir = std::env::temp_dir().join(format!("okena-orchestrator-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("automations_state.json");
        let mut state = crate::state::AutomationsState::default();
        state.orchestrator.session = Some("orch".into());
        state.orchestrator.set_wake("orch", 0, 600, "look again");
        state.save(&path).unwrap();
        let mut loaded = crate::state::AutomationsState::load(&path);
        assert_eq!(loaded, state);
        assert_eq!(loaded.orchestrator.take_due(600, |_| Some(true)).len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
