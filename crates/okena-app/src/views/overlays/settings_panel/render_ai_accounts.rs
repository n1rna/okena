//! Settings → AI Proxy → Accounts: one table with a row per Claude account and
//! a column per machine, whose cells say how far that machine may use the
//! account and change it.

use crate::settings::settings_entity;
use crate::theme::{ThemeColors, theme};
use crate::ui::tokens::{ui_text_md, ui_text_ms, ui_text_sm};
use crate::views::components::simple_input::SimpleInput;
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::ai_proxy::{
    AiAccount, AiAccountRule, AiLoginState, AiPendingLogin, AiProxyCommand, AiProxyStatus,
    AiRoutingPolicy, AiUsage,
};
use okena_core::claude_accounts::{ClaudeAccountAccess, ClaudeAccountsCommand, ClaudeAccountsPeer};
use okena_ui::button::button;
use okena_ui::dropdown::{dropdown_button, dropdown_overlay};
use okena_ui::empty_state::empty_state;
use okena_ui::menu::menu_separator;

use super::SettingsPanel;
use super::components::*;
use super::render_ai_proxy::{account_title, format_remaining, login_age_text, now_ms, usage_text};
use super::render_ai_sharing::RowEdit;

const MACHINE_WIDTH: Pixels = px(116.0);
const ACCOUNT_MIN_WIDTH: Pixels = px(190.0);

/// A column: this machine, or a connected one.
#[derive(Clone, Debug)]
pub(super) struct Machine {
    /// The connection; `None` for this machine.
    id: Option<String>,
    name: String,
    /// New terminals there go through the AI proxy.
    routed: bool,
    policy: AiRoutingPolicy,
    accounts: Vec<AiAccount>,
    unreachable: bool,
}

impl Machine {
    pub(super) fn local(status: &AiProxyStatus, routed: bool) -> Self {
        Self {
            id: None,
            name: if cfg!(target_os = "macos") {
                "This Mac".into()
            } else {
                "This Machine".into()
            },
            routed,
            policy: status.routing.default.clone(),
            accounts: status.accounts.clone(),
            unreachable: false,
        }
    }

    pub(super) fn peer(peer: &ClaudeAccountsPeer) -> Self {
        Self {
            id: Some(peer.connection_id.clone()),
            name: peer.name.clone(),
            routed: peer.routed,
            policy: peer.policy.clone(),
            accounts: peer.accounts.clone(),
            unreachable: peer.error.is_some(),
        }
    }

    fn account(&self, id: &str) -> Option<&AiAccount> {
        self.accounts.iter().find(|account| account.id == id)
    }
}

/// What a cell shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cell {
    Access(ClaudeAccountAccess),
    /// Not on that machine, but this one can copy it there.
    CanAdd,
    Missing,
}

fn cell(machines: &[Machine], machine: &Machine, account_id: &str) -> Cell {
    if machine.unreachable {
        return Cell::Missing;
    }
    if let Some(account) = machine.account(account_id) {
        return Cell::Access(ClaudeAccountAccess::of(account, &machine.policy));
    }
    // Only the token of an account added with Add Account works on more than
    // one machine, and this machine's daemon copies only what it has.
    let here = machines.iter().find(|machine| machine.id.is_none());
    let copyable = here
        .and_then(|here| here.account(account_id))
        .is_some_and(|account| account.token_ends_ms.is_some());
    if copyable && machine.id.is_some() {
        Cell::CanAdd
    } else {
        Cell::Missing
    }
}

/// Whether some connected machine misses an account that can be copied to it.
fn misses_accounts(machines: &[Machine], rows: &[Row]) -> bool {
    machines.iter().any(|machine| {
        rows.iter()
            .any(|row| cell(machines, machine, &row.account.id) == Cell::CanAdd)
    })
}

/// A row: one account, on however many machines it is.
#[derive(Debug)]
struct Row {
    /// As this machine has it, else the first that does, with the usage of all.
    account: AiAccount,
    /// The machines that have it.
    on: Vec<String>,
    /// The machines where it has to log in again.
    needs_login: Vec<String>,
}

fn rows(machines: &[Machine], now: i64) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for machine in machines {
        for account in &machine.accounts {
            let index = match rows.iter().position(|row| row.account.id == account.id) {
                Some(index) => {
                    let known = &mut rows[index].account;
                    known.requests += account.requests;
                    known.last_used_ms = known.last_used_ms.max(account.last_used_ms);
                    merge_usage(&mut known.five_hour, &account.five_hour, now);
                    merge_usage(&mut known.seven_day, &account.seven_day, now);
                    index
                }
                None => {
                    let mut account = account.clone();
                    for usage in [&mut account.five_hour, &mut account.seven_day] {
                        usage.take_if(|usage| !is_current(usage, now));
                    }
                    rows.push(Row {
                        account,
                        on: Vec::new(),
                        needs_login: Vec::new(),
                    });
                    rows.len() - 1
                }
            };
            rows[index].on.push(machine.name.clone());
            if account.needs_login {
                rows[index].needs_login.push(machine.name.clone());
            }
        }
    }
    rows
}

fn is_current(usage: &AiUsage, now: i64) -> bool {
    usage.resets_at_ms.is_none_or(|reset| reset > now)
}

/// The machines see the same quota at different times. Within a window it only
/// grows, so the highest is the latest.
fn merge_usage(known: &mut Option<AiUsage>, other: &Option<AiUsage>, now: i64) {
    let Some(other) = other.as_ref().filter(|usage| is_current(usage, now)) else {
        return;
    };
    if known
        .as_ref()
        .is_none_or(|known| known.utilization < other.utilization)
    {
        *known = Some(other.clone());
    }
}

/// What is wrong with the login of an account, and where when only there.
fn login_problem(row: &Row, now: i64) -> Option<String> {
    if row.needs_login.len() == row.on.len() {
        return Some("Needs a new login".into());
    }
    if !row.needs_login.is_empty() {
        let machines = row.needs_login.join(", ");
        return Some(format!("Needs a new login on {machines}"));
    }
    let ends = row.account.token_ends_ms?;
    (row.account.login_state(now) == AiLoginState::Expiring)
        .then(|| format!("Login ends in {}", format_remaining((ends - now).max(0))))
}

/// Usage and login of an account on one line. What a machine may do with it is
/// in the cells.
fn row_details(row: &Row, now: i64) -> String {
    let account = &row.account;
    let mut details = Vec::new();
    if account.five_hour.is_none() && account.seven_day.is_none() {
        details.push("Usage not known yet".to_owned());
    }
    for (window, usage) in [("5h", &account.five_hour), ("7d", &account.seven_day)] {
        if usage.is_some() {
            details.push(usage_text(window, usage.as_ref(), now));
        }
    }
    if account.token_ends_ms.is_none()
        && let Some(days) = account.login_age_days(now)
    {
        details.push(login_age_text(days));
    }
    details.join(" \u{2022} ")
}

/// The cell a dropdown is open for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct CellKey {
    machine: Option<String>,
    /// `None` for the accounts added later.
    account: Option<String>,
}

impl CellKey {
    fn element_id(&self, prefix: &str) -> SharedString {
        let machine = self.machine.as_deref().unwrap_or("local");
        let account = self.account.as_deref().unwrap_or("new");
        format!("{prefix}-{machine}-{account}").into()
    }
}

fn access_label(access: ClaudeAccountAccess) -> &'static str {
    match access {
        ClaudeAccountAccess::First => "Use First",
        ClaudeAccountAccess::Allow => "Allowed",
        ClaudeAccountAccess::Never => "Never",
        ClaudeAccountAccess::Paused => "Paused",
    }
}

fn access_description(access: ClaudeAccountAccess, new_accounts: bool) -> &'static str {
    match access {
        ClaudeAccountAccess::First => "Before the others, until its limit",
        ClaudeAccountAccess::Allow if new_accounts => "Used once they are added",
        ClaudeAccountAccess::Allow => "When the first one is at its limit",
        ClaudeAccountAccess::Never => "Only by projects that allow it",
        ClaudeAccountAccess::Paused => "By no project at all",
    }
}

/// An entry of a cell's dropdown.
#[derive(Debug)]
struct Choice {
    label: String,
    description: Option<&'static str>,
    selected: bool,
    command: ClaudeAccountsCommand,
}

/// What a cell's dropdown offers, in groups.
fn choices(machines: &[Machine], key: &CellKey) -> Vec<Vec<Choice>> {
    let Some(machine) = machines.iter().find(|machine| machine.id == key.machine) else {
        return Vec::new();
    };
    let options: &[ClaudeAccountAccess] = match &key.account {
        Some(_) => &[
            ClaudeAccountAccess::First,
            ClaudeAccountAccess::Allow,
            ClaudeAccountAccess::Never,
            ClaudeAccountAccess::Paused,
        ],
        None => &[ClaudeAccountAccess::Allow, ClaudeAccountAccess::Never],
    };
    let current = match &key.account {
        Some(id) => machine
            .account(id)
            .map(|account| ClaudeAccountAccess::of(account, &machine.policy)),
        None => Some(new_accounts_access(&machine.policy)),
    };
    let mut groups = vec![
        options
            .iter()
            .map(|access| Choice {
                label: access_label(*access).into(),
                description: Some(access_description(*access, key.account.is_none())),
                selected: current == Some(*access),
                command: ClaudeAccountsCommand::SetAccess {
                    account_id: key.account.clone(),
                    access: *access,
                    machine: key.machine.clone(),
                },
            })
            .collect::<Vec<_>>(),
    ];
    let Some(account_id) = &key.account else {
        return groups;
    };
    let on = |machine: &&Machine| !machine.unreachable && machine.account(account_id).is_some();
    // This machine tells the others, about an account it has itself.
    let everywhere = machines.iter().filter(on).count() > 1
        && machines
            .iter()
            .filter(on)
            .any(|machine| machine.id.is_none());
    let plain = |label: String, command: ClaudeAccountsCommand| Choice {
        label,
        description: None,
        selected: false,
        command,
    };
    if everywhere {
        groups.push(vec![plain(
            "Use First Everywhere".into(),
            ClaudeAccountsCommand::Use {
                account_id: account_id.clone(),
                machine: None,
                everywhere: true,
            },
        )]);
    }
    groups.push(vec![plain(
        format!("Remove from {}", machine.name),
        ClaudeAccountsCommand::Remove {
            account_id: account_id.clone(),
            machine: key.machine.clone(),
            everywhere: false,
        },
    )]);
    groups
}

fn new_accounts_access(policy: &AiRoutingPolicy) -> ClaudeAccountAccess {
    match policy.others {
        AiAccountRule::Forbid => ClaudeAccountAccess::Never,
        AiAccountRule::Prefer | AiAccountRule::Allow => ClaudeAccountAccess::Allow,
    }
}

impl SettingsPanel {
    /// This machine and the connected ones, as last seen.
    fn ai_machines(&self, status: &AiProxyStatus, cx: &App) -> Vec<Machine> {
        let routed = settings_entity(cx).read(cx).settings.ai_proxy_enabled;
        let peers = self.ai_sharing.state.iter().flat_map(|state| &state.peers);
        std::iter::once(Machine::local(status, routed))
            .chain(peers.map(Machine::peer))
            .collect()
    }

    /// The table with what belongs to it. `relogin` is the running login of an
    /// account that was in the pool before.
    pub(super) fn render_ai_accounts(
        &self,
        status: &AiProxyStatus,
        relogin: Option<(String, AiPendingLogin)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = theme(cx);
        let machines = self.ai_machines(status, cx);
        let now = now_ms();
        let rows = rows(&machines, now);
        let border = |row: Div| row.border_b_1().border_color(rgb(t.border));

        let mut table = v_flex()
            .min_w(ACCOUNT_MIN_WIDTH + MACHINE_WIDTH * machines.len() as f32 + px(24.0))
            .w_full()
            .child(border(render_header(&machines, cx)))
            .child(border(self.render_routing_row(&machines, cx)));
        if rows.is_empty() {
            table = table.child(border(
                empty_state(
                    "No accounts yet. Until one is added, requests use each terminal's own Claude login.",
                    &t,
                    cx,
                )
                .py(px(16.0)),
            ));
        }
        for row in &rows {
            let relogin_step = self.render_claude_relogin(&row.account.id, &row.account.label, cx);
            table = table.child(border(
                div()
                    .child(self.render_account_row(&machines, row, now, cx))
                    .children(relogin_step),
            ));
            if let Some((_, login)) = relogin.as_ref().filter(|(id, _)| *id == row.account.id) {
                table = table.child(self.render_ai_login_finish(
                    login.clone(),
                    true,
                    self.ai_proxy.busy,
                    cx,
                ));
            }
        }
        table = table.child(self.render_new_accounts_row(&machines, cx));

        let busy = self.ai_proxy.busy || self.ai_sharing.busy();
        let unreachable = self
            .ai_sharing
            .state
            .iter()
            .flat_map(|state| &state.peers)
            .filter_map(|peer| Some(format!("{}: {}", peer.name, peer.error.as_ref()?)));
        div()
            .child(section_header("Accounts", &t, cx))
            .child(section_note(
                "Which account Claude uses on each machine. Change one here and the terminals \
                 there follow, also the running ones.",
                &t,
                cx,
            ))
            .child(
                section_container(&t).child(
                    div()
                        .id("ai-accounts-table")
                        .w_full()
                        .overflow_x_scroll()
                        .child(table),
                ),
            )
            .children(unreachable.map(|text| {
                section_note(text, &t, cx)
                    .pt(px(2.0))
                    .text_color(rgb(t.warning))
            }))
            .child(self.render_ai_sharing_messages(cx))
            .child(
                h_flex()
                    .px(px(16.0))
                    .pt(px(4.0))
                    .justify_end()
                    .gap(px(6.0))
                    .when(misses_accounts(&machines, &rows), |row| {
                        row.child(
                            button("ai-proxy-copy", "Add Missing Accounts", &t).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.ai_sharing_command(ClaudeAccountsCommand::ShareAll, cx);
                                }),
                            ),
                        )
                    })
                    .child(
                        button(
                            "ai-proxy-refresh",
                            if busy { "Refreshing..." } else { "Refresh" },
                            &t,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ai_proxy_command(AiProxyCommand::CheckUsage, cx);
                            this.ai_sharing_command(
                                ClaudeAccountsCommand::Status { peers: true },
                                cx,
                            );
                        })),
                    ),
            )
    }

    fn render_routing_row(&self, machines: &[Machine], cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        table_row(
            row_text(
                "AI Proxy",
                "For new terminals. Off: the machine's own Claude login.",
                cx,
            ),
            machines.iter().map(|machine| {
                if machine.unreachable {
                    return dash(cx);
                }
                let (id, routed) = (machine.id.clone(), machine.routed);
                let key = id.as_deref().unwrap_or("local");
                toggle_switch(format!("ai-routed-{key}"), routed, &t)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| match &id {
                            Some(id) => this.ai_sharing_command(
                                ClaudeAccountsCommand::Route {
                                    enabled: !routed,
                                    machine: Some(id.clone()),
                                },
                                cx,
                            ),
                            None => settings_entity(cx).update(cx, |state, cx| {
                                state.set_ai_proxy_enabled(!routed, cx);
                            }),
                        }),
                    )
                    .into_any_element()
            }),
        )
    }

    fn render_account_row(
        &self,
        machines: &[Machine],
        row: &Row,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = theme(cx);
        let account = &row.account;
        let here = machines
            .iter()
            .find(|machine| machine.id.is_none())
            .and_then(|machine| machine.account(&account.id));
        let expiring = account.login_state(now) != AiLoginState::Ok;
        let urgent = expiring || !row.needs_login.is_empty();
        let long_lived = account.token_ends_ms.is_some();
        // A normal login belongs to its machine.
        let can_log_in = here.is_some() || long_lived;
        let edit = self.ai_sharing.row_edit.as_ref();
        let renaming = edit == Some(&RowEdit::Rename(account.id.clone()));
        let deleting = edit == Some(&RowEdit::Delete(account.id.clone()));
        let info = row_text(&account_title(account), &row_details(row, now), cx)
            .children(login_problem(row, now).map(|problem| {
                div()
                    .text_size(ui_text_sm(cx))
                    .text_color(rgb(t.warning))
                    .child(problem)
            }))
            .child(if renaming {
                self.render_rename(account, cx)
            } else if deleting {
                self.render_delete(row, cx)
            } else {
                self.render_row_actions(account, can_log_in, urgent, cx)
            });
        let cells: Vec<AnyElement> = machines
            .iter()
            .map(|machine| {
                let key = CellKey {
                    machine: machine.id.clone(),
                    account: Some(account.id.clone()),
                };
                match (cell(machines, machine, &account.id), &machine.id) {
                    (Cell::Access(access), _) => self.render_access(key, access, cx),
                    (Cell::CanAdd, Some(id)) => {
                        let share = ClaudeAccountsCommand::Share {
                            account_id: account.id.clone(),
                            machine: id.clone(),
                        };
                        button(key.element_id("ai-add"), "Add", &t)
                            .px(px(8.0))
                            .h(px(26.0))
                            .flex()
                            .items_center()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ai_sharing_command(share.clone(), cx);
                            }))
                            .into_any_element()
                    }
                    _ => dash(cx),
                }
            })
            .collect();
        table_row(info, cells)
    }

    /// Rename, log in again and delete.
    fn render_row_actions(
        &self,
        account: &AiAccount,
        can_log_in: bool,
        urgent: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = theme(cx);
        let (id, label) = (account.id.clone(), account.label.clone());
        let long_lived = account.token_ends_ms.is_some();
        let log_in = cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.log_in_again(&id, &label, long_lived, cx);
        });
        let (id, label) = (account.id.clone(), account.label.clone());
        let rename = cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.close_all_dropdowns();
            this.ai_sharing.row_edit = Some(RowEdit::Rename(id.clone()));
            this.ai_sharing.rename_input.update(cx, |input, cx| {
                input.set_value(label.clone(), cx);
                input.select_all(cx);
                input.focus(window, cx);
            });
            cx.notify();
        });
        let id = account.id.clone();
        let delete = cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.close_all_dropdowns();
            this.ai_sharing.row_edit = Some(RowEdit::Delete(id.clone()));
            cx.notify();
        });
        let id = &account.id;
        let log_in_id = format!("ai-account-relogin-{id}");
        h_flex()
            .flex_wrap()
            .pt(px(3.0))
            .gap_x(px(12.0))
            .gap_y(px(4.0))
            .when(can_log_in, |row| {
                let log_in_button = if urgent {
                    small_button(log_in_id, "Log In Again", &t)
                } else {
                    text_action(log_in_id, "Log In Again", cx)
                };
                row.child(log_in_button.on_click(log_in))
            })
            .child(text_action(format!("ai-account-rename-{id}"), "Rename", cx).on_click(rename))
            .child(text_action(format!("ai-account-delete-{id}"), "Delete", cx).on_click(delete))
    }

    fn render_rename(&self, account: &AiAccount, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let id = account.id.clone();
        h_flex()
            .pt(px(4.0))
            .gap(px(6.0))
            .on_key_down(cx.listener({
                let id = id.clone();
                move |this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" {
                        cx.stop_propagation();
                        this.save_account_name(&id, cx);
                    }
                }
            }))
            .child(
                input_box(&t)
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(SimpleInput::new(&self.ai_sharing.rename_input)),
            )
            .child(
                small_button("ai-account-rename-save", "Save", &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.save_account_name(&id, cx))),
            )
            .child(self.render_row_cancel(cx))
    }

    fn save_account_name(&mut self, id: &str, cx: &mut Context<Self>) {
        let input = self.ai_sharing.rename_input.read(cx);
        let label = input.value().trim().to_owned();
        // One change at a time; the name stays in the box until then.
        if label.is_empty() || self.ai_sharing.changing() {
            return;
        }
        self.ai_sharing.row_edit = None;
        self.ai_sharing_command(
            ClaudeAccountsCommand::Rename {
                account_id: id.to_owned(),
                label,
            },
            cx,
        );
    }

    fn render_delete(&self, row: &Row, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let id = row.account.id.clone();
        v_flex()
            .pt(px(4.0))
            .gap(px(6.0))
            .child(
                div()
                    .text_size(ui_text_sm(cx))
                    .text_color(rgb(t.text_primary))
                    .child(format!(
                        "Delete it from {}? To use it again you have to sign in again.",
                        and_list(&row.on)
                    )),
            )
            .child(
                h_flex()
                    .gap(px(6.0))
                    .child(
                        small_button("ai-account-delete-confirm", "Delete", &t)
                            .text_color(rgb(t.term_red))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.ai_sharing.changing() {
                                    return;
                                }
                                this.ai_sharing.row_edit = None;
                                this.ai_sharing_command(
                                    ClaudeAccountsCommand::Remove {
                                        account_id: id.clone(),
                                        machine: None,
                                        everywhere: true,
                                    },
                                    cx,
                                );
                            })),
                    )
                    .child(self.render_row_cancel(cx)),
            )
    }

    fn render_row_cancel(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        small_button("ai-account-edit-cancel", "Cancel", &theme(cx)).on_click(cx.listener(
            |this, _, _, cx| {
                this.ai_sharing.row_edit = None;
                cx.notify();
            },
        ))
    }

    fn render_new_accounts_row(&self, machines: &[Machine], cx: &mut Context<Self>) -> Div {
        let cells: Vec<AnyElement> = machines
            .iter()
            .map(|machine| {
                if machine.unreachable {
                    return dash(cx);
                }
                let key = CellKey {
                    machine: machine.id.clone(),
                    account: None,
                };
                self.render_access(key, new_accounts_access(&machine.policy), cx)
            })
            .collect();
        table_row(
            row_text("New Accounts", "Accounts you add later", cx),
            cells,
        )
    }

    fn render_access(
        &self,
        key: CellKey,
        access: ClaudeAccountAccess,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let open = self.ai_sharing.open_cell.as_ref() == Some(&key);
        let entity = cx.entity().downgrade();
        let bounds_key = key.clone();
        dropdown_button(
            key.element_id("ai-access"),
            access_label(access),
            open,
            &t,
            cx,
            move |bounds, _, cx: &mut App| {
                let _ = entity.update(cx, |this, _| {
                    this.ai_sharing
                        .cell_bounds
                        .insert(bounds_key.clone(), bounds);
                });
            },
        )
        .min_w(px(0.0))
        .w(px(100.0))
        .h(px(26.0))
        .px(px(8.0))
        .when(access == ClaudeAccountAccess::First, |el| {
            el.bg(okena_ui::theme::with_alpha(t.border_active, 0.22))
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.close_all_dropdowns();
            this.ai_sharing.open_cell = (!open).then(|| key.clone());
            cx.notify();
        }))
        .into_any_element()
    }

    /// The open cell's dropdown and where it goes.
    pub(super) fn render_ai_access_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<(Bounds<Pixels>, AnyElement)> {
        let t = theme(cx);
        let key = self.ai_sharing.open_cell.as_ref()?;
        let bounds = *self.ai_sharing.cell_bounds.get(key)?;
        let machines = self.ai_machines(self.ai_proxy.status()?, cx);
        let mut overlay = dropdown_overlay("ai-access-overlay", &t)
            .w(px(250.0))
            .max_h(px(380.0));
        for (group, entries) in choices(&machines, key).into_iter().enumerate() {
            if group > 0 {
                overlay = overlay.child(menu_separator(&t));
            }
            for (index, choice) in entries.into_iter().enumerate() {
                let (command, selected) = (choice.command, choice.selected);
                overlay = overlay.child(
                    h_flex()
                        .id(SharedString::from(format!("ai-access-{group}-{index}")))
                        .cursor_pointer()
                        .px(px(10.0))
                        .py(px(5.0))
                        .gap(px(8.0))
                        .justify_between()
                        .hover(|el| el.bg(rgb(t.bg_hover)))
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(ui_text_md(cx))
                                        .text_color(rgb(t.text_primary))
                                        .child(choice.label),
                                )
                                .children(choice.description.map(|text| {
                                    div()
                                        .text_size(ui_text_sm(cx))
                                        .text_color(rgb(t.text_muted))
                                        .child(text)
                                })),
                        )
                        .when(selected, |el| {
                            el.child(
                                div()
                                    .text_size(ui_text_sm(cx))
                                    .text_color(rgb(t.border_active))
                                    .child("✓"),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_all_dropdowns();
                            if !selected {
                                this.ai_sharing_command(command.clone(), cx);
                            }
                            cx.notify();
                        })),
                );
            }
        }
        Some((bounds, overlay.into_any_element()))
    }
}

fn render_header(machines: &[Machine], cx: &App) -> Div {
    let t = theme(cx);
    let text = |text: String| {
        div()
            .truncate()
            .text_size(ui_text_sm(cx))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(t.text_muted))
            .child(text)
    };
    table_row(
        v_flex().child(text("Account".into())),
        machines
            .iter()
            .map(|machine| text(machine.name.clone()).into_any_element())
            .collect::<Vec<_>>(),
    )
    .py(px(6.0))
}

/// The account column and one cell per machine, aligned over all rows.
fn table_row(info: Div, cells: impl IntoIterator<Item = AnyElement>) -> Div {
    h_flex()
        .px(px(12.0))
        .py(px(9.0))
        .child(info.flex_1().min_w_0().pr(px(12.0)))
        .children(cells.into_iter().map(|cell| {
            h_flex()
                .flex_none()
                .w(MACHINE_WIDTH - px(8.0))
                .ml(px(4.0))
                .child(cell)
        }))
}

fn row_text(title: &str, description: &str, cx: &App) -> Div {
    let t = theme(cx);
    v_flex()
        .gap(px(2.0))
        .child(
            div()
                .text_size(okena_ui::tokens::ui_text(13.0, cx))
                .text_color(rgb(t.text_primary))
                .child(title.to_owned()),
        )
        .child(
            div()
                .text_size(ui_text_sm(cx))
                .text_color(rgb(t.text_muted))
                .child(description.to_owned()),
        )
}

fn small_button(
    id: impl Into<SharedString>,
    label: &'static str,
    t: &ThemeColors,
) -> Stateful<Div> {
    button(id.into(), label, t).px(px(8.0)).py(px(3.0))
}

/// A quiet button that reads as text.
fn text_action(id: String, label: &'static str, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    div()
        .id(SharedString::from(id))
        .cursor_pointer()
        .text_size(ui_text_sm(cx))
        .text_color(rgb(t.text_secondary))
        .hover(|el| el.text_color(rgb(t.text_primary)).underline())
        .child(label)
}

/// "a", "a and b", "a, b and c".
fn and_list(names: &[String]) -> String {
    match names {
        [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        _ => names.concat(),
    }
}

fn dash(cx: &App) -> AnyElement {
    div()
        .px(px(8.0))
        .text_size(ui_text_ms(cx))
        .text_color(rgb(theme(cx).text_muted))
        .child("\u{2013}")
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    // `gpui::*` brings its own `test`.
    use core::prelude::rust_2024::test;

    const NOW: i64 = 1_800_000_000_000;

    fn account(id: &str, long_lived: bool) -> AiAccount {
        let mut account = serde_json::json!({
            "id": id, "label": id, "email": null, "plan": null, "enabled": true,
            "needs_login": false, "cooldown_until_ms": null, "five_hour": null,
            "seven_day": null, "requests": 1, "last_used_ms": null,
        });
        if long_lived {
            account["token_ends_ms"] = (NOW + 300 * 24 * 60 * 60 * 1000).into();
        }
        serde_json::from_value(account).unwrap()
    }

    fn machine(id: Option<&str>, accounts: Vec<AiAccount>) -> Machine {
        Machine {
            id: id.map(Into::into),
            name: id.unwrap_or("here").into(),
            routed: true,
            policy: AiRoutingPolicy::default(),
            accounts,
            unreachable: false,
        }
    }

    fn usage(utilization: f64, reset: i64) -> Option<AiUsage> {
        Some(AiUsage {
            utilization,
            resets_at_ms: Some(reset),
        })
    }

    #[test]
    fn an_account_on_two_machines_is_one_row_with_its_latest_usage() {
        let (mut here, mut there) = (account("a", true), account("a", true));
        here.five_hour = usage(20.0, NOW + 1);
        there.five_hour = usage(35.0, NOW + 1);
        here.seven_day = usage(90.0, NOW - 1);
        there.seven_day = usage(4.0, NOW + 1);
        there.needs_login = true;
        let machines = [
            machine(None, vec![here]),
            machine(Some("box"), vec![there, account("b", false)]),
        ];
        let rows = rows(&machines, NOW);
        let ids: Vec<_> = rows.iter().map(|row| row.account.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
        let merged = &rows[0].account;
        assert_eq!(merged.five_hour.as_ref().unwrap().utilization, 35.0);
        let weekly = merged.seven_day.as_ref().unwrap().utilization;
        assert_eq!(weekly, 4.0, "a window that ended says nothing");
        assert_eq!(rows[0].needs_login, ["box"]);
        assert_eq!(and_list(&rows[0].on), "here and box");
        assert_eq!(and_list(&rows[1].on), "box");
        assert_eq!(
            login_problem(&rows[0], NOW).as_deref(),
            Some("Needs a new login on box")
        );
        assert_eq!(login_problem(&rows[1], NOW), None);
        assert_eq!(row_details(&rows[1], NOW), "Usage not known yet");
    }

    #[test]
    fn a_missing_account_can_be_added_only_when_this_machine_can_copy_it() {
        let mut machines = vec![
            machine(None, vec![account("a", true), account("login", false)]),
            machine(Some("box"), vec![account("there", true)]),
        ];
        let at =
            |machines: &[Machine], index: usize, id: &str| cell(machines, &machines[index], id);
        assert_eq!(
            at(&machines, 0, "a"),
            Cell::Access(ClaudeAccountAccess::Allow)
        );
        assert_eq!(at(&machines, 1, "a"), Cell::CanAdd);
        assert_eq!(at(&machines, 1, "login"), Cell::Missing);
        assert_eq!(at(&machines, 0, "there"), Cell::Missing);
        assert!(misses_accounts(&machines, &rows(&machines, NOW)));
        machines[1].unreachable = true;
        assert_eq!(at(&machines, 1, "a"), Cell::Missing);
        assert!(!misses_accounts(&machines, &rows(&machines, NOW)));
    }

    #[test]
    fn a_cell_offers_everywhere_only_for_an_account_on_more_machines() {
        let mut here = machine(None, vec![account("a", true), account("b", true)]);
        here.policy
            .accounts
            .insert("a".into(), AiAccountRule::Prefer);
        let machines = [here, machine(Some("box"), vec![account("a", true)])];
        let offered = |machine: Option<&str>, account: Option<&str>| {
            let key = CellKey {
                machine: machine.map(Into::into),
                account: account.map(Into::into),
            };
            let entries = choices(&machines, &key).into_iter().flatten();
            entries
                .map(|c| format!("{}{}", c.label, if c.selected { "*" } else { "" }))
                .collect::<Vec<_>>()
        };
        let shared = offered(None, Some("a"));
        assert_eq!(shared[0], "Use First*");
        assert_eq!(shared[4..], ["Use First Everywhere", "Remove from here"]);
        assert_eq!(offered(None, Some("b"))[4..], ["Remove from here"]);
        assert_eq!(offered(Some("box"), Some("a"))[1], "Allowed*");
        assert_eq!(offered(Some("box"), None), ["Allowed*", "Never"]);
    }
}
