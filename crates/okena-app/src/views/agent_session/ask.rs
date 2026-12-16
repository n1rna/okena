//! Asking the session's agent to deal with something on its PR, from a chip.
//!
//! The message is the loop's own brief for the same fact (`loop-review`,
//! `loop-conflict`, …), rendered by the daemon so a knowledge store's
//! override of it applies, then typed into the agent the way any instruction
//! from the panel is. A manual ask and a loop's wake-up read the same, save
//! the tag: see [`manual_brief`].

use super::AgentSessionPanel;
use crate::views::components::asset_row::{AgentAsk, AgentAsks, manual_brief};
use gpui::*;
use okena_core::api::ActionRequest;
use okena_transport::remote_action::RemoteActionClient;
use std::rc::Rc;

/// Render `ask`'s brief on the daemon and send it to the agent of session
/// `project_id` (its id on that daemon). Returns the text sent.
///
/// Blocking: two round trips.
pub(super) fn deliver(
    client: &RemoteActionClient,
    project_id: &str,
    ask: &AgentAsk,
) -> Result<String, String> {
    let rendered = client
        .post_action(ActionRequest::PromptRender {
            flow: ask.flow().to_string(),
            vars: ask.vars.clone(),
        })?
        .ok_or_else(|| format!("the daemon rendered no `{}` brief", ask.flow()))?;
    let text = rendered
        .get("text")
        .and_then(|t| t.as_str())
        .map(manual_brief)
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| format!("the `{}` brief is empty", ask.flow()))?;
    client.post_action(ActionRequest::AgentSendInstruction {
        project_id: project_id.to_string(),
        text: text.clone(),
    })?;
    Ok(text)
}

impl AgentSessionPanel {
    /// What this panel's PR chips can ask: nothing for a closed session (it
    /// is history), a note while the agent is stopped, else a send through
    /// [`Self::ask_agent`].
    pub(super) fn agent_asks(&self, closed: bool, running: bool, cx: &Context<Self>) -> AgentAsks {
        if closed {
            return AgentAsks::None;
        }
        if !running {
            return AgentAsks::Stopped;
        }
        let panel = cx.entity().downgrade();
        AgentAsks::Live(Rc::new(move |ask, cx| {
            let _ = panel.update(cx, |this, cx| this.ask_agent(ask, cx));
        }))
    }

    /// Send `ask` to the agent, and say how it went.
    pub(super) fn ask_agent(&mut self, ask: AgentAsk, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        self.sending = true;
        cx.notify();
        let client = self.client.clone();
        let daemon_id =
            okena_transport::client::strip_prefix(&self.project_id, client.connection_id());
        cx.spawn(async move |this, cx| {
            let done = ask.done();
            let result = crate::blocking::unblock(move || deliver(&client, &daemon_id, &ask)).await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.sending = false;
                    match result {
                        Ok(_) => crate::views::panels::toast::ToastManager::success(done, cx),
                        Err(error) => crate::views::panels::toast::ToastManager::error(
                            format!("Could not ask the agent: {error}"),
                            cx,
                        ),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::deliver;
    use crate::views::components::asset_row::{PrAsk, ask_for};
    use okena_core::api::{MergeState, PrInfo, PrReadiness, PrState};

    /// Serves `responses.len()` HTTP requests in turn, one per connection,
    /// and returns each request's JSON body.
    fn serve(
        responses: Vec<&'static str>,
    ) -> (u16, std::thread::JoinHandle<Vec<serde_json::Value>>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut bodies = Vec::new();
            for body in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0_u8; 4096];
                let request_body = loop {
                    let read = stream.read(&mut buffer).unwrap();
                    request.extend_from_slice(&buffer[..read]);
                    let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&request[..end]).to_string();
                    let length = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break request[end + 4..end + 4 + length].to_vec();
                    }
                };
                bodies.push(serde_json::from_slice(&request_body).unwrap());
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
            bodies
        });
        (port, server)
    }

    fn client(port: u16) -> okena_transport::remote_action::RemoteActionClient {
        okena_transport::remote_action::RemoteActionClient::new(
            okena_transport::RemoteConnectionConfig {
                id: "test".into(),
                name: "test".into(),
                host: "127.0.0.1".into(),
                port,
                saved_token: None,
                token_obtained_at: None,
                tls: false,
                pinned_cert_sha256: None,
                local_endpoint: None,
                ssh: None,
                share_through: false,
            },
            "t".into(),
        )
    }

    fn pr() -> PrInfo {
        PrInfo {
            url: "https://github.com/acme/widgets/pull/42".into(),
            state: PrState::Open,
            number: 42,
            base: Some("main".into()),
            readiness: Some(PrReadiness {
                merge_state: MergeState::Clean,
                review_decision: None,
                unresolved_threads: 2,
                threads_truncated: false,
            }),
            readiness_unavailable: false,
            merge_queue: None,
        }
    }

    #[test]
    fn renders_the_brief_on_the_daemon_and_sends_it_untagged_as_a_loop() {
        let (port, server) = serve(vec![
            r#"{"flow":"loop-review","text":"[okena loop] PR #42 has 2 unresolved review thread(s).","unknown":[]}"#,
            r#"{"ok":true}"#,
        ]);
        let ask = ask_for(PrAsk::Review, &pr(), None);

        let sent = deliver(&client(port), "s1", &ask).unwrap();

        assert_eq!(sent, "[okena] PR #42 has 2 unresolved review thread(s).");
        let bodies = server.join().unwrap();
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0]["action"], "prompt_render", "{}", bodies[0]);
        assert_eq!(bodies[0]["flow"], "loop-review");
        assert_eq!(bodies[0]["vars"]["count"], "2");
        assert_eq!(
            bodies[0]["vars"]["url"],
            "https://github.com/acme/widgets/pull/42"
        );
        assert_eq!(
            bodies[1]["action"], "agent_send_instruction",
            "{}",
            bodies[1]
        );
        assert_eq!(bodies[1]["project_id"], "s1");
        assert_eq!(
            bodies[1]["text"],
            "[okena] PR #42 has 2 unresolved review thread(s)."
        );
    }

    #[test]
    fn a_stopped_agent_comes_back_as_an_error() {
        let (port, server) = serve(vec![
            r#"{"flow":"loop-conflict","text":"[okena loop] PR #42 conflicts with `main`.","unknown":[]}"#,
            r#"{"error":"the agent is stopped — start it first"}"#,
        ]);
        let ask = ask_for(PrAsk::Conflict, &pr(), None);
        assert_eq!(
            deliver(&client(port), "s1", &ask).unwrap_err(),
            "the agent is stopped — start it first"
        );
        server.join().unwrap();
    }
}
