//! Settings → Claude Accounts: the saved logins of this machine and the
//! connected ones, and which one `claude` runs on. The local daemon does the
//! work, also for the other machines.

use crate::settings::settings_entity;
use crate::theme::theme;
use crate::ui::tokens::ui_text_ms;
use crate::views::components::simple_input::{SimpleInput, SimpleInputState};
use gpui::prelude::FluentBuilder;
use gpui::*;
use okena_core::api::ActionRequest;
use okena_core::claude_accounts::{
    ClaudeAccount, ClaudeAccountKind, ClaudeAccountsCommand, ClaudeAccountsState, Secret,
};
use okena_ui::button::{button, button_primary};
use okena_ui::empty_state::empty_state;
use std::time::Duration;

use super::SettingsPanel;
use super::components::*;

pub(super) struct ClaudeAccountsPanel {
    state: Option<ClaudeAccountsState>,
    failure: Option<String>,
    busy: bool,
    continue_agents: bool,
    label_input: Entity<SimpleInputState>,
    token_input: Entity<SimpleInputState>,
}

impl ClaudeAccountsPanel {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            state: None,
            failure: None,
            busy: false,
            continue_agents: true,
            label_input: cx.new(|cx| SimpleInputState::new(cx).placeholder("e.g. Work Max")),
            token_input: cx.new(|cx| SimpleInputState::new(cx).placeholder("sk-ant-oat01-…")),
        }
    }
}

impl SettingsPanel {
    /// Send one command to the local daemon and show the accounts after it.
    fn claude_accounts_command(&mut self, request: ClaudeAccountsCommand, cx: &mut Context<Self>) {
        if self.claude_accounts.busy {
            return;
        }
        let Some(endpoint) = self.daemon_endpoint.clone() else {
            self.claude_accounts.failure = Some("Local daemon is not connected".into());
            cx.notify();
            return;
        };
        let adds = matches!(request, ClaudeAccountsCommand::AddToken { .. });
        self.claude_accounts.busy = true;
        self.claude_accounts.failure = None;
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move {
                    crate::remote::local::post_action(
                        &endpoint,
                        &ActionRequest::ClaudeAccounts { request },
                        // Asking machines that are down takes a while.
                        Duration::from_secs(75),
                    )
                    .and_then(|value| {
                        serde_json::from_value::<ClaudeAccountsState>(value)
                            .map_err(|e| format!("Invalid answer: {e}"))
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let panel = &mut this.claude_accounts;
                panel.busy = false;
                match reply {
                    Ok(mut state) => {
                        // A command that leaves the other machines alone does
                        // not list them; keep what was last seen.
                        if state.peers.is_empty()
                            && let Some(before) = panel.state.take()
                        {
                            state.peers = before.peers;
                        }
                        panel.state = Some(state);
                        if adds {
                            for input in [&panel.label_input, &panel.token_input] {
                                input.update(cx, |input, cx| input.set_value("", cx));
                            }
                        }
                    }
                    Err(e) => panel.failure = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_claude_accounts(&mut self, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let panel = &self.claude_accounts;
        if panel.state.is_none() && panel.failure.is_none() && !panel.busy {
            self.claude_accounts_command(ClaudeAccountsCommand::Status { peers: true }, cx);
        }
        let panel = &self.claude_accounts;
        let busy = panel.busy;
        let state = panel.state.clone().unwrap_or_default();
        let loaded = panel.state.is_some();
        let continue_agents = panel.continue_agents;
        let has_peers = !state.peers.is_empty();
        let message = |text: String, color: u32, cx: &App| {
            div()
                .px(px(4.0))
                .pt(px(6.0))
                .text_size(ui_text_ms(cx))
                .text_color(rgb(color))
                .child(text)
        };

        let mut local = section_container(&t);
        if state.accounts.is_empty() {
            let text = if loaded {
                "No accounts saved yet. Add one below."
            } else {
                "Reading accounts..."
            };
            local = local.child(empty_state(text, &t, cx).py(px(16.0)));
        }
        for (index, account) in state.accounts.iter().enumerate() {
            let border = index + 1 < state.accounts.len();
            local = local.child(self.render_claude_account(account, None, has_peers, border, cx));
        }

        let mut content = div()
            .child(section_header("Claude Accounts", &t, cx))
            .child(section_note(
                "Switching moves running Claude sessions too, without a restart. The login \
                 you leave stays saved.",
                &t,
                cx,
            ))
            .child(
                section_container(&t).child(
                    settings_row_with_desc(
                        "claude-accounts-continue",
                        "Continue Stopped Agents",
                        "After a switch, tell the agents that stopped at the usage limit to \
                         continue.",
                        &t,
                        cx,
                        false,
                    )
                    .child(
                        toggle_switch("claude-accounts-continue-toggle", continue_agents, &t)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.claude_accounts.continue_agents ^= true;
                                    cx.notify();
                                }),
                            ),
                    ),
                ),
            )
            .child(section_header("This Machine", &t, cx))
            .child(local);

        if state.unsaved_login {
            content = content.child(section_note(
                "Claude here uses a login that is not in this list. A switch saves it first.",
                &t,
                cx,
            ));
        }
        if state.proxied || settings_entity(cx).read(cx).settings.ai_proxy_enabled {
            content = content.child(message(
                "The AI Proxy is on: terminals opened with it use the proxy's own accounts, \
                 and a switch here does not reach them."
                    .into(),
                t.warning,
                cx,
            ));
        }
        for peer in &state.peers {
            let mut rows = section_container(&t);
            if let Some(error) = &peer.error {
                rows = rows.child(empty_state(error.clone(), &t, cx).py(px(12.0)));
            } else if peer.accounts.is_empty() {
                rows = rows.child(empty_state("No accounts saved there.", &t, cx).py(px(12.0)));
            }
            for (index, account) in peer.accounts.iter().enumerate() {
                let border = index + 1 < peer.accounts.len();
                rows = rows.child(self.render_claude_account(
                    account,
                    Some(&peer.connection_id),
                    false,
                    border,
                    cx,
                ));
            }
            content = content
                .child(section_header(&peer.name, &t, cx))
                .child(rows);
        }

        let mut actions = div()
            .px(px(4.0))
            .pt(px(6.0))
            .flex()
            .justify_end()
            .gap(px(6.0));
        let tokens = state
            .accounts
            .iter()
            .any(|a| a.kind == ClaudeAccountKind::Token);
        if has_peers && tokens {
            actions = actions.child(
                button("claude-accounts-share", "Copy Tokens to All Machines", &t).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.claude_accounts_command(ClaudeAccountsCommand::ShareAll, cx);
                    }),
                ),
            );
        }
        content = content.child(
            actions.child(
                button(
                    "claude-accounts-refresh",
                    if busy { "Working..." } else { "Refresh" },
                    &t,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.claude_accounts_command(ClaudeAccountsCommand::Status { peers: true }, cx);
                })),
            ),
        );
        for line in &state.messages {
            content = content.child(message(line.clone(), t.text_secondary, cx));
        }
        if let Some(failure) = &self.claude_accounts.failure {
            content = content.child(message(failure.clone(), t.term_red, cx));
        }

        content
            .child(section_header("Add Account", &t, cx))
            .child(self.render_claude_account_add(cx))
    }

    /// One saved account. `machine` is the connection it was read from, `None`
    /// for this machine.
    fn render_claude_account(
        &self,
        account: &ClaudeAccount,
        machine: Option<&str>,
        everywhere: bool,
        has_border: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let kind = match account.kind {
            ClaudeAccountKind::Token => "Long-lived token, works on every machine",
            ClaudeAccountKind::Login => "Claude login of this machine only",
        };
        let detail = match &account.email {
            Some(email) if *email != account.label => format!("{email} · {kind}"),
            _ => kind.to_string(),
        };
        let key = format!("{}-{}", machine.unwrap_or("local"), account.id);
        let use_on = |id: String, label: &'static str, everywhere: bool| {
            let account_id = account.id.clone();
            let machine = machine.map(str::to_string);
            button(SharedString::from(id), label, &t).on_click(cx.listener(
                move |this, _, _, cx| {
                    let continue_agents = this.claude_accounts.continue_agents;
                    this.claude_accounts_command(
                        ClaudeAccountsCommand::Use {
                            account_id: account_id.clone(),
                            machine: machine.clone(),
                            everywhere,
                            continue_agents,
                        },
                        cx,
                    );
                },
            ))
        };
        let shared = account.kind == ClaudeAccountKind::Token;
        let mut buttons = div().flex().items_center().gap(px(6.0));
        if account.active {
            buttons = buttons.child(
                div()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.success))
                    .child("In use"),
            );
        } else {
            buttons = buttons.child(use_on(format!("claude-account-use-{key}"), "Use", false));
        }
        if everywhere && shared {
            buttons = buttons.child(use_on(
                format!("claude-account-everywhere-{key}"),
                "Use Everywhere",
                true,
            ));
        }
        if machine.is_none() && !account.active {
            let account_id = account.id.clone();
            buttons = buttons.child(
                button(
                    SharedString::from(format!("claude-account-remove-{key}")),
                    "Remove",
                    &t,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.claude_accounts_command(
                        ClaudeAccountsCommand::Remove {
                            account_id: account_id.clone(),
                            everywhere: false,
                        },
                        cx,
                    );
                })),
            );
        }
        settings_row_with_desc(
            SharedString::from(format!("claude-account-{key}")),
            &account.label,
            &detail,
            &t,
            cx,
            has_border,
        )
        .child(buttons)
    }

    fn render_claude_account_add(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let label_input = self.claude_accounts.label_input.clone();
        let token_input = self.claude_accounts.token_input.clone();
        let field = |input: &Entity<SimpleInputState>| {
            input_box(&t)
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(SimpleInput::new(input))
        };
        section_container(&t)
            .child(
                settings_input_row(
                    "claude-account-add",
                    "Name and Token",
                    "Run `claude setup-token` in a terminal, sign in to the account to add, and \
                 paste the token it prints. It is saved here and on every connected machine.",
                    &t,
                    cx,
                    false,
                )
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(field(&label_input))
                        .child(field(&token_input))
                        .child(
                            button_primary("claude-account-add-button", "Save", &t).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let label = label_input.read(cx).value().trim().to_owned();
                                    let token = token_input.read(cx).value().trim().to_owned();
                                    if label.is_empty() || token.is_empty() {
                                        return;
                                    }
                                    this.claude_accounts_command(
                                        ClaudeAccountsCommand::AddToken {
                                            id: None,
                                            label,
                                            token: Secret(token),
                                            share: true,
                                        },
                                        cx,
                                    );
                                }),
                            ),
                        ),
                ),
            )
            .when(self.claude_accounts.busy, |el| el.opacity(0.6))
    }
}
