//! Settings → AI Proxy, the part that reaches past this machine's proxy:
//! signing in to an account in the browser, and the accounts of the connected
//! machines. The local daemon does the work, also for the other machines.

use crate::theme::theme;
use crate::ui::tokens::ui_text_ms;
use crate::views::components::simple_input::{SimpleInput, SimpleInputState};
use gpui::prelude::FluentBuilder;
use gpui::*;
use okena_core::ai_proxy::{AiAccount, AiProxyCommand, Secret};
use okena_core::api::ActionRequest;
use okena_core::claude_accounts::{
    ClaudeAccountsCommand, ClaudeAccountsPeer, ClaudeAccountsState, ClaudeSignIn,
};
use okena_ui::button::{button, button_primary};
use okena_ui::empty_state::empty_state;
use std::time::Duration;

use super::SettingsPanel;
use super::components::*;

const SIGN_IN_POLL: Duration = Duration::from_millis(700);

pub(super) struct AiSharingPanel {
    state: Option<ClaudeAccountsState>,
    failure: Option<String>,
    busy: bool,
    /// A loop asks how the sign-in goes.
    watching: bool,
    /// Counts the starts and cancels, to tell an older answer.
    sign_in_commands: u64,
    /// The sign-in was started here and its page is not open yet.
    open_page: bool,
    /// Show the field for a token made elsewhere.
    paste_token: bool,
    label_input: Entity<SimpleInputState>,
    token_input: Entity<SimpleInputState>,
}

impl AiSharingPanel {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            state: None,
            failure: None,
            busy: false,
            watching: false,
            sign_in_commands: 0,
            open_page: false,
            paste_token: false,
            label_input: cx
                .new(|cx| SimpleInputState::new(cx).placeholder("Name, e.g. Work (optional)")),
            token_input: cx.new(|cx| SimpleInputState::new(cx).placeholder("sk-ant-oat01-…")),
        }
    }
}

impl SettingsPanel {
    /// Send one command to the local daemon and show the accounts after it.
    pub(super) fn ai_sharing_command(
        &mut self,
        request: ClaudeAccountsCommand,
        cx: &mut Context<Self>,
    ) {
        let signs_in = matches!(request, ClaudeAccountsCommand::SignIn { .. });
        // Asking machines that are down takes a while; the sign-in does not
        // wait for that.
        let sign_in_command = signs_in || matches!(request, ClaudeAccountsCommand::CancelSignIn);
        if self.ai_sharing.busy && !sign_in_command {
            return;
        }
        let Some(endpoint) = self.daemon_endpoint.clone() else {
            self.ai_sharing.failure = Some("Local daemon is not connected".into());
            cx.notify();
            return;
        };
        let changes = !sign_in_command && !matches!(request, ClaudeAccountsCommand::Status { .. });
        let adds = matches!(request, ClaudeAccountsCommand::AddToken { .. });
        self.ai_sharing.busy = true;
        self.ai_sharing.sign_in_commands += u64::from(sign_in_command);
        let sign_in_commands = self.ai_sharing.sign_in_commands;
        self.ai_sharing.failure = None;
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
                let panel = &mut this.ai_sharing;
                panel.busy = false;
                if signs_in {
                    panel.open_page = reply.is_ok();
                }
                match reply {
                    Ok(mut state) => {
                        // Asked before the latest sign-in command: what it says
                        // about the sign-in is old.
                        if panel.sign_in_commands != sign_in_commands {
                            state.sign_in = panel.state.as_ref().and_then(|s| s.sign_in.clone());
                        }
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
                this.watch_claude_sign_in(cx);
                if changes {
                    this.ai_proxy_command(AiProxyCommand::Status, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// While somebody signs in, ask the daemon how it goes, and open the page
    /// once there is one.
    fn watch_claude_sign_in(&mut self, cx: &mut Context<Self>) {
        let panel = &mut self.ai_sharing;
        let running = |panel: &AiSharingPanel| {
            let sign_in = panel.state.as_ref().and_then(|s| s.sign_in.as_ref());
            sign_in.is_some_and(ClaudeSignIn::running)
        };
        let Some(endpoint) = self.daemon_endpoint.clone() else {
            return;
        };
        if panel.watching || !running(panel) {
            return;
        }
        panel.watching = true;
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(SIGN_IN_POLL).await;
                let endpoint = endpoint.clone();
                let reply = cx
                    .background_executor()
                    .spawn(async move {
                        let request = ClaudeAccountsCommand::Status { peers: false };
                        crate::remote::local::post_action(
                            &endpoint,
                            &ActionRequest::ClaudeAccounts { request },
                            Duration::from_secs(20),
                        )
                        .and_then(|value| {
                            serde_json::from_value::<ClaudeAccountsState>(value)
                                .map_err(|e| format!("Invalid answer: {e}"))
                        })
                    })
                    .await;
                let go_on = this.update(cx, |this, cx| {
                    let panel = &mut this.ai_sharing;
                    // Cancelled while the answer was on its way.
                    if !running(panel) {
                        panel.watching = false;
                        return false;
                    }
                    match reply {
                        Ok(now) => {
                            if let Some(state) = panel.state.as_mut() {
                                state.sign_in = now.sign_in;
                            }
                        }
                        Err(e) => {
                            panel.failure = Some(e);
                            if let Some(state) = panel.state.as_mut() {
                                state.sign_in = None;
                            }
                        }
                    }
                    let sign_in = panel.state.as_ref().and_then(|s| s.sign_in.clone());
                    if let Some(ClaudeSignIn::Waiting { url }) = &sign_in
                        && std::mem::take(&mut panel.open_page)
                        && let Some(url) = url
                    {
                        cx.open_url(url);
                    }
                    let go_on = running(panel);
                    panel.watching = go_on;
                    if matches!(sign_in, Some(ClaudeSignIn::Saved { .. })) {
                        panel
                            .label_input
                            .update(cx, |input, cx| input.set_value("", cx));
                        // Back from the browser, and show it on every machine.
                        cx.activate(true);
                        this.ai_proxy_command(AiProxyCommand::Status, cx);
                        this.ai_sharing_command(ClaudeAccountsCommand::Status { peers: true }, cx);
                    }
                    cx.notify();
                    go_on
                });
                if !matches!(go_on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// What the connected machines were asked, once, when the page first shows.
    pub(super) fn load_ai_sharing(&mut self, cx: &mut Context<Self>) {
        let panel = &self.ai_sharing;
        if panel.state.is_none() && panel.failure.is_none() && !panel.busy {
            self.ai_sharing_command(ClaudeAccountsCommand::Status { peers: true }, cx);
        }
    }

    pub(super) fn ai_sharing_busy(&self) -> bool {
        self.ai_sharing.busy
    }

    pub(super) fn has_ai_peers(&self) -> bool {
        let state = self.ai_sharing.state.as_ref();
        state.is_some_and(|state| !state.peers.is_empty())
    }

    /// What the last command did, and what did not work.
    pub(super) fn render_ai_sharing_messages(&self, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let panel = &self.ai_sharing;
        let messages = panel.state.iter().flat_map(|state| &state.messages);
        let lines = messages
            .map(|line| (line.clone(), t.text_secondary))
            .chain(panel.failure.iter().map(|line| (line.clone(), t.term_red)));
        div().children(lines.map(|(line, color)| {
            div()
                .px(px(4.0))
                .pt(px(6.0))
                .text_size(ui_text_ms(cx))
                .text_color(rgb(color))
                .child(line)
        }))
    }

    /// Each connected machine: whether its terminals use the proxy, and the
    /// accounts there.
    pub(super) fn render_ai_machines(&self, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let mut content = div();
        let peers = self.ai_sharing.state.iter().flat_map(|state| &state.peers);
        for peer in peers {
            let mut rows = section_container(&t);
            if let Some(error) = &peer.error {
                rows = rows.child(empty_state(error.clone(), &t, cx).py(px(12.0)));
            } else {
                rows = rows.child(self.render_ai_machine_routing(peer, cx));
                for (index, account) in peer.accounts.iter().enumerate() {
                    let border = index + 1 < peer.accounts.len();
                    rows = rows.child(self.render_ai_machine_account(peer, account, border, cx));
                }
            }
            content = content
                .child(section_header(&peer.name, &t, cx))
                .child(rows);
        }
        content
    }

    fn render_ai_machine_routing(
        &self,
        peer: &ClaudeAccountsPeer,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let (routed, machine) = (peer.routed, peer.connection_id.clone());
        settings_row_with_desc(
            SharedString::from(format!("ai-machine-{machine}")),
            "Route Claude Through the AI Proxy",
            if peer.accounts.is_empty() {
                "No accounts there yet. New terminals use its own Claude login."
            } else {
                "Applies to new terminals on this machine."
            },
            &t,
            cx,
            !peer.accounts.is_empty(),
        )
        .child(
            toggle_switch(format!("ai-machine-routed-{machine}"), routed, &t).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.ai_sharing_command(
                        ClaudeAccountsCommand::Route {
                            enabled: !routed,
                            machine: Some(machine.clone()),
                        },
                        cx,
                    );
                }),
            ),
        )
    }

    fn render_ai_machine_account(
        &self,
        peer: &ClaudeAccountsPeer,
        account: &AiAccount,
        has_border: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let machine = peer.connection_id.clone();
        let key = format!("{machine}-{}", account.id);
        let preferred = peer.preferred.contains(&account.id);
        let remove = ClaudeAccountsCommand::Remove {
            account_id: account.id.clone(),
            machine: Some(machine.clone()),
            everywhere: false,
        };
        settings_row_with_desc(
            SharedString::from(format!("ai-machine-account-{key}")),
            &super::render_ai_proxy::account_title(account),
            &super::render_ai_proxy::account_details(account),
            &t,
            cx,
            has_border,
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(self.render_ai_use(&key, account, preferred, Some(machine), cx))
                .child(
                    button(SharedString::from(format!("ai-remove-{key}")), "Remove", &t).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.ai_sharing_command(remove.clone(), cx);
                        }),
                    ),
                ),
        )
    }

    /// "Use" for an account, or that it is the one in use. `machine` is the
    /// connection it is on, `None` for this machine.
    pub(super) fn render_ai_use(
        &self,
        key: &str,
        account: &AiAccount,
        preferred: bool,
        machine: Option<String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = theme(cx);
        // The same account is on the other machines only when it was copied.
        let everywhere =
            machine.is_none() && self.has_ai_peers() && account.token_ends_ms.is_some();
        let use_on = |label: &'static str, everywhere: bool| {
            let command = ClaudeAccountsCommand::Use {
                account_id: account.id.clone(),
                machine: machine.clone(),
                everywhere,
            };
            button(SharedString::from(format!("ai-{label}-{key}")), label, &t).on_click(
                cx.listener(move |this, _, _, cx| this.ai_sharing_command(command.clone(), cx)),
            )
        };
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .when(preferred, |row| {
                row.child(
                    div()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.success))
                        .child("Used first"),
                )
            })
            .when(!preferred && !account.needs_login, |row| {
                row.child(use_on("Use", false))
            })
            .when(everywhere && !account.needs_login, |row| {
                row.child(use_on("Use Everywhere", true))
            })
    }

    pub(super) fn render_claude_account_add(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let panel = &self.ai_sharing;
        let sign_in = panel.state.as_ref().and_then(|s| s.sign_in.as_ref());
        let mut section = section_container(&t);
        section = match sign_in {
            Some(step) if step.running() => {
                section.child(self.render_claude_sign_in_running(step, cx))
            }
            ended => section.child(self.render_claude_sign_in_start(ended, cx)),
        };
        if panel.paste_token {
            section = section.child(self.render_claude_token_paste(cx));
        }
        section.when(panel.busy, |el| el.opacity(0.6))
    }

    /// The name and the button, under the result of the last sign-in.
    fn render_claude_sign_in_start(
        &self,
        ended: Option<&ClaudeSignIn>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let label_input = self.ai_sharing.label_input.clone();
        let paste_token = self.ai_sharing.paste_token;
        let (lines, color) = match ended {
            Some(ClaudeSignIn::Saved { messages }) => (messages.clone(), t.success),
            Some(ClaudeSignIn::Failed { error }) => {
                (vec![format!("Sign-in failed: {error}")], t.term_red)
            }
            _ => (Vec::new(), t.text_secondary),
        };
        settings_input_row(
            "claude-account-sign-in",
            "Sign In to Another Account",
            "Opens claude.ai in your browser. Once you approve, the account is saved here and on \
             every connected machine.",
            &t,
            cx,
            paste_token,
        )
        .children(lines.into_iter().map(|line| {
            div()
                .text_size(ui_text_ms(cx))
                .text_color(rgb(color))
                .child(line)
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    input_box(&t)
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(SimpleInput::new(&label_input)),
                )
                .child(
                    button_primary("claude-account-sign-in-button", "Add Account", &t).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let label = label_input.read(cx).value().trim().to_owned();
                            let label = (!label.is_empty()).then_some(label);
                            this.ai_sharing_command(
                                ClaudeAccountsCommand::SignIn {
                                    label,
                                    account_id: None,
                                },
                                cx,
                            );
                        }),
                    ),
                )
                .child(
                    button(
                        "claude-account-have-token",
                        if paste_token {
                            "Hide Token"
                        } else {
                            "Use a Token..."
                        },
                        &t,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai_sharing.paste_token ^= true;
                        cx.notify();
                    })),
                ),
        )
    }

    fn render_claude_sign_in_running(
        &self,
        step: &ClaudeSignIn,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let (title, detail, url) = match step {
            ClaudeSignIn::Waiting { url } => (
                "Finish in Your Browser",
                "Approve the request on claude.ai. If the page shows an account you already \
                 added, switch accounts there, or copy the link into a private window.",
                url.clone(),
            ),
            ClaudeSignIn::Saving => ("Saving the Account...", "Almost done.", None),
            _ => ("Opening Your Browser...", "This takes a few seconds.", None),
        };
        let mut buttons = div().flex().gap(px(6.0));
        if let Some(url) = url {
            let copy = url.clone();
            buttons = buttons
                .child(
                    button("claude-sign-in-open", "Open Page Again", &t)
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
                .child(
                    button("claude-sign-in-copy", "Copy Link", &t).on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    }),
                );
        }
        if !matches!(step, ClaudeSignIn::Saving) {
            buttons = buttons.child(button("claude-sign-in-cancel", "Cancel", &t).on_click(
                cx.listener(|this, _, _, cx| {
                    this.ai_sharing_command(ClaudeAccountsCommand::CancelSignIn, cx);
                }),
            ));
        }
        settings_input_row(
            "claude-account-signing-in",
            title,
            detail,
            &t,
            cx,
            self.ai_sharing.paste_token,
        )
        .child(buttons)
    }

    /// For a token made on a machine without a browser, or by somebody else.
    fn render_claude_token_paste(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let label_input = self.ai_sharing.label_input.clone();
        let token_input = self.ai_sharing.token_input.clone();
        settings_input_row(
            "claude-account-add",
            "Use a Token You Already Have",
            "From `claude setup-token`. Fill in the name above too.",
            &t,
            cx,
            false,
        )
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .child(
                    input_box(&t)
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(SimpleInput::new(&token_input)),
                )
                .child(
                    button("claude-account-add-button", "Save Token", &t).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let label = label_input.read(cx).value().trim().to_owned();
                            let token = token_input.read(cx).value().trim().to_owned();
                            if label.is_empty() || token.is_empty() {
                                this.ai_sharing.failure = Some("Enter a name and a token.".into());
                                cx.notify();
                                return;
                            }
                            this.ai_sharing_command(
                                ClaudeAccountsCommand::AddToken {
                                    id: None,
                                    label,
                                    token: Secret(token),
                                    made_ms: None,
                                    share: true,
                                },
                                cx,
                            );
                        },
                    )),
                ),
        )
    }
}
