//! Each minute, answer Claude's Fable-limit dialog on every open agent
//! session, so a turn nobody watches carries on on the fallback model. The
//! decision is `okena_automations::fable`; this does the I/O.

use okena_automations::{FallbackKey, fable_fallback};

use super::Engine;

/// The terminal each open agent session runs its agent in.
fn agent_terminals(engine: &Engine) -> Vec<(String, String)> {
    let ws = engine.workspace.lock();
    ws.projects()
        .iter()
        .filter(|p| p.is_any_agent_session() && p.closed_at.is_none())
        .filter_map(|p| {
            let layout = p.layout.as_ref()?;
            let path = layout.agent_terminal_path()?;
            match layout.get_at_path(&path)? {
                okena_workspace::state::LayoutNode::Terminal {
                    terminal_id: Some(id),
                    ..
                } => Some((p.name.clone(), id.clone())),
                _ => None,
            }
        })
        .collect()
}

pub async fn fable(engine: &mut Engine) {
    for (session, terminal) in agent_terminals(engine) {
        let screen = engine
            .action(serde_json::json!({ "action": "read_content", "terminal_id": terminal }))
            .await;
        let Ok(Some(screen)) = screen else { continue };
        let Some(key) = fable_fallback(screen["content"].as_str().unwrap_or("")) else {
            continue;
        };
        let press = match key {
            FallbackKey::Digit(d) => serde_json::json!({
                "action": "send_text", "terminal_id": terminal, "text": d.to_string(),
            }),
            FallbackKey::Enter => serde_json::json!({
                "action": "send_special_key", "terminal_id": terminal, "key": "Enter",
            }),
        };
        match engine.action(press).await {
            Ok(_) => {
                log::info!("[automations] {session}: Fable limit, switched models and continued")
            }
            Err(e) => log::warn!("[automations] {session}: could not answer the Fable dialog: {e}"),
        }
    }
}
