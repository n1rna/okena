//! Switching `claude` between saved accounts, here and on connected machines,
//! and telling the agents that stopped at the usage limit to continue. The
//! login itself is replaced in `okena_agent_usage::claude_login`. See
//! `docs/reference/claude-accounts.md`.

use std::net::{IpAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures::future::join_all;
use okena_agent_usage::claude_login::{ClaudeLoginStore, KEYCHAIN_SETTLE};
use okena_core::api::{ActionRequest, CommandResult};
use okena_core::claude_accounts::{
    ClaudeAccountsCommand, ClaudeAccountsPeer, ClaudeAccountsState, Secret, stopped_at_limit,
};
use okena_core::keys::SpecialKey;
use okena_remote_server::bridge::{BridgeMessage, BridgeSender, RemoteCommand};
use okena_transport::RemoteConnectionConfig;
use okena_workspace::persistence::AppSettings;
use parking_lot::Mutex;
use tokio::sync::oneshot;

/// A peer may wait for its `claude` to finish renewing its login.
const PEER_TIMEOUT: Duration = Duration::from_secs(25);
/// Between the words and Enter, so `claude` takes them as typed, not pasted.
const SUBMIT_DELAY: Duration = Duration::from_millis(300);

struct Context {
    settings: Arc<Mutex<AppSettings>>,
    activity: Arc<crate::agent_activity::AgentActivityTracker>,
    bridge: BridgeSender,
    /// Counts switches: a newer one replaces a continue still waiting.
    switches: AtomicU64,
}

static CONTEXT: OnceLock<Context> = OnceLock::new();

pub fn init(
    settings: Arc<Mutex<AppSettings>>,
    activity: Arc<crate::agent_activity::AgentActivityTracker>,
    bridge: BridgeSender,
) {
    let _ = CONTEXT.set(Context {
        settings,
        activity,
        bridge,
        switches: AtomicU64::new(0),
    });
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("account task failed: {e}"))?
}

pub async fn handle(command: ClaudeAccountsCommand) -> Result<ClaudeAccountsState, String> {
    let ctx = CONTEXT.get().ok_or("the daemon is still starting")?;
    let settings = ctx.settings.clone();
    let store = blocking(move || {
        let settings = settings.lock().clone();
        Ok(ClaudeLoginStore::new(
            &okena_workspace::claude_env::resolve_claude_dir(&settings),
        ))
    })
    .await?;

    let mut messages = Vec::new();
    let mut continuing = 0;
    let mut with_peers = true;
    match command {
        ClaudeAccountsCommand::Status { peers } => with_peers = peers,
        ClaudeAccountsCommand::AddToken {
            id,
            label,
            token,
            share,
        } => {
            let s = store.clone();
            let (name, secret) = (label.clone(), token.0.clone());
            let id = blocking(move || s.add_token(id.as_deref(), &name, &secret)).await?;
            messages.push(format!("Saved `{}`.", label.trim()));
            with_peers = share;
            if share {
                let add = ClaudeAccountsCommand::AddToken {
                    id: Some(id),
                    label,
                    token,
                    share: false,
                };
                messages.extend(tell_peers(&peers().await, &add).await);
            }
        }
        ClaudeAccountsCommand::SaveCurrent { label } => {
            let s = store.clone();
            blocking(move || s.save_current(&label)).await?;
        }
        ClaudeAccountsCommand::ShareAll => {
            let s = store.clone();
            let tokens = blocking(move || s.tokens()).await?;
            let peers = peers().await;
            for (id, label, token) in tokens {
                let add = ClaudeAccountsCommand::AddToken {
                    id: Some(id),
                    label,
                    token: Secret(token),
                    share: false,
                };
                messages.extend(tell_peers(&peers, &add).await);
            }
        }
        ClaudeAccountsCommand::Remove {
            account_id,
            everywhere,
        } => {
            let s = store.clone();
            let id = resolve(&store, &account_id).await?;
            let here = id.clone();
            blocking(move || s.remove(&here)).await?;
            with_peers = everywhere;
            if everywhere {
                let remove = ClaudeAccountsCommand::Remove {
                    account_id: id,
                    everywhere: false,
                };
                messages.extend(tell_peers(&peers().await, &remove).await);
            }
        }
        ClaudeAccountsCommand::Use {
            account_id,
            machine,
            everywhere,
            continue_agents,
        } => {
            // A name is looked up here first, so it means the same account on
            // every machine; one only the other machine knows goes as given.
            let account = match resolve(&store, &account_id).await {
                Ok(id) => id,
                Err(e) if machine.is_none() => return Err(e),
                Err(_) => account_id,
            };
            let on_peer = ClaudeAccountsCommand::Use {
                account_id: account.clone(),
                machine: None,
                everywhere: false,
                continue_agents,
            };
            if let Some(machine) = machine {
                let conn = peers()
                    .await
                    .into_iter()
                    .find(|c| c.id == machine || c.name.eq_ignore_ascii_case(machine.trim()))
                    .ok_or_else(|| format!("no connected machine named `{machine}`"))?;
                let reply = ask(&conn, on_peer)
                    .await
                    .map_err(|e| format!("{}: {e}", conn.name))?;
                messages.extend(reply.messages.iter().map(|m| format!("{}: {m}", conn.name)));
            } else {
                continuing = switch(ctx, &store, &account, continue_agents, &mut messages).await?;
                with_peers = everywhere;
                if everywhere {
                    messages.extend(tell_peers(&peers().await, &on_peer).await);
                }
            }
        }
    }

    let s = store.clone();
    let (accounts, unsaved_login) = blocking(move || s.list()).await?;
    let proxied = ctx.settings.lock().ai_proxy_enabled;
    Ok(ClaudeAccountsState {
        accounts,
        unsaved_login,
        proxied,
        continuing,
        peers: if with_peers {
            join_all(peers().await.into_iter().map(peer_accounts)).await
        } else {
            Vec::new()
        },
        messages,
    })
}

/// The id of the saved account `spec` names by id or label.
async fn resolve(store: &ClaudeLoginStore, spec: &str) -> Result<String, String> {
    let store = store.clone();
    let spec = spec.trim().to_string();
    blocking(move || {
        let (accounts, _) = store.list()?;
        accounts
            .iter()
            .find(|a| a.id == spec)
            .or_else(|| {
                accounts
                    .iter()
                    .find(|a| a.label.eq_ignore_ascii_case(&spec))
            })
            .map(|a| a.id.clone())
            .ok_or_else(|| format!("no saved Claude account `{spec}`"))
    })
    .await
}

/// Switch this machine, and start the agents that stopped at the limit again
/// once their `claude` sees the new login. Returns how many.
async fn switch(
    ctx: &'static Context,
    store: &ClaudeLoginStore,
    account: &str,
    continue_agents: bool,
    messages: &mut Vec<String>,
) -> Result<usize, String> {
    let (s, id) = (store.clone(), account.to_string());
    let switched = blocking(move || s.switch(&id)).await?;
    let number = ctx.switches.fetch_add(1, Ordering::SeqCst) + 1;
    messages.push(if switched {
        "Switched.".into()
    } else {
        "claude already runs on that account.".into()
    });
    if !continue_agents {
        return Ok(0);
    }
    let stopped = stopped_terminals(ctx).await;
    if stopped.is_empty() {
        return Ok(0);
    }
    let wait = if store.settles_slowly() {
        KEYCHAIN_SETTLE
    } else {
        Duration::from_secs(1)
    };
    let count = stopped.len();
    messages.push(format!(
        "{count} stopped agent{} will continue in about {} s.",
        if count == 1 { "" } else { "s" },
        wait.as_secs()
    ));
    tokio::spawn(async move {
        tokio::time::sleep(wait).await;
        for terminal in stopped {
            if ctx.switches.load(Ordering::SeqCst) != number {
                return;
            }
            // Somebody may have picked it up, or started typing, meanwhile.
            if at_limit(ctx, &terminal).await
                && let Err(e) = tell_to_continue(ctx, &terminal).await
            {
                log::warn!("[claude-accounts] could not continue {terminal}: {e}");
            }
        }
    });
    Ok(count)
}

/// The terminals whose `claude` waits at the usage limit.
async fn stopped_terminals(ctx: &Context) -> Vec<String> {
    let mut stopped = Vec::new();
    for (terminal, agent) in ctx.activity.terminal_agents() {
        if agent == "claude" && at_limit(ctx, &terminal).await {
            stopped.push(terminal);
        }
    }
    stopped
}

async fn at_limit(ctx: &Context, terminal: &str) -> bool {
    let screen = local(
        ctx,
        ActionRequest::ReadContent {
            terminal_id: terminal.to_string(),
            scrollback: None,
        },
    )
    .await;
    matches!(screen, Ok(Some(value)) if value["content"].as_str().is_some_and(stopped_at_limit))
}

async fn tell_to_continue(ctx: &Context, terminal: &str) -> Result<(), String> {
    local(
        ctx,
        ActionRequest::SendText {
            terminal_id: terminal.to_string(),
            text: "continue".into(),
        },
    )
    .await?;
    tokio::time::sleep(SUBMIT_DELAY).await;
    local(
        ctx,
        ActionRequest::SendSpecialKey {
            terminal_id: terminal.to_string(),
            key: SpecialKey::Enter,
        },
    )
    .await
    .map(|_| ())
}

async fn local(ctx: &Context, action: ActionRequest) -> Result<Option<serde_json::Value>, String> {
    let (reply, answer) = oneshot::channel();
    ctx.bridge
        .send(BridgeMessage {
            command: RemoteCommand::Action(action),
            reply: Some(reply),
        })
        .await
        .map_err(|_| "the daemon is shutting down".to_string())?;
    match answer.await {
        Ok(CommandResult::Ok(value)) => Ok(value),
        Ok(CommandResult::Err(e)) => Err(e),
        Ok(other) => Err(format!("unexpected answer: {other:?}")),
        Err(_) => Err("no answer from the daemon".into()),
    }
}

/// The connected machines, never this one.
async fn peers() -> Vec<RemoteConnectionConfig> {
    tokio::task::spawn_blocking(|| okena_workspace::settings::load_settings().remote_connections)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c.id != okena_transport::client::LOCAL_DAEMON_CONNECTION_ID)
        .collect()
}

async fn peer_accounts(conn: RemoteConnectionConfig) -> ClaudeAccountsPeer {
    let reply = ask(&conn, ClaudeAccountsCommand::Status { peers: false }).await;
    let (accounts, error) = match reply {
        Ok(state) => (state.accounts, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    ClaudeAccountsPeer {
        connection_id: conn.id,
        name: conn.name,
        accounts,
        error,
    }
}

/// Send `command` to every peer; one line for each that has something to say.
async fn tell_peers(
    peers: &[RemoteConnectionConfig],
    command: &ClaudeAccountsCommand,
) -> Vec<String> {
    let replies = join_all(peers.iter().map(|conn| ask(conn, command.clone()))).await;
    peers
        .iter()
        .zip(replies)
        .flat_map(|(conn, reply)| match reply {
            Ok(state) => state
                .messages
                .iter()
                .map(|m| format!("{}: {m}", conn.name))
                .collect(),
            Err(e) => vec![format!("{}: {e}", conn.name)],
        })
        .collect()
}

async fn ask(
    conn: &RemoteConnectionConfig,
    command: ClaudeAccountsCommand,
) -> Result<ClaudeAccountsState, String> {
    let conn = conn.clone();
    blocking(move || {
        if matches!(command, ClaudeAccountsCommand::AddToken { .. }) && !private_route(&conn) {
            return Err(
                "not sent: the connection is not encrypted. Turn on TLS for it, or reach the \
                 machine over SSH or Tailscale."
                    .into(),
            );
        }
        let client = crate::handover::remote_client_from_config(conn)?;
        let reply = client
            .post_action_with_timeout(
                ActionRequest::ClaudeAccounts { request: command },
                PEER_TIMEOUT,
            )
            .map_err(|e| {
                if e.contains("unknown variant") {
                    "its okena is too old for Claude accounts; update it".to_string()
                } else {
                    e
                }
            })?
            .ok_or("it did not answer")?;
        serde_json::from_value(reply).map_err(|e| format!("unexpected answer: {e}"))
    })
    .await
}

/// Whether nobody on the way can read what goes over `conn`: TLS, this machine
/// (the near end of an SSH tunnel), or a Tailscale address.
fn private_route(conn: &RemoteConnectionConfig) -> bool {
    conn.tls
        || (conn.host.as_str(), conn.port)
            .to_socket_addrs()
            .is_ok_and(|addrs| {
                let addrs: Vec<IpAddr> = addrs.map(|a| a.ip()).collect();
                !addrs.is_empty() && addrs.iter().all(private_address)
            })
}

fn private_address(ip: &IpAddr) -> bool {
    match ip {
        // 100.64.0.0/10 and fd7a:115c:a1e0::/48 are Tailscale's.
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_loopback() || (a == 100 && (64..128).contains(&b))
        }
        IpAddr::V6(v6) => v6.is_loopback() || v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn(host: &str, tls: bool) -> RemoteConnectionConfig {
        serde_json::from_value(serde_json::json!({
            "id": "c1", "name": "box", "host": host, "port": 44100, "tls": tls,
        }))
        .expect("a connection")
    }

    #[test]
    fn a_token_only_goes_over_a_private_route() {
        for host in ["127.0.0.1", "::1", "100.101.102.103", "fd7a:115c:a1e0::1"] {
            assert!(private_route(&conn(host, false)), "{host}");
        }
        for host in ["192.168.1.20", "100.20.1.1", "8.8.8.8"] {
            assert!(!private_route(&conn(host, false)), "{host}");
            assert!(private_route(&conn(host, true)), "{host} over TLS");
        }
    }

    #[tokio::test]
    async fn an_unprotected_connection_is_refused_before_anything_is_sent() {
        let add = ClaudeAccountsCommand::AddToken {
            id: None,
            label: "Work".into(),
            token: Secret("sk-ant-oat01-x".into()),
            share: false,
        };
        let lines = tell_peers(&[conn("192.0.2.1", false)], &add).await;
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("not encrypted"), "{lines:?}");
    }
}
