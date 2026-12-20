//! Connections back to machines that share themselves through this daemon,
//! and fresh tokens on every saved connection (`docs/reference/remote.md`
//! § Calling back).
//!
//! A machine that links here (the relay's spoke) can be reached on its relay
//! port, but only with a token of its own. For each linked machine this
//! daemon has no connection to, it asks for a pairing code over the link,
//! pairs on the relay port and saves a connection (`relay-<name>`,
//! [`RemoteConnectionConfig::call_back`]). Everything that uses saved
//! connections then reaches that machine too: the orchestrator's session
//! tools, handover. What callers from here may do there is that machine's
//! `automations.orchestrator.remote_access`.
//!
//! Tokens expire 14 days after they were issued. Desktops and the CLI
//! refresh the ones they use; a daemon on a box nobody opens a desktop on
//! would lose its connections, so this daemon refreshes every saved token
//! that is due, too. A call-back token the machine no longer takes is
//! dropped and paired again.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use okena_remote_server::relay::{RelayHub, RelayedMachine};
use okena_transport::RemoteConnectionConfig;
use okena_transport::client::TOKEN_REFRESH_AGE_SECS;
use okena_transport::pair_code::{self, RefreshFailure};

/// How often linked machines and token ages are looked at.
const EVERY: Duration = Duration::from_secs(30);

/// How long after a failed pairing or refresh the next one is tried.
const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);

/// How long one refresh may take.
const REFRESH_TIMEOUT: Duration = Duration::from_secs(10);

/// Start the loop. Needs a tokio runtime.
pub(super) fn spawn() {
    tokio::spawn(async {
        let mut tried = Tried::default();
        loop {
            tick(&mut tried).await;
            tokio::time::sleep(EVERY).await;
        }
    });
}

/// When each pairing (by machine name) and refresh (by connection id) was
/// last tried and failed.
#[derive(Default)]
struct Tried {
    pairing: HashMap<String, Instant>,
    refresh: HashMap<String, Instant>,
}

fn recently(map: &HashMap<String, Instant>, key: &str) -> bool {
    map.get(key).is_some_and(|at| at.elapsed() < RETRY_AFTER)
}

async fn tick(tried: &mut Tried) {
    let connections = super::saved_connections().await;
    if let Some(hub) = okena_remote_server::relay::hub() {
        for step in plan(&hub.machines(), &connections) {
            run(&hub, step, tried).await;
        }
    }
    let now = now_unix();
    for config in connections.iter().filter(|c| refresh_due(c, now)) {
        if recently(&tried.refresh, &config.id) {
            continue;
        }
        match pair_code::refresh_token(config, REFRESH_TIMEOUT).await {
            Ok(token) => {
                tried.refresh.remove(&config.id);
                let id = config.id.clone();
                save(move |conns| {
                    if let Some(c) = conns.iter_mut().find(|c| c.id == id) {
                        c.saved_token = Some(token);
                        c.token_obtained_at = Some(now_unix());
                    }
                })
                .await;
                log::info!("[machines] refreshed the token for {}", config.name);
            }
            Err(RefreshFailure::Rejected) if config.call_back_of().is_some() => {
                // Paired again on the next tick, while the machine is linked.
                let id = config.id.clone();
                save(move |conns| {
                    if let Some(c) = conns.iter_mut().find(|c| c.id == id) {
                        c.saved_token = None;
                        c.token_obtained_at = None;
                    }
                })
                .await;
                log::info!(
                    "[relay] {} no longer takes this machine's token: pairing again",
                    config.name
                );
            }
            Err(failure) => {
                tried.refresh.insert(config.id.clone(), Instant::now());
                let why = match failure {
                    RefreshFailure::Rejected => "it no longer takes this token: pair again".into(),
                    RefreshFailure::Failed(e) => e,
                };
                log::warn!("[machines] could not refresh the token for {}: {why}", config.name);
            }
        }
    }
}

/// What to do about one linked machine.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    /// Pair with it and save (or complete) its call-back connection.
    Pair { name: String },
    /// Its call-back connection names an old port: move it to `port`.
    Move { id: String, port: u16 },
}

/// The steps that give every linked machine a working call-back
/// connection. A machine this daemon has a connection of another kind to,
/// under the same name, is left alone: it is reached already.
fn plan(machines: &[RelayedMachine], connections: &[RemoteConnectionConfig]) -> Vec<Step> {
    let mut steps = Vec::new();
    for machine in machines.iter().filter(|m| m.connected) {
        let existing = connections
            .iter()
            .find(|c| c.call_back_of() == Some(machine.name.as_str()));
        match existing {
            Some(c) if c.saved_token.as_deref().is_none_or(str::is_empty) => {
                steps.push(Step::Pair {
                    name: machine.name.clone(),
                });
            }
            Some(c) if c.port != machine.port => steps.push(Step::Move {
                id: c.id.clone(),
                port: machine.port,
            }),
            Some(_) => {}
            None => {
                let reached_otherwise = connections.iter().any(|c| {
                    c.call_back_of().is_none() && c.name.eq_ignore_ascii_case(&machine.name)
                });
                if !reached_otherwise {
                    steps.push(Step::Pair {
                        name: machine.name.clone(),
                    });
                }
            }
        }
    }
    steps
}

async fn run(hub: &RelayHub, step: Step, tried: &mut Tried) {
    match step {
        Step::Move { id, port } => {
            save(move |conns| {
                if let Some(c) = conns.iter_mut().find(|c| c.id == id) {
                    c.port = port;
                }
            })
            .await;
        }
        Step::Pair { name } => {
            if recently(&tried.pairing, &name) {
                return;
            }
            match hub.pair_through(&name).await {
                Ok(back) => {
                    tried.pairing.remove(&name);
                    let config = RemoteConnectionConfig::call_back(
                        &name,
                        back.host,
                        back.port,
                        back.paired.token,
                        now_unix(),
                        back.paired.tls,
                        back.paired.fingerprint,
                    );
                    save(move |conns| upsert(conns, config)).await;
                    log::info!(
                        "[relay] paired back with {name}: this machine reaches it through its link now"
                    );
                }
                Err(e) => {
                    tried.pairing.insert(name.clone(), Instant::now());
                    log::warn!("[relay] could not pair back with {name}: {e}");
                }
            }
        }
    }
}

/// Put `config` in place of the connection with its id, or add it.
fn upsert(conns: &mut Vec<RemoteConnectionConfig>, config: RemoteConnectionConfig) {
    match conns.iter_mut().find(|c| c.id == config.id) {
        Some(slot) => *slot = config,
        None => conns.push(config),
    }
}

/// Whether `config`'s token should be refreshed now: a remote connection
/// with a token at least [`TOKEN_REFRESH_AGE_SECS`] old, or of unknown age.
fn refresh_due(config: &RemoteConnectionConfig, now: i64) -> bool {
    config.local_endpoint.is_none()
        && config.saved_token.as_deref().is_some_and(|t| !t.is_empty())
        && config
            .token_obtained_at
            .is_none_or(|at| now.saturating_sub(at) >= TOKEN_REFRESH_AGE_SECS)
}

async fn save<F>(update: F)
where
    F: FnOnce(&mut Vec<RemoteConnectionConfig>) + Send + 'static,
{
    let result = tokio::task::spawn_blocking(move || {
        okena_workspace::settings::update_remote_connections(update)
    })
    .await;
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => log::warn!("[machines] could not save the connections: {e}"),
        Err(e) => log::warn!("[machines] could not save the connections: {e}"),
    }
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linked(name: &str, port: u16, connected: bool) -> RelayedMachine {
        RelayedMachine {
            name: name.into(),
            port,
            connected,
        }
    }

    fn saved(id: &str, name: &str, port: u16, token: Option<&str>) -> RemoteConnectionConfig {
        let mut c: RemoteConnectionConfig = serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "host": "127.0.0.1", "port": port,
        }))
        .unwrap();
        c.saved_token = token.map(str::to_string);
        c
    }

    #[test]
    fn a_linked_machine_without_a_connection_is_paired_with() {
        let steps = plan(&[linked("laptop", 44101, true)], &[]);
        assert_eq!(steps, [Step::Pair { name: "laptop".into() }]);
    }

    #[test]
    fn an_unlinked_machine_is_left_until_it_links() {
        assert!(plan(&[linked("laptop", 44101, false)], &[]).is_empty());
    }

    #[test]
    fn a_working_call_back_is_kept_and_one_without_a_token_paired_again() {
        let machines = [linked("laptop", 44101, true), linked("desk", 44102, true)];
        let conns = [
            saved("relay-laptop", "laptop", 44101, Some("t")),
            saved("relay-desk", "desk", 44102, None),
        ];
        assert_eq!(plan(&machines, &conns), [Step::Pair { name: "desk".into() }]);
    }

    #[test]
    fn a_call_back_on_an_old_port_moves() {
        let steps = plan(
            &[linked("laptop", 44105, true)],
            &[saved("relay-laptop", "laptop", 44101, Some("t"))],
        );
        assert_eq!(
            steps,
            [Step::Move {
                id: "relay-laptop".into(),
                port: 44105
            }]
        );
    }

    #[test]
    fn a_machine_reached_another_way_gets_no_second_connection() {
        let steps = plan(
            &[linked("laptop", 44101, true)],
            &[saved("6f1c-uuid", "Laptop", 19100, Some("t"))],
        );
        assert!(steps.is_empty());
    }

    #[test]
    fn upsert_replaces_by_id() {
        let mut conns = vec![saved("relay-laptop", "laptop", 1, None), saved("x", "x", 2, None)];
        upsert(&mut conns, saved("relay-laptop", "laptop", 3, Some("t")));
        assert_eq!(conns.len(), 2);
        assert_eq!((conns[0].port, conns[0].saved_token.as_deref()), (3, Some("t")));
        upsert(&mut conns, saved("relay-desk", "desk", 4, Some("t")));
        assert_eq!(conns.len(), 3);
    }

    #[test]
    fn tokens_are_refreshed_once_three_days_old_or_of_unknown_age() {
        let now = 10 * 24 * 3600;
        let mut c = saved("a", "a", 1, Some("t"));
        c.token_obtained_at = Some(now - TOKEN_REFRESH_AGE_SECS + 60);
        assert!(!refresh_due(&c, now));
        c.token_obtained_at = Some(now - TOKEN_REFRESH_AGE_SECS);
        assert!(refresh_due(&c, now));
        c.token_obtained_at = None;
        assert!(refresh_due(&c, now));
        c.saved_token = None;
        assert!(!refresh_due(&c, now));
        let mut local = saved("b", "b", 1, Some("t"));
        local.local_endpoint = Some(okena_transport::LocalEndpoint::UnixSocket {
            path: "/tmp/okena.sock".into(),
        });
        assert!(!refresh_due(&local, now));
    }
}
