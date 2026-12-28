//! The software factory's requests (`okena_core::factory`), handed to the
//! module each is about: `lines`, `spec_owner`, `revisions`.

use okena_automations::AutomationsConfig;
use okena_core::factory::FactoryCall;
use serde_json::Value;

use super::Engine;

impl Engine {
    pub async fn factory(
        &mut self,
        config: &AutomationsConfig,
        call: FactoryCall,
    ) -> Result<Value, String> {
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
