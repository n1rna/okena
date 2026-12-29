//! Messages for a session that asks the person something. A message is typed
//! into the agent's terminal and submitted, so typed at a permission prompt
//! or a question it would be taken for the person's answer. It is kept in
//! `automations_state.json` until the session asks nothing.

use okena_automations::state::HeldMessage;
use okena_core::agent_activity::AgentActivity;
use okena_core::harness::AgentState;
use okena_state::ProjectData;

use super::Engine;

impl Engine {
    /// Whether `project`'s agent waits for the person's answer.
    pub(super) fn is_asking(&self, project: &ProjectData) -> bool {
        match self.activity_of(project) {
            Some(activity) => activity == AgentActivity::NeedsInput,
            None => project.agent.as_ref().and_then(|a| a.state) == Some(AgentState::NeedsInput),
        }
    }

    pub(super) fn session_asks(&self, session: &str) -> bool {
        let project = self.workspace.lock().project(session).cloned();
        project.is_some_and(|p| self.is_asking(&p))
    }

    /// Whether `session` sits on a prompt of its own, such as a permission
    /// one. A question it reported and ended its turn on is not one: what a
    /// person writes then is the answer.
    pub(super) fn on_a_prompt(&self, session: &str) -> bool {
        let project = self.workspace.lock().project(session).cloned();
        project.is_some_and(|p| {
            self.activity_of(&p) == Some(AgentActivity::NeedsInput)
                && !matches!(
                    p.agent.as_ref().and_then(|a| a.state),
                    Some(AgentState::NeedsInput | AgentState::Unknown)
                )
        })
    }

    /// Send `text` to `session`, or keep it while it asks something. Whether
    /// it was sent now.
    pub(super) async fn say(&mut self, session: &str, text: String) -> Result<bool, String> {
        let earlier = self
            .state
            .held_messages
            .iter()
            .any(|m| m.session == session);
        if earlier || self.session_asks(session) {
            self.keep_message(session, text, None);
            return Ok(false);
        }
        self.tell_session(session, text).await.map(|()| true)
    }

    /// Keep `text` until `session` asks nothing; `change` when it is written
    /// to it as that change's spec owner.
    pub(super) fn keep_message(&mut self, session: &str, text: String, change: Option<&str>) {
        self.state.held_messages.push(HeldMessage {
            session: session.to_string(),
            text,
            change: change.map(str::to_string),
        });
        self.save();
    }

    /// Send what was kept for sessions that ask nothing any more, in one
    /// message each. One that fails stays kept while its session is open.
    pub(super) async fn deliver_held(&mut self) {
        let mut sessions: Vec<String> = Vec::new();
        for m in &self.state.held_messages {
            if !sessions.contains(&m.session) {
                sessions.push(m.session.clone());
            }
        }
        for session in sessions {
            let project = self.workspace.lock().project(&session).cloned();
            let Some(project) = project.filter(|p| !p.is_closed()) else {
                self.forget_held(&session);
                continue;
            };
            if self.is_asking(&project) || !self.agent_running(&project) {
                continue;
            }
            let held: Vec<HeldMessage> = self
                .state
                .held_messages
                .iter()
                .filter(|m| m.session == session)
                .cloned()
                .collect();
            let change = held.iter().find_map(|m| m.change.clone());
            let texts: Vec<String> = held.into_iter().map(|m| m.text).collect();
            let text = texts.join("\n\n");
            let sent = match change {
                Some(change) => self.tell_owner(&session, &change, &text).await,
                None => self.tell_session(&session, text).await,
            };
            match sent {
                Ok(()) => self.forget_held(&session),
                Err(e) => log::info!("[supervisor] a kept message for {session}: {e}"),
            }
        }
    }

    fn forget_held(&mut self, session: &str) {
        self.state.held_messages.retain(|m| m.session != session);
        self.save();
    }
}
