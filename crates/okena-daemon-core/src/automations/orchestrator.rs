//! The orchestrator's I/O: the tools its MCP calls, the pinned session, and
//! the wake ticker (`docs/reference/automations.md#orchestrator`).
//!
//! Every tool call comes here as `OrchestratorTool`, with the terminal of the
//! agent that made it. The caller is resolved to its session and checked
//! against `automations.orchestrator.mode` before anything is done, so the
//! mode holds whatever the agent's prompt says. Tools that act go through the
//! same actions a client sends, over the daemon's own bridge; a loop is set
//! on the engine directly, because `LoopSet` over the bridge would come back
//! to this same loop and wait on itself.

use std::collections::HashMap;
use std::time::Duration;

use okena_automations::AutomationsConfig;
use okena_automations::orchestrator::{
    Caller, Mode, Tool, permit, permit_remote, started_under, wake_time,
};
use okena_core::agent_activity::AgentActivity;
use okena_core::api::{ActionRequest, PeerCaller, PeerCallerRole};
use okena_state::ProjectData;
use okena_state::session_cleanup;
use okena_transport::RemoteConnectionConfig;
use serde_json::{Value, json};

use super::{Engine, now_secs};

/// Lines of an agent's screen `okena_read_session` returns by default, and
/// at most.
const SCREEN_LINES: usize = 60;
const SCREEN_LINES_MAX: usize = 200;

/// Per-peer timeout for cross-machine list / read / locate calls. One slow or
/// unreachable machine delays the answer by at most this long and never fails
/// a list.
const PEER_READ_TIMEOUT: Duration = Duration::from_secs(4);
/// Per-peer timeout for cross-machine steering calls (`message_session`,
/// `start_agent`, `answer_question`, `loop_session`).
const PEER_STEER_TIMEOUT: Duration = Duration::from_secs(15);

/// How a call to a connected peer machine failed.
#[derive(Debug)]
enum PeerError {
    /// Transport failure, timeout, auth failure, or not paired.
    Unreachable(String),
    /// The peer daemon rejected the action tag as unknown (HTTP 422).
    TooOld(String),
    /// The peer daemon understood the request and refused or failed it.
    Rejected(String),
}

impl PeerError {
    fn is_not_found(&self) -> bool {
        matches!(self, PeerError::Rejected(m) if m.starts_with("no session "))
    }
}

impl Engine {
    /// Answer one tool call from the agent in `terminal_id`.
    pub async fn orchestrator_tool(
        &mut self,
        config: &AutomationsConfig,
        terminal_id: &str,
        tool: &str,
        args: &Value,
    ) -> Result<Value, String> {
        let tool = Tool::from_name(tool).ok_or_else(|| format!("unknown tool `{tool}`"))?;
        let caller_session = self.session_of_terminal(terminal_id);
        // An agent that starts another runs it from then on. One that may not
        // take the role still starts it, as any session may.
        if tool == Tool::StartSession
            && let Some(me) = caller_session.as_deref()
            && !self.is_orchestrator(me)
        {
            let _ = self.promote_itself(config, me);
        }
        let (caller, peer_caller) = self.caller_info(config, caller_session.as_deref());
        if tool == Tool::CloseSessions {
            // Checked per session: a batch may hold some the caller owns and
            // some it does not.
            return self
                .close_sessions(caller, caller_session.as_deref(), args)
                .await;
        }
        // Tools that can reach connected peer machines resolve their target
        // machine before checking local ownership, so a session on another
        // machine is not prematurely refused as "not found".
        match tool {
            Tool::ListSessions => {
                return self
                    .list_sessions(args, caller_session.as_deref(), &peer_caller)
                    .await;
            }
            Tool::ReadSession => {
                return self.read_session(args, &peer_caller).await;
            }
            Tool::MessageSession | Tool::StartAgent | Tool::AnswerQuestion | Tool::LoopSession => {
                return self
                    .steer_session(
                        config,
                        tool,
                        caller,
                        caller_session.as_deref(),
                        &peer_caller,
                        args,
                    )
                    .await;
            }
            _ => {}
        }
        if let Err(refusal) = permit(caller, tool) {
            // A parent may steer and clean up the sessions it started, and
            // the ones they started, whatever the orchestrator's mode.
            let own = tool.for_own_sessions()
                && caller_session.as_deref().is_some_and(|me| {
                    args.get("session")
                        .and_then(Value::as_str)
                        .and_then(|spec| self.find_session(spec).ok())
                        .is_some_and(|target| target.id != me && self.started_under(&target.id, me))
                });
            if !own {
                return Err(refusal);
            }
        }
        match tool {
            Tool::ListSessions
            | Tool::ReadSession
            | Tool::MessageSession
            | Tool::StartAgent
            | Tool::AnswerQuestion
            | Tool::LoopSession
            | Tool::CloseSessions => unreachable!("handled above"),
            Tool::StopSession => {
                let close = args.get("close").and_then(Value::as_bool).unwrap_or(false);
                if close {
                    // The same close as okena_close_sessions, worktrees and
                    // all, so a closed one is not an error either.
                    let spec = required(args, "session")?;
                    let target = self.find_session(&spec)?;
                    if caller_session.as_deref() == Some(target.id.as_str()) {
                        return Err("that is your own session".into());
                    }
                    let remove = args
                        .get("remove_worktrees")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    let ids = [target.id.as_str()];
                    return Ok(self.close_one(&target, &ids, remove).await);
                }
                let target = self.target(args, caller_session.as_deref())?;
                self.action(json!({ "action": "agent_stop", "project_id": target.id }))
                    .await?;
                Ok(
                    json!({ "stopped": true, "closed": false, "session": target.id, "name": target.name }),
                )
            }
            Tool::SettleSession => {
                let target = self.target(args, caller_session.as_deref())?;
                let settle = args.get("settle").and_then(Value::as_bool).unwrap_or(true);
                let out = self
                    .action(json!({
                        "action": "agent_settle",
                        "project_id": target.id,
                        "settle": settle,
                    }))
                    .await?
                    .unwrap_or_default();
                Ok(json!({
                    "settled": settle,
                    "changed": out["changed"].as_bool().unwrap_or(false),
                    "session": target.id,
                    "name": target.name,
                }))
            }
            Tool::StartSession => {
                // Listed under its starter, who alone may steer it, so a
                // caller okena does not know cannot start one.
                let me = caller_session.ok_or("no session to start it under")?;
                self.start_session(args, Some(&me)).await
            }
            Tool::WakeMe => {
                let session = caller_session.ok_or("no session to wake")?;
                let now = now_secs();
                let at = args
                    .get("at")
                    .and_then(Value::as_str)
                    .map(|s| {
                        s.parse::<jiff::Timestamp>()
                            .map(|t| t.as_second())
                            .map_err(|e| format!("`at` is not an RFC 3339 time: {e}"))
                    })
                    .transpose()?;
                let in_minutes = args.get("in_minutes").and_then(Value::as_f64);
                let at = wake_time(now, in_minutes, at)?;
                let reason = required(args, "reason")?;
                let wake = self.state.orchestrator.set_wake(&session, now, at, &reason);
                self.save();
                Ok(json!({
                    "wake_at": rfc3339(wake.at),
                    "in_minutes": (wake.at - now + 59) / 60,
                    "reason": wake.reason,
                    "note": "Delivered once your session is idle; a new okena_wake_me replaces it.",
                }))
            }
            Tool::Notify => {
                let text = required(args, "text")?;
                let title = args
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .unwrap_or("Orchestrator");
                self.toast(okena_state::Toast::info(title.to_string()).with_detail(text.clone()));
                Ok(json!({ "notified": true }))
            }
        }
    }

    /// Answer a session tool call forwarded from an agent on another connected
    /// machine (`ActionRequest::OrchestratorPeerTool`).
    ///
    /// This machine decides what callers from other machines may do through
    /// `config.orchestrator.remote_access`, and enforces that a project run
    /// lead may steer only sessions working on tickets of its own run.
    pub async fn orchestrator_peer_tool(
        &mut self,
        config: &AutomationsConfig,
        caller: &PeerCaller,
        tool: &str,
        args: &Value,
    ) -> Result<Value, String> {
        let tool = Tool::from_name(tool).ok_or_else(|| format!("unknown tool `{tool}`"))?;
        permit_remote(config.orchestrator.remote_access, tool)?;
        match tool {
            Tool::ListSessions => {
                let filter_tickets = if args.get("mine").and_then(Value::as_bool) == Some(true) {
                    match caller.role {
                        PeerCallerRole::RunLead => Some(caller.run_tickets.as_slice()),
                        // A non-lead caller on another machine started no
                        // sessions on this machine.
                        PeerCallerRole::Orchestrator | PeerCallerRole::Session => Some(&[][..]),
                    }
                } else {
                    None
                };
                self.list_sessions_local(args, None, filter_tickets).await
            }
            Tool::ReadSession => self.read_session_local(args).await,
            Tool::MessageSession | Tool::StartAgent | Tool::AnswerQuestion | Tool::LoopSession => {
                match caller.role {
                    PeerCallerRole::Session => {
                        return Err(format!(
                            "okena_{} from another machine is only for that machine's \
                             orchestrator or a builder. Nothing was done.",
                            tool.name()
                        ));
                    }
                    PeerCallerRole::Orchestrator | PeerCallerRole::RunLead => {}
                }
                let target = self.target(args, None)?;
                if caller.role == PeerCallerRole::RunLead
                    && !works_on_any_ticket(&target, &caller.run_tickets)
                {
                    return Err(format!(
                        "a builder may only steer sessions working on its own tickets; \
                         `{}` is not among them. Nothing was done.",
                        target.name
                    ));
                }
                self.execute_steer_local(config, tool, &target, args, Some(caller))
                    .await
            }
            _ => Err(format!(
                "okena_{} is not allowed from another machine. Nothing was done.",
                tool.name()
            )),
        }
    }

    /// Resolve a local caller's role and its cross-machine identity.
    fn caller_info(
        &self,
        config: &AutomationsConfig,
        caller_session: Option<&str>,
    ) -> (Caller, PeerCaller) {
        let name = caller_session
            .and_then(|id| self.workspace.lock().project(id).map(|p| p.name.clone()))
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "Agent".to_string());
        let machine = self.host();
        if let Some(id) = caller_session
            && config.orchestrator.enabled
        {
            if self.is_orchestrator(id) {
                return (
                    Caller::Orchestrator(config.orchestrator.mode),
                    PeerCaller {
                        machine,
                        name,
                        role: PeerCallerRole::Orchestrator,
                        run_tickets: Vec::new(),
                    },
                );
            }
            if let Some(run_tickets) = self.run_lead_tickets(id) {
                return (
                    Caller::Orchestrator(config.orchestrator.mode),
                    PeerCaller {
                        machine,
                        name,
                        role: PeerCallerRole::RunLead,
                        run_tickets,
                    },
                );
            }
        }
        let leads = self.factory_on()
            && caller_session.is_some_and(|id| {
            let ws = self.workspace.lock();
            ws.project(id)
                .and_then(|p| p.agent.as_ref())
                .is_some_and(|a| a.is_orchestrator())
        });
        (
            if leads { Caller::Lead } else { Caller::Session },
            PeerCaller {
                machine,
                name,
                role: PeerCallerRole::Session,
                run_tickets: Vec::new(),
            },
        )
    }

    /// Execute one of the steering tools (`message_session`, `start_agent`,
    /// `answer_question`, `loop_session`) either locally or on the connected
    /// peer machine that owns the target session.
    async fn steer_session(
        &mut self,
        config: &AutomationsConfig,
        tool: Tool,
        caller: Caller,
        caller_session: Option<&str>,
        peer_caller: &PeerCaller,
        args: &Value,
    ) -> Result<Value, String> {
        let spec = required(args, "session")?;
        let machine_arg = args
            .get("machine")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|m| !m.is_empty());

        // Check whether the request explicitly names a connected peer machine
        // (via `machine` or a `remote:<conn_id>:<id>` desktop id).
        let explicit_peer = self.explicit_peer(machine_arg, &spec).await?;
        if let Some((conn, peer_spec)) = explicit_peer {
            permit(caller, tool)?;
            let peer_args = with_session_without_machine(args, &peer_spec);
            return self
                .forward_peer_steer(&conn, peer_caller, tool, &peer_args)
                .await;
        }

        // Explicit local machine, or local lookup first when no machine given.
        if machine_arg.is_none_or(|m| self.is_local_machine(m)) {
            match self.find_session(&spec) {
                Ok(target) => {
                    if caller_session == Some(target.id.as_str()) {
                        return Err("that is your own session".into());
                    }
                    if target.closed_at.is_some() {
                        return Err(format!("`{}` is closed", target.name));
                    }
                    if let Err(refusal) = permit(caller, tool) {
                        let own = tool.for_own_sessions()
                            && caller_session.is_some_and(|me| self.started_under(&target.id, me));
                        if !own {
                            return Err(refusal);
                        }
                    }
                    // A run lead may steer only sessions of its own run
                    // (started under it, or working on one of its tickets).
                    if peer_caller.role == PeerCallerRole::RunLead {
                        let in_run = caller_session
                            .is_some_and(|me| self.started_under(&target.id, me))
                            || works_on_any_ticket(&target, &peer_caller.run_tickets)
                            // What the spec does not answer, it asks the
                            // change's owner.
                            || (tool == Tool::MessageSession
                                && caller_session
                                    .is_some_and(|me| self.owns_led_change(&target.id, me)));
                        if !in_run {
                            return Err(format!(
                                "a builder may only steer sessions working on its own \
                                 tickets; `{}` is not among them. Nothing was done.",
                                target.name
                            ));
                        }
                    }
                    return self
                        .execute_steer_local(config, tool, &target, args, None)
                        .await;
                }
                Err(e) if e.contains("names several sessions") || machine_arg.is_some() => {
                    return Err(e);
                }
                Err(_) => {
                    // Not on this machine: fall through to search peers.
                }
            }
        }

        // Not found locally: check local permission before touching any peer.
        permit(caller, tool)?;
        let peers = self.peer_connections().await;
        if peers.is_empty() {
            return Err(self.not_found_error(&spec, &peers, &[], &[], &[]).await);
        }
        let (conn, peer_session_id) = self.locate_on_peers(&spec, &peers, peer_caller).await?;
        let peer_args = with_session_without_machine(args, &peer_session_id);
        self.forward_peer_steer(&conn, peer_caller, tool, &peer_args)
            .await
    }

    async fn forward_peer_steer(
        &self,
        conn: &RemoteConnectionConfig,
        peer_caller: &PeerCaller,
        tool: Tool,
        peer_args: &Value,
    ) -> Result<Value, String> {
        let mut out = call_peer(
            conn.clone(),
            peer_caller.clone(),
            tool.name().to_string(),
            peer_args.clone(),
            PEER_STEER_TIMEOUT,
        )
        .await
        .map_err(|e| match e {
            PeerError::Unreachable(msg) => format!("`{}` is unreachable: {msg}", conn.name),
            PeerError::TooOld(msg) | PeerError::Rejected(msg) => msg,
        })?;
        if let Some(obj) = out.as_object_mut() {
            obj.insert("machine".into(), conn.name.clone().into());
        }
        Ok(out)
    }

    async fn execute_steer_local(
        &mut self,
        config: &AutomationsConfig,
        tool: Tool,
        target: &ProjectData,
        args: &Value,
        from_peer: Option<&PeerCaller>,
    ) -> Result<Value, String> {
        match tool {
            Tool::MessageSession => {
                let text = required(args, "text")?;
                let delivered = match from_peer {
                    Some(caller) => peer_message(caller, &text),
                    None => text,
                };
                self.action(json!({
                    "action": "agent_send_instruction",
                    "project_id": target.id,
                    "text": delivered,
                }))
                .await
                .map_err(rewrite_stopped_error)?;
                Ok(json!({
                    "sent": true,
                    "session": target.id,
                    "name": target.name,
                    "machine": self.host(),
                }))
            }
            Tool::StartAgent => {
                if self.agent_running(target) {
                    return Ok(json!({
                        "started": false,
                        "already_running": true,
                        "session": target.id,
                        "name": target.name,
                        "machine": self.host(),
                    }));
                }
                self.action(json!({
                    "action": "agent_restart",
                    "project_id": target.id,
                }))
                .await?;
                Ok(json!({
                    "started": true,
                    "session": target.id,
                    "name": target.name,
                    "machine": self.host(),
                }))
            }
            Tool::AnswerQuestion => {
                let answer = required(args, "answer")?;
                let activity = self.activity_of(target);
                let reported = target
                    .agent
                    .as_ref()
                    .and_then(|a| a.state)
                    .is_some_and(|s| s == okena_core::harness::AgentState::NeedsInput);
                if activity != Some(AgentActivity::NeedsInput) && !reported {
                    return Err(format!(
                        "`{}` is not waiting on a question. Use okena_message_session to tell \
                         it something.",
                        target.name
                    ));
                }
                let delivered = match from_peer {
                    Some(caller) => peer_message(caller, &answer),
                    None => answer,
                };
                self.action(json!({
                    "action": "agent_send_instruction",
                    "project_id": target.id,
                    "text": delivered,
                }))
                .await
                .map_err(rewrite_stopped_error)?;
                Ok(json!({
                    "answered": true,
                    "session": target.id,
                    "name": target.name,
                    "machine": self.host(),
                }))
            }
            Tool::LoopSession => {
                let goal = args
                    .get("goal")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                // `off` stops the loop, as `okena project loop --goal off` does.
                let goal = (goal != "off").then_some(goal);
                self.set_loop(config, &target.id, goal, None).await
            }
            _ => unreachable!("not a steering tool"),
        }
    }

    /// Start or hand back this machine's orchestrator session.
    pub async fn orchestrator_open(&mut self, config: &AutomationsConfig) -> Result<Value, String> {
        let oc = &config.orchestrator;
        if !oc.enabled {
            return Err(
                "the orchestrator is turned off; turn it on in Settings → Automations → \
                 Orchestrator (automations.orchestrator.enabled)"
                    .into(),
            );
        }
        if let Some(id) = self.state.orchestrator.session.clone() {
            if let Some(reply) = self.reopen_standing(&id).await? {
                return Ok(reply);
            }
            // Closed or deleted: a new conversation, without the old alarm.
            self.state.orchestrator.wakes.retain(|w| w.session != id);
        }
        let (home_id, home_path) = self.standing_project(&oc.project, "orchestrator")?;
        let mut start = json!({
            "action": "agent_start_session",
            "goal": "",
            "brief": "orchestrator",
            "name": "Orchestrator",
            "root": home_path,
            "project_ids": [home_id],
            "purpose": { "kind": "orchestrator" },
        });
        start["agent_command"] = self.agent_command(oc.agent_command.as_deref()).into();
        if let Some(model) = oc.model.as_deref().filter(|m| !m.trim().is_empty()) {
            start["model"] = model.into();
        }
        let started = self.action(start).await?;
        let id = started
            .as_ref()
            .and_then(|v| v["project_id"].as_str())
            .ok_or("the session started without an id")?
            .to_string();
        self.state.orchestrator.session = Some(id.clone());
        self.save();
        Ok(json!({ "project_id": id, "started": true }))
    }

    /// Hand back the standing session `id` (the orchestrator's, a
    /// resident's) while it is open, resuming its agent when it was stopped
    /// rather than starting another conversation. `None` when it was closed
    /// or deleted: the caller starts a new one.
    pub(super) async fn reopen_standing(&mut self, id: &str) -> Result<Option<Value>, String> {
        let open = self
            .workspace
            .lock()
            .project(id)
            .filter(|p| p.closed_at.is_none())
            .cloned();
        let Some(project) = open else {
            return Ok(None);
        };
        if project
            .layout
            .as_ref()
            .is_some_and(|l| l.agent_terminal_path().is_some() && l.agent_terminal_id().is_none())
            || self.activity_of(&project) == Some(AgentActivity::Stopped)
        {
            self.action(json!({ "action": "agent_restart", "project_id": id }))
                .await?;
        }
        Ok(Some(json!({ "project_id": id, "started": false })))
    }

    /// Start one of this machine's residents, or hand back its open session
    /// (`ActionRequest::ResidentOpen`). The orchestrator is opened as
    /// [`Self::orchestrator_open`] does.
    pub async fn resident_open(
        &mut self,
        config: &AutomationsConfig,
        id: &str,
    ) -> Result<Value, String> {
        if id == okena_core::residents::ORCHESTRATOR_ID {
            return self.orchestrator_open(config).await;
        }
        let resident = config.resident(id).cloned().ok_or_else(|| {
            format!("there is no resident `{id}` on this machine (automations.residents)")
        })?;
        // Its session says whose it is, as clients read it: one made a
        // resident or turned back (`ResidentAdopt`) needs no other record.
        let open = self
            .workspace
            .lock()
            .projects()
            .iter()
            .find(|p| {
                !p.is_closed() && p.agent_purpose.as_ref().and_then(|a| a.resident_id()) == Some(id)
            })
            .map(|p| p.id.clone());
        if let Some(session) = open
            && let Some(reply) = self.reopen_standing(&session).await?
        {
            return Ok(reply);
        }
        let (home_id, home_path) = self.standing_project(&resident.project, &resident.name)?;
        let mut start = json!({
            "action": "agent_start_session",
            "goal": resident.first_message(),
            "name": resident.name.trim(),
            "root": home_path,
            "project_ids": [home_id],
            "purpose": { "kind": "resident", "id": resident.id },
        });
        start["agent_command"] = self.agent_command(resident.agent_command.as_deref()).into();
        if let Some(model) = resident.model.as_deref().filter(|m| !m.trim().is_empty()) {
            start["model"] = model.into();
        }
        let started = self.action(start).await?;
        let session = started
            .as_ref()
            .and_then(|v| v["project_id"].as_str())
            .ok_or("the session started without an id")?
            .to_string();
        Ok(json!({ "project_id": session, "started": true }))
    }

    /// Where a standing agent of this machine (the orchestrator, the fleet
    /// curator) runs: the project `configured` names, else the first git
    /// checkout that is not a worktree, else the first such project.
    pub(super) fn standing_project(
        &self,
        configured: &str,
        who: &str,
    ) -> Result<(String, String), String> {
        if !configured.trim().is_empty() {
            return self
                .resolve_project(configured)
                .ok_or_else(|| format!("no project `{configured}` on this machine"));
        }
        let ws = self.workspace.lock();
        let candidates: Vec<_> = ws
            .projects()
            .iter()
            .filter(|p| !p.is_any_agent_session() && p.worktree_info.is_none())
            .collect();
        // A git checkout first: the home folder (a box's "Default" project) makes
        // Claude ask to trust it on every start, and nobody is there to answer.
        let home = std::env::var("HOME").ok();
        candidates
            .iter()
            .find(|p| {
                home.as_deref() != Some(p.path.trim_end_matches('/'))
                    && std::path::Path::new(&p.path).join(".git").exists()
            })
            .or_else(|| candidates.first())
            .map(|p| (p.id.clone(), p.path.clone()))
            .ok_or_else(|| format!("there is no project on this machine for the {who} to run in"))
    }

    pub fn orchestrator_status(&self, config: &AutomationsConfig) -> Value {
        let oc = &config.orchestrator;
        let session = self.state.orchestrator.session.as_ref().and_then(|id| {
            let project = self.workspace.lock().project(id).cloned()?;
            Some(json!({
                "id": project.id,
                "name": project.name,
                "path": project.path,
                "closed": project.closed_at.is_some(),
                "activity": self.activity_of(&project),
            }))
        });
        let wakes: Vec<Value> = self
            .state
            .orchestrator
            .wakes
            .iter()
            .map(|w| json!({ "session": w.session, "at": rfc3339(w.at), "reason": w.reason }))
            .collect();
        json!({
            "enabled": oc.enabled,
            "mode": oc.mode,
            "mode_rule": oc.mode.rule(),
            "remote_access": oc.remote_access,
            "remote_access_rule": oc.remote_access.rule(),
            "model": oc.model,
            "machine": self.host(),
            "session": session,
            "wakes": wakes,
        })
    }

    /// Send each due wake to its session, once its agent is idle.
    pub async fn deliver_wakes(&mut self) {
        if self.state.orchestrator.wakes.is_empty() {
            return;
        }
        let sessions: Vec<String> = self
            .state
            .orchestrator
            .wakes
            .iter()
            .map(|w| w.session.clone())
            .collect();
        let idle: HashMap<String, bool> = self
            .live(&sessions)
            .into_iter()
            .map(|l| (l.session, l.idle))
            .collect();
        let now = now_secs();
        let due = self
            .state
            .orchestrator
            .take_due(now, |s| idle.get(s).copied());
        // Saved before sending: a delivery that fails is not retried every
        // minute.
        self.save();
        for wake in due {
            let vars = okena_knowledge::prompts::Vars::from([
                ("reason", wake.reason.clone()),
                ("minutes", ((now - wake.set_at) / 60).max(1).to_string()),
            ]);
            let text = self.render_text("{>orchestrator-wake}", &vars);
            if let Err(e) = self
                .action(json!({
                    "action": "agent_send_instruction",
                    "project_id": wake.session,
                    "text": text,
                }))
                .await
            {
                log::warn!(
                    "[orchestrator] could not deliver a wake to {}: {e}",
                    wake.session
                );
            }
        }
    }

    /// Whether `session` was started by `starter`, or by a session it started.
    fn started_under(&self, session: &str, starter: &str) -> bool {
        let ws = self.workspace.lock();
        started_under(session, starter, |id| {
            ws.project(id).and_then(|p| p.started_by.clone())
        })
    }

    fn is_orchestrator(&self, session: &str) -> bool {
        self.state.orchestrator.session.as_deref() == Some(session)
    }

    /// If `session` is the lead an active project run opened, every ticket key
    /// and provider id of that run (deduplicated).
    fn run_lead_tickets(&self, session: &str) -> Option<Vec<String>> {
        let mut out = Vec::new();
        let mut matched = false;
        for run in &self.state.runs {
            if run.status.is_active() && run.lead_opened && run.lead.as_deref() == Some(session) {
                matched = true;
                for ticket in &run.tickets {
                    if !ticket.key.is_empty() && !out.contains(&ticket.key) {
                        out.push(ticket.key.clone());
                    }
                    if !ticket.issue_id.is_empty() && !out.contains(&ticket.issue_id) {
                        out.push(ticket.issue_id.clone());
                    }
                }
            }
        }
        matched.then_some(out)
    }

    /// Whether `project`'s agent process is currently running.
    pub(super) fn agent_running(&self, project: &ProjectData) -> bool {
        let has_terminal = project.layout.as_ref().is_some_and(|l| {
            if l.agent_terminal_path().is_some() {
                l.agent_terminal_id().is_some()
            } else {
                !l.collect_terminal_ids().is_empty()
            }
        });
        has_terminal && self.activity_of(project) != Some(AgentActivity::Stopped)
    }

    /// Whether `name` refers to this machine itself.
    fn is_local_machine(&self, name: &str) -> bool {
        let name = name.trim();
        let host = self.host();
        name.eq_ignore_ascii_case("local")
            || name.eq_ignore_ascii_case(&host)
            // The short names other machines know this one by: claims use
            // `my-macbook`, a hub calling back the name it linked with.
            || name.eq_ignore_ascii_case(host.split('.').next().unwrap_or(&host))
            || name.eq_ignore_ascii_case(&okena_remote_server::relay::spoke::machine_name())
    }

    /// Connected peer machine configs (never this machine's own local daemon).
    ///
    /// In a live daemon (`state_path` set), reads `settings.json` off the loop
    /// because `remote_connections` are written through
    /// `update_remote_connections`; in unit tests without a profile on disk,
    /// reads the in-memory settings directly.
    async fn peer_connections(&self) -> Vec<RemoteConnectionConfig> {
        let conns = if self.state_path.is_some() {
            tokio::task::spawn_blocking(|| {
                okena_workspace::settings::load_settings().remote_connections
            })
            .await
            .unwrap_or_default()
        } else {
            self.settings.lock().remote_connections.clone()
        };
        conns
            .into_iter()
            .filter(|c| c.id != okena_transport::client::LOCAL_DAEMON_CONNECTION_ID)
            .collect()
    }

    /// If `machine` or a desktop `remote:<conn_id>:<id>` spec explicitly names
    /// a connected peer machine, return that peer's config and the session spec
    /// to send it. Errors if `machine` names an unknown machine.
    async fn explicit_peer(
        &self,
        machine: Option<&str>,
        spec: &str,
    ) -> Result<Option<(RemoteConnectionConfig, String)>, String> {
        let peers = self.peer_connections().await;
        if let Some(m) = machine {
            if self.is_local_machine(m) {
                return Ok(None);
            }
            if let Some(conn) = find_peer(&peers, m) {
                return Ok(Some((conn.clone(), strip_remote_prefix(spec, &conn.id))));
            }
            return Err(unknown_machine_error(&self.host(), m, &peers));
        }
        if let Some(rest) = spec.strip_prefix("remote:")
            && let Some((conn_id, session_id)) = rest.split_once(':')
            && let Some(conn) = peers.iter().find(|c| c.id == conn_id)
        {
            return Ok(Some((conn.clone(), session_id.to_string())));
        }
        Ok(None)
    }

    /// The session whose layout holds `terminal_id`.
    pub(super) fn session_of_terminal(&self, terminal_id: &str) -> Option<String> {
        let terminal_id = terminal_id.trim();
        if terminal_id.is_empty() {
            return None;
        }
        let ws = self.workspace.lock();
        ws.projects()
            .iter()
            .find(|p| {
                p.layout
                    .as_ref()
                    .is_some_and(|l| l.find_terminal_path(terminal_id).is_some())
                    || p.terminal_names.contains_key(terminal_id)
            })
            .map(|p| p.id.clone())
    }

    pub(super) fn activity_of(&self, project: &ProjectData) -> Option<AgentActivity> {
        let terminal = project.layout.as_ref()?.agent_terminal_id()?;
        self.activity.activities().get(&terminal).copied()
    }

    /// The session `args.session` names, never the caller itself: a session
    /// that messages, answers or stops itself is a mistake.
    fn target(&self, args: &Value, caller: Option<&str>) -> Result<ProjectData, String> {
        let spec = required(args, "session")?;
        let target = self.find_session(&spec)?;
        if caller == Some(target.id.as_str()) {
            return Err("that is your own session".into());
        }
        if target.closed_at.is_some() {
            return Err(format!("`{}` is closed", target.name));
        }
        Ok(target)
    }

    /// An agent session by id, name, task key or branch.
    fn find_session(&self, spec: &str) -> Result<ProjectData, String> {
        let spec = spec.trim();
        let sessions: Vec<ProjectData> = self
            .workspace
            .lock()
            .projects()
            .iter()
            .filter(|p| p.is_any_agent_session())
            .cloned()
            .collect();
        if let Some(p) = sessions.iter().find(|p| p.id == spec) {
            return Ok(p.clone());
        }
        // A desktop's id for it (`remote:<connection>:<id>`, as the fleet
        // snapshot names sessions): the id is its last part.
        if let Some(id) = spec
            .strip_prefix("remote:")
            .and_then(|r| r.rsplit(':').next())
            && let Some(p) = sessions.iter().find(|p| p.id == id)
        {
            return Ok(p.clone());
        }
        let matches = |pred: &dyn Fn(&ProjectData) -> bool| -> Vec<&ProjectData> {
            // Open sessions first: a closed one of the same name is history.
            let open: Vec<_> = sessions
                .iter()
                .filter(|p| pred(p) && p.closed_at.is_none())
                .collect();
            if open.is_empty() {
                sessions.iter().filter(|p| pred(p)).collect()
            } else {
                open
            }
        };
        let candidates = [
            matches(&|p| p.name.eq_ignore_ascii_case(spec)),
            matches(&|p| {
                p.linked_tasks()
                    .any(|t| t.display_key.eq_ignore_ascii_case(spec))
            }),
            matches(&|p| {
                p.agent.as_ref().is_some_and(|a| {
                    a.pushed_branches.iter().any(|b| b.branch == spec)
                        || a.tracked_prs
                            .iter()
                            .any(|pr| pr.branch.as_deref() == Some(spec))
                })
            }),
        ];
        for found in candidates {
            match found.as_slice() {
                [] => continue,
                [one] => return Ok((*one).clone()),
                many => {
                    let ids: Vec<String> = many
                        .iter()
                        .map(|p| format!("{} ({})", p.name, p.id))
                        .collect();
                    return Err(format!(
                        "`{spec}` names several sessions: {}. Pass the id.",
                        ids.join(", ")
                    ));
                }
            }
        }
        Err(format!(
            "no session `{spec}`; okena_list_sessions lists them with their ids"
        ))
    }

    async fn list_sessions(
        &self,
        args: &Value,
        caller: Option<&str>,
        peer_caller: &PeerCaller,
    ) -> Result<Value, String> {
        let machine_arg = args
            .get("machine")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|m| !m.is_empty());
        let Some(wanted) = machine_arg else {
            return self.list_sessions_local(args, caller, None).await;
        };
        if self.is_local_machine(wanted) {
            let mut out = self.list_sessions_local(args, caller, None).await?;
            out["machines"] = json!([{ "name": self.host(), "reachable": true }]);
            return Ok(out);
        }
        let peers = self.peer_connections().await;
        let peer_args = without_machine(args);
        if wanted.eq_ignore_ascii_case("all") {
            let local = self.list_sessions_local(args, caller, None).await?;
            let mut sessions = local["sessions"].as_array().cloned().unwrap_or_default();
            let mut machines = vec![json!({ "name": self.host(), "reachable": true })];
            let results = fan_out_peers(
                &peers,
                peer_caller,
                "list_sessions",
                &peer_args,
                PEER_READ_TIMEOUT,
            )
            .await;
            for (conn, res) in peers.iter().zip(results) {
                match res {
                    Ok(val) => {
                        machines.push(json!({ "name": conn.name, "reachable": true }));
                        if let Some(items) = val["sessions"].as_array() {
                            for item in items {
                                let mut item = item.clone();
                                if let Some(obj) = item.as_object_mut() {
                                    obj.insert("machine".into(), conn.name.clone().into());
                                }
                                sessions.push(item);
                            }
                        }
                    }
                    Err(PeerError::Unreachable(e)) => {
                        machines.push(json!({
                            "name": conn.name,
                            "reachable": false,
                            "error": e,
                        }));
                    }
                    Err(PeerError::TooOld(e) | PeerError::Rejected(e)) => {
                        machines.push(json!({
                            "name": conn.name,
                            "reachable": true,
                            "error": e,
                        }));
                    }
                }
            }
            return Ok(json!({
                "machine": self.host(),
                "sessions": sessions,
                "machines": machines,
            }));
        }
        let Some(conn) = find_peer(&peers, wanted) else {
            return Err(unknown_machine_error(&self.host(), wanted, &peers));
        };
        match call_peer(
            conn.clone(),
            peer_caller.clone(),
            "list_sessions".into(),
            peer_args,
            PEER_READ_TIMEOUT,
        )
        .await
        {
            Ok(val) => {
                let mut sessions = Vec::new();
                if let Some(items) = val["sessions"].as_array() {
                    for item in items {
                        let mut item = item.clone();
                        if let Some(obj) = item.as_object_mut() {
                            obj.insert("machine".into(), conn.name.clone().into());
                        }
                        sessions.push(item);
                    }
                }
                Ok(json!({
                    "machine": conn.name,
                    "sessions": sessions,
                    "machines": [{ "name": conn.name, "reachable": true }],
                }))
            }
            Err(PeerError::Unreachable(e)) => Ok(json!({
                "machine": conn.name,
                "sessions": [],
                "machines": [{ "name": conn.name, "reachable": false, "error": e }],
            })),
            Err(PeerError::TooOld(e) | PeerError::Rejected(e)) => Ok(json!({
                "machine": conn.name,
                "sessions": [],
                "machines": [{ "name": conn.name, "reachable": true, "error": e }],
            })),
        }
    }

    async fn list_sessions_local(
        &self,
        args: &Value,
        caller: Option<&str>,
        peer_ticket_filter: Option<&[String]>,
    ) -> Result<Value, String> {
        let flag = |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
        let (closed, mine, finished_only) =
            (flag("include_closed"), flag("mine"), flag("finished"));
        if mine && caller.is_none() && peer_ticket_filter.is_none() {
            return Err("`mine` needs a session to be yours; this call has none".into());
        }
        let sessions: Vec<ProjectData> = self
            .workspace
            .lock()
            .projects()
            .iter()
            .filter(|p| p.is_any_agent_session() && (closed || p.closed_at.is_none()))
            .cloned()
            .collect();
        let sessions: Vec<ProjectData> = sessions
            .into_iter()
            .filter(|p| {
                if !mine {
                    return true;
                }
                if let Some(tickets) = peer_ticket_filter {
                    return works_on_any_ticket(p, tickets);
                }
                caller.is_some_and(|me| self.started_under(&p.id, me))
            })
            .filter(|p| !finished_only || self.finished(p).is_some())
            .collect();
        let branches = branches(&sessions).await;
        let list: Vec<Value> = sessions
            .iter()
            .map(|p| self.describe(p, branches.get(&p.id).cloned().flatten()))
            .collect();
        Ok(json!({ "machine": self.host(), "sessions": list }))
    }

    async fn read_session(&self, args: &Value, peer_caller: &PeerCaller) -> Result<Value, String> {
        let spec = required(args, "session")?;
        let machine_arg = args
            .get("machine")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|m| !m.is_empty());

        if let Some((conn, peer_spec)) = self.explicit_peer(machine_arg, &spec).await? {
            let peer_args = with_session_without_machine(args, &peer_spec);
            let mut out = call_peer(
                conn.clone(),
                peer_caller.clone(),
                "read_session".into(),
                peer_args,
                PEER_READ_TIMEOUT,
            )
            .await
            .map_err(|e| match e {
                PeerError::Unreachable(msg) => format!("`{}` is unreachable: {msg}", conn.name),
                PeerError::TooOld(msg) | PeerError::Rejected(msg) => msg,
            })?;
            if let Some(obj) = out.as_object_mut() {
                obj.insert("machine".into(), conn.name.into());
            }
            return Ok(out);
        }

        if machine_arg.is_none_or(|m| self.is_local_machine(m)) {
            match self.find_session(&spec) {
                Ok(session) => return self.read_session_project(session, args).await,
                Err(e) if e.contains("names several sessions") || machine_arg.is_some() => {
                    return Err(e);
                }
                Err(_) => {}
            }
        }

        let peers = self.peer_connections().await;
        if peers.is_empty() {
            return Err(self.not_found_error(&spec, &peers, &[], &[], &[]).await);
        }
        let peer_args = without_machine(args);
        let results = fan_out_peers(
            &peers,
            peer_caller,
            "read_session",
            &peer_args,
            PEER_READ_TIMEOUT,
        )
        .await;
        let mut found: Vec<(String, Value)> = Vec::new();
        let mut unreachable: Vec<(String, String)> = Vec::new();
        let mut too_old: Vec<(String, String)> = Vec::new();
        let mut refused: Vec<(String, String)> = Vec::new();
        for (conn, res) in peers.iter().zip(results) {
            match res {
                Ok(mut val) => {
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("machine".into(), conn.name.clone().into());
                    }
                    found.push((conn.name.clone(), val));
                }
                Err(e) if e.is_not_found() => {}
                Err(PeerError::Unreachable(msg)) => unreachable.push((conn.name.clone(), msg)),
                Err(PeerError::TooOld(msg)) => too_old.push((conn.name.clone(), msg)),
                Err(PeerError::Rejected(msg)) => refused.push((conn.name.clone(), msg)),
            }
        }
        match found.len() {
            1 => Ok(found.remove(0).1),
            n if n > 1 => Err(ambiguous_across_machines(&spec, &found)),
            _ => Err(self
                .not_found_error(&spec, &peers, &unreachable, &too_old, &refused)
                .await),
        }
    }

    async fn read_session_local(&self, args: &Value) -> Result<Value, String> {
        let spec = required(args, "session")?;
        let session = self.find_session(&spec)?;
        self.read_session_project(session, args).await
    }

    async fn read_session_project(
        &self,
        session: ProjectData,
        args: &Value,
    ) -> Result<Value, String> {
        let branch = branches(std::slice::from_ref(&session))
            .await
            .remove(&session.id)
            .flatten();
        let mut out = self.describe(&session, branch);
        let lines = args
            .get("lines")
            .and_then(Value::as_u64)
            .map(|n| (n as usize).clamp(1, SCREEN_LINES_MAX))
            .unwrap_or(SCREEN_LINES);
        if let Some(terminal) = session.layout.as_ref().and_then(|l| l.agent_terminal_id()) {
            let screen = self
                .action(json!({ "action": "read_content", "terminal_id": terminal }))
                .await
                .ok()
                .flatten()
                .and_then(|v| v["content"].as_str().map(str::to_string))
                .unwrap_or_default();
            out["screen"] = trim_screen(&screen, lines).into();
        }
        let ws = self.workspace.lock();
        let worktrees: Vec<Value> = session
            .worktree_ids
            .iter()
            .filter_map(|id| ws.project(id))
            .map(|w| json!({ "id": w.id, "name": w.name, "path": w.path }))
            .collect();
        drop(ws);
        out["path"] = session.path.clone().into();
        out["worktrees"] = worktrees.into();
        if let Some(agent) = &session.agent {
            out["suggestions"] = json!(agent.suggestions);
        }
        if let Some(w) = self.state.orchestrator.wake_of(&session.id) {
            out["wake"] = json!({ "at": rfc3339(w.at), "reason": w.reason });
        }
        Ok(out)
    }

    /// Find which single peer owns `spec` using a read-only `read_session`
    /// probe across all connected peers in parallel, so a mutating steering
    /// call never goes to more than one machine.
    async fn locate_on_peers(
        &self,
        spec: &str,
        peers: &[RemoteConnectionConfig],
        peer_caller: &PeerCaller,
    ) -> Result<(RemoteConnectionConfig, String), String> {
        let probe_args = json!({ "session": spec, "lines": 1 });
        let results = fan_out_peers(
            peers,
            peer_caller,
            "read_session",
            &probe_args,
            PEER_READ_TIMEOUT,
        )
        .await;
        let mut found: Vec<(RemoteConnectionConfig, Value)> = Vec::new();
        let mut unreachable: Vec<(String, String)> = Vec::new();
        let mut too_old: Vec<(String, String)> = Vec::new();
        let mut refused: Vec<(String, String)> = Vec::new();
        for (conn, res) in peers.iter().zip(results) {
            match res {
                Ok(val) => found.push((conn.clone(), val)),
                Err(e) if e.is_not_found() => {}
                Err(PeerError::Unreachable(msg)) => unreachable.push((conn.name.clone(), msg)),
                Err(PeerError::TooOld(msg)) => too_old.push((conn.name.clone(), msg)),
                Err(PeerError::Rejected(msg)) => refused.push((conn.name.clone(), msg)),
            }
        }
        match found.len() {
            1 => {
                let (conn, val) = found.remove(0);
                let id = val["id"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| spec.to_string());
                Ok((conn, id))
            }
            n if n > 1 => {
                let pairs: Vec<(String, Value)> = found
                    .into_iter()
                    .map(|(conn, val)| (conn.name, val))
                    .collect();
                Err(ambiguous_across_machines(spec, &pairs))
            }
            _ => Err(self
                .not_found_error(spec, peers, &unreachable, &too_old, &refused)
                .await),
        }
    }

    async fn not_found_error(
        &self,
        spec: &str,
        peers: &[RemoteConnectionConfig],
        unreachable: &[(String, String)],
        too_old: &[(String, String)],
        refused: &[(String, String)],
    ) -> String {
        let claimed_by = if self.state_path.is_some() && looks_like_ticket_key(spec) {
            check_claim_holder(&self.tickets(), spec).await
        } else {
            None
        };
        format_not_found_error(
            spec,
            &self.host(),
            peers,
            unreachable,
            too_old,
            refused,
            claimed_by.as_deref(),
        )
    }

    /// Whether `p` has nothing left to do (`session_cleanup::finished`).
    fn finished(&self, p: &ProjectData) -> Option<session_cleanup::Finished> {
        let agent = p.agent.as_ref();
        session_cleanup::finished(
            agent.and_then(|a| a.state),
            self.activity_of(p),
            agent
                .map(|a| {
                    a.tracked_prs
                        .iter()
                        .map(|pr| pr.state.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
        )
    }

    /// `okena_close_sessions`: close the sessions named, or the caller's
    /// finished ones, each on its own: one refused or failing does not stop
    /// the rest, and one already closed is not an error.
    async fn close_sessions(
        &self,
        caller: Caller,
        me: Option<&str>,
        args: &Value,
    ) -> Result<Value, String> {
        let remove = args
            .get("remove_worktrees")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let named: Vec<String> = args
            .get("sessions")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let which = args.get("which").and_then(Value::as_str).map(str::trim);
        // Anyone may close what it started; the orchestrator in `act` also
        // what it did not.
        let may_close_any = matches!(caller, Caller::Orchestrator(mode) if mode >= Mode::Act);

        let mut results: Vec<Value> = Vec::new();
        let mut targets: Vec<ProjectData> = Vec::new();
        match (named.is_empty(), which) {
            (false, None) => {
                for spec in &named {
                    match self.find_session(spec) {
                        Ok(t) => targets.push(t),
                        Err(e) => {
                            results.push(json!({ "session": spec, "result": "failed", "error": e }))
                        }
                    }
                }
            }
            (true, Some("finished")) => {
                let me = me.ok_or("`which` needs a session of your own; this call has none")?;
                let open: Vec<ProjectData> = self
                    .workspace
                    .lock()
                    .projects()
                    .iter()
                    .filter(|p| p.is_any_agent_session() && p.closed_at.is_none())
                    .cloned()
                    .collect();
                targets = open
                    .into_iter()
                    .filter(|p| self.started_under(&p.id, me) && self.finished(p).is_some())
                    .collect();
            }
            (true, Some(other)) => {
                return Err(format!("`which` is `finished`; `{other}` is not known"));
            }
            _ => {
                return Err(
                    "pass `sessions` (ids or names) or `which: \"finished\"`, not both".into(),
                );
            }
        }

        let mut allowed: Vec<ProjectData> = Vec::new();
        for t in targets {
            let refusal = if me == Some(t.id.as_str()) {
                Some("that is your own session".to_string())
            } else if may_close_any || me.is_some_and(|me| self.started_under(&t.id, me)) {
                None
            } else {
                Some(
                    "not a session you started (or one they started); only those, or the \
                     orchestrator in `act`, may close it"
                        .to_string(),
                )
            };
            match refusal {
                Some(error) => results.push(json!({
                    "session": t.id, "name": t.name, "result": "refused", "error": error,
                })),
                None => allowed.push(t),
            }
        }
        let closing: Vec<&str> = allowed.iter().map(|t| t.id.as_str()).collect();
        for t in &allowed {
            results.push(self.close_one(t, &closing, remove).await);
        }
        let count = |r: &str| results.iter().filter(|v| v["result"] == r).count();
        Ok(json!({
            "closed": count("closed"),
            "already_closed": count("already_closed"),
            "refused": count("refused"),
            "failed": count("failed"),
            "sessions": results,
        }))
    }

    /// Close the sessions the person chose (`AgentCloseSessions`): no
    /// ownership check, a person may close any session.
    pub async fn close_chosen(
        &self,
        project_ids: &[String],
        remove_worktrees: bool,
    ) -> Result<Value, String> {
        let targets: Vec<ProjectData> = {
            let ws = self.workspace.lock();
            project_ids
                .iter()
                .filter_map(|id| ws.project(id).cloned())
                .collect()
        };
        let closing: Vec<&str> = targets.iter().map(|t| t.id.as_str()).collect();
        let mut results = Vec::new();
        for t in &targets {
            results.push(self.close_one(t, &closing, remove_worktrees).await);
        }
        Ok(json!({ "sessions": results }))
    }

    /// Close one session and, with `remove_worktrees`, the checkouts only it
    /// (and others in `closing`) worked in, each only when removing it loses
    /// nothing (`session_cleanup::safe_to_remove`). Never an `Err`: the
    /// outcome is in `result`.
    async fn close_one(&self, t: &ProjectData, closing: &[&str], remove_worktrees: bool) -> Value {
        let mut out = json!({ "session": t.id, "name": t.name });
        if t.closed_at.is_some() {
            out["result"] = "already_closed".into();
        } else if let Err(e) = self
            .action(json!({ "action": "agent_close", "project_id": t.id }))
            .await
        {
            out["result"] = "failed".into();
            out["error"] = e.into();
            return out;
        } else {
            out["result"] = "closed".into();
        }
        if !remove_worktrees {
            return out;
        }
        let checkouts: Vec<(String, String, String)> = {
            let ws = self.workspace.lock();
            session_cleanup::removable_checkouts(ws.projects(), t, closing)
                .into_iter()
                .map(|w| {
                    let root = w
                        .worktree_info
                        .as_ref()
                        .map(|i| i.worktree_path.clone())
                        .filter(|p| !p.is_empty())
                        .unwrap_or_else(|| w.path.clone());
                    (w.id.clone(), w.name.clone(), root)
                })
                .collect()
        };
        let merged: Vec<String> = t
            .agent
            .as_ref()
            .map(|a| {
                a.tracked_prs
                    .iter()
                    .filter(|pr| pr.state == okena_core::api::PrState::Merged)
                    .filter_map(|pr| pr.branch.clone())
                    .collect()
            })
            .unwrap_or_default();
        let (mut removed, mut kept) = (Vec::new(), Vec::new());
        for (id, name, root) in checkouts {
            let check = {
                let (root, merged) = (root.clone(), merged.clone());
                tokio::task::spawn_blocking(move || {
                    let path = std::path::Path::new(&root);
                    if !path.exists() {
                        return Ok(());
                    }
                    let branch = okena_git::get_current_branch(path);
                    let pr_merged = branch.is_some_and(|b| merged.contains(&b));
                    session_cleanup::safe_to_remove(
                        okena_git::has_uncommitted_changes(path),
                        okena_git::count_unpushed_commits(path),
                        pr_merged,
                    )
                })
                .await
                .unwrap_or_else(|e| Err(format!("could not check it: {e}")))
            };
            if let Err(reason) = check {
                kept.push(json!({ "worktree": name, "path": root, "reason": reason }));
                continue;
            }
            match self
                .action(json!({
                    "action": "remove_worktree_project",
                    "project_id": id,
                    "force": false,
                }))
                .await
            {
                Ok(_) => removed.push(json!({ "worktree": name, "path": root })),
                Err(e) => kept.push(json!({ "worktree": name, "path": root, "reason": e })),
            }
        }
        out["worktrees_removed"] = removed.into();
        out["worktrees_kept"] = kept.into();
        out
    }

    /// One session, as `okena_list_sessions` shows it.
    fn describe(&self, p: &ProjectData, branch: Option<String>) -> Value {
        let agent = p.agent.as_ref();
        let mut prs: Vec<Value> = agent
            .map(|a| {
                a.tracked_prs
                    .iter()
                    .map(|pr| {
                        json!({
                            "number": pr.number,
                            "url": pr.url,
                            "state": pr.state,
                            "branch": pr.branch,
                            "project": pr.project,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let looped = agent.and_then(|a| a.looped.as_ref());
        if let Some(url) = looped.and_then(|l| l.pr_url.as_deref())
            && !prs.iter().any(|pr| pr["url"] == url)
        {
            prs.push(json!({ "url": url }));
        }
        json!({
            "id": p.id,
            "name": p.name,
            "project": self.project_of(p),
            "machine": self.host(),
            "branch": branch,
            "task": p.task_ref.as_ref().map(|t| json!({ "key": t.display_key, "title": t.title, "url": t.url })),
            "activity": self.activity_of(p),
            "state": agent.and_then(|a| a.state),
            "status": agent.and_then(|a| a.status.clone()),
            "question": agent.and_then(|a| a.question.clone()),
            "prs": prs,
            "loop": looped.map(|l| json!({
                "goal": l.goal,
                "phase": l.phase,
                "waiting_on": l.waiting_on,
                "nudges": l.nudges,
                "max_nudges": l.max_nudges,
                "detail": l.detail,
                "question": l.question,
            })),
            "closed": p.closed_at.is_some(),
            // Nothing left to do: a parent may close it (okena_close_sessions).
            "finished": self.finished(p).filter(|_| p.closed_at.is_none()).map(|f| f.reason()),
            "started_by": p.started_by,
            "orchestrator": self.is_orchestrator(&p.id),
            // The OpenSpec change it works on, as okena or the agent said.
            "spec": agent.and_then(|a| a.spec.clone()),
            // The one session that answers for that change and edits it.
            "spec_owner": self.is_spec_owner(&p.id),
        })
    }

    /// The repository a session works in, by name: the repos its worktrees
    /// were cut from, else the project it was pointed at, else the project
    /// whose checkout holds it.
    fn project_of(&self, p: &ProjectData) -> Option<String> {
        let ws = self.workspace.lock();
        let names = |ids: &[String]| -> Vec<String> {
            ids.iter()
                .filter_map(|id| ws.project(id))
                .map(|p| p.name.clone())
                .collect()
        };
        for ids in [&p.repo_ids, &p.context_projects] {
            let found = names(ids);
            if !found.is_empty() {
                return Some(found.join(", "));
            }
        }
        ws.projects()
            .iter()
            .filter(|r| !r.is_any_agent_session() && r.worktree_info.is_none())
            .filter(|r| std::path::Path::new(&p.path).starts_with(&r.path))
            .max_by_key(|r| r.path.len())
            .map(|r| r.name.clone())
    }

    /// Start a session in a project, on a worktree of its own when a branch
    /// is given.
    ///
    /// The new session is listed under `caller`, the session that asked for
    /// it, as a sub-agent is under the agent that started it.
    async fn start_session(&self, args: &Value, caller: Option<&str>) -> Result<Value, String> {
        let project = required(args, "project")?;
        let goal = required(args, "goal")?;
        let (mut project_id, mut root) = self.resolve_project(&project).ok_or_else(|| {
            format!("no project `{project}`; okena_list_projects lists the `repo` ones")
        })?;
        let branch = args
            .get("branch")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(str::to_string);
        let mut worktree = None;
        if let Some(branch) = &branch {
            let exists = {
                let (path, branch) = (root.clone(), branch.clone());
                tokio::task::spawn_blocking(move || branch_exists(&path, &branch))
                    .await
                    .unwrap_or(false)
            };
            let created = self
                .action(json!({
                    "action": "create_worktree",
                    "project_id": project_id,
                    "branch": branch,
                    "create_branch": !exists,
                    "wait": true,
                }))
                .await?
                .unwrap_or_default();
            project_id = created["project_id"]
                .as_str()
                .ok_or("the worktree was made without an id")?
                .to_string();
            root = created["path"].as_str().unwrap_or(&root).to_string();
            worktree = Some(json!({ "project_id": project_id, "path": root, "branch": branch }));
        }
        let mut start = json!({
            "action": "agent_start_session",
            "goal": goal,
            "root": root,
            "project_ids": [project_id],
        });
        start["agent_command"] = self
            .agent_command(args.get("agent_command").and_then(Value::as_str))
            .into();
        for key in ["name", "model"] {
            if let Some(v) = args
                .get(key)
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
            {
                start[key] = v.into();
            }
        }
        let started = self.action(start).await?.unwrap_or_default();
        if let (Some(caller), Some(id)) = (caller, started["project_id"].as_str()) {
            // Only the list's nesting rides on it: a failure here leaves a
            // started session standing on its own, not a failed start.
            if let Err(e) = self
                .action(json!({
                    "action": "agent_set_started_by",
                    "project_id": id,
                    "started_by": caller,
                }))
                .await
            {
                log::warn!("orchestrator: could not nest {id} under {caller}: {e}");
            }
        }
        Ok(json!({ "started": started, "worktree": worktree }))
    }
}

fn required(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("`{key}` is required"))
}

fn rfc3339(secs: i64) -> String {
    jiff::Timestamp::from_second(secs)
        .map(|t| t.to_string())
        .unwrap_or_default()
}

/// The last `lines` lines of a screen, without the blank rows below the
/// prompt, which are most of an idle agent's screen.
fn trim_screen(screen: &str, lines: usize) -> String {
    let rows: Vec<&str> = screen.lines().map(str::trim_end).collect();
    let end = rows
        .iter()
        .rposition(|r| !r.is_empty())
        .map_or(0, |i| i + 1);
    let start = end.saturating_sub(lines);
    rows[start..end].join("\n")
}

/// Each session's checked-out branch, read with `git` off the loop.
async fn branches(sessions: &[ProjectData]) -> HashMap<String, Option<String>> {
    let paths: Vec<(String, String)> = sessions
        .iter()
        .map(|p| (p.id.clone(), p.path.clone()))
        .collect();
    tokio::task::spawn_blocking(move || {
        paths
            .into_iter()
            .map(|(id, path)| (id, current_branch(&path)))
            .collect()
    })
    .await
    .unwrap_or_default()
}

fn current_branch(path: &str) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["-C", path, "rev-parse", "--abbrev-ref", "HEAD"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let branch = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !branch.is_empty() && branch != "HEAD").then_some(branch)
}

fn branch_exists(path: &str, branch: &str) -> bool {
    std::process::Command::new("git")
        .args(["-C", path, "rev-parse", "--verify", "--quiet"])
        .arg(format!("refs/heads/{branch}"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether `project` works on any ticket in `tickets` (matching display key
/// case-insensitively or provider external id).
fn works_on_any_ticket(project: &ProjectData, tickets: &[String]) -> bool {
    project.linked_tasks().any(|task| {
        tickets.iter().any(|wanted| {
            task.display_key.eq_ignore_ascii_case(wanted) || task.id.external_id == *wanted
        })
    })
}

/// Attribute a message or answer delivered from an agent on another machine so
/// both the receiving agent and a person looking at its pane see who sent it.
fn peer_message(caller: &PeerCaller, text: &str) -> String {
    let who = caller.name.trim();
    let machine = caller.machine.trim();
    match (who.is_empty(), machine.is_empty()) {
        (false, false) => format!("[from {who} on {machine}] {text}"),
        (false, true) => format!("[from {who}] {text}"),
        (true, false) => format!("[from another machine ({machine})] {text}"),
        (true, true) => format!("[from another machine] {text}"),
    }
}

/// Rewrite the stopped-agent error from `agent_send_instruction` so an agent
/// calling over MCP knows which tool starts the stopped agent again.
fn rewrite_stopped_error(err: String) -> String {
    if err.contains("the agent is stopped") && !err.contains("okena_start_agent") {
        if err.contains("start it first") {
            err.replace("start it first", "start it first with okena_start_agent")
        } else {
            format!("{err} — start it first with okena_start_agent")
        }
    } else {
        err
    }
}

fn find_peer<'a>(
    peers: &'a [RemoteConnectionConfig],
    name: &str,
) -> Option<&'a RemoteConnectionConfig> {
    let name = name.trim();
    peers
        .iter()
        .find(|c| c.id == name || c.name.eq_ignore_ascii_case(name))
}

fn strip_remote_prefix(spec: &str, conn_id: &str) -> String {
    spec.strip_prefix(&format!("remote:{conn_id}:"))
        .unwrap_or(spec)
        .to_string()
}

fn without_machine(args: &Value) -> Value {
    let mut out = args.clone();
    if let Some(obj) = out.as_object_mut() {
        obj.remove("machine");
    }
    out
}

fn with_session_without_machine(args: &Value, session: &str) -> Value {
    let mut out = without_machine(args);
    if let Some(obj) = out.as_object_mut() {
        obj.insert("session".into(), session.into());
    }
    out
}

fn unknown_machine_error(
    local_host: &str,
    wanted: &str,
    peers: &[RemoteConnectionConfig],
) -> String {
    let mut known = vec![local_host.to_string()];
    for p in peers {
        known.push(p.name.clone());
    }
    format!(
        "no connected machine `{wanted}` (known: {})",
        known.join(", ")
    )
}

fn ambiguous_across_machines(spec: &str, matches: &[(String, Value)]) -> String {
    let list: Vec<String> = matches
        .iter()
        .map(|(machine, val)| {
            let name = val["name"].as_str().unwrap_or(spec);
            let id = val["id"].as_str().unwrap_or("?");
            format!("{machine}: {name} ({id})")
        })
        .collect();
    format!(
        "`{spec}` matches sessions on several machines: {}. Pass `machine` or the session id.",
        list.join(", ")
    )
}

/// Whether `spec` looks like an issue key (`ENG-123`, `QBL-42`, `#42`) worth
/// checking for a ticket claim when no session matched locally or on peers.
fn looks_like_ticket_key(spec: &str) -> bool {
    let spec = spec.trim();
    if let Some(num) = spec.strip_prefix('#') {
        return !num.is_empty() && num.chars().all(|c| c.is_ascii_digit());
    }
    let Some((prefix, num)) = spec.split_once('-') else {
        return false;
    };
    !prefix.is_empty()
        && prefix.len() <= 12
        && prefix.chars().all(|c| c.is_ascii_alphanumeric())
        && prefix.chars().any(|c| c.is_ascii_alphabetic())
        && !num.is_empty()
        && num.chars().all(|c| c.is_ascii_digit())
}

/// Read the task provider to see if `spec` carries an active claim by another
/// machine. Returns that machine's name when found.
async fn check_claim_holder(
    tickets: &okena_automations::TicketsConfig,
    spec: &str,
) -> Option<String> {
    let prefix = tickets.prefix().to_string();
    let tickets = tickets.clone();
    let spec = spec.trim().to_string();
    tokio::task::spawn_blocking(move || {
        let conn = super::ticket_connection(&tickets);
        let provider = okena_tasks::provider_for(&conn)?;
        let id = okena_core::tasks::TaskId::new(provider.id(), spec);
        let task = provider.get_task(&id).ok()?;
        if !okena_core::claims::is_claimed(&task.labels, &prefix) {
            return None;
        }
        let comments = provider
            .list_comments(&okena_core::tasks::TaskId::new(
                provider.id(),
                task.id.external_id,
            ))
            .ok()?;
        okena_core::claims::holder(&comments).machine
    })
    .await
    .ok()
    .flatten()
}

fn format_not_found_error(
    spec: &str,
    local_host: &str,
    peers: &[RemoteConnectionConfig],
    unreachable: &[(String, String)],
    too_old: &[(String, String)],
    refused: &[(String, String)],
    claimed_by: Option<&str>,
) -> String {
    if let Some(machine) = claimed_by {
        let short = machine.split('.').next().unwrap_or(machine);
        if !short.eq_ignore_ascii_case(local_host) && !machine.eq_ignore_ascii_case(local_host) {
            if let Some((name, err)) = unreachable
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(machine) || n.eq_ignore_ascii_case(short))
            {
                return format!(
                    "no session `{spec}`: claimed by `{name}`, which is unreachable ({err})"
                );
            }
            let connected = peers.iter().any(|p| {
                p.name.eq_ignore_ascii_case(machine)
                    || p.name.eq_ignore_ascii_case(short)
                    || p.host.eq_ignore_ascii_case(machine)
                    || p.host
                        .split('.')
                        .next()
                        .is_some_and(|h| h.eq_ignore_ascii_case(short))
            });
            if !connected {
                return format!(
                    "no session `{spec}`: claimed by `{machine}`, which this machine is not connected to"
                );
            }
        }
    }
    let mut notes = Vec::new();
    for (name, err) in unreachable {
        notes.push(format!("{name} unreachable ({err})"));
    }
    for (_, msg) in too_old {
        notes.push(msg.clone());
    }
    for (name, err) in refused {
        notes.push(format!("{name}: {err}"));
    }
    if notes.is_empty() {
        format!("no session `{spec}`; okena_list_sessions lists them with their ids")
    } else {
        format!(
            "no session `{spec}` ({}); okena_list_sessions lists them with their ids",
            notes.join("; ")
        )
    }
}

/// Call `OrchestratorPeerTool` on one connected peer daemon with a strict
/// timeout, classifying transport / old-daemon / daemon-refusal errors cleanly.
async fn call_peer(
    conn: RemoteConnectionConfig,
    caller: PeerCaller,
    tool: String,
    args: Value,
    timeout: Duration,
) -> Result<Value, PeerError> {
    let name = conn.name.clone();
    let client = match crate::handover::remote_client_from_config(conn) {
        Ok(client) => client,
        Err(e) => return Err(PeerError::Unreachable(e)),
    };
    let action = ActionRequest::OrchestratorPeerTool { caller, tool, args };
    let join =
        tokio::task::spawn_blocking(move || client.post_action_with_timeout(action, timeout));
    let result = match tokio::time::timeout(timeout, join).await {
        Ok(Ok(res)) => res,
        Ok(Err(e)) => return Err(PeerError::Unreachable(format!("peer task failed: {e}"))),
        Err(_) => {
            return Err(PeerError::Unreachable(format!(
                "timed out after {}s",
                timeout.as_secs()
            )));
        }
    };
    match result {
        Ok(Some(val)) => Ok(val),
        Ok(None) => Ok(json!({ "ok": true })),
        Err(err) => Err(classify_peer_error(&name, &err)),
    }
}

/// Call `tool` on every peer in `peers` concurrently, preserving `peers`'s
/// order in the returned results.
async fn fan_out_peers(
    peers: &[RemoteConnectionConfig],
    caller: &PeerCaller,
    tool: &str,
    args: &Value,
    timeout: Duration,
) -> Vec<Result<Value, PeerError>> {
    let mut set = tokio::task::JoinSet::new();
    for (idx, conn) in peers.iter().cloned().enumerate() {
        let caller = caller.clone();
        let tool = tool.to_string();
        let args = args.clone();
        set.spawn(async move { (idx, call_peer(conn, caller, tool, args, timeout).await) });
    }
    let mut out: Vec<Option<Result<Value, PeerError>>> = (0..peers.len()).map(|_| None).collect();
    while let Some(joined) = set.join_next().await {
        if let Ok((idx, res)) = joined {
            out[idx] = Some(res);
        }
    }
    out.into_iter()
        .map(|slot| slot.unwrap_or_else(|| Err(PeerError::Unreachable("peer task failed".into()))))
        .collect()
}

/// Classify a string error returned by `RemoteActionClient::post_action_*`.
fn classify_peer_error(peer_name: &str, err: &str) -> PeerError {
    if let Some(rest) = err.strip_prefix("Server returned ") {
        if rest.starts_with("422 ")
            && (rest.contains("orchestrator_peer_tool") || rest.contains("unknown variant"))
        {
            return PeerError::TooOld(format!(
                "{peer_name} is on an older okena that does not support cross-machine sessions yet"
            ));
        }
        if rest.starts_with("400 ")
            && let Some((_, body)) = rest.split_once(": ")
        {
            if let Ok(json) = serde_json::from_str::<Value>(body)
                && let Some(msg) = json.get("error").and_then(Value::as_str)
            {
                return PeerError::Rejected(msg.to_string());
            }
            return PeerError::Rejected(body.to_string());
        }
        return PeerError::Unreachable(err.to_string());
    }
    if err.starts_with("HTTP request failed:")
        || err.starts_with("Failed to read response:")
        || err.starts_with("Failed to parse response:")
        || err.starts_with("Invalid server address")
        || err.contains("is not paired")
    {
        return PeerError::Unreachable(err.to_string());
    }
    PeerError::Rejected(err.to_string())
}

#[cfg(test)]
pub(super) mod tests {
    use super::trim_screen;
    use crate::automations::Engine;
    use okena_automations::AutomationsConfig;
    use okena_automations::orchestrator::Mode;
    use okena_core::api::{ActionRequest, CommandResult};
    use okena_remote_server::bridge::{BridgeReceiver, RemoteCommand, bridge_channel};
    use okena_state::{LayoutNode, ProjectData};
    use okena_terminal::shell_config::ShellType;
    use okena_workspace::persistence::AppSettings;
    use okena_workspace::state::Workspace;
    use parking_lot::Mutex;
    use serde_json::{Value, json};
    use std::sync::Arc;

    #[test]
    fn a_screen_is_trimmed_to_its_last_lines_without_trailing_blanks() {
        let screen = "a\nb\nc  \n\n   \n\n";
        assert_eq!(trim_screen(screen, 2), "b\nc");
        assert_eq!(trim_screen(screen, 10), "a\nb\nc");
        assert_eq!(trim_screen("", 5), "");
    }

    pub(in crate::automations) fn project(
        id: &str,
        path: &str,
        terminal: Option<&str>,
        session: bool,
    ) -> ProjectData {
        let mut p: ProjectData =
            serde_json::from_value(json!({ "id": id, "name": id, "path": path })).unwrap();
        if session {
            p.custom_session = Some(id.into());
        }
        p.layout = terminal.map(|t| LayoutNode::Terminal {
            terminal_id: Some(t.into()),
            minimized: false,
            detached: false,
            shell_type: ShellType::Default,
            zoom_level: 1.0,
            agent: session,
            pending_agent_resume: None,
            start_page: None,
        });
        p
    }

    /// An engine over a workspace with a repo, the orchestrator and one
    /// worker session; the receiving end of its bridge, to see what it sent.
    pub(in crate::automations) fn engine() -> (Engine, BridgeReceiver) {
        let mut data = crate::test_support::empty_workspace_data();
        data.projects = vec![
            project("repo", "/work/repo", Some("t-repo"), false),
            project("orch", "/work/repo", Some("t-orch"), true),
            project("worker", "/work/repo", Some("t-worker"), true),
        ];
        data.project_order = data.projects.iter().map(|p| p.id.clone()).collect();
        let (bridge, rx) = bridge_channel();
        let (workspace_tick, _) = tokio::sync::watch::channel(0);
        let mut engine = Engine {
            workspace: Arc::new(Mutex::new(Workspace::new(data))),
            settings: factory_settings(),
            bridge,
            activity: Arc::default(),
            hook_monitor: None,
            workspace_tick,
            hook_runner: None,
            state: Default::default(),
            state_path: None,
            build_due: None,
        };
        engine.state.orchestrator.session = Some("orch".into());
        (engine, rx)
    }

    /// Settings with the software factory turned on.
    fn factory_settings() -> Arc<Mutex<AppSettings>> {
        let mut settings = AppSettings::default();
        settings.automations.factory.enabled = true;
        Arc::new(Mutex::new(settings))
    }

    fn config(mode: Mode) -> AutomationsConfig {
        let mut c = AutomationsConfig::default();
        c.orchestrator.mode = mode;
        c
    }

    /// Answer every action the engine sends with `Ok`, and hand back what
    /// was sent.
    pub(in crate::automations) fn answer_all(rx: BridgeReceiver) -> Arc<Mutex<Vec<ActionRequest>>> {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let seen = sent.clone();
        tokio::spawn(async move {
            while let Ok(msg) = rx.recv().await {
                if let RemoteCommand::Action(action) = msg.command {
                    seen.lock().push(action);
                }
                if let Some(reply) = msg.reply {
                    let _ = reply.send(CommandResult::Ok(None));
                }
            }
        });
        sent
    }

    #[tokio::test]
    async fn list_returns_the_sessions_the_workspace_holds() {
        let (mut engine, _rx) = engine();
        let c = config(Mode::Observe);
        let out = engine
            .orchestrator_tool(&c, "t-worker", "okena_list_sessions", &json!({}))
            .await
            .unwrap();
        let ids: Vec<&str> = out["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["orch", "worker"]);
        assert_eq!(out["sessions"][0]["orchestrator"], true);
        assert_eq!(out["sessions"][1]["project"], "repo");
    }

    #[tokio::test]
    async fn a_tool_above_the_mode_is_refused_and_nothing_is_sent() {
        let (mut engine, rx) = engine();
        let sent = answer_all(rx);
        let args = json!({ "session": "worker" });
        let e = engine
            .orchestrator_tool(&config(Mode::Nudge), "t-orch", "okena_stop_session", &args)
            .await
            .unwrap_err();
        assert!(e.contains("`act`"), "{e}");
        // Another session gets only the read tools, whatever the mode.
        let e = engine
            .orchestrator_tool(
                &config(Mode::Act),
                "t-worker",
                "message_session",
                &json!({ "session": "orch", "text": "hi" }),
            )
            .await
            .unwrap_err();
        assert!(e.contains("sessions you started"), "{e}");
        assert!(sent.lock().is_empty());

        engine
            .orchestrator_tool(&config(Mode::Act), "t-orch", "okena_stop_session", &args)
            .await
            .unwrap();
        assert!(matches!(
            sent.lock().as_slice(),
            [ActionRequest::AgentStop { project_id }] if project_id == "worker"
        ));
    }

    #[tokio::test]
    async fn a_coordinator_messages_the_agents_it_started_and_no_others() {
        let (mut engine, rx) = engine();
        let sent = answer_all(rx);
        {
            let mut ws = engine.workspace.lock();
            let mut lead = project("lead", "/work/repo", Some("t-lead"), true);
            lead.started_by = None;
            let mut child = project("child", "/work/repo", Some("t-child"), true);
            child.started_by = Some("lead".into());
            let mut grandchild = project("grandchild", "/work/repo", Some("t-gc"), true);
            grandchild.started_by = Some("child".into());
            let mut data = ws.data().clone();
            data.projects.extend([lead, child, grandchild]);
            data.project_order = data.projects.iter().map(|p| p.id.clone()).collect();
            *ws = Workspace::new(data);
        }
        // The orchestrator's mode does not limit a coordinator.
        let c = config(Mode::Observe);
        for to in ["child", "grandchild"] {
            let out = engine
                .orchestrator_tool(
                    &c,
                    "t-lead",
                    "okena_message_session",
                    &json!({ "session": to, "text": "keep to netsuite.md" }),
                )
                .await
                .unwrap();
            assert_eq!(out["session"], to);
        }
        assert!(matches!(
            sent.lock().as_slice(),
            [
                ActionRequest::AgentSendInstruction { project_id: a, .. },
                ActionRequest::AgentSendInstruction { project_id: b, .. },
            ] if a == "child" && b == "grandchild"
        ));

        // Not a session it started, and not a tool beyond talking to one.
        let e = engine
            .orchestrator_tool(
                &c,
                "t-lead",
                "okena_message_session",
                &json!({ "session": "worker", "text": "hi" }),
            )
            .await
            .unwrap_err();
        assert!(e.contains("sessions you started"), "{e}");
        let e = engine
            .orchestrator_tool(
                &c,
                "t-child",
                "okena_message_session",
                &json!({ "session": "lead", "text": "hi" }),
            )
            .await
            .unwrap_err();
        assert!(e.contains("sessions you started"), "{e}");
        // A parent stops what it started, whatever the orchestrator's mode,
        // and a person can have made it a plain one.
        {
            let mut ws = engine.workspace.lock();
            let mut data = ws.data().clone();
            let lead = data.projects.iter_mut().find(|p| p.id == "lead").unwrap();
            lead.agent = Some(
                serde_json::from_value(json!({ "orchestrator": { "on": false, "by": "person" } }))
                    .unwrap(),
            );
            *ws = Workspace::new(data);
        }
        engine
            .orchestrator_tool(
                &c,
                "t-lead",
                "okena_stop_session",
                &json!({ "session": "child" }),
            )
            .await
            .unwrap();
        let e = engine
            .orchestrator_tool(
                &c,
                "t-lead",
                "okena_stop_session",
                &json!({ "session": "worker" }),
            )
            .await
            .unwrap_err();
        assert!(e.contains("sessions you started"), "{e}");
        // It may start one, as any session may, and stays the plain agent a
        // person made it.
        engine
            .orchestrator_tool(
                &c,
                "t-lead",
                "okena_start_session",
                &json!({ "project": "repo", "goal": "x" }),
            )
            .await
            .unwrap();
        assert!(!engine.is_orchestrator("lead"));
        assert_eq!(sent.lock().len(), 4);
    }

    #[tokio::test]
    async fn any_session_starts_one_but_an_unknown_terminal_does_not() {
        let (mut engine, rx) = engine();
        let sent = answer_all(rx);
        let args = json!({ "project": "repo", "goal": "look into it" });
        // The orchestrator's mode limits the orchestrator, not a session.
        let c = config(Mode::Observe);
        engine
            .orchestrator_tool(&c, "t-worker", "okena_start_session", &args)
            .await
            .unwrap();
        assert!(matches!(
            sent.lock().first(),
            Some(ActionRequest::AgentStartSession { goal, .. }) if goal == "look into it"
        ));
        let before = sent.lock().len();
        for terminal in ["t-orch", "t-nobody"] {
            engine
                .orchestrator_tool(&c, terminal, "okena_start_session", &args)
                .await
                .unwrap_err();
        }
        assert_eq!(sent.lock().len(), before);
    }

    #[tokio::test]
    async fn a_session_that_may_not_orchestrate_still_starts_one() {
        let (mut engine, rx) = engine();
        let sent = answer_all(rx);
        let mut c = config(Mode::Observe);
        c.orchestrator.self_promote = false;
        let args = json!({ "project": "repo", "goal": "look into it" });
        engine
            .orchestrator_tool(&c, "t-worker", "okena_start_session", &args)
            .await
            .unwrap();
        assert!(matches!(
            sent.lock().first(),
            Some(ActionRequest::AgentStartSession { .. })
        ));
        assert!(!engine.is_orchestrator("worker"));
    }

    /// A lead with three children — one finished, one still working, one
    /// closed already — beside the fixture's unrelated `worker`.
    fn engine_with_children() -> (Engine, BridgeReceiver) {
        let (engine, rx) = engine();
        {
            let mut ws = engine.workspace.lock();
            let mut lead = project("lead", "/work/repo", Some("t-lead"), true);
            lead.started_by = None;
            let mut done = project("done", "/work/repo", Some("t-done"), true);
            done.started_by = Some("lead".into());
            done.agent = Some(serde_json::from_value(json!({ "state": "done" })).unwrap());
            let mut busy = project("busy", "/work/repo", Some("t-busy"), true);
            busy.started_by = Some("lead".into());
            let mut old = project("old", "/work/repo", Some("t-old"), true);
            old.started_by = Some("lead".into());
            old.closed_at = Some(1);
            let mut data = ws.data().clone();
            data.projects.extend([lead, done, busy, old]);
            data.project_order = data.projects.iter().map(|p| p.id.clone()).collect();
            *ws = Workspace::new(data);
        }
        (engine, rx)
    }

    #[tokio::test]
    async fn a_parent_lists_and_closes_its_finished_children_and_nothing_else() {
        let (mut engine, rx) = engine_with_children();
        let sent = answer_all(rx);
        let c = config(Mode::Observe);

        let mine = engine
            .orchestrator_tool(
                &c,
                "t-lead",
                "okena_list_sessions",
                &json!({ "mine": true }),
            )
            .await
            .unwrap();
        let names: Vec<&str> = mine["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["done", "busy"]);
        assert_eq!(mine["sessions"][0]["finished"], "its agent reported done");
        assert_eq!(mine["sessions"][1]["finished"], Value::Null);

        let out = engine
            .orchestrator_tool(
                &c,
                "t-lead",
                "okena_close_sessions",
                &json!({ "which": "finished" }),
            )
            .await
            .unwrap();
        assert_eq!(out["closed"], 1, "{out}");
        assert_eq!(out["sessions"][0]["name"], "done");
        assert!(matches!(
            sent.lock().as_slice(),
            [ActionRequest::AgentClose { project_id }] if project_id == "done"
        ));

        // Named: one closed already, one not its own, one unknown. Each is
        // answered on its own and nothing is sent for them.
        let out = engine
            .orchestrator_tool(
                &c,
                "t-lead",
                "okena_close_sessions",
                &json!({ "sessions": ["old", "worker", "nobody"] }),
            )
            .await
            .unwrap();
        assert_eq!(
            (&out["already_closed"], &out["refused"], &out["failed"]),
            (&json!(1), &json!(1), &json!(1)),
            "{out}"
        );
        assert_eq!(sent.lock().len(), 1);

        // Closing a closed one through okena_stop_session is no error either.
        let out = engine
            .orchestrator_tool(
                &c,
                "t-lead",
                "okena_stop_session",
                &json!({ "session": "old", "close": true }),
            )
            .await
            .unwrap();
        assert_eq!(out["result"], "already_closed");
    }

    #[tokio::test]
    async fn a_parent_settles_a_child_and_the_orchestrator_in_act_closes_anyones() {
        let (mut engine, rx) = engine_with_children();
        let sent = answer_all(rx);
        engine
            .orchestrator_tool(
                &config(Mode::Observe),
                "t-lead",
                "okena_settle_session",
                &json!({ "session": "busy" }),
            )
            .await
            .unwrap();
        let out = engine
            .orchestrator_tool(
                &config(Mode::Act),
                "t-orch",
                "okena_close_sessions",
                &json!({ "sessions": ["worker"] }),
            )
            .await
            .unwrap();
        assert_eq!(out["closed"], 1, "{out}");
        assert!(matches!(
            sent.lock().as_slice(),
            [
                ActionRequest::AgentSettle { project_id: a, settle: true, .. },
                ActionRequest::AgentClose { project_id: b },
            ] if a == "busy" && b == "worker"
        ));
    }

    #[tokio::test]
    async fn a_wake_is_kept_for_the_caller_and_waits_for_it_to_be_idle() {
        let (mut engine, rx) = engine();
        let sent = answer_all(rx);
        let out: Value = engine
            .orchestrator_tool(
                &config(Mode::Nudge),
                "t-orch",
                "okena_wake_me",
                &json!({ "in_minutes": 0, "reason": "check #12" }),
            )
            .await
            .unwrap();
        assert_eq!(out["reason"], "check #12");
        let wake = engine.state.orchestrator.wake_of("orch").unwrap().clone();
        // Due, but its agent has reported nothing, so it is not idle: kept.
        engine.state.orchestrator.wakes[0].at = 0;
        engine.deliver_wakes().await;
        assert!(sent.lock().is_empty());
        assert_eq!(engine.state.orchestrator.wakes.len(), 1);
        assert_eq!(engine.state.orchestrator.wakes[0].reason, wake.reason);
    }

    // ── Part 1 & Cross-machine tests (06-sessions-on-other-machines) ────

    fn task_session(id: &str, key: &str, terminal: Option<&str>) -> ProjectData {
        let mut p: ProjectData = serde_json::from_value(json!({
            "id": id,
            "name": format!("Work on {key}"),
            "path": "/work/repo",
            "task_ref": {
                "id": { "provider": "linear", "external_id": format!("issue-{key}") },
                "display_key": key,
                "title": format!("Title {key}"),
                "url": format!("https://linear.app/x/issue/{key}"),
            },
        }))
        .unwrap();
        p.layout = Some(LayoutNode::Terminal {
            terminal_id: terminal.map(String::from),
            minimized: false,
            detached: false,
            shell_type: ShellType::Custom {
                path: "claude".into(),
                args: vec![
                    "--session-id".into(),
                    "11111111-1111-1111-1111-111111111111".into(),
                ],
            },
            zoom_level: 1.0,
            agent: true,
            pending_agent_resume: None,
            start_page: None,
        });
        p
    }

    fn peer_config(id: &str, name: &str, port: u16) -> okena_transport::RemoteConnectionConfig {
        okena_transport::RemoteConnectionConfig {
            id: id.into(),
            name: name.into(),
            host: "127.0.0.1".into(),
            port,
            saved_token: Some("test-token".into()),
            token_obtained_at: None,
            tls: false,
            pinned_cert_sha256: None,
            local_endpoint: None,
            ssh: None,
            share_through: false,
        }
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> Option<Vec<u8>> {
        use std::io::Read as _;
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut tmp).ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let headers = String::from_utf8_lossy(&buf[..header_end]);
        let content_len: usize = headers
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while buf.len() < header_end + content_len {
            let n = stream.read(&mut tmp).ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        Some(buf[header_end..header_end + content_len.min(buf.len() - header_end)].to_vec())
    }

    fn write_http_response(stream: &mut std::net::TcpStream, status: &str, body: &str) {
        use std::io::Write as _;
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
    }

    /// Serve a real second `Engine` (daemon B) on an ephemeral loopback port
    /// over `/v1/actions` so daemon A talks to it through `RemoteActionClient`.
    struct PeerDaemon {
        port: u16,
        sent: Arc<Mutex<Vec<ActionRequest>>>,
        config: Arc<Mutex<AutomationsConfig>>,
        shutdown: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Drop for PeerDaemon {
        fn drop(&mut self) {
            self.shutdown
                .store(true, std::sync::atomic::Ordering::Relaxed);
            // Wake accept() if blocked.
            let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        }
    }

    fn spawn_peer_daemon(
        projects: Vec<ProjectData>,
        remote_access: okena_automations::orchestrator::RemoteAccess,
        screen_content: &'static str,
    ) -> PeerDaemon {
        let mut data = crate::test_support::empty_workspace_data();
        data.project_order = projects.iter().map(|p| p.id.clone()).collect();
        data.projects = projects;
        let (bridge, rx) = bridge_channel();
        let (workspace_tick, _) = tokio::sync::watch::channel(0);
        let engine = Engine {
            workspace: Arc::new(Mutex::new(Workspace::new(data))),
            settings: factory_settings(),
            bridge,
            activity: Arc::default(),
            hook_monitor: None,
            workspace_tick,
            hook_runner: None,
            state: Default::default(),
            state_path: None,
            build_due: None,
        };
        let sent = Arc::new(Mutex::new(Vec::new()));
        let seen = sent.clone();
        let ws_for_bridge = engine.workspace.clone();
        tokio::spawn(async move {
            while let Ok(msg) = rx.recv().await {
                let result = match msg.command {
                    RemoteCommand::Action(action) => {
                        seen.lock().push(action.clone());
                        match action {
                            ActionRequest::ReadContent { .. } => {
                                CommandResult::Ok(Some(json!({ "content": screen_content })))
                            }
                            ActionRequest::AgentRestart { ref project_id } => {
                                // Simulate respawning the stopped agent pane so
                                // subsequent checks see it running again.
                                let mut ws = ws_for_bridge.lock();
                                if let Some(p) =
                                    ws.data.projects.iter_mut().find(|p| &p.id == project_id)
                                    && let Some(LayoutNode::Terminal { terminal_id, .. }) =
                                        p.layout.as_mut()
                                {
                                    *terminal_id = Some(format!("t-resumed-{project_id}"));
                                }
                                CommandResult::Ok(None)
                            }
                            ActionRequest::AgentSendInstruction { ref project_id, .. } => {
                                let stopped = ws_for_bridge
                                    .lock()
                                    .project(project_id)
                                    .and_then(|p| p.layout.as_ref())
                                    .and_then(|l| l.agent_terminal_id())
                                    .is_none();
                                if stopped {
                                    CommandResult::Err(
                                        "the agent is stopped — start it first".into(),
                                    )
                                } else {
                                    CommandResult::Ok(None)
                                }
                            }
                            _ => CommandResult::Ok(None),
                        }
                    }
                    _ => CommandResult::Ok(None),
                };
                if let Some(reply) = msg.reply {
                    let _ = reply.send(result);
                }
            }
        });

        let mut cfg = AutomationsConfig::default();
        cfg.orchestrator.remote_access = remote_access;
        let shared_config = Arc::new(Mutex::new(cfg));
        let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind peer");
        let port = listener.local_addr().unwrap().port();
        let handle = tokio::runtime::Handle::current();
        let engine = Arc::new(tokio::sync::Mutex::new(engine));

        let cfg_bg = shared_config.clone();
        let shut_bg = shutdown.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if shut_bg.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let Ok(mut stream) = stream else { break };
                let Some(body) = read_http_request(&mut stream) else {
                    continue;
                };
                let parsed: Result<ActionRequest, _> = serde_json::from_slice(&body);
                match parsed {
                    Ok(ActionRequest::OrchestratorPeerTool { caller, tool, args }) => {
                        let cfg = cfg_bg.lock().clone();
                        let res = handle.block_on(async {
                            let mut eng = engine.lock().await;
                            eng.orchestrator_peer_tool(&cfg, &caller, &tool, &args)
                                .await
                        });
                        match res {
                            Ok(val) => write_http_response(&mut stream, "200 OK", &val.to_string()),
                            Err(e) => write_http_response(
                                &mut stream,
                                "400 Bad Request",
                                &json!({ "error": e }).to_string(),
                            ),
                        }
                    }
                    Ok(_) => write_http_response(
                        &mut stream,
                        "400 Bad Request",
                        &json!({ "error": "unexpected action" }).to_string(),
                    ),
                    Err(e) => write_http_response(
                        &mut stream,
                        "422 Unprocessable Entity",
                        &format!("Failed to deserialize: {e}"),
                    ),
                }
            }
        });

        PeerDaemon {
            port,
            sent,
            config: shared_config,
            shutdown,
        }
    }

    #[tokio::test]
    async fn stopped_local_worker_restarts_and_message_error_names_start_agent() {
        let (mut engine, rx) = engine();
        {
            let mut ws = engine.workspace.lock();
            let mut stopped = task_session("stopped-w", "ENG-5", None);
            stopped.started_by = Some("orch".into());
            let mut data = ws.data().clone();
            data.projects.push(stopped);
            data.project_order.push("stopped-w".into());
            *ws = Workspace::new(data);
        }
        let sent = Arc::new(Mutex::new(Vec::new()));
        let seen = sent.clone();
        tokio::spawn(async move {
            while let Ok(msg) = rx.recv().await {
                let res = match msg.command {
                    RemoteCommand::Action(action) => {
                        seen.lock().push(action.clone());
                        match action {
                            ActionRequest::AgentSendInstruction { .. } => {
                                CommandResult::Err("the agent is stopped — start it first".into())
                            }
                            _ => CommandResult::Ok(None),
                        }
                    }
                    _ => CommandResult::Ok(None),
                };
                if let Some(reply) = msg.reply {
                    let _ = reply.send(res);
                }
            }
        });

        // Messaging a stopped worker tells the caller to use okena_start_agent.
        let err = engine
            .orchestrator_tool(
                &config(Mode::Nudge),
                "t-orch",
                "okena_message_session",
                &json!({ "session": "ENG-5", "text": "keep going" }),
            )
            .await
            .unwrap_err();
        assert!(err.contains("okena_start_agent"), "{err}");

        // A parent or orchestrator in nudge starts the stopped worker via AgentRestart.
        let out = engine
            .orchestrator_tool(
                &config(Mode::Nudge),
                "t-orch",
                "okena_start_agent",
                &json!({ "session": "ENG-5" }),
            )
            .await
            .unwrap();
        assert_eq!(out["started"], true);
        assert!(matches!(
            sent.lock().last(),
            Some(ActionRequest::AgentRestart { project_id }) if project_id == "stopped-w"
        ));

        // Already-running worker is not killed by okena_start_agent.
        let before = sent.lock().len();
        let out = engine
            .orchestrator_tool(
                &config(Mode::Nudge),
                "t-orch",
                "okena_start_agent",
                &json!({ "session": "worker" }),
            )
            .await
            .unwrap();
        assert_eq!(out["started"], false);
        assert_eq!(out["already_running"], true);
        assert_eq!(sent.lock().len(), before);
    }

    #[tokio::test]
    async fn run_lead_on_a_lists_reads_messages_and_restarts_worker_on_b_and_enforces_limits() {
        use okena_automations::orchestrator::RemoteAccess;
        use okena_core::project_run::{ProjectRun, ProjectRunSpec, RunTicket};

        // Daemon B holds:
        // - `b-run-worker`: working on ENG-1 (part of A's run), currently stopped!
        // - `b-live-worker`: working on ENG-2 (part of A's run), running.
        // - `b-other`: working on ENG-99 (NOT part of A's run), running.
        let peer_b = spawn_peer_daemon(
            vec![
                task_session("b-run-worker", "ENG-1", None),
                task_session("b-live-worker", "ENG-2", Some("t-b2")),
                task_session("b-other", "ENG-99", Some("t-b99")),
            ],
            RemoteAccess::Nudge,
            "working on ENG-2\nall tests green\n",
        );

        // Daemon A holds an active project run whose lead is `lead` (`t-lead`)
        // with tickets ENG-1 and ENG-2, and a saved connection to B (`devbox`).
        let (mut engine_a, _rx_a) = engine();
        {
            let mut ws = engine_a.workspace.lock();
            let mut lead = project("lead", "/work/repo", Some("t-lead"), true);
            lead.name = "Checkout Run Lead".into();
            let mut data = ws.data().clone();
            data.projects.push(lead);
            data.project_order.push("lead".into());
            *ws = Workspace::new(data);
        }
        engine_a
            .settings
            .lock()
            .remote_connections
            .push(peer_config("conn-b", "devbox", peer_b.port));

        let mut spec = ProjectRunSpec::new("linear", "proj-1");
        spec.group_name = "Checkout".into();
        spec.group_url = Some("https://linear.app/proj-1".into());
        spec.repo = "/work/repo".into();
        spec.max_parallel = 2;
        spec.goal = okena_core::agent_loop::LoopGoal::Merged;
        let mut run = ProjectRun::new("run-1", spec, 100);
        run.lead = Some("lead".into());
        run.lead_opened = true;
        run.tickets = vec![
            RunTicket {
                adopted: false,
                told: false,
                issue_id: "issue-ENG-1".into(),
                key: "ENG-1".into(),
                title: "Title ENG-1".into(),
                url: String::new(),
                role: Default::default(),
                phase: Default::default(),
                state: okena_core::tasks::TaskState::InProgress,
                state_name: String::new(),
                blocked_by: vec![],
                session: None,
                branch: String::new(),
                pr_url: None,
                loop_phase: None,
                attempts: 0,
                reason: String::new(),
                start_now: false,
                started_at: None,
                finished_at: None,
                synced: false,
            },
            RunTicket {
                adopted: false,
                told: false,
                issue_id: "issue-ENG-2".into(),
                key: "ENG-2".into(),
                title: "Title ENG-2".into(),
                url: String::new(),
                role: Default::default(),
                phase: Default::default(),
                state: okena_core::tasks::TaskState::InProgress,
                state_name: String::new(),
                blocked_by: vec![],
                session: None,
                branch: String::new(),
                pr_url: None,
                loop_phase: None,
                attempts: 0,
                reason: String::new(),
                start_now: false,
                started_at: None,
                finished_at: None,
                synced: false,
            },
        ];
        engine_a.state.runs.push(run);
        let cfg_a = config(Mode::Act);

        // 1. List across all machines: sees A's sessions + B's workers, both reachable.
        let listed = engine_a
            .orchestrator_tool(
                &cfg_a,
                "t-lead",
                "okena_list_sessions",
                &json!({ "machine": "all" }),
            )
            .await
            .unwrap();
        let machines = listed["machines"].as_array().unwrap();
        assert_eq!(machines.len(), 2);
        assert_eq!(machines[1]["name"], "devbox");
        assert_eq!(machines[1]["reachable"], true);
        let ids: Vec<&str> = listed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect();
        assert!(
            ids.contains(&"b-run-worker") && ids.contains(&"b-live-worker"),
            "{ids:?}"
        );

        // With `mine: true` and `machine: "all"`, the run lead sees only its run's tickets on B.
        let mine = engine_a
            .orchestrator_tool(
                &cfg_a,
                "t-lead",
                "okena_list_sessions",
                &json!({ "machine": "all", "mine": true }),
            )
            .await
            .unwrap();
        let mine_ids: Vec<&str> = mine["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect();
        assert!(mine_ids.contains(&"b-run-worker") && mine_ids.contains(&"b-live-worker"));
        assert!(!mine_ids.contains(&"b-other"), "outside run: {mine_ids:?}");

        // 2. Read a worker on B by ticket key (screen included).
        let read = engine_a
            .orchestrator_tool(
                &cfg_a,
                "t-lead",
                "okena_read_session",
                &json!({ "session": "ENG-2" }),
            )
            .await
            .unwrap();
        assert_eq!(read["id"], "b-live-worker");
        assert_eq!(read["machine"], "devbox");
        assert_eq!(read["screen"], "working on ENG-2\nall tests green");

        // 3. Message a worker on B that belongs to the run: delivered with caller attribution.
        let msg = engine_a
            .orchestrator_tool(
                &cfg_a,
                "t-lead",
                "okena_message_session",
                &json!({ "session": "ENG-2", "text": "please rebase on main" }),
            )
            .await
            .unwrap();
        assert_eq!(msg["sent"], true);
        assert_eq!(msg["machine"], "devbox");
        let sent_text = peer_b
            .sent
            .lock()
            .iter()
            .find_map(|a| match a {
                ActionRequest::AgentSendInstruction { project_id, text }
                    if project_id == "b-live-worker" =>
                {
                    Some(text.clone())
                }
                _ => None,
            })
            .expect("instruction delivered to B");
        assert!(
            sent_text.contains("[from Checkout Run Lead on ")
                && sent_text.contains("please rebase on main"),
            "{sent_text}"
        );

        // 4. Restart a stopped worker on B that belongs to the run.
        let restarted = engine_a
            .orchestrator_tool(
                &cfg_a,
                "t-lead",
                "okena_start_agent",
                &json!({ "session": "ENG-1" }),
            )
            .await
            .unwrap();
        assert_eq!(restarted["started"], true);
        assert_eq!(restarted["machine"], "devbox");
        assert!(peer_b.sent.lock().iter().any(|a| matches!(
            a,
            ActionRequest::AgentRestart { project_id } if project_id == "b-run-worker"
        )));

        // 5. Run lead on A is refused for a session on B outside its run (ENG-99).
        let before = peer_b.sent.lock().len();
        let err = engine_a
            .orchestrator_tool(
                &cfg_a,
                "t-lead",
                "okena_message_session",
                &json!({ "session": "ENG-99", "text": "hi" }),
            )
            .await
            .unwrap_err();
        assert!(err.contains("its own tickets"), "{err}");
        assert!(
            !peer_b.sent.lock()[before..]
                .iter()
                .any(|a| matches!(a, ActionRequest::AgentSendInstruction { .. })),
            "nothing should reach ENG-99"
        );

        // 6. With B switched to `observe`, a message from A is refused and nothing reaches the agent.
        peer_b.config.lock().orchestrator.remote_access = RemoteAccess::Observe;
        let before = peer_b.sent.lock().len();
        let err = engine_a
            .orchestrator_tool(
                &cfg_a,
                "t-lead",
                "okena_message_session",
                &json!({ "session": "ENG-2", "text": "blocked" }),
            )
            .await
            .unwrap_err();
        assert!(
            err.contains("`nudge`") && err.contains("`observe`"),
            "{err}"
        );
        assert!(
            !peer_b.sent.lock()[before..]
                .iter()
                .any(|a| matches!(a, ActionRequest::AgentSendInstruction { .. })),
            "nothing should reach B on observe"
        );
    }

    #[tokio::test]
    async fn down_peer_is_reported_unreachable_without_failing_list() {
        // Bind and immediately drop a port so TCP connection refuses fast.
        let closed_port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let (mut engine_a, _rx) = engine();
        engine_a
            .settings
            .lock()
            .remote_connections
            .push(peer_config("conn-down", "down-box", closed_port));

        let start = std::time::Instant::now();
        let listed = engine_a
            .orchestrator_tool(
                &config(Mode::Observe),
                "t-orch",
                "okena_list_sessions",
                &json!({ "machine": "all" }),
            )
            .await
            .unwrap();
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        // Local sessions are still returned.
        assert!(!listed["sessions"].as_array().unwrap().is_empty());
        let machines = listed["machines"].as_array().unwrap();
        assert_eq!(machines[0]["reachable"], true);
        assert_eq!(machines[1]["name"], "down-box");
        assert_eq!(machines[1]["reachable"], false);
        assert!(machines[1]["error"].as_str().is_some_and(|e| !e.is_empty()));
    }

    #[tokio::test]
    async fn old_peer_daemon_is_reported_as_too_old_and_ambiguity_lists_both_machines() {
        use okena_automations::orchestrator::RemoteAccess;

        // Peer 1: an older daemon returning 422 on unknown `orchestrator_peer_tool`.
        let old_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let old_port = old_listener.local_addr().unwrap().port();
        let stop_old = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_old_bg = stop_old.clone();
        std::thread::spawn(move || {
            for stream in old_listener.incoming() {
                if stop_old_bg.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let Ok(mut stream) = stream else { break };
                let _ = read_http_request(&mut stream);
                write_http_response(
                    &mut stream,
                    "422 Unprocessable Entity",
                    "Failed to deserialize: unknown variant `orchestrator_peer_tool`",
                );
            }
        });

        let peer_1 = spawn_peer_daemon(
            vec![task_session("s-one", "DUP-1", Some("t-1"))],
            RemoteAccess::Observe,
            "",
        );
        let peer_2 = spawn_peer_daemon(
            vec![task_session("s-two", "DUP-1", Some("t-2"))],
            RemoteAccess::Observe,
            "",
        );

        let (mut engine_a, _rx) = engine();
        {
            let mut conns = engine_a.settings.lock();
            conns
                .remote_connections
                .push(peer_config("conn-old", "legacy-box", old_port));
            conns
                .remote_connections
                .push(peer_config("conn-1", "box-1", peer_1.port));
            conns
                .remote_connections
                .push(peer_config("conn-2", "box-2", peer_2.port));
        }

        let listed = engine_a
            .orchestrator_tool(
                &config(Mode::Observe),
                "t-orch",
                "okena_list_sessions",
                &json!({ "machine": "all" }),
            )
            .await
            .unwrap();
        let legacy = listed["machines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == "legacy-box")
            .unwrap();
        assert!(
            legacy["error"]
                .as_str()
                .unwrap_or("")
                .contains("older okena"),
            "{legacy}"
        );

        // Reading `DUP-1` matches both box-1 and box-2: error lists both.
        let err = engine_a
            .orchestrator_tool(
                &config(Mode::Observe),
                "t-orch",
                "okena_read_session",
                &json!({ "session": "DUP-1" }),
            )
            .await
            .unwrap_err();
        assert!(err.contains("box-1") && err.contains("box-2"), "{err}");

        // Passing `machine: "box-2"` disambiguates cleanly.
        let read = engine_a
            .orchestrator_tool(
                &config(Mode::Observe),
                "t-orch",
                "okena_read_session",
                &json!({ "session": "DUP-1", "machine": "box-2" }),
            )
            .await
            .unwrap();
        assert_eq!(read["id"], "s-two");
        assert_eq!(read["machine"], "box-2");

        stop_old.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = std::net::TcpStream::connect(("127.0.0.1", old_port));
    }

    #[test]
    fn not_found_error_reports_unconnected_claim_holder() {
        let msg = super::format_not_found_error(
            "ENG-42",
            "laptop",
            &[peer_config("c1", "devbox", 19100)],
            &[],
            &[],
            &[],
            Some("gpu-box"),
        );
        assert_eq!(
            msg,
            "no session `ENG-42`: claimed by `gpu-box`, which this machine is not connected to"
        );
        assert!(super::looks_like_ticket_key("ENG-42"));
        assert!(super::looks_like_ticket_key("#123"));
        assert!(!super::looks_like_ticket_key("feat/my-branch"));
    }

    // ---- residents ----

    fn with_jeff() -> AutomationsConfig {
        let mut c = config(Mode::Act);
        c.residents = vec![okena_automations::residents::ResidentConfig {
            id: "jeff".into(),
            name: "Jeff".into(),
            role: "Butler".into(),
            prompt: "Keep my worktrees tidy.".into(),
            ..Default::default()
        }];
        c
    }

    /// Answer a session start with `new`'s id and everything else with
    /// `Ok`; hand back what was sent.
    pub(in crate::automations) fn answer_starts(
        rx: BridgeReceiver,
    ) -> Arc<Mutex<Vec<ActionRequest>>> {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let seen = sent.clone();
        tokio::spawn(async move {
            while let Ok(msg) = rx.recv().await {
                let mut reply_with = None;
                if let RemoteCommand::Action(action) = msg.command {
                    if matches!(action, ActionRequest::AgentStartSession { .. }) {
                        reply_with = Some(json!({ "project_id": "new" }));
                    }
                    seen.lock().push(action);
                }
                if let Some(reply) = msg.reply {
                    let _ = reply.send(CommandResult::Ok(reply_with));
                }
            }
        });
        sent
    }

    #[tokio::test]
    async fn a_resident_starts_under_its_name_and_purpose() {
        let (mut engine, rx) = engine();
        let sent = answer_starts(rx);
        let out = engine.resident_open(&with_jeff(), "jeff").await.unwrap();
        assert_eq!(out, json!({ "project_id": "new", "started": true }));
        let sent = sent.lock();
        let Some(ActionRequest::AgentStartSession {
            name,
            goal,
            purpose,
            ..
        }) = sent.first()
        else {
            panic!("{sent:?}");
        };
        assert_eq!(name, "Jeff");
        assert!(
            goal.starts_with("You are Jeff") && goal.ends_with("Keep my worktrees tidy."),
            "{goal}"
        );
        assert_eq!(
            purpose,
            &Some(okena_core::harness::AgentPurpose::Resident { id: "jeff".into() })
        );
    }

    #[tokio::test]
    async fn an_open_resident_is_handed_back_not_started_again() {
        let (mut engine, rx) = engine();
        let sent = answer_starts(rx);
        {
            let mut ws = engine.workspace.lock();
            let mut data = ws.data().clone();
            for p in data.projects.iter_mut().filter(|p| p.id == "worker") {
                p.agent_purpose =
                    Some(okena_core::harness::AgentPurpose::Resident { id: "jeff".into() });
            }
            *ws = Workspace::new(data);
        }
        let out = engine.resident_open(&with_jeff(), "jeff").await.unwrap();
        assert_eq!(out, json!({ "project_id": "worker", "started": false }));
        assert!(
            !sent
                .lock()
                .iter()
                .any(|a| matches!(a, ActionRequest::AgentStartSession { .. })),
            "nothing new was started"
        );
    }

    #[tokio::test]
    async fn the_orchestrator_opens_as_a_resident_and_an_unknown_one_is_refused() {
        let (mut engine, rx) = engine();
        let _sent = answer_starts(rx);
        let out = engine
            .resident_open(&with_jeff(), "orchestrator")
            .await
            .unwrap();
        assert_eq!(out["project_id"], "orch");
        let e = engine
            .resident_open(&with_jeff(), "gholam")
            .await
            .unwrap_err();
        assert!(e.contains("no resident `gholam`"), "{e}");
    }
}
