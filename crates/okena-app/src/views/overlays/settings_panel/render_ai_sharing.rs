//! Settings → AI Proxy, the part that reaches past this machine's proxy:
//! signing in to an account in the browser, and the accounts of the connected
//! machines. The local daemon does the work, also for the other machines.

use crate::theme::{ThemeColors, theme};
use crate::ui::tokens::ui_text_ms;
use crate::views::components::simple_input::{SimpleInput, SimpleInputState};
use gpui::prelude::FluentBuilder;
use gpui::*;
use okena_core::ai_proxy::{AiProxyCommand, Secret};
use okena_core::api::ActionRequest;
use okena_core::claude_accounts::{
    ClaudeAccountsCommand, ClaudeAccountsPeer, ClaudeAccountsState, ClaudeSignIn,
};
use okena_ui::button::{button, button_primary};
use std::collections::HashMap;
use std::time::Duration;

use super::SettingsPanel;
use super::components::*;
use super::render_ai_accounts::CellKey;

const SIGN_IN_POLL: Duration = Duration::from_millis(700);

pub(super) struct AiSharingPanel {
    pub(super) state: Option<ClaudeAccountsState>,
    failure: Option<String>,
    /// Commands under way.
    running: usize,
    /// One of them changes something; the next change waits for it.
    changing: bool,
    /// Counts the starts and ends of changes, to tell a look that was taken
    /// before one of them.
    changes: u64,
    /// The table cell whose dropdown is open.
    pub(super) open_cell: Option<CellKey>,
    pub(super) cell_bounds: HashMap<CellKey, Bounds<Pixels>>,
    /// The account row being renamed or deleted.
    pub(super) row_edit: Option<RowEdit>,
    pub(super) rename_input: Entity<SimpleInputState>,
    /// The account the sign-in is for, which then shows in its row; `None` for
    /// a new one.
    signing_in: Option<String>,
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
            running: 0,
            changing: false,
            changes: 0,
            open_cell: None,
            cell_bounds: HashMap::new(),
            row_edit: None,
            rename_input: cx.new(|cx| SimpleInputState::new(cx).placeholder("Name")),
            signing_in: None,
            watching: false,
            sign_in_commands: 0,
            open_page: false,
            paste_token: false,
            label_input: cx
                .new(|cx| SimpleInputState::new(cx).placeholder("Name, e.g. Work (optional)")),
            token_input: cx.new(|cx| SimpleInputState::new(cx).placeholder("sk-ant-oat01-…")),
        }
    }

    pub(super) fn changing(&self) -> bool {
        self.changing
    }

    pub(super) fn busy(&self) -> bool {
        self.running > 0
    }
}

/// What a table row shows instead of its buttons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RowEdit {
    Rename(String),
    Delete(String),
}

/// How a sign-in ended, and the color of that.
fn sign_in_result(step: &ClaudeSignIn, t: &ThemeColors) -> (Option<String>, u32) {
    match step {
        // One sentence per machine: they read as one line.
        ClaudeSignIn::Saved { messages } => (Some(messages.join(" ")), t.success),
        ClaudeSignIn::Failed { error } => (Some(format!("Sign-in failed: {error}")), t.term_red),
        _ => (None, t.text_secondary),
    }
}

/// Take in what a reply says about connected machines. It lists only those the
/// command was about; `newer` tells whether it replaces what was seen before.
fn merge_peers(panel: &mut AiSharingPanel, peers: Vec<ClaudeAccountsPeer>, newer: bool) {
    let Some(state) = panel.state.as_mut() else {
        return;
    };
    for peer in peers {
        let mut known = state.peers.iter_mut();
        match known.find(|known| known.connection_id == peer.connection_id) {
            Some(known) if newer => *known = peer,
            Some(_) => {}
            None => state.peers.push(peer),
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
        let sign_in_command = signs_in || matches!(request, ClaudeAccountsCommand::CancelSignIn);
        if let ClaudeAccountsCommand::SignIn { account_id, .. } = &request {
            self.ai_sharing.signing_in = account_id.clone();
        }
        let asks_all = matches!(request, ClaudeAccountsCommand::Status { peers: true });
        let changes = !sign_in_command && !matches!(request, ClaudeAccountsCommand::Status { .. });
        // Asking machines that are down takes a while: neither a change nor a
        // sign-in waits for that, only a change for the one before it.
        if self.ai_sharing.changing && changes {
            return;
        }
        let Some(endpoint) = self.daemon_endpoint.clone() else {
            self.ai_sharing.failure = Some("Local daemon is not connected".into());
            cx.notify();
            return;
        };
        let adds = matches!(request, ClaudeAccountsCommand::AddToken { .. });
        self.ai_sharing.running += 1;
        self.ai_sharing.changing |= changes;
        self.ai_sharing.changes += u64::from(changes);
        let changes_before = self.ai_sharing.changes;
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
                panel.running -= 1;
                panel.changing &= !changes;
                panel.changes += u64::from(changes);
                if signs_in {
                    panel.open_page = reply.is_ok();
                }
                match reply {
                    // Something changed since this look: only what it says
                    // about machines not seen yet is of use.
                    Ok(state)
                        if !changes && !sign_in_command && panel.changes != changes_before =>
                    {
                        merge_peers(panel, state.peers, false);
                    }
                    Ok(mut state) => {
                        // Asked before the latest sign-in command: what it says
                        // about the sign-in is old.
                        if panel.sign_in_commands != sign_in_commands {
                            state.sign_in = panel.state.as_ref().and_then(|s| s.sign_in.clone());
                        }
                        let peers = std::mem::take(&mut state.peers);
                        if !asks_all && let Some(before) = panel.state.take() {
                            state.peers = before.peers;
                        }
                        panel.state = Some(state);
                        merge_peers(panel, peers, true);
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
        if panel.state.is_none() && panel.failure.is_none() && panel.running == 0 {
            self.ai_sharing_command(ClaudeAccountsCommand::Status { peers: true }, cx);
        }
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
            section_note(line, &t, cx)
                .pt(px(2.0))
                .text_color(rgb(color))
        }))
    }

    pub(super) fn render_claude_account_add(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let panel = &self.ai_sharing;
        let sign_in = panel.state.as_ref().and_then(|s| s.sign_in.as_ref());
        // A new login of an account shows in its row.
        let sign_in = sign_in.filter(|_| panel.signing_in.is_none());
        let mut section = section_container(&t);
        section = match sign_in {
            Some(step) if step.running() => {
                section.child(self.render_claude_sign_in_running(step, None, cx))
            }
            ended => section.child(self.render_claude_sign_in_start(ended, cx)),
        };
        if panel.paste_token {
            section = section.child(self.render_claude_token_paste(cx));
        }
        section.when(panel.changing, |el| el.opacity(0.6))
    }

    /// How the new login of this account goes, for its row in the table.
    pub(super) fn render_claude_relogin(
        &self,
        account_id: &str,
        label: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let panel = &self.ai_sharing;
        if panel.signing_in.as_deref() != Some(account_id) {
            return None;
        }
        let step = panel.state.as_ref()?.sign_in.as_ref()?;
        if step.running() {
            let running = self.render_claude_sign_in_running(step, Some(label), cx);
            return Some(running.into_any_element());
        }
        let (lines, color) = sign_in_result(step, &theme(cx));
        Some(
            div()
                .px(px(12.0))
                .pb(px(9.0))
                .text_size(ui_text_ms(cx))
                .text_color(rgb(color))
                .children(lines)
                .into_any_element(),
        )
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
        let (lines, color) =
            ended.map_or((None, t.text_secondary), |ended| sign_in_result(ended, &t));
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
        again: Option<&str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let (title, detail, url) = match step {
            ClaudeSignIn::Waiting { url } => (
                "Finish in Your Browser",
                match again {
                    Some(label) => format!(
                        "Approve the request on claude.ai as \u{201c}{label}\u{201d}. If the page \
                         shows another account, switch accounts there, or copy the link into a \
                         private window."
                    ),
                    None => "Approve the request on claude.ai. If the page shows an account you \
                             already added, switch accounts there, or copy the link into a \
                             private window."
                        .into(),
                },
                url.clone(),
            ),
            ClaudeSignIn::Saving => ("Saving the Account...", "Almost done.".into(), None),
            _ => (
                "Opening Your Browser...",
                "This takes a few seconds.".into(),
                None,
            ),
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
            &detail,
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
