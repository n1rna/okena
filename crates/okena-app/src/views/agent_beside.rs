//! Start an agent in the space of work that has one already: the same
//! directory, task and OpenSpec change (`ActionRequest::AgentStartInGroup`).
//! It knows the work and waits for the person, who talks to it in its
//! terminal.

use crate::views::panels::toast::ToastManager;
use gpui::App;
use okena_core::api::ActionRequest;
use okena_transport::client::{make_prefixed_id, strip_prefix};
use okena_transport::remote_action::RemoteActionClient;

/// What the new agent is told: enough to be useful at once, and to do nothing
/// until asked.
fn goal(change: Option<&str>) -> String {
    match change {
        Some(change) => format!(
            "You are on the OpenSpec change `{change}`, beside the agents already \
             working on it. Read the change, then say in one line that you are \
             ready and wait for me. Do not start on a part, and do not change the \
             spec or any code, before I ask."
        ),
        None => "You work beside the agents already on this. Look at what the work \
                 is, then say in one line that you are ready and wait for me."
            .to_string(),
    }
}

/// Start an agent beside `session` (its id in this window), which is on
/// `client`'s machine. `then` gets the new session's id in this window; its
/// project may take a moment to arrive in the mirror.
pub fn start_beside(
    client: RemoteActionClient,
    session: &str,
    change: Option<&str>,
    then: impl FnOnce(String, &mut App) + 'static,
    cx: &mut App,
) {
    let connection = client.connection_id().to_string();
    let request = ActionRequest::AgentStartInGroup {
        project_id: strip_prefix(session, &connection),
        agent_command: None,
        goal: goal(change),
    };
    cx.spawn(async move |cx| {
        let result = crate::blocking::unblock(move || client.post_action(request)).await;
        cx.update(|cx| match result {
            Ok(reply) => {
                let id = reply
                    .as_ref()
                    .and_then(|r| r.get("project_id"))
                    .and_then(|v| v.as_str());
                if let Some(id) = id {
                    then(make_prefixed_id(&connection, id), cx);
                }
            }
            Err(e) => ToastManager::error(format!("Could not start an agent: {e}"), cx),
        });
    })
    .detach();
}
