//! The AI proxy's Claude accounts, here and on the connected machines: signing
//! in once in the browser, copying the token to every machine's proxy, choosing
//! the account each one uses, and telling the agents that stopped at the usage
//! limit to continue. The accounts themselves are the proxy's (`okena-ai`). See
//! `docs/reference/ai-proxy.md`.

use std::net::{IpAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use futures::future::join_all;
use okena_core::ai_proxy::{AiAccountRule, AiProxyCommand, AiProxyStatus, Secret};
use okena_core::api::{ActionRequest, CommandResult};
use okena_core::claude_accounts::{
    ClaudeAccountsCommand, ClaudeAccountsPeer, ClaudeAccountsState, ClaudeSignIn, stopped_at_limit,
};
use okena_core::keys::SpecialKey;
use okena_remote_server::bridge::{BridgeMessage, BridgeSender, RemoteCommand};
use okena_transport::RemoteConnectionConfig;
use okena_workspace::persistence::AppSettings;
use parking_lot::Mutex;
use tokio::sync::oneshot;

/// A peer may have to start its proxy first.
const PEER_TIMEOUT: Duration = Duration::from_secs(25);
/// Between the words and Enter, so `claude` takes them as typed, not pasted.
const SUBMIT_DELAY: Duration = Duration::from_millis(300);
/// Lets the person see the switch before the agents move.
const CONTINUE_DELAY: Duration = Duration::from_secs(1);
/// How long the result of a sign-in is still told.
const SIGN_IN_TOLD: Duration = Duration::from_secs(60);

/// A sign-in in the browser. One at a time: the page belongs to one person.
struct SignIn {
    step: ClaudeSignIn,
    changed: Instant,
    cancelled: Arc<AtomicBool>,
}

struct Context {
    settings: Arc<Mutex<AppSettings>>,
    activity: Arc<crate::agent_activity::AgentActivityTracker>,
    bridge: BridgeSender,
    ai_proxy_poll: crate::ai_proxy::AiProxyPoll,
    /// Counts switches: a newer one replaces a continue still waiting.
    switches: AtomicU64,
    sign_in: Mutex<Option<SignIn>>,
}

static CONTEXT: OnceLock<Context> = OnceLock::new();

pub(crate) fn init(
    settings: Arc<Mutex<AppSettings>>,
    activity: Arc<crate::agent_activity::AgentActivityTracker>,
    bridge: BridgeSender,
    ai_proxy_poll: crate::ai_proxy::AiProxyPoll,
) {
    let _ = CONTEXT.set(Context {
        settings,
        activity,
        bridge,
        ai_proxy_poll,
        switches: AtomicU64::new(0),
        sign_in: Mutex::new(None),
    });
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("account task failed: {e}"))?
}

/// One command to this machine's proxy, which starts if it does not run.
async fn proxy(ctx: &Context, command: AiProxyCommand) -> Result<AiProxyStatus, String> {
    let changes = crate::ai_proxy::changes_accounts(&command);
    let state = crate::ai_proxy::execute(command).await;
    if changes {
        ctx.ai_proxy_poll.refresh();
    }
    match (state.failure, state.status) {
        (Some(failure), _) => Err(failure),
        (None, Some(status)) => Ok(status),
        (None, None) => Err("the AI proxy did not answer".into()),
    }
}

pub async fn handle(command: ClaudeAccountsCommand) -> Result<ClaudeAccountsState, String> {
    let ctx = CONTEXT.get().ok_or("the daemon is still starting")?;
    let mut messages = Vec::new();
    let mut with_peers = false;
    // On another machine: that one's daemon does it.
    if let Some((machine, there)) = for_machine(&command) {
        let conn = find_peer(&machine).await?;
        let reply = ask(&conn, there)
            .await
            .map_err(|e| format!("{}: {e}", conn.name))?;
        messages.extend(reply.messages.iter().map(|m| format!("{}: {m}", conn.name)));
        return state(ctx, true, messages).await;
    }
    match command {
        ClaudeAccountsCommand::Status { peers } => with_peers = peers,
        ClaudeAccountsCommand::SignIn { label, account_id } => {
            let status = proxy(ctx, AiProxyCommand::Status).await?;
            let label = match &account_id {
                Some(id) => status
                    .accounts
                    .iter()
                    .find(|a| a.id == *id && a.token_ends_ms.is_some())
                    .map(|a| a.label.clone())
                    .ok_or("that account cannot get a new token")?,
                None => free_label(&status, &label.unwrap_or_default())?,
            };
            start_sign_in(ctx, account_id, label);
        }
        ClaudeAccountsCommand::CancelSignIn => {
            if let Some(sign_in) = ctx.sign_in.lock().take() {
                sign_in.cancelled.store(true, Ordering::SeqCst);
            }
        }
        ClaudeAccountsCommand::AddToken {
            id,
            label,
            token,
            made_ms,
            share,
        } => {
            messages = save_token(ctx, id, label, token, made_ms, share).await?;
            with_peers = share;
        }
        ClaudeAccountsCommand::ShareAll => {
            let tokens = crate::ai_proxy::long_lived_tokens().await?;
            let peers = peers().await;
            for t in tokens {
                let add = ClaudeAccountsCommand::AddToken {
                    id: Some(t.id),
                    label: t.label,
                    token: t.token,
                    made_ms: Some(t.made_ms),
                    share: false,
                };
                messages.extend(tell_peers(&peers, &add).await);
            }
            with_peers = true;
        }
        ClaudeAccountsCommand::Remove {
            account_id,
            everywhere,
            ..
        } => {
            let status = proxy(ctx, AiProxyCommand::Status).await?;
            let id = resolve(&status, &account_id)?;
            let remove = AiProxyCommand::RemoveAccount {
                account_id: id.clone(),
            };
            proxy(ctx, remove).await?;
            messages.push("Removed.".into());
            with_peers = everywhere;
            if everywhere {
                let remove = ClaudeAccountsCommand::Remove {
                    account_id: id,
                    machine: None,
                    everywhere: false,
                };
                messages.extend(tell_peers(&peers().await, &remove).await);
            }
        }
        ClaudeAccountsCommand::Use {
            account_id,
            everywhere,
            ..
        } => {
            let status = proxy(ctx, AiProxyCommand::Status).await?;
            let id = resolve(&status, &account_id)?;
            let use_it = AiProxyCommand::UseAccount {
                account_id: id.clone(),
            };
            let status = proxy(ctx, use_it).await?;
            let name = status.accounts.iter().find(|a| a.id == id);
            let name = name.map_or(account_id.as_str(), |a| a.label.as_str());
            messages.push(format!("Now using `{name}`."));
            if !ctx.settings.lock().ai_proxy_enabled {
                messages.push("The AI proxy is off here, so terminals do not use it yet.".into());
            }
            messages.extend(continue_stopped(ctx).await);
            with_peers = everywhere;
            if everywhere {
                let use_it = ClaudeAccountsCommand::Use {
                    account_id: id,
                    machine: None,
                    everywhere: false,
                };
                messages.extend(tell_peers(&peers().await, &use_it).await);
            }
        }
        ClaudeAccountsCommand::Route { enabled, .. } => {
            local(
                ctx,
                ActionRequest::SetSettings {
                    patch: serde_json::json!({ "ai_proxy_enabled": enabled }),
                },
            )
            .await?;
            messages.push(if enabled {
                "New terminals use the AI proxy.".into()
            } else {
                "New terminals use claude's own login.".into()
            });
        }
    }
    state(ctx, with_peers, messages).await
}

/// The machine a command names, and the command as that machine gets it.
fn for_machine(command: &ClaudeAccountsCommand) -> Option<(String, ClaudeAccountsCommand)> {
    let mut there = command.clone();
    let machine = match &mut there {
        ClaudeAccountsCommand::Use { machine, .. }
        | ClaudeAccountsCommand::Remove { machine, .. }
        | ClaudeAccountsCommand::Route { machine, .. } => machine.take()?,
        _ => return None,
    };
    Some((machine, there))
}

async fn state(
    ctx: &Context,
    with_peers: bool,
    messages: Vec<String>,
) -> Result<ClaudeAccountsState, String> {
    let read_peers = async {
        if with_peers {
            join_all(peers().await.into_iter().map(peer_accounts)).await
        } else {
            Vec::new()
        }
    };
    let (status, peers) = tokio::join!(proxy(ctx, AiProxyCommand::Status), read_peers);
    let status = status?;
    Ok(ClaudeAccountsState {
        preferred: status
            .routing
            .default
            .accounts
            .iter()
            .filter(|(_, rule)| **rule == AiAccountRule::Prefer)
            .map(|(id, _)| id.clone())
            .collect(),
        accounts: status.accounts,
        routed: ctx.settings.lock().ai_proxy_enabled,
        peers,
        sign_in: ctx
            .sign_in
            .lock()
            .as_ref()
            .filter(|s| s.step.running() || s.changed.elapsed() < SIGN_IN_TOLD)
            .map(|s| s.step.clone()),
        messages,
    })
}

/// Save a token here and, with `share`, on every connected machine under the
/// same id. Returns what to tell the person.
async fn save_token(
    ctx: &'static Context,
    id: Option<String>,
    label: String,
    token: Secret,
    made_ms: Option<i64>,
    share: bool,
) -> Result<Vec<String>, String> {
    let id = match id {
        Some(id) => id,
        None => okena_core::ai_proxy::random_token().map_err(|e| e.to_string())?,
    };
    let add = AiProxyCommand::AddToken {
        id: Some(id.clone()),
        label: label.clone(),
        token: token.clone(),
        made_ms,
    };
    proxy(ctx, add).await?;
    let mut messages = vec![format!("Saved `{}`.", label.trim())];
    messages.extend(continue_stopped(ctx).await);
    if share {
        let add = ClaudeAccountsCommand::AddToken {
            id: Some(id),
            label,
            token,
            made_ms,
            share: false,
        };
        messages.extend(tell_peers(&peers().await, &add).await);
    }
    Ok(messages)
}

/// `label`, or the first free numbered name when it is empty. Fails when an
/// account has it already, so a sign-in is not done for nothing.
fn free_label(status: &AiProxyStatus, label: &str) -> Result<String, String> {
    let taken = |label: &str| {
        status
            .accounts
            .iter()
            .any(|a| a.label.eq_ignore_ascii_case(label))
    };
    let label = label.trim();
    if !label.is_empty() {
        return if taken(label) {
            Err(format!("there is already an account named `{label}`"))
        } else {
            Ok(label.to_string())
        };
    }
    let first = status.accounts.len() + 1;
    (first..)
        .map(|n| format!("Account {n}"))
        .find(|name| !taken(name))
        .ok_or_else(|| "give the account a name".into())
}

/// The id of the account `spec` names by id or label.
fn resolve(status: &AiProxyStatus, spec: &str) -> Result<String, String> {
    let spec = spec.trim();
    let accounts = &status.accounts;
    accounts
        .iter()
        .find(|a| a.id == spec)
        .or_else(|| accounts.iter().find(|a| a.label.eq_ignore_ascii_case(spec)))
        .map(|a| a.id.clone())
        .ok_or_else(|| format!("no Claude account `{spec}`"))
}

/// Let `claude` make a token for the account the person signs in to, and save
/// it as `label`. Replaces a sign-in still waiting.
fn start_sign_in(ctx: &'static Context, account_id: Option<String>, label: String) {
    let cancelled = Arc::new(AtomicBool::new(false));
    let before = ctx.sign_in.lock().replace(SignIn {
        step: ClaudeSignIn::Starting,
        changed: Instant::now(),
        cancelled: cancelled.clone(),
    });
    if let Some(before) = before {
        before.cancelled.store(true, Ordering::SeqCst);
    }
    // A sign-in that was replaced or given up has nothing to say any more.
    let mine = cancelled.clone();
    let step = move |step: ClaudeSignIn| {
        if let Some(current) = ctx.sign_in.lock().as_mut()
            && Arc::ptr_eq(&current.cancelled, &mine)
        {
            current.step = step;
            current.changed = Instant::now();
        }
    };
    tokio::spawn(async move {
        let (flag, waiting) = (cancelled.clone(), step.clone());
        let token = blocking(move || {
            crate::claude_sign_in::sign_in("claude", &flag, |url| {
                waiting(ClaudeSignIn::Waiting { url });
            })
        })
        .await;
        if cancelled.load(Ordering::SeqCst) {
            return;
        }
        step(ClaudeSignIn::Saving);
        let saved = match token {
            Ok(token) => save_signed_in(ctx, account_id, label, token).await,
            Err(e) => Err(e),
        };
        step(match saved {
            Ok(messages) => ClaudeSignIn::Saved { messages },
            Err(error) => {
                log::warn!("[claude-accounts] sign-in failed: {error}");
                ClaudeSignIn::Failed { error }
            }
        });
    });
}

async fn save_signed_in(
    ctx: &'static Context,
    account_id: Option<String>,
    label: String,
    token: Secret,
) -> Result<Vec<String>, String> {
    let label = if account_id.is_some() {
        label
    } else {
        // The name can be taken since the sign-in began; that must not cost
        // the person the sign-in.
        let status = proxy(ctx, AiProxyCommand::Status).await?;
        free_label(&status, &label).or_else(|_| free_label(&status, ""))?
    };
    save_token(ctx, account_id, label, token, None, true).await
}

/// Tell the agents that stopped at the usage limit to continue, if an account
/// has room again. Returns what to tell the person.
async fn continue_stopped(ctx: &'static Context) -> Option<String> {
    let number = ctx.switches.fetch_add(1, Ordering::SeqCst) + 1;
    let status = proxy(ctx, AiProxyCommand::Status).await.ok()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    if !ctx.settings.lock().ai_proxy_enabled || !status.accounts.iter().any(|a| a.has_room(now)) {
        return None;
    }
    let stopped = stopped_terminals(ctx).await;
    if stopped.is_empty() {
        return None;
    }
    let count = stopped.len();
    tokio::spawn(async move {
        tokio::time::sleep(CONTINUE_DELAY).await;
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
    Some(format!(
        "Told {count} stopped agent{} to continue.",
        if count == 1 { "" } else { "s" }
    ))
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

async fn find_peer(machine: &str) -> Result<RemoteConnectionConfig, String> {
    peers()
        .await
        .into_iter()
        .find(|c| c.id == machine || c.name.eq_ignore_ascii_case(machine.trim()))
        .ok_or_else(|| format!("no connected machine named `{machine}`"))
}

async fn peer_accounts(conn: RemoteConnectionConfig) -> ClaudeAccountsPeer {
    let reply = ask(&conn, ClaudeAccountsCommand::Status { peers: false }).await;
    let (state, error) = match reply {
        Ok(state) => (state, None),
        Err(e) => (ClaudeAccountsState::default(), Some(e)),
    };
    ClaudeAccountsPeer {
        connection_id: conn.id,
        name: conn.name,
        accounts: state.accounts,
        preferred: state.preferred,
        routed: state.routed,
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
                    "its okena is too old to share Claude accounts; update it".to_string()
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

    fn status(labels: &[&str]) -> AiProxyStatus {
        let accounts: Vec<_> = labels
            .iter()
            .map(|label| {
                serde_json::json!({
                    "id": format!("id-{label}"), "label": label, "enabled": true,
                    "needs_login": false, "requests": 0,
                })
            })
            .collect();
        AiProxyStatus {
            accounts: serde_json::from_value(accounts.into()).expect("accounts"),
            ..AiProxyStatus::default()
        }
    }

    #[test]
    fn an_unnamed_account_gets_a_free_name_and_a_taken_one_is_refused() {
        assert_eq!(free_label(&status(&[]), "").unwrap(), "Account 1");
        let status = status(&["Account 2"]);
        assert_eq!(free_label(&status, " ").unwrap(), "Account 3");
        assert_eq!(free_label(&status, " Work ").unwrap(), "Work");
        assert!(free_label(&status, "account 2").is_err());
        assert_eq!(resolve(&status, "account 2").unwrap(), "id-Account 2");
    }

    #[test]
    fn a_command_for_a_machine_reaches_it_as_its_own() {
        let use_it = |machine: Option<&str>| ClaudeAccountsCommand::Use {
            account_id: "a".into(),
            machine: machine.map(str::to_string),
            everywhere: false,
        };
        assert_eq!(
            for_machine(&use_it(Some("box"))),
            Some(("box".to_string(), use_it(None)))
        );
        assert_eq!(for_machine(&use_it(None)), None);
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
            made_ms: None,
            share: false,
        };
        let lines = tell_peers(&[conn("192.0.2.1", false)], &add).await;
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("not encrypted"), "{lines:?}");
    }
}
