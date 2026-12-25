//! Account pool: persisted credentials, runtime quota state and account selection.

use crate::diagnostics::RequestContext;
use crate::now_ms;
use crate::oauth::{self, Pkce, RefreshError, Tokens, Upstream};
use okena_agent_usage::history::{self as usage_history, LimitSample, Provider, UsageSample};
use okena_core::ai_proxy::{
    AiAccount, AiAccountHistory, AiAccountRule, AiActivity, AiLongLivedToken, AiPendingLogin,
    AiProxyStatus, AiRouting, AiRoutingPolicy, AiUsage, Secret, is_routable_project_id,
    login_age_days, write_private,
};
use parking_lot::Mutex;
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How long a conversation keeps preferring the account that served it last.
const AFFINITY_TTL_MS: i64 = 6 * 60 * 60 * 1000;
const LOGIN_TTL_MS: i64 = 30 * 60 * 1000;
/// How long a `claude setup-token` token works.
const LONG_LIVED_MS: i64 = 365 * 24 * 60 * 60 * 1000;
const LONG_LIVED_PREFIX: &str = "sk-ant-oat01-";
/// How old the usage of a long-lived account gets before it is asked for.
const USAGE_CHECK_MS: i64 = 15 * 60 * 1000;
const USAGE_CHECK_RETRY_MS: i64 = 60 * 1000;
const DEFAULT_COOLDOWN_MS: i64 = 60 * 1000;
/// 5-hour utilization below which an account still has room in that window.
const SESSION_ROOM_PERCENT: f64 = 90.0;

#[derive(Clone, Serialize, Deserialize)]
struct StoredAccount {
    id: String,
    label: String,
    email: Option<String>,
    account_uuid: Option<String>,
    plan: Option<String>,
    #[serde(default)]
    rate_limit_tier: Option<String>,
    enabled: bool,
    needs_login: bool,
    tokens: Tokens,
    /// The interactive login; a refresh keeps it, a new login resets it.
    #[serde(default)]
    logged_in_ms: Option<i64>,
    #[serde(default)]
    refreshed_ms: Option<i64>,
    /// A long-lived token: no refresh token, `tokens.expires_at_ms` is its end.
    /// With the Keychain in use, `tokens.access_token` is empty in the file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    long_lived: bool,
}

impl StoredAccount {
    fn login_age_days(&self, now: i64) -> Option<i64> {
        self.logged_in_ms
            .map(|logged_in| login_age_days(logged_in, now))
    }
}

#[derive(Default, Serialize, Deserialize)]
struct StoredAccounts {
    accounts: Vec<StoredAccount>,
}

#[derive(Default)]
struct Runtime {
    cooldown_until_ms: Option<i64>,
    /// 429s seen so far. A usage reading started before the latest one cannot end its
    /// cooldown; a counter orders the two even when they share a millisecond.
    cooldowns_set: u64,
    five_hour: Option<AiUsage>,
    seven_day: Option<AiUsage>,
    requests: u64,
    last_used_ms: Option<i64>,
    /// When an answer last told the usage, or was last asked to.
    usage_checked_ms: Option<i64>,
    /// The plan was looked up in this process.
    plan_checked: bool,
}

impl Runtime {
    fn blocked_until(&self, now: i64) -> Option<i64> {
        let quota_resets = [self.five_hour.as_ref(), self.seven_day.as_ref()]
            .into_iter()
            .flatten()
            .filter(|usage| usage.is_exhausted(now))
            .map(|usage| usage.resets_at_ms.unwrap_or(now + DEFAULT_COOLDOWN_MS));
        self.cooldown_until_ms
            .filter(|until| *until > now)
            .into_iter()
            .chain(quota_resets)
            .max()
    }

    /// A 429 cooldown can last until a weekly reset days away; the provider can lift
    /// the limit sooner, so a reading taken after the 429 with room in every window ends it.
    /// `cooldowns_at_read` is `cooldowns_set` as it was when the reading started.
    fn clear_cooldown_with_room(&mut self, now: i64, cooldowns_at_read: u64) {
        let exhausted = [self.five_hour.as_ref(), self.seven_day.as_ref()]
            .into_iter()
            .flatten()
            .any(|usage| usage.is_exhausted(now));
        if !exhausted && self.cooldowns_set == cooldowns_at_read {
            self.cooldown_until_ms = None;
        }
    }

    /// What an answer's headers say about the quota, and the cooldown of a 429.
    fn record_quota(&mut self, status: u16, headers: &HeaderMap, now: i64) {
        for (window, name) in [(&mut self.five_hour, "5h"), (&mut self.seven_day, "7d")] {
            if let Some(usage) = header_usage(headers, name) {
                *window = Some(usage);
                self.usage_checked_ms = Some(now);
            }
        }
        if status == 429 {
            self.cooldown_until_ms = Some(cooldown_until(headers, now));
            self.cooldowns_set += 1;
        }
    }

    /// Room in the 5-hour window; an unknown window or one that has reset has room.
    fn has_session_room(&self, now: i64) -> bool {
        current(self.five_hour.as_ref(), now)
            .is_none_or(|usage| usage.utilization < SESSION_ROOM_PERCENT)
    }

    /// The upcoming weekly reset, if known.
    fn weekly_reset(&self, now: i64) -> Option<i64> {
        current(self.seven_day.as_ref(), now).and_then(|usage| usage.resets_at_ms)
    }

    fn weekly_utilization(&self, now: i64) -> f64 {
        current(self.seven_day.as_ref(), now).map_or(0.0, |usage| usage.utilization)
    }
}

/// A window whose reset has passed says nothing about the current one.
fn current(usage: Option<&AiUsage>, now: i64) -> Option<&AiUsage> {
    usage.filter(|usage| usage.resets_at_ms.is_none_or(|reset| reset > now))
}

struct Account {
    stored: StoredAccount,
    runtime: Runtime,
    /// Serializes refreshes: a refresh token is single-use.
    refresh: Arc<tokio::sync::Mutex<()>>,
}

impl Account {
    fn available(&self, now: i64) -> bool {
        self.stored.enabled && !self.stored.needs_login && self.runtime.blocked_until(now).is_none()
    }

    /// Whether to ask for the usage of this account. A normal login has the
    /// usage endpoint for that; a blocked account is known to be full.
    fn usage_check_due(&self, now: i64) -> bool {
        self.stored.long_lived
            && self.available(now)
            && self
                .runtime
                .usage_checked_ms
                .is_none_or(|checked| now - checked >= USAGE_CHECK_MS)
    }
}

struct Login {
    id: String,
    label: String,
    pkce: Pkce,
    authorize_url: String,
    error: Option<String>,
    created_ms: i64,
}

#[derive(Default)]
struct State {
    accounts: Vec<Account>,
    logins: Vec<Login>,
    /// Conversation (`x-claude-code-session-id`) → account id, last used.
    affinity: HashMap<String, (String, i64)>,
    routing: AiRouting,
}

impl State {
    fn account(&mut self, id: &str) -> anyhow::Result<&mut Account> {
        self.accounts
            .iter_mut()
            .find(|account| account.stored.id == id)
            .ok_or_else(|| anyhow::anyhow!("Unknown account"))
    }

    /// Drop rules for accounts that are not in the pool (e.g. removed meanwhile).
    fn known_accounts_only(&self, mut policy: AiRoutingPolicy) -> AiRoutingPolicy {
        policy
            .accounts
            .retain(|id, _| self.accounts.iter().any(|account| &account.stored.id == id));
        policy
    }
}

/// Read a JSON file the proxy owns; a missing file is the default value.
fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> anyhow::Result<T> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("{} is corrupt", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error.into()),
    }
}

pub struct Accounts {
    path: PathBuf,
    routing_path: PathBuf,
    history_path: PathBuf,
    http: reqwest::Client,
    upstream: Upstream,
    state: Mutex<State>,
    /// Held while a long-lived token is added or removed.
    tokens_change: tokio::sync::Mutex<()>,
}

/// Account picked for one upstream attempt.
pub struct Selected {
    pub id: String,
    pub access_token: String,
    pub account_uuid: Option<String>,
}

pub enum Selection {
    Selected(Selected),
    /// The pool has no enabled, logged-in account: callers use their own credentials.
    NoAccounts,
    /// The policy forbids an account and no account it permits is enabled and
    /// logged in. Never served with the caller's own credentials.
    NoPermittedAccount,
    /// No usable account; the earliest unblock time and its known quota window.
    Exhausted {
        retry_at_ms: Option<i64>,
        quota_claim: Option<&'static str>,
    },
}

impl Accounts {
    /// Load `accounts.json` and `routing.json` from the proxy directory.
    pub fn open(dir: &Path, http: reqwest::Client, upstream: Upstream) -> anyhow::Result<Self> {
        let path = dir.join("accounts.json");
        let routing_path = dir.join("routing.json");
        // A corrupt file is an error, never an empty pool or an open policy: one
        // holds the only copy of the refresh tokens, the other forbids accounts.
        let stored: StoredAccounts = read_json(&path)?;
        let routing: AiRouting = read_json(&routing_path)?;
        let accounts = stored
            .accounts
            .into_iter()
            .map(|stored| Account {
                stored,
                runtime: Runtime::default(),
                refresh: Arc::default(),
            })
            .collect();
        Ok(Self {
            path,
            routing_path,
            history_path: dir.join("usage-history"),
            http,
            upstream,
            state: Mutex::new(State {
                accounts,
                routing,
                ..State::default()
            }),
            tokens_change: tokio::sync::Mutex::default(),
        })
    }

    fn persist(&self, state: &State) -> anyhow::Result<()> {
        let stored = StoredAccounts {
            accounts: state
                .accounts
                .iter()
                .map(|account| {
                    let mut stored = account.stored.clone();
                    if stored.long_lived && self.upstream.keychain {
                        stored.tokens.access_token.clear();
                    }
                    stored
                })
                .collect(),
        };
        write_private(&self.path, &serde_json::to_vec_pretty(&stored)?)
    }

    fn persist_routing(&self, state: &State) -> anyhow::Result<()> {
        write_private(
            &self.routing_path,
            &serde_json::to_vec_pretty(&state.routing)?,
        )
    }

    pub fn status(&self, inflight: usize, activity: AiActivity) -> AiProxyStatus {
        let mut state = self.state.lock();
        let now = now_ms();
        state
            .logins
            .retain(|login| now - login.created_ms < LOGIN_TTL_MS);
        AiProxyStatus {
            version: crate::VERSION.to_owned(),
            inflight,
            accounts: state
                .accounts
                .iter()
                .map(|account| AiAccount {
                    id: account.stored.id.clone(),
                    label: account.stored.label.clone(),
                    email: account.stored.email.clone(),
                    plan: account.stored.plan.clone(),
                    rate_limit_tier: account.stored.rate_limit_tier.clone(),
                    enabled: account.stored.enabled,
                    needs_login: account.stored.needs_login,
                    cooldown_until_ms: account
                        .runtime
                        .cooldown_until_ms
                        .filter(|until| *until > now),
                    five_hour: account.runtime.five_hour.clone(),
                    seven_day: account.runtime.seven_day.clone(),
                    requests: account.runtime.requests,
                    last_used_ms: account.runtime.last_used_ms,
                    logged_in_ms: account.stored.logged_in_ms,
                    refreshed_ms: account.stored.refreshed_ms,
                    token_ends_ms: account
                        .stored
                        .long_lived
                        .then_some(account.stored.tokens.expires_at_ms),
                })
                .collect(),
            logins: state
                .logins
                .iter()
                .map(|login| AiPendingLogin {
                    id: login.id.clone(),
                    label: login.label.clone(),
                    authorize_url: login.authorize_url.clone(),
                    error: login.error.clone(),
                })
                .collect(),
            routing: state.routing.clone(),
            activity,
            usage_history: None,
        }
    }

    /// Number of accounts in the pool, in service or not.
    pub fn pool_size(&self) -> usize {
        self.state.lock().accounts.len()
    }

    pub fn start_login(&self, label: String) -> anyhow::Result<()> {
        let label = label.trim().to_owned();
        anyhow::ensure!(!label.is_empty(), "Account label is required");
        let pkce = Pkce::new()?;
        let login = Login {
            id: okena_core::ai_proxy::random_token()?,
            label,
            authorize_url: pkce.authorize_url()?,
            pkce,
            error: None,
            created_ms: now_ms(),
        };
        let mut state = self.state.lock();
        // Starting the same login again replaces the one left pending.
        state.logins.retain(|pending| pending.label != login.label);
        state.logins.push(login);
        Ok(())
    }

    pub fn cancel_login(&self, login_id: &str) {
        self.state
            .lock()
            .logins
            .retain(|login| login.id != login_id);
    }

    pub async fn finish_login(&self, login_id: &str, code: &str) -> anyhow::Result<()> {
        let (pkce, label) = {
            let state = self.state.lock();
            let login = state
                .logins
                .iter()
                .find(|login| login.id == login_id)
                .ok_or_else(|| anyhow::anyhow!("Login expired; start it again"))?;
            (
                Pkce {
                    verifier: login.pkce.verifier.clone(),
                    state: login.pkce.state.clone(),
                },
                login.label.clone(),
            )
        };
        let result = match oauth::exchange_code(&self.http, &self.upstream, &pkce, code).await {
            Ok(result) => result,
            Err(error) => {
                if let Some(login) = self
                    .state
                    .lock()
                    .logins
                    .iter_mut()
                    .find(|login| login.id == login_id)
                {
                    login.error = Some(error.to_string());
                }
                return Err(error);
            }
        };
        let plan = oauth::fetch_plan(&self.http, &self.upstream, &result.tokens.access_token).await;

        // A refresh running for the same account would overwrite the new tokens.
        let refresh_lock = result.account_uuid.as_ref().and_then(|uuid| {
            self.state
                .lock()
                .accounts
                .iter()
                .find(|account| account.stored.account_uuid.as_ref() == Some(uuid))
                .map(|account| account.refresh.clone())
        });
        let _refreshing = match &refresh_lock {
            Some(lock) => Some(lock.lock().await),
            None => None,
        };
        let mut state = self.state.lock();
        let now = now_ms();
        state.logins.retain(|login| login.id != login_id);
        // Logging the same provider account in again replaces its credentials.
        let existing = result.account_uuid.as_ref().and_then(|uuid| {
            state
                .accounts
                .iter_mut()
                .find(|account| account.stored.account_uuid.as_ref() == Some(uuid))
        });
        if let Some(account) = existing {
            account.stored.tokens = result.tokens;
            account.stored.needs_login = false;
            account.stored.logged_in_ms = Some(now);
            account.stored.refreshed_ms = None;
            log::info!(
                "[ai-proxy] login account={:?} (logged in again)",
                account.stored.id
            );
            account.stored.email = result.email.or(account.stored.email.take());
            if let Some(plan) = plan {
                account.stored.plan = Some(plan.kind);
                account.stored.rate_limit_tier = plan.rate_limit_tier;
            }
            account.runtime.plan_checked = true;
            account.runtime.cooldown_until_ms = None;
        } else {
            let id = okena_core::ai_proxy::random_token()?;
            log::info!("[ai-proxy] login account={id:?} (new account)");
            state.accounts.push(Account {
                stored: StoredAccount {
                    id,
                    label,
                    email: result.email,
                    account_uuid: result.account_uuid,
                    rate_limit_tier: plan.as_ref().and_then(|plan| plan.rate_limit_tier.clone()),
                    plan: plan.map(|plan| plan.kind),
                    enabled: true,
                    needs_login: false,
                    tokens: result.tokens,
                    logged_in_ms: Some(now),
                    refreshed_ms: None,
                    long_lived: false,
                },
                runtime: Runtime {
                    plan_checked: true,
                    ..Runtime::default()
                },
                refresh: Arc::default(),
            });
        }
        self.persist(&state)
    }

    /// Add a long-lived token, or give the account `id` a new one. The same
    /// token again is the same account.
    pub async fn add_token(
        &self,
        id: Option<String>,
        label: &str,
        token: &str,
        made_ms: Option<i64>,
    ) -> anyhow::Result<()> {
        let label = label.trim().to_owned();
        // A token copied from a terminal can be wrapped over lines.
        let token: String = token.chars().filter(|c| !c.is_whitespace()).collect();
        anyhow::ensure!(!label.is_empty(), "Account label is required");
        anyhow::ensure!(
            token
                .strip_prefix(LONG_LIVED_PREFIX)
                .is_some_and(|rest| !rest.is_empty() && rest.chars().all(is_token_char)),
            "That is not a long-lived Claude token ({LONG_LIVED_PREFIX}…)"
        );
        if let Some(id) = &id {
            anyhow::ensure!(
                !id.is_empty() && id.len() <= 128 && id.chars().all(is_token_char),
                "Invalid account id"
            );
        }
        // One at a time, so the Keychain and the file agree.
        let _adding = self.tokens_change.lock().await;
        self.load_secrets().await?;
        let (id, refresh) = {
            let state = self.state.lock();
            let same = state.accounts.iter().find(|account| {
                account.stored.long_lived
                    && (Some(&account.stored.id) == id.as_ref()
                        || account.stored.tokens.access_token == token)
            });
            match (same, id) {
                (Some(account), _) => (account.stored.id.clone(), Some(account.refresh.clone())),
                (None, Some(id)) => {
                    anyhow::ensure!(
                        state.accounts.iter().all(|a| a.stored.id != id),
                        "That account has a normal login"
                    );
                    (id, None)
                }
                (None, None) => (okena_core::ai_proxy::random_token()?, None),
            }
        };
        if self.upstream.keychain {
            crate::keychain::write(self.keychain_scope(), id.clone(), token.clone()).await?;
        }
        let _refreshing = match &refresh {
            Some(lock) => Some(lock.lock().await),
            None => None,
        };
        let made = made_ms.unwrap_or_else(now_ms).min(now_ms());
        let mut state = self.state.lock();
        let tokens = Tokens {
            access_token: token,
            refresh_token: String::new(),
            expires_at_ms: made + LONG_LIVED_MS,
        };
        if let Ok(account) = state.account(&id) {
            log::info!("[ai-proxy] token account={id:?} (new token)");
            account.stored.label = label;
            account.stored.tokens = tokens;
            account.stored.logged_in_ms = Some(made);
            account.stored.needs_login = false;
            account.runtime.cooldown_until_ms = None;
            account.runtime.usage_checked_ms = None;
        } else {
            log::info!("[ai-proxy] token account={id:?} (new account)");
            state.accounts.push(Account {
                stored: StoredAccount {
                    id,
                    label,
                    email: None,
                    account_uuid: None,
                    plan: None,
                    rate_limit_tier: None,
                    enabled: true,
                    needs_login: false,
                    tokens,
                    logged_in_ms: Some(made),
                    refreshed_ms: None,
                    long_lived: true,
                },
                runtime: Runtime::default(),
                refresh: Arc::default(),
            });
        }
        self.persist(&state)
    }

    /// The long-lived accounts with their tokens. One whose token is gone is
    /// left out.
    pub async fn long_lived_tokens(&self) -> anyhow::Result<Vec<AiLongLivedToken>> {
        self.load_secrets().await?;
        let state = self.state.lock();
        Ok(state
            .accounts
            .iter()
            .map(|account| &account.stored)
            .filter(|s| s.long_lived && !s.needs_login && !s.tokens.access_token.is_empty())
            .map(|stored| AiLongLivedToken {
                id: stored.id.clone(),
                label: stored.label.clone(),
                token: Secret(stored.tokens.access_token.clone()),
                made_ms: stored.tokens.expires_at_ms - LONG_LIVED_MS,
            })
            .collect())
    }

    /// Read the tokens that are only in the Keychain. They are not read at the
    /// start, so a locked Keychain does not keep the proxy from serving the
    /// other accounts.
    async fn load_secrets(&self) -> anyhow::Result<()> {
        if !self.upstream.keychain {
            return Ok(());
        }
        let missing: Vec<String> = {
            let state = self.state.lock();
            state
                .accounts
                .iter()
                .map(|account| &account.stored)
                .filter(|s| s.long_lived && !s.needs_login && s.tokens.access_token.is_empty())
                .map(|stored| stored.id.clone())
                .collect()
        };
        for id in missing {
            let token = crate::keychain::read(self.keychain_scope(), id.clone()).await?;
            let mut state = self.state.lock();
            let Ok(account) = state.account(&id) else {
                continue;
            };
            match token {
                Some(token) => account.stored.tokens.access_token = token,
                None => {
                    log::warn!("[ai-proxy] the token of account={id:?} is gone from the Keychain");
                    account.stored.needs_login = true;
                    self.persist(&state)?;
                }
            }
        }
        Ok(())
    }

    /// Keeps the items of two profiles apart.
    fn keychain_scope(&self) -> PathBuf {
        self.path.clone()
    }

    pub fn use_account(&self, account_id: &str) -> anyhow::Result<()> {
        let mut state = self.state.lock();
        let account = state.account(account_id)?;
        anyhow::ensure!(
            !account.stored.needs_login,
            "The account needs a new login first"
        );
        account.stored.enabled = true;
        for rule in state.routing.default.accounts.values_mut() {
            if *rule == AiAccountRule::Prefer {
                *rule = AiAccountRule::Allow;
            }
        }
        state
            .routing
            .default
            .accounts
            .insert(account_id.to_owned(), AiAccountRule::Prefer);
        state.affinity.clear();
        self.persist(&state)?;
        self.persist_routing(&state)
    }

    pub async fn remove(&self, account_id: &str) -> anyhow::Result<()> {
        let _changing = self.tokens_change.lock().await;
        let long_lived = self.remove_account(account_id)?;
        if long_lived && self.upstream.keychain {
            crate::keychain::delete(self.keychain_scope(), account_id.to_owned()).await;
        }
        Ok(())
    }

    /// Returns whether it was a long-lived token.
    fn remove_account(&self, account_id: &str) -> anyhow::Result<bool> {
        let mut state = self.state.lock();
        let long_lived = state.account(account_id)?.stored.long_lived;
        state
            .accounts
            .retain(|account| account.stored.id != account_id);
        state.affinity.retain(|_, (id, _)| id != account_id);
        self.persist(&state)?;
        let routing = &mut state.routing;
        for policy in std::iter::once(&mut routing.default).chain(routing.projects.values_mut()) {
            policy.accounts.remove(account_id);
        }
        self.persist_routing(&state)?;
        Ok(long_lived)
    }

    pub fn rename(&self, account_id: &str, label: &str) -> anyhow::Result<()> {
        let label = label.trim();
        anyhow::ensure!(!label.is_empty(), "Account label is required");
        let mut state = self.state.lock();
        anyhow::ensure!(
            !state.accounts.iter().any(|account| {
                account.stored.id != account_id && account.stored.label.eq_ignore_ascii_case(label)
            }),
            "There is already an account named \u{201c}{label}\u{201d}"
        );
        state.account(account_id)?.stored.label = label.to_owned();
        self.persist(&state)
    }

    pub fn set_enabled(&self, account_id: &str, enabled: bool) -> anyhow::Result<()> {
        let mut state = self.state.lock();
        state.account(account_id)?.stored.enabled = enabled;
        self.persist(&state)
    }

    pub fn set_default_policy(&self, policy: AiRoutingPolicy) -> anyhow::Result<()> {
        let mut state = self.state.lock();
        state.routing.default = state.known_accounts_only(policy);
        self.persist_routing(&state)
    }

    pub fn set_project_policy(
        &self,
        project_id: &str,
        policy: Option<AiRoutingPolicy>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(is_routable_project_id(project_id), "Invalid project id");
        let mut state = self.state.lock();
        match policy {
            Some(policy) => {
                let policy = state.known_accounts_only(policy);
                state.routing.projects.insert(project_id.to_owned(), policy);
            }
            None => {
                state.routing.projects.remove(project_id);
            }
        }
        self.persist_routing(&state)
    }

    /// Pick an account the project's policy permits: the conversation's previous
    /// account while it is usable, otherwise a preferred one before an allowed
    /// one, then one with room in its 5-hour window, then the earliest weekly
    /// reset (its unused quota expires first), then the least-used.
    pub async fn select(
        self: &Arc<Self>,
        project: Option<&str>,
        session: Option<&str>,
        exclude: &[String],
    ) -> Selection {
        let mut excluded = exclude.to_vec();
        loop {
            let candidate = {
                let state = self.state.lock();
                let now = now_ms();
                let policy = state.routing.policy(project);
                let permitted =
                    |account: &&Account| policy.rule(&account.stored.id) != AiAccountRule::Forbid;
                let preferred =
                    |account: &Account| policy.rule(&account.stored.id) == AiAccountRule::Prefer;
                let usable = |account: &&Account| {
                    account.available(now)
                        && !excluded.contains(&account.stored.id)
                        && permitted(account)
                };
                let sticky = session
                    .and_then(|session| state.affinity.get(session))
                    .and_then(|(id, _)| {
                        state
                            .accounts
                            .iter()
                            .filter(usable)
                            .find(|account| &account.stored.id == id)
                    });
                let chosen = sticky.or_else(|| {
                    state.accounts.iter().filter(usable).min_by(|a, b| {
                        let preference = preferred(b).cmp(&preferred(a));
                        let (a, b) = (&a.runtime, &b.runtime);
                        let reset =
                            |runtime: &Runtime| runtime.weekly_reset(now).unwrap_or(i64::MAX);
                        preference
                            .then_with(|| b.has_session_room(now).cmp(&a.has_session_room(now)))
                            .then_with(|| reset(a).cmp(&reset(b)))
                            .then_with(|| {
                                a.weekly_utilization(now)
                                    .total_cmp(&b.weekly_utilization(now))
                            })
                            .then(a.requests.cmp(&b.requests))
                    })
                });
                match chosen {
                    Some(account) => account.stored.id.clone(),
                    None => {
                        let in_service = |account: &&Account| {
                            account.stored.enabled && !account.stored.needs_login
                        };
                        if !state
                            .accounts
                            .iter()
                            .filter(in_service)
                            .any(|account| permitted(&account))
                        {
                            return if policy.forbids_any() {
                                Selection::NoPermittedAccount
                            } else {
                                Selection::NoAccounts
                            };
                        }
                        let first_available = state
                            .accounts
                            .iter()
                            .filter(in_service)
                            .filter(permitted)
                            .filter_map(|account| {
                                account.runtime.blocked_until(now).map(|at| (account, at))
                            })
                            .min_by_key(|(_, at)| *at);
                        let retry_at_ms = first_available.map(|(_, at)| at);
                        let quota_claim = first_available.and_then(|(account, at)| {
                            [
                                ("five_hour", account.runtime.five_hour.as_ref()),
                                ("seven_day", account.runtime.seven_day.as_ref()),
                            ]
                            .into_iter()
                            .find_map(|(claim, usage)| {
                                usage
                                    .filter(|usage| {
                                        usage.is_exhausted(now) && usage.resets_at_ms == Some(at)
                                    })
                                    .map(|_| claim)
                            })
                        });
                        return Selection::Exhausted {
                            retry_at_ms,
                            quota_claim,
                        };
                    }
                }
            };
            match self.fresh_token(&candidate, None).await {
                Ok(selected) => return Selection::Selected(selected),
                Err(error) => {
                    log::warn!("[ai-proxy] account {candidate} unusable: {error}");
                    excluded.push(candidate);
                }
            }
        }
    }

    /// Return a valid access token, refreshing when it is about to expire or when
    /// `rejected` (a token the provider just refused) is still the current one.
    pub async fn fresh_token(
        self: &Arc<Self>,
        account_id: &str,
        rejected: Option<&str>,
    ) -> anyhow::Result<Selected> {
        let lock = self.state.lock().account(account_id)?.refresh.clone();
        let refreshing = lock.lock_owned().await;
        if let Some(selected) = self.long_lived_token(account_id, rejected).await? {
            return Ok(selected);
        }
        let (tokens, account_uuid) = {
            let mut state = self.state.lock();
            let account = state.account(account_id)?;
            anyhow::ensure!(!account.stored.needs_login, "account needs login");
            (
                account.stored.tokens.clone(),
                account.stored.account_uuid.clone(),
            )
        };
        let stale = rejected == Some(tokens.access_token.as_str());
        if !stale && !tokens.expires_soon(now_ms()) {
            return Ok(Selected {
                id: account_id.to_owned(),
                access_token: tokens.access_token,
                account_uuid,
            });
        }
        // The provider rotates the refresh token: once the call is sent, its reply
        // must be persisted even when the request that needed it is dropped.
        let accounts = self.clone();
        let id = account_id.to_owned();
        tokio::spawn(async move {
            let _refreshing = refreshing;
            accounts.refresh(&id, &tokens, account_uuid).await
        })
        .await?
    }

    /// The token of a long-lived account, `None` for a normal login. Nothing
    /// renews it: once it ended or was refused, only signing in again helps.
    async fn long_lived_token(
        &self,
        account_id: &str,
        rejected: Option<&str>,
    ) -> anyhow::Result<Option<Selected>> {
        if !self.state.lock().account(account_id)?.stored.long_lived {
            return Ok(None);
        }
        self.load_secrets().await?;
        {
            let mut state = self.state.lock();
            let stored = &state.account(account_id)?.stored;
            anyhow::ensure!(!stored.needs_login, "account needs login");
            anyhow::ensure!(!stored.tokens.access_token.is_empty(), "no token");
            if rejected != Some(stored.tokens.access_token.as_str())
                && !stored.tokens.expires_soon(now_ms())
            {
                return Ok(Some(Selected {
                    id: account_id.to_owned(),
                    access_token: stored.tokens.access_token.clone(),
                    // Whose token it is is not known; `claude` itself sends an
                    // empty id then. The caller's own would name another account.
                    account_uuid: Some(String::new()),
                }));
            }
        }
        self.mark_needs_login(account_id);
        anyhow::bail!("the long-lived token ended or was refused")
    }

    async fn refresh(
        &self,
        account_id: &str,
        tokens: &Tokens,
        account_uuid: Option<String>,
    ) -> anyhow::Result<Selected> {
        match oauth::refresh(&self.http, &self.upstream, tokens).await {
            Ok(refreshed) => {
                let mut state = self.state.lock();
                let now = now_ms();
                let account = state.account(account_id)?;
                account.stored.tokens = refreshed.clone();
                account.stored.refreshed_ms = Some(now);
                log::info!(
                    "[ai-proxy] token_refresh ok account={account_id:?} login_age_days={:?}",
                    account.stored.login_age_days(now)
                );
                // Keep serving from memory even if the write fails; the error is logged.
                if let Err(error) = self.persist(&state) {
                    log::error!("[ai-proxy] failed to persist refreshed credentials: {error}");
                }
                Ok(Selected {
                    id: account_id.to_owned(),
                    access_token: refreshed.access_token,
                    account_uuid,
                })
            }
            Err(RefreshError::Rejected) => {
                let mut state = self.state.lock();
                let account = state.account(account_id)?;
                account.stored.needs_login = true;
                log::warn!(
                    "[ai-proxy] token_refresh rejected account={account_id:?} login_age_days={:?}; the account needs a new login",
                    account.stored.login_age_days(now_ms())
                );
                if let Err(error) = self.persist(&state) {
                    log::error!("[ai-proxy] failed to persist account state: {error}");
                }
                anyhow::bail!("refresh token rejected")
            }
            Err(RefreshError::Transient(error)) => Err(error),
        }
    }

    /// Wait until no refresh is running; one cut short by process exit would lose
    /// the rotated refresh token.
    pub async fn finish_refreshes(&self) {
        let locks: Vec<_> = self
            .state
            .lock()
            .accounts
            .iter()
            .map(|account| account.refresh.clone())
            .collect();
        for lock in locks {
            drop(lock.lock().await);
        }
    }

    pub fn mark_needs_login(&self, account_id: &str) {
        let mut state = self.state.lock();
        if let Ok(account) = state.account(account_id) {
            account.stored.needs_login = true;
            log::warn!(
                "[ai-proxy] token rejected account={account_id:?} login_age_days={:?}; the account needs a new login",
                account.stored.login_age_days(now_ms())
            );
            if let Err(error) = self.persist(&state) {
                log::error!("[ai-proxy] failed to persist account state: {error}");
            }
        }
    }

    pub(crate) fn log_availability(&self, context: &RequestContext, excluded: &[String]) {
        let state = self.state.lock();
        let now = now_ms();
        let policy = state.routing.policy(context.project());
        for account in &state.accounts {
            let id = &account.stored.id;
            log::warn!(
                "[ai-proxy] account_availability {context} pool_account={id:?} rule={:?} enabled={} needs_login={} excluded={} cooldown_until_ms={:?} blocked_until_ms={:?} five_hour={:?} seven_day={:?}",
                policy.rule(id),
                account.stored.enabled,
                account.stored.needs_login,
                excluded.contains(id),
                account
                    .runtime
                    .cooldown_until_ms
                    .filter(|until| *until > now),
                account.runtime.blocked_until(now),
                account.runtime.five_hour,
                account.runtime.seven_day,
            );
        }
    }

    /// Record an upstream response: quota headers, rate-limit cooldown, affinity.
    pub fn observe(
        &self,
        account_id: &str,
        session: Option<&str>,
        status: u16,
        headers: &HeaderMap,
    ) {
        let mut state = self.state.lock();
        let now = now_ms();
        if status < 400
            && let Some(session) = session
        {
            state
                .affinity
                .retain(|_, (_, used)| now - *used < AFFINITY_TTL_MS);
            state
                .affinity
                .insert(session.to_owned(), (account_id.to_owned(), now));
        }
        let Ok(account) = state.account(account_id) else {
            return;
        };
        account.runtime.requests += 1;
        account.runtime.last_used_ms = Some(now);
        account.runtime.record_quota(status, headers, now);
    }

    /// Ask the provider for the usage of the long-lived accounts whose usage is
    /// unknown or old: it is otherwise only learnt from requests, so an account
    /// waiting for its turn would never show any.
    pub async fn check_usage(self: &Arc<Self>) {
        let due: Vec<String> = {
            let mut state = self.state.lock();
            let now = now_ms();
            let accounts = state.accounts.iter_mut();
            accounts
                .filter(|account| account.usage_check_due(now))
                .map(|account| {
                    // Also when it fails: not again at the next look.
                    account.runtime.usage_checked_ms = Some(now);
                    account.stored.id.clone()
                })
                .collect()
        };
        futures::future::join_all(due.iter().map(|id| self.check_account_usage(id))).await;
    }

    async fn check_account_usage(self: &Arc<Self>, id: &str) {
        let token = match self.fresh_token(id, None).await {
            Ok(selected) => selected.access_token,
            Err(error) => {
                log::warn!("[ai-proxy] usage check skipped for {id}: {error}");
                return;
            }
        };
        match oauth::probe_quota(&self.http, &self.upstream, &token).await {
            Ok((401, _)) => {
                // Marks the account as needing a login, unless it has a new
                // token since.
                let _ = self.fresh_token(id, Some(&token)).await;
            }
            Ok((status, headers)) => {
                if status != 200 && status != 429 {
                    log::warn!("[ai-proxy] usage check for {id} answered {status}");
                }
                if let Ok(account) = self.state.lock().account(id) {
                    account.runtime.record_quota(status, &headers, now_ms());
                }
            }
            Err(error) => {
                log::warn!("[ai-proxy] usage check failed for {id}: {error}");
                // It never got an answer: try again soon.
                if let Ok(account) = self.state.lock().account(id) {
                    let retry = now_ms() - USAGE_CHECK_MS + USAGE_CHECK_RETRY_MS;
                    account.runtime.usage_checked_ms = Some(retry);
                }
            }
        }
    }

    pub async fn usage_history(&self, account_id: &str) -> anyhow::Result<AiAccountHistory> {
        self.state.lock().account(account_id)?;
        let source = account_id.to_owned();
        let path = self.history_path.clone();
        let samples = tokio::task::spawn_blocking(move || {
            match usage_history::load(
                &path,
                Provider::Claude,
                &source,
                now_ms() as f64 / 1000.0 - 7.0 * 86400.0,
            ) {
                Ok(samples) => Ok(samples),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
                Err(error) => Err(error),
            }
        })
        .await??;
        Ok(AiAccountHistory {
            account_id: account_id.to_owned(),
            samples,
        })
    }

    /// Refresh quota windows from the usage endpoint, so idle accounts are ranked
    /// by real numbers rather than by whatever the last response said.
    pub async fn poll_usage(self: &Arc<Self>) {
        let ids: Vec<String> = {
            let state = self.state.lock();
            state
                .accounts
                .iter()
                .filter(|account| account.stored.enabled && !account.stored.needs_login)
                .map(|account| account.stored.id.clone())
                .collect()
        };
        for id in ids {
            if self.record_long_lived_usage(&id).await {
                continue;
            }
            let selected = match self.fresh_token(&id, None).await {
                Ok(selected) => selected,
                Err(error) => {
                    log::warn!("[ai-proxy] usage poll skipped for {id}: {error}");
                    continue;
                }
            };
            self.learn_plan(&id, &selected.access_token).await;
            let Some(cooldowns_at_read) = self
                .state
                .lock()
                .account(&id)
                .ok()
                .map(|account| account.runtime.cooldowns_set)
            else {
                continue;
            };
            match oauth::fetch_usage(&self.http, &self.upstream, &selected.access_token).await {
                Ok(usage) if usage.five_hour.is_none() && usage.seven_day.is_none() => {
                    log::warn!("[ai-proxy] usage poll for {id} reported no window; kept the last");
                }
                Ok(usage) => {
                    let sample = {
                        let mut state = self.state.lock();
                        if let Ok(account) = state.account(&id) {
                            // A reading is a full snapshot: an omitted window is gone, not
                            // unchanged, so a 100 % left by a 429's headers cannot outlive it.
                            account.runtime.five_hour = usage.five_hour;
                            account.runtime.seven_day = usage.seven_day;
                            account
                                .runtime
                                .clear_cooldown_with_room(now_ms(), cooldowns_at_read);
                            Some(usage_sample(account))
                        } else {
                            None
                        }
                    };
                    if let Some(sample) = sample.filter(|sample| !sample.limits.is_empty()) {
                        self.save_sample(sample).await;
                    }
                }
                Err(error) => log::warn!("[ai-proxy] usage poll failed for {id}: {error}"),
            }
        }
    }

    /// A long-lived token may not read the usage endpoint, so its windows come
    /// from response headers only. Keep them in the history like a poll's.
    /// `false` for a normal login.
    async fn record_long_lived_usage(&self, id: &str) -> bool {
        let sample = {
            let mut state = self.state.lock();
            let Ok(account) = state.account(id) else {
                return true;
            };
            if !account.stored.long_lived {
                return false;
            }
            let now = now_ms();
            let runtime = &mut account.runtime;
            for window in [&mut runtime.five_hour, &mut runtime.seven_day] {
                // Its reset passed: what it said is over.
                if window.is_some() && current(window.as_ref(), now).is_none() {
                    *window = None;
                }
            }
            usage_sample(account)
        };
        if !sample.limits.is_empty() {
            self.save_sample(sample).await;
        }
        true
    }

    async fn save_sample(&self, sample: UsageSample) {
        let path = self.history_path.clone();
        match tokio::task::spawn_blocking(move || usage_history::append(&path, &sample)).await {
            Ok(Ok(())) => {}
            result => log::warn!("[ai-proxy] could not save usage history: {result:?}"),
        }
    }

    /// Accounts logged in before the tier was stored learn it once per process.
    async fn learn_plan(&self, id: &str, access_token: &str) {
        let needed = {
            let mut state = self.state.lock();
            state.account(id).is_ok_and(|account| {
                let needed =
                    !account.runtime.plan_checked && account.stored.rate_limit_tier.is_none();
                account.runtime.plan_checked = true;
                needed
            })
        };
        if !needed {
            return;
        }
        let Some(plan) = oauth::fetch_plan(&self.http, &self.upstream, access_token).await else {
            return;
        };
        let mut state = self.state.lock();
        if let Ok(account) = state.account(id) {
            account.stored.plan = Some(plan.kind);
            account.stored.rate_limit_tier = plan.rate_limit_tier;
        }
        if let Err(error) = self.persist(&state) {
            log::warn!("[ai-proxy] could not save the plan of {id}: {error}");
        }
    }
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

fn usage_sample(account: &Account) -> UsageSample {
    let limits = [
        ("5h", account.runtime.five_hour.as_ref(), 18000.0),
        ("7d", account.runtime.seven_day.as_ref(), 604800.0),
    ]
    .into_iter()
    .filter_map(|(name, usage, window_seconds)| {
        let usage = usage?;
        Some(LimitSample {
            name: name.into(),
            used_percent: usage.utilization,
            window_seconds,
            reset_at: usage.resets_at_ms.map(|ms| ms as f64 / 1000.0),
        })
    })
    .collect();
    UsageSample {
        version: 1,
        recorded_at: now_ms() as f64 / 1000.0,
        provider: Provider::Claude,
        source: account.stored.id.clone(),
        plan: account.stored.plan.clone(),
        limits,
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn header_usage(headers: &HeaderMap, window: &str) -> Option<AiUsage> {
    let prefix = format!("anthropic-ratelimit-unified-{window}");
    let fraction: f64 = header(headers, &format!("{prefix}-utilization"))?
        .parse()
        .ok()?;
    Some(AiUsage {
        utilization: (fraction * 100.0).clamp(0.0, 100.0),
        resets_at_ms: header(headers, &format!("{prefix}-reset"))
            .and_then(|value| value.parse::<i64>().ok())
            .map(|seconds| seconds * 1000),
    })
}

/// Rate-limited until the provider's reset time, else `retry-after`, else a minute.
/// The unified reset names a quota window, so only a quota rejection waits for it;
/// another 429 carries the reset of a window that still has room.
fn cooldown_until(headers: &HeaderMap, now: i64) -> i64 {
    let reset = (header(headers, "anthropic-ratelimit-unified-status") == Some("rejected"))
        .then(|| header(headers, "anthropic-ratelimit-unified-reset"))
        .flatten()
        .and_then(|value| value.parse::<i64>().ok())
        .map(|seconds| seconds * 1000)
        .filter(|reset| *reset > now);
    let retry_after = header(headers, "retry-after")
        .and_then(|value| value.parse::<i64>().ok())
        .map(|seconds| now + seconds * 1000);
    reset.or(retry_after).unwrap_or(now + DEFAULT_COOLDOWN_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(*name, value.parse().unwrap());
        }
        map
    }

    #[test]
    fn quota_headers_become_percent() {
        let usage = header_usage(
            &headers(&[
                ("anthropic-ratelimit-unified-5h-utilization", "0.42"),
                ("anthropic-ratelimit-unified-5h-reset", "1800000000"),
            ]),
            "5h",
        )
        .unwrap();
        assert!((usage.utilization - 42.0).abs() < 1e-9);
        assert_eq!(usage.resets_at_ms, Some(1_800_000_000_000));
    }

    #[test]
    fn cooldown_prefers_provider_reset_of_a_quota_rejection() {
        let now = 1_000_000;
        assert_eq!(
            cooldown_until(
                &headers(&[
                    ("anthropic-ratelimit-unified-status", "rejected"),
                    ("anthropic-ratelimit-unified-reset", "2000"),
                    ("retry-after", "5")
                ]),
                now
            ),
            2_000_000
        );
        for status in [None, Some("allowed"), Some("allowed_warning")] {
            let mut pairs = vec![("anthropic-ratelimit-unified-reset", "2000")];
            pairs.extend(status.map(|status| ("anthropic-ratelimit-unified-status", status)));
            assert_eq!(
                cooldown_until(&headers(&pairs), now),
                now + DEFAULT_COOLDOWN_MS,
                "status {status:?}"
            );
            pairs.push(("retry-after", "5"));
            assert_eq!(
                cooldown_until(&headers(&pairs), now),
                now + 5_000,
                "status {status:?}"
            );
        }
        assert_eq!(
            cooldown_until(&headers(&[("retry-after", "5")]), now),
            now + 5_000
        );
        assert_eq!(
            cooldown_until(&HeaderMap::new(), now),
            now + DEFAULT_COOLDOWN_MS
        );
    }

    #[test]
    fn quota_and_429_cooldowns_expire_independently() {
        let mut runtime = Runtime {
            cooldown_until_ms: Some(2_000),
            five_hour: Some(AiUsage {
                utilization: 0.0,
                resets_at_ms: None,
            }),
            seven_day: Some(AiUsage {
                utilization: 100.0,
                resets_at_ms: Some(3_000),
            }),
            ..Runtime::default()
        };
        assert_eq!(runtime.blocked_until(1_000), Some(3_000));
        assert_eq!(runtime.blocked_until(2_000), Some(3_000));
        assert_eq!(runtime.blocked_until(3_000), None);
        runtime.seven_day = Some(AiUsage {
            utilization: 7.0,
            resets_at_ms: Some(3_000),
        });
        assert_eq!(runtime.blocked_until(1_000), Some(2_000));
        assert_eq!(runtime.blocked_until(2_000), None);
        runtime.seven_day = Some(AiUsage {
            utilization: 100.0,
            resets_at_ms: None,
        });
        assert_eq!(
            runtime.blocked_until(3_000),
            Some(3_000 + DEFAULT_COOLDOWN_MS)
        );
    }

    #[test]
    fn a_reading_taken_before_the_429_keeps_its_cooldown() {
        let mut runtime = Runtime {
            cooldown_until_ms: Some(10_000),
            cooldowns_set: 2,
            ..Runtime::default()
        };
        runtime.clear_cooldown_with_room(3_000, 1);
        assert_eq!(runtime.cooldown_until_ms, Some(10_000));
        runtime.clear_cooldown_with_room(3_000, 2);
        assert_eq!(runtime.cooldown_until_ms, None);
    }

    fn open_pool(dir: &Path, ids: &[&str]) -> Arc<Accounts> {
        let stored = StoredAccounts {
            accounts: ids
                .iter()
                .copied()
                .map(|id| StoredAccount {
                    id: id.into(),
                    label: id.into(),
                    email: None,
                    account_uuid: None,
                    plan: None,
                    rate_limit_tier: None,
                    enabled: true,
                    needs_login: false,
                    tokens: Tokens {
                        access_token: format!("token-{id}"),
                        refresh_token: format!("refresh-{id}"),
                        expires_at_ms: i64::MAX / 2,
                    },
                    logged_in_ms: None,
                    refreshed_ms: None,
                    long_lived: false,
                })
                .collect(),
        };
        write_private(
            &dir.join("accounts.json"),
            &serde_json::to_vec(&stored).unwrap(),
        )
        .unwrap();
        Arc::new(Accounts::open(dir, reqwest::Client::new(), Upstream::default()).unwrap())
    }

    #[tokio::test]
    async fn exhausted_quota_is_skipped_without_waiting_for_a_429() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = open_pool(dir.path(), &["a", "b"]);
        let reset = (now_ms() / 1000 + 3_600).to_string();
        accounts.observe(
            "a",
            Some("conversation"),
            200,
            &headers(&[
                ("anthropic-ratelimit-unified-5h-utilization", "0"),
                ("anthropic-ratelimit-unified-7d-utilization", "1"),
                ("anthropic-ratelimit-unified-7d-reset", &reset),
            ]),
        );
        accounts.observe(
            "b",
            None,
            200,
            &headers(&[("anthropic-ratelimit-unified-5h-utilization", "0.23")]),
        );
        let Selection::Selected(selected) = accounts.select(None, Some("conversation"), &[]).await
        else {
            panic!("the account with remaining quota should be selected");
        };
        assert_eq!(selected.id, "b");
        let status = accounts.status(0, AiActivity::default());
        assert_eq!(status.accounts[0].cooldown_until_ms, None);
        assert_eq!(status.accounts[0].exhausted_period(now_ms()).unwrap(), "7d");

        accounts.observe(
            "b",
            None,
            200,
            &headers(&[
                ("anthropic-ratelimit-unified-5h-utilization", "1"),
                ("anthropic-ratelimit-unified-5h-reset", &reset),
            ]),
        );
        let Selection::Exhausted { retry_at_ms, .. } = accounts.select(None, None, &[]).await
        else {
            panic!("both accounts have exhausted their quota");
        };
        assert_eq!(retry_at_ms, Some(reset.parse::<i64>().unwrap() * 1000));
    }

    #[tokio::test]
    async fn short_429_without_a_quota_rejection_does_not_wait_for_the_weekly_reset() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = open_pool(dir.path(), &["a"]);
        let weekly_reset = (now_ms() / 1000 + 5 * 24 * 60 * 60).to_string();
        let before = now_ms();
        accounts.observe(
            "a",
            None,
            429,
            &headers(&[
                ("anthropic-ratelimit-unified-status", "allowed"),
                ("anthropic-ratelimit-unified-reset", &weekly_reset),
                ("anthropic-ratelimit-unified-7d-utilization", "0.3"),
                ("anthropic-ratelimit-unified-7d-reset", &weekly_reset),
                ("retry-after", "5"),
            ]),
        );
        let after = now_ms();
        let status = accounts.status(0, AiActivity::default());
        let until = status.accounts[0].cooldown_until_ms.unwrap();
        assert!(
            (before + 5_000..=after + 5_000).contains(&until),
            "cooldown {until} should follow retry-after, not the weekly reset"
        );
    }

    const HOUR_MS: i64 = 60 * 60 * 1000;
    const DAY_MS: i64 = 24 * HOUR_MS;

    /// One quota window as response headers: utilization (0–1) and, when given,
    /// the reset `offset_ms` from now.
    struct Window(&'static str, Option<i64>);

    fn observe_windows(
        accounts: &Accounts,
        id: &str,
        session: Option<&str>,
        five_hour: Option<Window>,
        seven_day: Window,
    ) {
        let now = now_ms();
        let mut pairs: Vec<(&'static str, String)> = Vec::new();
        let windows = [
            (
                "anthropic-ratelimit-unified-5h-utilization",
                "anthropic-ratelimit-unified-5h-reset",
                five_hour,
            ),
            (
                "anthropic-ratelimit-unified-7d-utilization",
                "anthropic-ratelimit-unified-7d-reset",
                Some(seven_day),
            ),
        ];
        for (utilization, reset, window) in windows {
            let Some(Window(value, offset_ms)) = window else {
                continue;
            };
            pairs.push((utilization, value.to_owned()));
            if let Some(offset_ms) = offset_ms {
                pairs.push((reset, ((now + offset_ms) / 1000).to_string()));
            }
        }
        let pairs: Vec<(&'static str, &str)> = pairs
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        accounts.observe(id, session, 200, &headers(&pairs));
    }

    async fn selected(accounts: &Arc<Accounts>, session: Option<&str>) -> String {
        let Selection::Selected(selected) = accounts.select(None, session, &[]).await else {
            panic!("an account should be selected");
        };
        selected.id
    }

    #[tokio::test]
    async fn earlier_weekly_reset_beats_lower_utilization() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = open_pool(dir.path(), &["late", "soon"]);
        observe_windows(
            &accounts,
            "late",
            None,
            None,
            Window("0.1", Some(6 * DAY_MS)),
        );
        observe_windows(
            &accounts,
            "soon",
            None,
            None,
            Window("0.8", Some(2 * DAY_MS)),
        );
        assert_eq!(selected(&accounts, None).await, "soon");
    }

    #[tokio::test]
    async fn account_without_room_in_the_session_window_ranks_lower() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = open_pool(dir.path(), &["full", "late"]);
        observe_windows(
            &accounts,
            "full",
            None,
            Some(Window("0.95", Some(HOUR_MS))),
            Window("0.2", Some(DAY_MS)),
        );
        observe_windows(
            &accounts,
            "late",
            None,
            Some(Window("0.1", Some(HOUR_MS))),
            Window("0.2", Some(5 * DAY_MS)),
        );
        assert_eq!(selected(&accounts, None).await, "late");

        // Without room anywhere, the earliest weekly reset still goes first.
        observe_windows(
            &accounts,
            "late",
            None,
            Some(Window("0.95", Some(HOUR_MS))),
            Window("0.2", Some(5 * DAY_MS)),
        );
        assert_eq!(selected(&accounts, None).await, "full");
    }

    #[tokio::test]
    async fn stale_session_window_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = open_pool(dir.path(), &["late", "soon"]);
        observe_windows(
            &accounts,
            "late",
            None,
            Some(Window("0", Some(HOUR_MS))),
            Window("0.2", Some(5 * DAY_MS)),
        );
        observe_windows(
            &accounts,
            "soon",
            None,
            Some(Window("0.95", Some(-60_000))),
            Window("0.95", Some(DAY_MS)),
        );
        assert_eq!(selected(&accounts, None).await, "soon");
    }

    #[tokio::test]
    async fn exhausted_account_is_skipped_despite_the_earliest_reset() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = open_pool(dir.path(), &["exhausted", "late"]);
        observe_windows(
            &accounts,
            "exhausted",
            None,
            None,
            Window("1", Some(DAY_MS)),
        );
        observe_windows(
            &accounts,
            "late",
            None,
            None,
            Window("0.5", Some(6 * DAY_MS)),
        );
        assert_eq!(selected(&accounts, None).await, "late");
    }

    #[tokio::test]
    async fn account_without_a_known_reset_goes_last() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = open_pool(dir.path(), &["unknown", "late"]);
        observe_windows(&accounts, "unknown", None, None, Window("0.1", None));
        observe_windows(
            &accounts,
            "late",
            None,
            None,
            Window("0.5", Some(6 * DAY_MS)),
        );
        assert_eq!(selected(&accounts, None).await, "late");
    }

    #[tokio::test]
    async fn conversation_affinity_wins_over_the_earliest_reset() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = open_pool(dir.path(), &["late", "soon"]);
        observe_windows(
            &accounts,
            "late",
            Some("conversation"),
            None,
            Window("0.1", Some(6 * DAY_MS)),
        );
        observe_windows(&accounts, "soon", None, None, Window("0.5", Some(DAY_MS)));
        assert_eq!(selected(&accounts, Some("conversation")).await, "late");
        assert_eq!(selected(&accounts, None).await, "soon");
    }

    #[test]
    fn corrupt_store_is_an_error() {
        for file in ["accounts.json", "routing.json"] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(file), b"{broken").unwrap();
            let opened = Accounts::open(dir.path(), reqwest::Client::new(), Upstream::default());
            assert!(opened.is_err(), "{file}");
        }
    }
}
