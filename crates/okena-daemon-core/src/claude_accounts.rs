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
use okena_core::ai_proxy::{
    AiAccount, AiAccountRule, AiProxyCommand, AiProxyState, AiProxyStatus, AiRoutingPolicy, Secret,
};
use okena_core::api::{ActionRequest, CommandResult};
use okena_core::claude_accounts::{
    ClaudeAccountAccess, ClaudeAccountsCommand, ClaudeAccountsPeer, ClaudeAccountsState,
    ClaudeSignIn, stopped_at_limit,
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
    answered(state)
}

fn answered(state: AiProxyState) -> Result<AiProxyStatus, String> {
    match (state.failure, state.status) {
        (Some(failure), _) => Err(failure),
        (None, Some(status)) => Ok(status),
        (None, None) => Err("the AI proxy did not answer".into()),
    }
}

/// [`proxy`], on a connected machine when there is a `conn`. Any okena with an
/// AI proxy understands it, also one older than this module.
async fn proxy_at(
    ctx: &Context,
    conn: Option<&RemoteConnectionConfig>,
    command: AiProxyCommand,
) -> Result<AiProxyStatus, String> {
    let Some(conn) = conn else {
        return proxy(ctx, command).await;
    };
    answered(post(conn, ActionRequest::AiProxy { request: command }).await?)
}

pub async fn handle(command: ClaudeAccountsCommand) -> Result<ClaudeAccountsState, String> {
    let ctx = CONTEXT.get().ok_or("the daemon is still starting")?;
    let mut messages = Vec::new();
    // The machines to list in the reply: those the command was about.
    let mut listed = Vec::new();
    let command = match command {
        // The same as `Use`, which also tells stopped agents to continue.
        ClaudeAccountsCommand::SetAccess {
            account_id: Some(account_id),
            access: ClaudeAccountAccess::First,
            machine,
        } => ClaudeAccountsCommand::Use {
            account_id,
            machine,
            everywhere: false,
        },
        command => command,
    };
    // On another machine: that one's daemon does it.
    if let Some((machine, there)) = for_machine(&command) {
        let conn = find_peer(&machine).await?;
        let reply = ask(&conn, there)
            .await
            .map_err(|e| format!("{}: {e}", conn.name))?;
        messages.extend(reply.messages.iter().map(|m| format!("{}: {m}", conn.name)));
        return state(ctx, vec![conn], messages).await;
    }
    match command {
        ClaudeAccountsCommand::Status { peers: true } => listed = peers().await,
        ClaudeAccountsCommand::Status { peers: false } => {}
        ClaudeAccountsCommand::SignIn { label, account_id } => {
            let label = match &account_id {
                Some(id) => {
                    let (pools, _) = pools(ctx, peers().await).await?;
                    let account = find_in(&pools, id)?;
                    if account.token_ends_ms.is_none() {
                        return Err("that account cannot get a new token".into());
                    }
                    account.label.clone()
                }
                None => {
                    let status = proxy(ctx, AiProxyCommand::Status).await?;
                    free_label(&status, &label.unwrap_or_default())?
                }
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
            if share {
                listed = peers().await;
            }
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
            listed = peers;
        }
        ClaudeAccountsCommand::Share {
            account_id,
            machine,
        } => {
            let conn = find_peer(&machine).await?;
            let token = crate::ai_proxy::long_lived_tokens()
                .await?
                .into_iter()
                .find(|t| t.id == account_id)
                .ok_or("only accounts added with Add Account can be copied")?;
            let add = ClaudeAccountsCommand::AddToken {
                id: Some(token.id),
                label: token.label,
                token: token.token,
                made_ms: Some(token.made_ms),
                share: false,
            };
            listed = vec![conn];
            messages.extend(tell_peers(&listed, &add).await);
        }
        ClaudeAccountsCommand::SetAccess {
            account_id,
            access,
            machine,
        } => {
            let conn = match &machine {
                Some(machine) => Some(find_peer(machine).await?),
                None => None,
            };
            let at = |e: String| match &conn {
                Some(conn) => format!("{}: {e}", conn.name),
                None => e,
            };
            let status = proxy_at(ctx, conn.as_ref(), AiProxyCommand::Status)
                .await
                .map_err(at)?;
            for change in access_changes(&status, account_id.as_deref(), access)? {
                proxy_at(ctx, conn.as_ref(), change).await.map_err(at)?;
            }
            if conn.is_none() && access == ClaudeAccountAccess::Allow {
                messages.extend(continue_stopped(ctx).await);
            }
            listed = conn.into_iter().collect();
        }
        ClaudeAccountsCommand::Rename { account_id, label } => {
            listed = peers().await;
            messages = rename(ctx, listed.clone(), &account_id, &label).await?;
        }
        ClaudeAccountsCommand::Remove {
            account_id,
            everywhere,
            ..
        } => {
            if everywhere {
                listed = peers().await;
            }
            let (pools, unreachable) = pools(ctx, listed.clone()).await?;
            let account = find_in(&pools, &account_id)?;
            let remove = AiProxyCommand::RemoveAccount {
                account_id: account.id.clone(),
            };
            messages.push(format!("Removed “{}”.", account.label));
            messages.extend(tell_holders(ctx, &pools, &account.id, &remove).await);
            messages.extend(unreachable);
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
            messages.push(format!("Now using “{name}”."));
            if !ctx.settings.lock().ai_proxy_enabled {
                messages.push("The AI proxy is off here, so terminals do not use it yet.".into());
            }
            messages.extend(continue_stopped(ctx).await);
            if everywhere {
                listed = peers().await;
                let use_it = ClaudeAccountsCommand::Use {
                    account_id: id,
                    machine: None,
                    everywhere: false,
                };
                messages.extend(tell_peers(&listed, &use_it).await);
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
    state(ctx, listed, messages).await
}

/// What to tell a proxy so that `account_id`, or with `None` every account
/// added later, gets `access`.
fn access_changes(
    status: &AiProxyStatus,
    account_id: Option<&str>,
    access: ClaudeAccountAccess,
) -> Result<Vec<AiProxyCommand>, String> {
    let rule = match access {
        ClaudeAccountAccess::First => AiAccountRule::Prefer,
        ClaudeAccountAccess::Allow => AiAccountRule::Allow,
        ClaudeAccountAccess::Never => AiAccountRule::Forbid,
        ClaudeAccountAccess::Paused => {
            let account = find(&status.accounts, account_id.unwrap_or_default())?;
            return Ok(vec![AiProxyCommand::SetAccountEnabled {
                account_id: account.id.clone(),
                enabled: false,
            }]);
        }
    };
    let before = &status.routing.default;
    let mut policy = before.clone();
    let mut changes = Vec::new();
    match account_id {
        Some(id) => {
            let account = find(&status.accounts, id)?;
            policy.accounts.insert(account.id.clone(), rule);
            if !account.enabled {
                changes.push(AiProxyCommand::SetAccountEnabled {
                    account_id: account.id.clone(),
                    enabled: true,
                });
            }
        }
        None => {
            // The accounts there keep the rule they had.
            policy = AiRoutingPolicy {
                others: rule,
                accounts: status
                    .accounts
                    .iter()
                    .map(|a| (a.id.clone(), before.rule(&a.id)))
                    .collect(),
            };
        }
    }
    // The rule first: an account paused until now is not used in between.
    changes.insert(0, AiProxyCommand::SetDefaultPolicy { policy });
    Ok(changes)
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
    listed: Vec<RemoteConnectionConfig>,
    messages: Vec<String>,
) -> Result<ClaudeAccountsState, String> {
    let read_peers = join_all(listed.into_iter().map(peer_accounts));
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
    let mut messages = vec![format!("Saved “{}”.", label.trim())];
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
            Err(format!("there is already an account named “{label}”"))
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
    find(&status.accounts, spec).map(|a| a.id.clone())
}

fn find<'a>(accounts: &'a [AiAccount], spec: &str) -> Result<&'a AiAccount, String> {
    let spec = spec.trim();
    accounts
        .iter()
        .find(|a| a.id == spec)
        .or_else(|| accounts.iter().find(|a| a.label.eq_ignore_ascii_case(spec)))
        .ok_or_else(|| format!("no Claude account “{spec}”"))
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
    let Some(id) = account_id else {
        // The name can be taken since the sign-in began; that must not cost
        // the person the sign-in.
        let status = proxy(ctx, AiProxyCommand::Status).await?;
        let label = free_label(&status, &label).or_else(|_| free_label(&status, ""))?;
        return save_token(ctx, None, label, token, None, true).await;
    };
    // Only where the account is: it may have been removed elsewhere on purpose.
    let (pools, mut messages) = pools(ctx, peers().await).await?;
    let holders = holders(&pools, &id);
    // It may have another name by now, or be gone.
    let label = find_in(&pools, &id).map_or(label, |account| account.label.clone());
    let made_ms = None;
    if holders.is_empty() || holders.iter().any(|pool| pool.conn.is_none()) {
        let saved = save_token(
            ctx,
            Some(id.clone()),
            label.clone(),
            token.clone(),
            made_ms,
            false,
        );
        messages.splice(0..0, saved.await?);
    }
    let there: Vec<_> = holders
        .iter()
        .filter_map(|pool| pool.conn.clone())
        .collect();
    let add = ClaudeAccountsCommand::AddToken {
        id: Some(id),
        label,
        token,
        made_ms,
        share: false,
    };
    messages.extend(tell_peers(&there, &add).await);
    Ok(messages)
}

/// The accounts of one machine's proxy.
struct Pool {
    /// `None` for this machine.
    conn: Option<RemoteConnectionConfig>,
    status: AiProxyStatus,
}

/// This machine's pool and those of `conns`, and a line for each of these that
/// could not be read.
async fn pools(
    ctx: &Context,
    conns: Vec<RemoteConnectionConfig>,
) -> Result<(Vec<Pool>, Vec<String>), String> {
    let read = join_all(
        conns
            .iter()
            .map(|conn| proxy_at(ctx, Some(conn), AiProxyCommand::Status)),
    );
    let (here, there) = tokio::join!(proxy(ctx, AiProxyCommand::Status), read);
    let mut pools = vec![Pool {
        conn: None,
        status: here?,
    }];
    let mut unreachable = Vec::new();
    for (conn, status) in conns.into_iter().zip(there) {
        match status {
            Ok(status) => pools.push(Pool {
                conn: Some(conn),
                status,
            }),
            Err(e) => unreachable.push(format!("{}: {e}", conn.name)),
        }
    }
    Ok((pools, unreachable))
}

/// The account `spec` names, on the first machine that has it.
fn find_in<'a>(pools: &'a [Pool], spec: &str) -> Result<&'a AiAccount, String> {
    pools
        .iter()
        .find_map(|pool| find(&pool.status.accounts, spec).ok())
        .ok_or_else(|| format!("no Claude account “{}”", spec.trim()))
}

fn holders<'a>(pools: &'a [Pool], id: &str) -> Vec<&'a Pool> {
    pools
        .iter()
        .filter(|pool| pool.status.accounts.iter().any(|a| a.id == id))
        .collect()
}

/// Send `command` to every proxy that has the account; a line for each failure.
async fn tell_holders(
    ctx: &Context,
    pools: &[Pool],
    id: &str,
    command: &AiProxyCommand,
) -> Vec<String> {
    let holders = holders(pools, id);
    let told = holders
        .iter()
        .map(|pool| proxy_at(ctx, pool.conn.as_ref(), command.clone()));
    let told = join_all(told).await;
    let failed = holders.iter().zip(told);
    failed
        .filter_map(|(pool, reply)| Some(at(pool, &reply.err()?)))
        .collect()
}

fn at(pool: &Pool, error: &str) -> String {
    match &pool.conn {
        Some(conn) => format!("{}: {error}", conn.name),
        None => error.to_owned(),
    }
}

async fn rename(
    ctx: &Context,
    conns: Vec<RemoteConnectionConfig>,
    spec: &str,
    label: &str,
) -> Result<Vec<String>, String> {
    let label = label.trim();
    let (pools, unreachable) = pools(ctx, conns).await?;
    let id = find_in(&pools, spec)?.id.clone();
    let holders = holders(&pools, &id);
    check_new_label(&holders, &id, label)?;
    let command = AiProxyCommand::RenameAccount {
        account_id: id.clone(),
        label: label.to_owned(),
    };
    let mut messages = vec![format!("Renamed to “{label}”.")];
    for pool in holders {
        let conn = pool.conn.as_ref();
        let renamed = match proxy_at(ctx, conn, command.clone()).await {
            // An okena 0.30 cannot rename, but takes the name along with a token.
            Err(e) if is_too_old(&e) => rename_with_token(ctx, conn, &id, label).await,
            reply => reply.map(|_| ()),
        };
        if let Err(e) = renamed {
            messages.push(at(pool, &e));
        }
    }
    messages.extend(unreachable);
    Ok(messages)
}

/// Before any machine is told, so the account has one name everywhere.
fn check_new_label(holders: &[&Pool], id: &str, label: &str) -> Result<(), String> {
    if label.is_empty() {
        return Err("give the account a name".into());
    }
    let mut accounts = holders.iter().flat_map(|pool| &pool.status.accounts);
    if accounts.any(|a| a.id != id && a.label.eq_ignore_ascii_case(label)) {
        return Err(format!("there is already an account named “{label}”"));
    }
    Ok(())
}

async fn rename_with_token(
    ctx: &Context,
    conn: Option<&RemoteConnectionConfig>,
    id: &str,
    label: &str,
) -> Result<(), String> {
    let token = crate::ai_proxy::long_lived_tokens()
        .await?
        .into_iter()
        .find(|t| t.id == id)
        .ok_or(TOO_OLD)?;
    let (id, label) = (Some(token.id), label.to_owned());
    match conn {
        Some(conn) => {
            let add = ClaudeAccountsCommand::AddToken {
                id,
                label,
                token: token.token,
                made_ms: Some(token.made_ms),
                share: false,
            };
            ask(conn, add).await.map(|_| ())
        }
        None => {
            let add = AiProxyCommand::AddToken {
                id,
                label,
                token: token.token,
                made_ms: Some(token.made_ms),
            };
            proxy(ctx, add).await.map(|_| ())
        }
    }
}

/// What [`post`] says when the other okena does not know the command.
const TOO_OLD: &str = "its okena is too old for this; update it";

fn is_too_old(error: &str) -> bool {
    error == TOO_OLD || error.contains("unknown variant")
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
    // Its proxy knows the policy; `Status` of an okena 0.30 does not tell it.
    let (reply, proxy) = tokio::join!(
        ask(&conn, ClaudeAccountsCommand::Status { peers: false }),
        post::<AiProxyState>(
            &conn,
            ActionRequest::AiProxy {
                request: AiProxyCommand::Status,
            },
        ),
    );
    let policy = proxy.and_then(answered).map(|s| s.routing.default);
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
        error: error.or_else(|| policy.as_ref().err().cloned()),
        policy: policy.unwrap_or_default(),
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
    if matches!(command, ClaudeAccountsCommand::AddToken { .. }) {
        let route = conn.clone();
        blocking(move || {
            private_route(&route).then_some(()).ok_or_else(|| {
                "not sent: the connection is not encrypted. Turn on TLS for it, or reach the \
                 machine over SSH or Tailscale."
                    .into()
            })
        })
        .await?;
    }
    post(conn, ActionRequest::ClaudeAccounts { request: command }).await
}

/// One action to a connected machine's daemon.
async fn post<T: serde::de::DeserializeOwned + Send + 'static>(
    conn: &RemoteConnectionConfig,
    action: ActionRequest,
) -> Result<T, String> {
    let conn = conn.clone();
    blocking(move || {
        let client = crate::handover::remote_client_from_config(conn)?;
        let reply = client
            .post_action_with_timeout(action, PEER_TIMEOUT)
            .map_err(|e| {
                if e.contains("unknown variant") {
                    TOO_OLD.to_string()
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
    fn access_is_a_rule_of_the_default_policy_or_a_pause() {
        use ClaudeAccountAccess::*;
        let mut status = status(&["a", "b"]);
        status.accounts[0].enabled = false;
        let mut apply = |id: Option<&str>, access| {
            for change in access_changes(&status, id, access).unwrap() {
                match change {
                    AiProxyCommand::SetDefaultPolicy { policy } => status.routing.default = policy,
                    AiProxyCommand::SetAccountEnabled {
                        account_id,
                        enabled,
                    } => {
                        let accounts = &mut status.accounts;
                        let account = accounts.iter_mut().find(|a| a.id == account_id);
                        account.unwrap().enabled = enabled;
                    }
                    other => panic!("{other:?}"),
                }
            }
            let policy = &status.routing.default;
            let of = |a: &AiAccount| ClaudeAccountAccess::of(a, policy);
            (
                of(&status.accounts[0]),
                of(&status.accounts[1]),
                policy.others,
            )
        };
        let allow = AiAccountRule::Allow;
        // A rule wakes a paused account.
        assert_eq!(apply(Some("id-a"), Never), (Never, Allow, allow));
        assert_eq!(apply(Some("id-b"), Paused), (Never, Paused, allow));
        assert_eq!(apply(Some("id-b"), Allow), (Never, Allow, allow));
        // Later accounts only: the ones there keep theirs.
        assert_eq!(apply(None, Never), (Never, Allow, AiAccountRule::Forbid));
        assert!(access_changes(&status, Some("gone"), Allow).is_err());
        assert!(access_changes(&status, None, Paused).is_err());
    }

    #[test]
    fn a_new_name_must_be_free_where_the_account_is() {
        let pool = |labels: &[&str], conn| Pool {
            conn,
            status: status(labels),
        };
        let pools = [
            pool(&["a"], None),
            pool(&["a", "b"], Some(conn("127.0.0.1", false))),
            pool(&["c"], Some(conn("127.0.0.1", false))),
        ];
        // Found by name, also when only a connected machine has it.
        assert_eq!(find_in(&pools, "B").unwrap().id, "id-b");
        assert!(find_in(&pools, "gone").is_err());
        let holders = holders(&pools, "id-a");
        assert_eq!(holders.len(), 2);
        assert!(check_new_label(&holders, "id-a", "B").is_err());
        assert!(check_new_label(&holders, "id-a", "").is_err());
        assert!(check_new_label(&holders, "id-a", "A").is_ok());
        assert!(check_new_label(&holders, "id-a", "c").is_ok());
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
