//! The agents on one piece of work, and what they tell each other
//! (`docs/reference/fleet.md#agents-on-the-same-work`). Who is on it comes
//! from `okena_state::spec_index`; the notes are kept with the factory.

use okena_core::factory::{NOTE_MAX, TeamNote};
use okena_core::harness::AgentState;
use okena_knowledge::prompts::Vars;
use okena_state::ProjectData;
use okena_state::spec_index::SpecIndex;
use serde_json::{Value, json};

use super::{Engine, now_secs};

/// Notes shown to an agent that asks, newest first.
const NOTES_SHOWN: usize = 20;
/// Notes one session may have sent to others within [`SENT_WINDOW`] seconds.
/// Each one makes an agent work: two that keep answering each other stop here.
const SENT_MAX: usize = 10;
const SENT_WINDOW: i64 = 10 * 60;

/// `change:add-login` as it is said in a sentence.
fn said(work: &str) -> String {
    match work.split_once(':') {
        Some(("change", id)) => format!("the spec `{id}`"),
        Some(("ticket", key)) => key.to_string(),
        Some((_, name)) => format!("the project `{name}`"),
        None => work.to_string(),
    }
}

impl Engine {
    /// The work `session` is on and who else is on it.
    fn team_of(&self, session: &str) -> Result<(String, Vec<ProjectData>), String> {
        let ws = self.workspace.lock();
        let index = SpecIndex::new(ws.projects());
        let work = index.work(session).ok_or(
            "okena does not know which spec, project or ticket this session is on, so it \
             has no team. Say it with okena_report_spec when it is on a spec",
        )?;
        Ok((work, index.team(session).into_iter().cloned().collect()))
    }

    /// `okena_teammates`: who else is on the caller's work, and what was
    /// shared on it.
    pub(super) fn teammates(&self, session: &str) -> Result<Value, String> {
        let (work, team) = self.team_of(session)?;
        let runs = &self.state.runs;
        let agents: Vec<Value> = team
            .iter()
            .map(|p| {
                let role = if self.state.factory.owners.iter().any(|o| o.session == p.id) {
                    Some("spec owner")
                } else if runs
                    .iter()
                    .any(|r| r.lead.as_deref() == Some(p.id.as_str()))
                {
                    Some("builder")
                } else {
                    None
                };
                let tickets: Vec<&str> = p.linked_tasks().map(|t| t.display_key.as_str()).collect();
                json!({
                    "id": p.id,
                    "name": p.name,
                    "role": role,
                    "tickets": tickets,
                    "activity": self.activity_of(p),
                    "status": p.agent.as_ref().and_then(|a| a.status.as_ref()),
                    "started_by": p.started_by,
                })
            })
            .collect();
        let notes: Vec<Value> = self
            .state
            .factory
            .notes_of(&work)
            .take(NOTES_SHOWN)
            .map(|n| {
                json!({
                    "from": n.name,
                    "session": n.session,
                    "text": n.text,
                    "to": n.to,
                    "minutes_ago": (now_secs() - n.at).max(0) / 60,
                })
            })
            .collect();
        Ok(json!({ "work": said(&work), "agents": agents, "notes": notes }))
    }

    /// `okena_share_note`: keep `text` for everyone on the caller's work, and
    /// send it to the ones it names.
    pub(super) async fn share_note(
        &mut self,
        session: &str,
        args: &Value,
    ) -> Result<Value, String> {
        let text = args
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if text.is_empty() {
            return Err("`text` is empty: what do the others need to know?".into());
        }
        if text.chars().count() > NOTE_MAX {
            return Err(format!("keep a note under {NOTE_MAX} characters"));
        }
        let (work, team) = self.team_of(session)?;
        let to = args
            .get("to")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        let to: Vec<ProjectData> = match to {
            "" => Vec::new(),
            "all" => team
                .into_iter()
                .filter(|p| {
                    p.agent.as_ref().and_then(|a| a.state) != Some(AgentState::Done)
                        && self.agent_running(p)
                })
                .collect(),
            one => {
                let found: Vec<&ProjectData> = team
                    .iter()
                    .filter(|p| p.id == one || p.name.eq_ignore_ascii_case(one))
                    .collect();
                match found[..] {
                    [only] => vec![only.clone()],
                    [] => {
                        return Err(format!(
                            "`{one}` is not on {} with you: okena_teammates lists who is",
                            said(&work)
                        ));
                    }
                    _ => return Err(format!("more than one is called `{one}`: use its id")),
                }
            }
        };
        let now = now_secs();
        let sent = self
            .state
            .factory
            .notes
            .iter()
            .filter(|n| n.session == session && !n.to.is_empty() && now - n.at < SENT_WINDOW)
            .count();
        if !to.is_empty() && sent >= SENT_MAX {
            return Err(format!(
                "you sent {SENT_MAX} notes in the last minutes, and each one interrupts an \
                 agent. Leave `to` out: the others read it when they look"
            ));
        }
        let name = self
            .workspace
            .lock()
            .project(session)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        self.state.factory.add_note(TeamNote {
            work: work.clone(),
            session: session.to_string(),
            name: name.clone(),
            text: text.to_string(),
            to: to.iter().map(|p| p.id.clone()).collect(),
            at: now,
        });
        self.save();
        let vars = Vars::from([
            ("name", name),
            ("id", session.to_string()),
            ("work", said(&work)),
            ("text", text.to_string()),
        ]);
        let message = self.render_text("{>team-note}", &vars);
        let (mut told, mut later, mut failed) = (Vec::new(), Vec::new(), Vec::new());
        for p in to {
            match self.say(&p.id, message.clone()).await {
                Ok(true) => told.push(p.name),
                Ok(false) => later.push(p.name),
                Err(e) => failed.push(format!("{}: {e}", p.name)),
            }
        }
        Ok(json!({ "shared": true, "told": told, "told_once_answered": later, "failed": failed }))
    }
}

#[cfg(test)]
mod tests {
    use crate::automations::orchestrator::tests::{answer_all, engine};
    use okena_automations::AutomationsConfig;
    use okena_core::api::ActionRequest;
    use okena_core::spec_work::SpecLink;
    use serde_json::json;

    fn on(engine: &crate::automations::Engine, session: &str, change: &str) {
        let mut ws = engine.workspace.lock();
        let p = ws
            .data
            .projects
            .iter_mut()
            .find(|p| p.id == session)
            .unwrap();
        p.agent.get_or_insert_with(Default::default).spec = Some(SpecLink::to_change(change));
    }

    #[tokio::test]
    async fn agents_on_one_spec_see_each_other_and_share_notes() {
        let (mut engine, rx) = engine();
        let sent = answer_all(rx);
        let c = AutomationsConfig::default();
        let tool = "okena_teammates";
        assert!(
            engine
                .factory_tool(&c, "t-worker", tool, json!({}))
                .await
                .is_err()
        );

        on(&engine, "worker", "add-lab");
        on(&engine, "orch", "add-lab");
        let args = json!({ "text": "The API is /lab/runs." });
        engine
            .factory_tool(&c, "t-worker", "okena_share_note", args)
            .await
            .unwrap();
        assert!(sent.lock().is_empty(), "a note to nobody interrupts nobody");
        let out = engine
            .factory_tool(&c, "t-orch", tool, json!({}))
            .await
            .unwrap();
        assert_eq!(out["agents"][0]["id"], "worker");
        assert_eq!(out["notes"][0]["text"], "The API is /lab/runs.");

        let args = json!({ "text": "Which port?", "to": "orch" });
        let out = engine
            .factory_tool(&c, "t-worker", "okena_share_note", args)
            .await
            .unwrap();
        assert_eq!(out["told"], json!(["orch"]));
        assert!(
            matches!(&sent.lock()[..], [ActionRequest::AgentSendInstruction { project_id, text, .. }]
            if project_id == "orch" && text.contains("Which port?") && text.contains("`worker`"))
        );

        on(&engine, "orch", "add-other");
        let args = json!({ "text": "Hi", "to": "orch" });
        let e = engine
            .factory_tool(&c, "t-worker", "okena_share_note", args)
            .await
            .unwrap_err();
        assert!(e.contains("not on the spec `add-lab`"), "{e}");
    }

    #[tokio::test]
    async fn two_agents_cannot_keep_each_other_busy_for_ever() {
        let (mut engine, rx) = engine();
        let _sent = answer_all(rx);
        let c = AutomationsConfig::default();
        on(&engine, "worker", "add-lab");
        on(&engine, "orch", "add-lab");
        let args = json!({ "text": "And?", "to": "orch" });
        for _ in 0..super::SENT_MAX {
            engine
                .factory_tool(&c, "t-worker", "okena_share_note", args.clone())
                .await
                .unwrap();
        }
        assert!(
            engine
                .factory_tool(&c, "t-worker", "okena_share_note", args)
                .await
                .is_err()
        );
        let kept = json!({ "text": "Noted." });
        assert!(
            engine
                .factory_tool(&c, "t-worker", "okena_share_note", kept)
                .await
                .is_ok()
        );
    }
}
