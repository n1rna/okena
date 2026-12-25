//! Claude Code usage widget: status-bar trigger + hover popover with chart.
//!
//! The numbers come from the daemon (`GET /v1/usage` / `usage_changed`), via
//! the app-installed [`GlobalDaemonUsage`] entity. This widget never fetches;
//! opening the popover asks the daemon to refresh (throttled there to 60 s).
//! While a host routes new shells through the AI proxy, the widget shows the
//! proxy's account pool instead, as the host publishes it in its usage
//! snapshot (`pool`): its accounts and its summary. Opening an account reads
//! that account's history from the host once.

use crate::pool_usage::{AccountKey, PoolHistory};
use crate::settings::PoolDisplay;
use crate::util::capitalize_first;
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::api::{
    ApiExtraUsage, ApiPool, ApiPoolAccount, ApiProviderUsage, ApiUsageProvider, ApiUsageWindow,
    ApiUsageWindowKind,
};
use okena_extensions::{ExtensionSettingsStore, ThemeColors};
use okena_transport::LOCAL_DAEMON_CONNECTION_ID;
use okena_usage::{
    DaemonUsage, GlobalDaemonUsage, HostUsage, WorkingDays, provider_usage, read_working_days,
    render_simple_bar, render_usage_row, usage_body_container, usage_divider, usage_kv_row,
    usage_popover_container, usage_popover_header, usage_trigger_items, window_points, window_row,
    window_trigger_item,
};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Hover delay before showing the popover (ms)
const HOVER_DELAY_MS: u64 = 300;

fn theme(cx: &App) -> ThemeColors {
    okena_extensions::theme(cx)
}

/// A status-bar entry with its own popover.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Trigger {
    /// The `claude` login's own usage.
    #[default]
    Login,
    /// The AI proxy's accounts, of every host that has them.
    Pool,
}

/// Claude API usage indicator with hover popover.
///
/// One of these exists per window; they all read the shared
/// [`GlobalDaemonUsage`] snapshot and hold only per-window UI state.
pub struct ClaudeUsage {
    store: Entity<DaemonUsage>,
    pool_history: Entity<PoolHistory>,
    active: Trigger,
    trigger_bounds: BTreeMap<Trigger, Bounds<Pixels>>,
    chart_state: Entity<okena_usage::HistoryChartState>,
    popover_visible: bool,
    hover_token: Arc<AtomicU64>,
    /// The host picked in the pool popover, by connection id.
    pool_host: Option<String>,
    /// The account opened from the pool popover, shown in place of the pool.
    pool_detail: Option<AccountKey>,
    /// The account `claude` is being moved to.
    switching: Option<AccountKey>,
    /// How the last move went.
    switched: Option<Result<Vec<String>, String>>,
}

/// The pool a host publishes in its usage snapshot.
fn host_pool(host: &HostUsage) -> Option<&ApiPool> {
    host.usage.provider(ApiUsageProvider::Claude)?.pool.as_ref()
}

/// The hosts that publish a pool; when there is any, their pools are shown
/// instead of the `claude` login's usage.
fn pool_hosts(store: &DaemonUsage) -> Vec<HostUsage> {
    store
        .hosts()
        .iter()
        .filter(|host| host_pool(host).is_some())
        .cloned()
        .collect()
}

impl ClaudeUsage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = GlobalDaemonUsage::entity(cx);
        let pool_history = PoolHistory::shared(cx);
        cx.observe(&pool_history, |_, _, cx| cx.notify()).detach();
        let chart_state = cx.new(|_| okena_usage::HistoryChartState::default());
        cx.observe(&chart_state, |_, _, cx| cx.notify()).detach();
        // Re-render whenever the daemon pushes a new snapshot.
        cx.observe(&store, |this, _, cx| this.forget_gone_triggers(cx))
            .detach();
        cx.observe_global::<ExtensionSettingsStore>(|_, cx| cx.notify())
            .detach();
        Self {
            store,
            pool_history,
            active: Trigger::Login,
            trigger_bounds: BTreeMap::new(),
            chart_state,
            popover_visible: false,
            hover_token: Arc::new(AtomicU64::new(0)),
            pool_host: None,
            pool_detail: None,
            switching: None,
            switched: None,
        }
    }

    /// Close what belongs to a login, pool or account no longer published.
    fn forget_gone_triggers(&mut self, cx: &mut Context<Self>) {
        let hosts = pool_hosts(self.store.read(cx));
        let shown = if hosts.is_empty() {
            Trigger::Login
        } else {
            Trigger::Pool
        };
        if self.active != shown {
            self.hover_token.fetch_add(1, Ordering::SeqCst);
            self.active = shown;
            self.popover_visible = false;
        }
        if let Some(key) = &self.pool_detail
            && find_account(&hosts, key).is_none()
        {
            self.pool_detail = None;
        }
        cx.notify();
    }

    /// Load the history of the account whose detail the popover shows.
    fn request_pool_history(&self, cx: &mut Context<Self>) {
        let Some(key) = self.pool_detail.clone() else {
            return;
        };
        self.pool_history
            .update(cx, |history, cx| history.request(key, cx));
    }

    /// Move `claude` to a pool account on its host, or on every machine.
    fn use_account(&mut self, key: AccountKey, everywhere: bool, cx: &mut Context<Self>) {
        if self.switching.is_some() {
            return;
        }
        let reply = GlobalDaemonUsage::use_pool_account(
            &key.connection_id,
            &key.account_id,
            everywhere,
            cx,
        );
        self.switching = Some(key);
        self.switched = None;
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let reply = reply.await;
            let _ = this.update(cx, |this, cx| {
                this.switching = None;
                this.switched = Some(reply);
                cx.notify();
            });
        })
        .detach();
    }

    fn show_popover(&mut self, trigger: Trigger, cx: &mut Context<Self>) {
        if self.popover_visible && self.active == trigger {
            self.hover_token.fetch_add(1, Ordering::SeqCst);
            return;
        }
        self.active = trigger;
        self.popover_visible = false;
        self.pool_detail = None;
        self.switched = None;
        cx.notify();

        let token = self.hover_token.fetch_add(1, Ordering::SeqCst) + 1;
        let hover_token = self.hover_token.clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            smol::Timer::after(Duration::from_millis(HOVER_DELAY_MS)).await;

            if hover_token.load(Ordering::SeqCst) != token {
                return;
            }

            let _ = this.update(cx, |this, cx| {
                if hover_token.load(Ordering::SeqCst) == token {
                    this.popover_visible = true;
                    this.request_pool_history(cx);
                    if pool_hosts(this.store.read(cx)).is_empty() {
                        GlobalDaemonUsage::request_refresh(ApiUsageProvider::Claude, cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn hide_popover(&mut self, cx: &mut Context<Self>) {
        let token = self.hover_token.fetch_add(1, Ordering::SeqCst) + 1;

        if !self.popover_visible {
            return;
        }

        let hover_token = self.hover_token.clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            smol::Timer::after(Duration::from_millis(100)).await;

            if hover_token.load(Ordering::SeqCst) != token {
                return;
            }

            let _ = this.update(cx, |this, cx| {
                if hover_token.load(Ordering::SeqCst) == token && this.popover_visible {
                    this.popover_visible = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn render_popover(&self, t: &ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.popover_visible {
            return div().size_0().into_any_element();
        }
        let working = read_working_days(cx);
        let Some(bounds) = self.trigger_bounds.get(&self.active).copied() else {
            return div().size_0().into_any_element();
        };
        let (title, plan, body) = match &self.active {
            Trigger::Pool => {
                let hosts = pool_hosts(self.store.read(cx));
                let Some(host) = picked_host(&hosts, self.pool_host.as_deref()) else {
                    return div().size_0().into_any_element();
                };
                (
                    "CLAUDE ACCOUNTS",
                    None,
                    self.render_pool(&hosts, host, t, cx),
                )
            }
            Trigger::Login => {
                if !pool_hosts(self.store.read(cx)).is_empty() {
                    return div().size_0().into_any_element();
                }
                let Some(data) = provider_usage(ApiUsageProvider::Claude, cx)
                    .filter(|data| data.fetched_at.is_some())
                else {
                    return div().size_0().into_any_element();
                };
                let source = self.store.read(cx).source_label().cloned();
                (
                    "CLAUDE USAGE",
                    header_badge(data.plan.as_deref(), source.as_deref()),
                    self.render_usage_body(&data, working, t, cx)
                        .into_any_element(),
                )
            }
        };
        let position = point(bounds.origin.x, bounds.origin.y - px(4.0));

        deferred(
            anchored()
                .position(position)
                .anchor(Anchor::BottomLeft)
                .snap_to_window()
                .child(
                    usage_popover_container(t)
                        .id("claude-usage-popover")
                        .occlude()
                        .on_hover(cx.listener(|this, hovered: &bool, _window, cx| {
                            if *hovered {
                                this.hover_token.fetch_add(1, Ordering::SeqCst);
                            } else {
                                this.hide_popover(cx);
                            }
                        }))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(usage_popover_header(
                            title,
                            plan.as_deref(),
                            "https://claude.ai/settings/usage",
                            "Open usage settings on claude.ai",
                            t,
                            cx,
                        ))
                        .child(body),
                ),
        )
        .with_priority(1)
        .into_any_element()
    }

    /// The accounts of `host`, with a way to the other hosts, or the account
    /// opened from them.
    fn render_pool(
        &self,
        hosts: &[HostUsage],
        host: &HostUsage,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let detail = self
            .pool_detail
            .as_ref()
            .and_then(|key| self.render_account_detail(key, t, cx));
        if let Some(detail) = detail {
            let entity = cx.entity().downgrade();
            let back = Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = entity.update(cx, |this, cx| {
                    this.pool_detail = None;
                    cx.notify();
                });
            });
            return div()
                .child(crate::pool_summary::render_back(back, t, cx))
                .child(detail)
                .into_any_element();
        }
        let Some(summary) =
            crate::pool_summary::summarize(&host.connection_id, &host.host_name, &host.usage)
        else {
            return div().into_any_element();
        };
        let entity = cx.entity().downgrade();
        let open = Rc::new(move |key: &AccountKey, _: &mut Window, cx: &mut App| {
            let _ = entity.update(cx, |this, cx| {
                this.pool_detail = Some(key.clone());
                this.request_pool_history(cx);
                cx.notify();
            });
        });
        let entity = cx.entity().downgrade();
        let use_account: crate::pool_summary::UseAccount =
            Rc::new(move |key, everywhere, _, cx| {
                let _ = entity.update(cx, |this, cx| this.use_account(key.clone(), everywhere, cx));
            });
        let accounts = crate::pool_summary::render_accounts(
            &summary,
            everywhere_account(hosts, host),
            self.switching.as_ref(),
            self.switched.as_ref(),
            open,
            use_account,
            t,
            cx,
        );
        let display = PoolDisplay::read(cx);
        div()
            .when(hosts.len() > 1, |el| {
                el.child(self.render_host_tabs(hosts, host, t, cx))
            })
            .child(accounts)
            .when(display.summary(), |el| {
                el.child(usage_divider(t))
                    .child(crate::pool_summary::render_body(&summary, t, cx))
            })
            .into_any_element()
    }

    fn render_host_tabs(
        &self,
        hosts: &[HostUsage],
        picked: &HostUsage,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .flex_wrap()
            .gap(px(4.0))
            .px(px(12.0))
            .pt(px(8.0))
            .children(hosts.iter().map(|host| {
                let selected = host.connection_id == picked.connection_id;
                let connection_id = host.connection_id.clone();
                div()
                    .id(SharedString::from(format!(
                        "claude-pool-host:{connection_id}"
                    )))
                    .cursor_pointer()
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .text_size(okena_ui::tokens::ui_text_sm(cx))
                    .text_color(rgb(if selected {
                        t.text_primary
                    } else {
                        t.text_muted
                    }))
                    .when(selected, |el| {
                        el.bg(okena_ui::theme::with_alpha(t.border_active, 0.22))
                    })
                    .hover(|el| el.text_color(rgb(t.text_primary)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pool_host = Some(connection_id.clone());
                        this.switched = None;
                        cx.notify();
                    }))
                    .child(crate::pool_summary::host_label(host))
            }))
    }

    /// One pool account's usage with its history chart, or `None` when the
    /// account is gone.
    fn render_account_detail(
        &self,
        key: &AccountKey,
        t: &ThemeColors,
        cx: &App,
    ) -> Option<AnyElement> {
        let hosts = pool_hosts(self.store.read(cx));
        let (host, account) = find_account(&hosts, key)?;
        let entry = self.pool_history.read(cx).entries.get(key);
        let detail = entry
            .map(|entry| entry.windows.as_slice())
            .unwrap_or_default();
        let error = entry.and_then(|entry| entry.error.clone());
        Some(
            div()
                .child(crate::pool_usage::render_body(
                    host,
                    account,
                    detail,
                    &self.chart_state,
                    t,
                    cx,
                ))
                .when_some(error, |el, error| {
                    el.child(
                        div()
                            .px(px(12.0))
                            .pb(px(10.0))
                            .text_size(okena_ui::tokens::ui_text_xs(cx))
                            .text_color(rgb(t.text_muted))
                            .child(format!("History unavailable: {error}")),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_usage_body(
        &self,
        data: &ApiProviderUsage,
        working: WorkingDays,
        t: &ThemeColors,
        cx: &App,
    ) -> Div {
        let rows: Vec<AnyElement> = data
            .windows
            .iter()
            .filter_map(|window| {
                let (label, marker_id) = popover_row_identity(window)?;
                Some(
                    render_usage_row(
                        t,
                        cx,
                        &window_row(window, label, marker_id),
                        working,
                        window_points(window),
                        &self.chart_state,
                    )
                    .into_any_element(),
                )
            })
            .collect();

        usage_body_container()
            .children(rows)
            .when_some(data.extra_usage.as_ref(), |el, extra| {
                if !extra.is_enabled {
                    return el;
                }
                el.child(usage_divider(t))
                    .child(render_extra_usage_row(t, cx, extra))
            })
    }
}

/// Plan badge, plus the daemon's machine when it is not this one.
fn header_badge(plan: Option<&str>, source: Option<&str>) -> Option<String> {
    let plan = plan.map(capitalize_first);
    match (plan, source) {
        (Some(plan), Some(source)) => Some(format!("{plan} · {source}")),
        (Some(plan), None) => Some(plan),
        (None, Some(source)) => Some(source.to_string()),
        (None, None) => None,
    }
}

/// Popover label + marker id for a window, or `None` when it is hidden.
fn popover_row_identity(window: &ApiUsageWindow) -> Option<(SharedString, SharedString)> {
    match &window.kind {
        ApiUsageWindowKind::FiveHour => Some(("Session".into(), "claude-marker-session".into())),
        ApiUsageWindowKind::Weekly => Some(("Weekly".into(), "claude-marker-weekly".into())),
        ApiUsageWindowKind::WeeklyScoped { model } if should_show_scoped(window) => {
            Some((model.clone().into(), marker_id_for_scoped(model)))
        }
        _ => None,
    }
}

/// Status-bar label for a window, or `None` when it stays out of the trigger.
fn trigger_label(window: &ApiUsageWindow) -> Option<SharedString> {
    match &window.kind {
        ApiUsageWindowKind::FiveHour => Some("5h".into()),
        ApiUsageWindowKind::Weekly => Some("7d".into()),
        ApiUsageWindowKind::WeeklyScoped { model } if should_show_scoped_in_trigger(window) => {
            Some(model.clone().into())
        }
        _ => None,
    }
}

fn should_show_scoped(window: &ApiUsageWindow) -> bool {
    window.active || window.used_percent >= 0.5
}

fn should_show_scoped_in_trigger(window: &ApiUsageWindow) -> bool {
    window.active || window.used_percent >= 80.0
}

fn marker_id_for_scoped(label: &str) -> SharedString {
    let slug: String = label
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    format!("claude-marker-scoped-{slug}").into()
}

fn render_extra_usage_row(t: &ThemeColors, cx: &App, extra: &ApiExtraUsage) -> impl IntoElement {
    v_flex()
        .gap(px(5.0))
        .child(usage_kv_row(
            t,
            cx,
            "Extra Usage",
            format!(
                "${:.2} / ${:.2}",
                extra.used_credits_cents / 100.0,
                extra.monthly_limit_cents / 100.0
            ),
            t.text_primary,
        ))
        .child(render_simple_bar(t, extra.utilization))
}

impl Render for ClaudeUsage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);

        let hosts = pool_hosts(self.store.read(cx));
        let triggers = if hosts.is_empty() {
            let items = login_trigger_items(read_working_days(cx), cx);
            if items.is_empty() {
                return div().size_0().into_any_element();
            }
            vec![self.render_trigger(Trigger::Login, usage_trigger_items(&t, cx, &items), &t, cx)]
        } else {
            // One item however many hosts and accounts there are: this
            // machine's, else the first host's. The popover has the rest.
            let content = picked_host(&hosts, None).and_then(|host| {
                let summary = crate::pool_summary::summarize(
                    &host.connection_id,
                    &host.host_name,
                    &host.usage,
                )?;
                let display = PoolDisplay::read(cx);
                let mut content = crate::pool_summary::render_trigger(&summary, display, &t, cx)
                    .unwrap_or_default();
                if (display.accounts || content.is_empty())
                    && let Some(account) = shown_account(host_pool(host)?)
                {
                    let working = WorkingDays::from_indices(&host.usage.working_days);
                    content.insert(
                        0,
                        crate::pool_usage::render_trigger(account, working, &t, cx),
                    );
                }
                Some(content)
            });
            let triggers: Vec<AnyElement> = content
                .into_iter()
                .map(|content| self.render_trigger(Trigger::Pool, content, &t, cx))
                .collect();
            triggers
        };
        // The agent's icon leads its figures, so several agents' bars side by
        // side on the Usage bar say whose is whose.
        h_flex()
            .gap(px(4.0))
            .items_center()
            .when(!triggers.is_empty(), |el| {
                el.child(crate::bar::agent_icon(
                    crate::selection::Agent::Claude,
                    t.text_muted,
                ))
            })
            .children(triggers)
            .child(self.render_popover(&t, cx))
            .into_any_element()
    }
}

impl ClaudeUsage {
    fn render_trigger(
        &self,
        trigger: Trigger,
        content: Vec<AnyElement>,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        let bounds_trigger = trigger.clone();
        let id: SharedString = match &trigger {
            Trigger::Login => "claude-usage-trigger".into(),
            Trigger::Pool => "claude-pool-trigger".into(),
        };
        h_flex()
            .id(id)
            .cursor_pointer()
            .gap(px(8.0))
            .px(px(4.0))
            .py(px(1.0))
            .rounded(px(3.0))
            .hover(|s| s.bg(rgb(t.bg_hover)))
            .children(content)
            .child(
                canvas(
                    move |bounds, window, app| {
                        entity.update(app, |this, _cx| {
                            let open = this.popover_visible && this.active == bounds_trigger;
                            let slot = this
                                .trigger_bounds
                                .entry(bounds_trigger.clone())
                                .or_default();
                            okena_ui::popover::record_trigger_bounds(slot, bounds, open, window);
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .on_hover(cx.listener(move |this, hovered: &bool, _window, cx| {
                if *hovered {
                    this.show_popover(trigger.clone(), cx);
                } else if this.active == trigger {
                    this.hide_popover(cx);
                }
            }))
            .into_any_element()
    }
}

/// The host and the published account `key` names.
fn find_account<'a>(
    hosts: &'a [HostUsage],
    key: &AccountKey,
) -> Option<(&'a HostUsage, &'a okena_core::api::ApiPoolAccount)> {
    let host = hosts
        .iter()
        .find(|host| host.connection_id == key.connection_id)?;
    let account = host_pool(host)?
        .accounts
        .iter()
        .find(|account| account.id == key.account_id)?;
    Some((host, account))
}

/// The host with this connection id, else this machine, else the first.
fn picked_host<'a>(hosts: &'a [HostUsage], picked: Option<&str>) -> Option<&'a HostUsage> {
    let with_id = |id: &str| hosts.iter().find(|host| host.connection_id == id);
    picked
        .and_then(with_id)
        .or_else(|| with_id(LOCAL_DAEMON_CONNECTION_ID))
        .or_else(|| hosts.first())
}

/// The account the status bar shows: the one in use. An older daemon does not
/// say which that is.
fn shown_account(pool: &ApiPool) -> Option<&ApiPoolAccount> {
    let in_use = pool.accounts.iter().find(|account| account.in_use);
    in_use.or_else(|| pool.accounts.first())
}

/// The account in use on `host` when other machines have it too and use another
/// one. This machine must have it: its daemon tells the others.
fn everywhere_account<'a>(
    hosts: &'a [HostUsage],
    host: &'a HostUsage,
) -> Option<&'a ApiPoolAccount> {
    let account = host_pool(host)?.accounts.iter().find(|a| a.in_use)?;
    let on = |host: &'a HostUsage| {
        host_pool(host)?
            .accounts
            .iter()
            .find(|a| a.id == account.id)
    };
    on(picked_host(hosts, Some(LOCAL_DAEMON_CONNECTION_ID))
        .filter(|host| host.connection_id == LOCAL_DAEMON_CONNECTION_ID)?)?;
    let elsewhere = hosts.iter().filter_map(on).any(|account| !account.in_use);
    elsewhere.then_some(account)
}

/// The `claude` login's usage for the status bar, empty before the daemon
/// reported any.
fn login_trigger_items(working: WorkingDays, cx: &mut App) -> Vec<okena_usage::TriggerItem> {
    provider_usage(ApiUsageProvider::Claude, cx)
        .map(|data| trigger_items(&data, working))
        .unwrap_or_default()
}

/// The figures the status bar previews, left to right.
///
/// Rate-limit windows come first, as the limits an account is actually
/// spending against. An enterprise account has none of them — its whole
/// allowance is the monthly extra-usage budget — so when no window is shown
/// that budget becomes the headline, rather than leaving a bare icon that
/// says nothing until it is hovered.
fn trigger_items(data: &ApiProviderUsage, working: WorkingDays) -> Vec<okena_usage::TriggerItem> {
    let mut items: Vec<okena_usage::TriggerItem> = data
        .windows
        .iter()
        .filter_map(|window| {
            let label = trigger_label(window)?;
            Some(window_trigger_item(window, label, working))
        })
        .collect();
    if items.is_empty()
        && let Some(extra) = data.extra_usage.as_ref()
        && extra.is_enabled
        && extra.monthly_limit_cents > 0.0
    {
        // No reset is reported for the monthly budget, so there is no pace to
        // compare against — the colour comes from the figure alone.
        items.push(("Extra".into(), extra.utilization, None));
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    // gpui::* re-exports a `test` attribute macro that conflicts with the built-in;
    // alias the built-in so `#[test]` works normally in this module.
    use core::prelude::rust_2024::test;

    fn window(kind: ApiUsageWindowKind, used_percent: f64, active: bool) -> ApiUsageWindow {
        ApiUsageWindow {
            id: "x".into(),
            label: "x".into(),
            kind,
            used_percent,
            window_seconds: 604800.0,
            reset_at: None,
            active,
            history: Vec::new(),
        }
    }

    #[test]
    fn scoped_rows_follow_visibility_thresholds() {
        let fable = |pct, active| {
            window(
                ApiUsageWindowKind::WeeklyScoped {
                    model: "Fable".into(),
                },
                pct,
                active,
            )
        };
        assert!(popover_row_identity(&fable(0.0, false)).is_none());
        assert!(popover_row_identity(&fable(0.5, false)).is_some());
        assert!(trigger_label(&fable(79.0, false)).is_none());
        assert_eq!(trigger_label(&fable(10.0, true)).as_deref(), Some("Fable"));
        assert_eq!(
            popover_row_identity(&fable(1.0, false)).map(|(_, id)| id),
            Some("claude-marker-scoped-fable".into())
        );
        assert_eq!(
            trigger_label(&window(ApiUsageWindowKind::FiveHour, 1.0, true)).as_deref(),
            Some("5h")
        );
    }

    /// A host with these accounts, the first letter of each being its id and a
    /// `*` marking the one in use.
    fn host(connection_id: &str, accounts: &[&str]) -> HostUsage {
        let amount = serde_json::json!({"work_seconds": 0.0, "account_week_percent": 0.0});
        let accounts: Vec<_> = accounts
            .iter()
            .map(|name| {
                serde_json::json!({
                    "id": &name[..1],
                    "label": name,
                    "used_today_percent": 0.0,
                    "in_use": name.ends_with('*'),
                })
            })
            .collect();
        let pool = serde_json::json!({
            "today": {
                "left": amount, "used": amount, "safe_per_day": amount, "off_day": amount,
            },
            "nonstop": {"type": "blocked"},
            "pace": {
                "session_fill_seconds": 1.0,
                "session_week_percent": 1.0,
                "from_history": false,
            },
            "accounts": accounts,
        });
        let mut claude = ApiProviderUsage::empty(
            ApiUsageProvider::Claude,
            okena_core::api::ApiUsageStatus::Ok,
        );
        claude.pool = Some(serde_json::from_value(pool).unwrap());
        HostUsage {
            connection_id: connection_id.into(),
            host_name: connection_id.into(),
            usage: okena_core::api::ApiUsage {
                providers: vec![claude],
                ..Default::default()
            },
        }
    }

    #[test]
    fn the_bar_shows_the_account_in_use_on_this_machine() {
        let hosts = [
            host("box", &["a", "b*"]),
            host(LOCAL_DAEMON_CONNECTION_ID, &["a*", "b"]),
        ];
        let shown = |picked| {
            let host = picked_host(&hosts, picked).unwrap();
            let account = shown_account(host_pool(host).unwrap()).unwrap();
            (host.connection_id.as_str(), account.id.as_str())
        };
        assert_eq!(shown(None), (LOCAL_DAEMON_CONNECTION_ID, "a"));
        assert_eq!(shown(Some("box")), ("box", "b"));
        assert_eq!(shown(Some("gone")), (LOCAL_DAEMON_CONNECTION_ID, "a"));
        assert_eq!(picked_host(&hosts[..1], None).unwrap().connection_id, "box");
    }

    #[test]
    fn an_account_is_offered_everywhere_only_where_that_changes_something() {
        let local = |accounts: &[&str]| host(LOCAL_DAEMON_CONNECTION_ID, accounts);
        let offered = |hosts: &[HostUsage], index: usize| {
            everywhere_account(hosts, &hosts[index]).map(|account| account.id.clone())
        };
        let differ = [local(&["a*", "b"]), host("box", &["a", "b*"])];
        assert_eq!(offered(&differ, 0).as_deref(), Some("a"));
        assert_eq!(offered(&differ, 1).as_deref(), Some("b"));
        let same = [local(&["a*", "b"]), host("box", &["a*", "b"])];
        assert_eq!(offered(&same, 0), None);
        let only_there = [local(&["a*"]), host("box", &["a", "c*"])];
        assert_eq!(offered(&only_there, 1), None, "this machine cannot tell");
    }

    fn usage_with_extra(windows: Vec<ApiUsageWindow>, extra: ApiExtraUsage) -> ApiProviderUsage {
        let mut usage = ApiProviderUsage::empty(
            ApiUsageProvider::Claude,
            okena_core::api::ApiUsageStatus::Ok,
        );
        usage.windows = windows;
        usage.extra_usage = Some(extra);
        usage
    }

    fn budget(is_enabled: bool, monthly_limit_cents: f64) -> ApiExtraUsage {
        ApiExtraUsage {
            is_enabled,
            monthly_limit_cents,
            used_credits_cents: 92146.0,
            utilization: 61.43,
        }
    }

    /// An enterprise account is billed against a monthly budget and reports no
    /// session or weekly window at all, so without this the status bar shows a
    /// bare icon and the figure is only reachable by hovering.
    #[test]
    fn an_enterprise_budget_is_the_headline_when_no_window_is() {
        let items = trigger_items(
            &usage_with_extra(Vec::new(), budget(true, 150000.0)),
            WorkingDays::all(),
        );
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].0, "Extra");
        assert_eq!(items[0].1, 61.43);
        assert_eq!(items[0].2, None, "a monthly budget reports no pace");
    }

    /// On a plan that has both, the budget stays out of the bar.
    #[test]
    fn a_budget_stays_behind_the_windows_it_supplements() {
        let items = trigger_items(
            &usage_with_extra(
                vec![window(ApiUsageWindowKind::FiveHour, 10.0, true)],
                budget(true, 150000.0),
            ),
            WorkingDays::all(),
        );
        let labels: Vec<_> = items.into_iter().map(|(label, _, _)| label).collect();
        assert_eq!(labels, vec!["5h"], "{labels:?}");
    }

    /// A budget that is switched off, or has no limit, is no headline either.
    #[test]
    fn a_budget_with_nothing_to_measure_is_not_shown() {
        for extra in [budget(false, 150000.0), budget(true, 0.0)] {
            assert!(
                trigger_items(&usage_with_extra(Vec::new(), extra), WorkingDays::all()).is_empty()
            );
        }
    }

    #[test]
    fn header_badge_labels_remote_source() {
        assert_eq!(header_badge(Some("max"), None).as_deref(), Some("Max"));
        assert_eq!(
            header_badge(Some("max"), Some("studio")).as_deref(),
            Some("Max · studio")
        );
        assert_eq!(header_badge(None, None), None);
    }
}
