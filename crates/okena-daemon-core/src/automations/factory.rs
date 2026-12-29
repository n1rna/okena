//! The software factory's requests (`okena_core::factory`), handed to the
//! module each is about: `lines`, `spec_owner`, `revisions`.

use okena_automations::AutomationsConfig;
use okena_core::factory::FactoryCall;
use serde_json::Value;

use super::Engine;

/// What anything that needs the factory answers while it is off.
pub(super) const OFF: &str = "the software factory is turned off on this machine \
     (Settings › Automations › Software factory)";

impl Engine {
    pub(super) fn factory_on(&self) -> bool {
        self.settings.lock().automations.factory.enabled
    }

    /// Put what the factory knows aside while it is off, and back once it is
    /// on: with no lines, owners or revisions the rest of the daemon goes on
    /// as if there were no factory.
    pub(super) fn settle_factory(&mut self) {
        let state = &mut self.state;
        if self.settings.lock().automations.factory.enabled {
            if let Some(kept) = state.factory_off.take() {
                state.factory = kept;
            }
        } else if state.factory != Default::default() {
            state.factory_off = Some(std::mem::take(&mut state.factory));
        }
    }

    pub async fn factory(
        &mut self,
        config: &AutomationsConfig,
        call: FactoryCall,
    ) -> Result<Value, String> {
        if !self.factory_on() {
            return match call {
                // No state at all, which clients show as no factory.
                FactoryCall::Get => Ok(Value::Null),
                _ => Err(OFF.into()),
            };
        }
        match call {
            FactoryCall::Get => {
                self.seed_lines();
                serde_json::to_value(&self.state.factory).map_err(|e| e.to_string())
            }
            FactoryCall::EditLines { edit } => self.lines_edit(edit),
            FactoryCall::OwnerOpen {
                root,
                change,
                message,
            } => {
                self.spec_owner_open(config, &root, &change, message.as_deref())
                    .await
            }
            FactoryCall::BuilderOpen { ask } => self.builder_open(config, ask).await,
            FactoryCall::RevisionDecide { id, agree } => {
                self.revision_decide(config, &id, agree).await
            }
            FactoryCall::RevisionPartAnswer { id, ticket, yes } => {
                self.revision_part_answer(config, &id, &ticket, yes).await
            }
            FactoryCall::RevisionWithdraw { id } => self.revision_withdraw(config, &id).await,
        }
    }

    /// A revision tool called by the agent in `terminal_id`.
    pub async fn factory_tool(
        &mut self,
        config: &AutomationsConfig,
        terminal_id: &str,
        tool: &str,
        args: Value,
    ) -> Result<Value, String> {
        if !self.factory_on() {
            return Err(OFF.into());
        }
        let session = self
            .session_of_terminal(terminal_id)
            .ok_or("this terminal is not an agent session")?;
        match tool.trim().trim_start_matches("okena_") {
            "propose_revision" => self.revision_propose(&session, args).await,
            "ack_revision" => self.revision_ack(config, &session, args).await,
            "become_orchestrator" => {
                let new = self.promote_itself(config, &session)?;
                Ok(serde_json::json!({ "orchestrator": true, "changed": new }))
            }
            "build_status" => self.build_status(config, &session).await,
            "build_start" => self.build_start(config, &session, &args).await,
            "build_close" => self.build_close(config, &session).await,
            "teammates" => self.teammates(&session),
            "share_note" => self.share_note(&session, &args).await,
            other => Err(format!("unknown factory tool `{other}`")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::OFF;
    use crate::automations::orchestrator::tests::engine;
    use okena_core::factory::{FactoryCall, SpecOwner};
    use okena_core::lines::Line;
    use serde_json::{Value, json};

    #[tokio::test]
    async fn off_it_does_nothing_and_what_it_knew_is_back_once_it_is_on() {
        let (mut engine, _rx) = engine();
        let turn = |engine: &super::Engine, on: bool| {
            engine.settings.lock().automations.factory.enabled = on;
        };
        engine.state.factory.book.lines.push(Line {
            id: "erp".into(),
            ..Default::default()
        });
        engine.state.factory.owners.push(SpecOwner {
            root: "spec:path:/p".into(),
            change: "add-x".into(),
            session: "worker".into(),
        });
        let known = engine.state.factory.clone();

        turn(&engine, false);
        engine.settle_factory();
        engine.settle_factory();
        assert!(!engine.is_spec_owner("worker"));
        let c = engine.config();
        assert_eq!(engine.factory(&c, FactoryCall::Get).await, Ok(Value::Null));
        let answer = engine.factory(&c, FactoryCall::RevisionWithdraw { id: "x".into() });
        assert_eq!(answer.await, Err(OFF.into()));
        let tool = engine.factory_tool(&c, "t-worker", "okena_teammates", json!({}));
        assert_eq!(tool.await, Err(OFF.into()));
        assert_eq!(engine.promote_itself(&c, "worker"), Err(OFF.into()));

        // It is kept across a restart too.
        let kept = serde_json::to_value(&engine.state).unwrap();
        engine.state = serde_json::from_value(kept).unwrap();
        turn(&engine, true);
        engine.settle_factory();
        assert_eq!(engine.state.factory, known);
        assert!(engine.state.factory_off.is_none());
    }
}
