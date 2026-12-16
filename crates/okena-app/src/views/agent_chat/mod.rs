//! The agent chat: a Claude session read as a conversation instead of a
//! terminal. Your prompts as bubbles, Claude's words as Markdown, runs of
//! tool calls folded into one line, and what it waits on (a question, a
//! permission) as a card with buttons. The terminal stays one click away in
//! the project column's header.
//!
//! Everything comes from the daemon's Claude routes (`/v1/claude/terminals/…`,
//! `docs/reference/claude-remote.md`), the same ones the phone's chat reads.
//! The transcript has no push, so the view polls it.

mod model;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::claude_remote::{
    ApiClaudeDecision, ApiClaudeDialog, ApiClaudePromptDelivery, ApiClaudePromptRequest,
    ApiClaudePromptResponse, ApiClaudeSession, ApiClaudeTranscriptPage,
};
use okena_markdown::MarkdownDocument;
use okena_transport::remote_action::{JsonRequestError, RemoteActionClient};
use okena_ui::simple_input::{SimpleInput, SimpleInputState};
use okena_ui::tokens::{ui_text, ui_text_md, ui_text_ms};

use crate::theme::theme;
use model::{ChatActivity, ChatRow, Question, Transcript};

/// How often the session and the transcript are asked for.
const POLL: Duration = Duration::from_millis(1200);
/// How close to the end still counts as reading the newest message.
const PIN_SLACK: f32 = 48.0;

/// What one poll brought back.
struct Fetched {
    session: Result<ApiClaudeSession, JsonRequestError>,
    page: Option<Result<ApiClaudeTranscriptPage, JsonRequestError>>,
}

pub struct AgentChat {
    client: RemoteActionClient,
    /// The agent's terminal as its daemon knows it, without this client's
    /// connection prefix.
    terminal_id: String,
    transcript: Transcript,
    rows: Vec<ChatRow>,
    session: Option<ApiClaudeSession>,
    /// Why the last poll failed, in words for the user.
    error: Option<String>,
    /// Tool rows the user opened, by row key.
    open_tools: HashSet<String>,
    /// Parsed Markdown per assistant row: its text, the theme it was
    /// highlighted for, and the document.
    docs: HashMap<String, (String, bool, Rc<MarkdownDocument>)>,
    input: Entity<SimpleInputState>,
    sending: bool,
    /// What happened to the last thing sent, until the next one.
    note: Option<String>,
    /// Options picked so far, by dialog id and question.
    picks: HashMap<(String, String), Vec<String>>,
    scroll: ScrollHandle,
    _poll: Task<()>,
}

impl AgentChat {
    /// A chat on the agent running in `terminal_id`, which may carry the
    /// client's connection prefix.
    pub fn new(client: RemoteActionClient, terminal_id: &str, cx: &mut Context<Self>) -> Self {
        let terminal_id = okena_transport::client::strip_prefix(terminal_id, client.connection_id());
        let input = cx.new(|cx| {
            SimpleInputState::new(cx)
                .multiline()
                .submit_on_enter()
                .placeholder("Reply, or give the agent a new instruction…")
        });
        let poll = Self::poll(cx);
        Self {
            client,
            terminal_id,
            transcript: Transcript::default(),
            rows: Vec::new(),
            session: None,
            error: None,
            open_tools: HashSet::new(),
            docs: HashMap::new(),
            input,
            sending: false,
            note: None,
            picks: HashMap::new(),
            scroll: ScrollHandle::new(),
            _poll: poll,
        }
    }

    /// The terminal this chat reads, as its daemon knows it.
    pub fn terminal_id(&self) -> &str {
        &self.terminal_id
    }

    /// Ask for the session and new transcript entries until the view goes.
    fn poll(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok((client, terminal_id, query)) = this.read_with(cx, |this, _| {
                    (this.client.clone(), this.terminal_id.clone(), this.transcript.query())
                }) else {
                    break;
                };
                let fetched = crate::blocking::unblock(move || fetch(&client, &terminal_id, &query)).await;
                if this.update(cx, |this, cx| this.take(fetched, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        })
    }

    fn take(&mut self, fetched: Fetched, cx: &mut Context<Self>) {
        let pinned = self.is_pinned();
        let mut changed = false;
        match fetched.session {
            Ok(session) => {
                if self.session.as_ref() != Some(&session) {
                    // Picks for a dialog that is gone mean nothing any more.
                    self.picks.retain(|(dialog, _), _| session.dialogs.iter().any(|d| d.id == *dialog));
                    self.session = Some(session);
                    changed = true;
                }
                if self.error.take().is_some() {
                    changed = true;
                }
            }
            Err(error) => {
                let message = session_error(&error);
                if self.error.as_deref() != Some(&message) {
                    self.error = Some(message);
                    changed = true;
                }
            }
        }
        match fetched.page {
            Some(Ok(page)) => {
                if self.transcript.apply(page) {
                    self.rows = model::chat_rows(&self.transcript.entries);
                    let keys: HashSet<&str> = self.rows.iter().map(ChatRow::key).collect();
                    self.docs.retain(|key, _| keys.contains(key.as_str()));
                    changed = true;
                }
            }
            Some(Err(error)) if self.error.is_none() => {
                self.error = Some(transcript_error(&error));
                changed = true;
            }
            Some(Err(_)) | None => {}
        }
        if changed {
            if pinned {
                self.scroll.scroll_to_bottom();
            }
            cx.notify();
        }
    }

    /// Whether the user is reading the end of the chat, so what arrives next
    /// should stay in view. Scrolled up, they are reading something older.
    fn is_pinned(&self) -> bool {
        let max = self.scroll.max_offset().y;
        let scrolled = -self.scroll.offset().y;
        max - scrolled <= px(PIN_SLACK)
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_string();
        if text.is_empty() || self.sending {
            return;
        }
        self.sending = true;
        self.note = None;
        cx.notify();
        let client = self.client.clone();
        let terminal_id = self.terminal_id.clone();
        let body = ApiClaudePromptRequest { text, expect_session_id: None };
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                client.post_json::<ApiClaudePromptResponse, _>(
                    &["v1", "claude", "terminals", &terminal_id, "prompt"],
                    &body,
                )
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.sending = false;
                match result {
                    Ok(response) => {
                        this.input.update(cx, |input, cx| input.set_value("", cx));
                        this.note = (response.delivery == ApiClaudePromptDelivery::Queued)
                            .then(|| "Queued: Claude gets it when it finishes this turn".to_string());
                        this.scroll.scroll_to_bottom();
                    }
                    Err(error) => this.note = Some(format!("Not sent: {}", plain_error(&error))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn decide(&mut self, dialog_id: String, decision: ApiClaudeDecision, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let terminal_id = self.terminal_id.clone();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                client.post_json::<serde_json::Value, _>(
                    &["v1", "claude", "terminals", &terminal_id, "dialogs", &dialog_id],
                    &decision,
                )
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.note = match result {
                    Ok(_) => None,
                    Err(JsonRequestError::Status { status: 404, .. }) => {
                        Some("That question was already answered".to_string())
                    }
                    Err(error) => Some(format!("Not answered: {}", plain_error(&error))),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Pick an option. A lone single-choice question is answered at once;
    /// otherwise picks gather until every question has one.
    fn pick(&mut self, dialog: &ApiClaudeDialog, questions: &[Question], qi: usize, label: String, cx: &mut Context<Self>) {
        let question = &questions[qi];
        let key = (dialog.id.clone(), question.question.clone());
        if questions.len() == 1 && !question.multi_select {
            let answers = [(question.question.clone(), label)].into_iter().collect();
            self.decide(dialog.id.clone(), ApiClaudeDecision::Answer { answers }, cx);
            return;
        }
        let picked = self.picks.entry(key).or_default();
        if question.multi_select {
            match picked.iter().position(|p| *p == label) {
                Some(at) => {
                    picked.remove(at);
                }
                None => picked.push(label),
            }
        } else {
            *picked = vec![label];
        }
        cx.notify();
    }

    fn submit_picks(&mut self, dialog: &ApiClaudeDialog, questions: &[Question], cx: &mut Context<Self>) {
        let mut answers = std::collections::BTreeMap::new();
        for q in questions {
            match self.picks.get(&(dialog.id.clone(), q.question.clone())) {
                Some(picked) if !picked.is_empty() => {
                    answers.insert(q.question.clone(), picked.join(", "));
                }
                _ => return,
            }
        }
        self.decide(dialog.id.clone(), ApiClaudeDecision::Answer { answers }, cx);
    }

    fn markdown(&mut self, key: &str, text: &str, is_dark: bool) -> Rc<MarkdownDocument> {
        if let Some((held, dark, doc)) = self.docs.get(key)
            && held == text
            && *dark == is_dark
        {
            return doc.clone();
        }
        let mut doc = MarkdownDocument::parse(text);
        doc.highlight_code_blocks(is_dark);
        let doc = Rc::new(doc);
        self.docs.insert(key.to_string(), (text.to_string(), is_dark, doc.clone()));
        doc
    }
}

/// One poll's requests. The transcript is only asked for once the session
/// says it has one.
fn fetch(client: &RemoteActionClient, terminal_id: &str, query: &[(&'static str, String)]) -> Fetched {
    let session = client.get_json::<ApiClaudeSession>(&["v1", "claude", "terminals", terminal_id], &[]);
    let wants_page = session.as_ref().is_ok_and(|s| s.has_transcript);
    let page = wants_page.then(|| {
        let query: Vec<(&str, &str)> = query.iter().map(|(k, v)| (*k, v.as_str())).collect();
        client.get_json::<ApiClaudeTranscriptPage>(
            &["v1", "claude", "terminals", terminal_id, "transcript"],
            &query,
        )
    });
    Fetched { session, page }
}

fn plain_error(error: &JsonRequestError) -> String {
    match error {
        JsonRequestError::Status { status, body } if body.trim().is_empty() => {
            format!("the daemon answered {status}")
        }
        JsonRequestError::Status { body, .. } => body.trim().to_string(),
        JsonRequestError::Transport(message) => message.clone(),
    }
}

fn session_error(error: &JsonRequestError) -> String {
    match error {
        JsonRequestError::Status { status: 404 | 409, .. } => {
            "Claude isn't running in this terminal. Switch to Terminal to see what is.".to_string()
        }
        other => format!("Can't reach the agent: {}", plain_error(other)),
    }
}

fn transcript_error(error: &JsonRequestError) -> String {
    match error {
        JsonRequestError::Status { status: 404, .. } => "No conversation yet".to_string(),
        other => format!("Can't read the conversation: {}", plain_error(other)),
    }
}

impl Render for AgentChat {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let is_dark = t.is_dark();
        let activity = ChatActivity::of(self.session.as_ref());

        let rows: Vec<AnyElement> = self
            .rows
            .clone()
            .into_iter()
            .map(|row| self.render_row(row, is_dark, cx))
            .collect();

        let empty = self.rows.is_empty();
        let placeholder = if let Some(error) = &self.error {
            Some(error.clone())
        } else if empty && self.session.as_ref().is_some_and(|s| !s.has_transcript) {
            Some(
                "The daemon can't find this session's conversation yet. It learns where \
                 Claude saves it from the session's status line, so it appears after \
                 Claude's next turn."
                    .to_string(),
            )
        } else if empty && self.transcript.loaded {
            Some("No messages yet".to_string())
        } else if empty {
            Some("Loading the conversation…".to_string())
        } else {
            None
        };

        let dialogs: Vec<AnyElement> = self
            .session
            .as_ref()
            .map(|s| s.dialogs.clone())
            .unwrap_or_default()
            .into_iter()
            .map(|dialog| self.render_dialog(dialog, cx))
            .collect();

        let running: Vec<String> = self
            .session
            .as_ref()
            .map(|s| s.running_subagents.iter().map(|a| a.agent_type.clone()).collect())
            .unwrap_or_default();

        let status_color = match activity {
            ChatActivity::NeedsYou => t.warning,
            ChatActivity::Working => t.term_blue,
            ChatActivity::Ready => t.success,
            ChatActivity::Loading | ChatActivity::Unhooked => t.text_muted,
        };

        v_flex()
            .size_full()
            .min_h_0()
            .bg(rgb(t.bg_primary))
            .child(
                h_flex()
                    .px(px(16.0))
                    .py(px(6.0))
                    .gap(px(8.0))
                    .border_b_1()
                    .border_color(rgb(t.border))
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child(div().size(px(7.0)).rounded_full().bg(rgb(status_color)))
                    .child(div().text_color(rgb(t.text_secondary)).child(activity.label()))
                    .when(!running.is_empty(), |d| {
                        d.child(format!(
                            "· {} subagent{} running: {}",
                            running.len(),
                            if running.len() == 1 { "" } else { "s" },
                            running.join(", ")
                        ))
                    })
                    .when_some(
                        self.session.as_ref().filter(|s| s.queued_prompts > 0),
                        |d, s| d.child(format!("· {} queued", s.queued_prompts)),
                    ),
            )
            .child(
                div()
                    .id("agent-chat-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(780.0))
                            .mx_auto()
                            .px(px(16.0))
                            .py(px(18.0))
                            .gap(px(16.0))
                            .children(rows)
                            .when_some(placeholder, |d, text| {
                                d.child(
                                    div()
                                        .py(px(40.0))
                                        .flex()
                                        .justify_center()
                                        .text_size(ui_text_md(cx))
                                        .text_color(rgb(t.text_muted))
                                        .child(text),
                                )
                            }),
                    ),
            )
            .when(!dialogs.is_empty(), |d| {
                d.child(
                    v_flex()
                        .w_full()
                        .max_w(px(780.0))
                        .mx_auto()
                        .px(px(16.0))
                        .pt(px(8.0))
                        .gap(px(8.0))
                        .children(dialogs),
                )
            })
            .child(self.render_composer(cx))
    }
}

impl AgentChat {
    fn render_row(&mut self, row: ChatRow, is_dark: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        match row {
            ChatRow::User { text, from_client, .. } => h_flex()
                .w_full()
                .justify_end()
                .child(
                    div()
                        .max_w(relative(0.8))
                        .px(px(14.0))
                        .py(px(9.0))
                        .rounded(px(12.0))
                        .bg(rgb(crate::ui::tint_color(t.bg_secondary, t.term_blue, 0.22)))
                        .text_size(ui_text_md(cx))
                        .text_color(rgb(t.text_primary))
                        .child(text)
                        .when(from_client, |d| {
                            d.child(
                                div()
                                    .pt(px(4.0))
                                    .text_size(ui_text(11.0, cx))
                                    .text_color(rgb(t.text_muted))
                                    .child("sent from okena"),
                            )
                        }),
                )
                .into_any_element(),
            ChatRow::Assistant { key, text } => {
                let doc = self.markdown(&key, &text, is_dark);
                v_flex()
                    .w_full()
                    .text_size(ui_text_md(cx))
                    .text_color(rgb(t.text_primary))
                    .children(crate::views::harness::markdown::markdown_blocks(&doc, cx))
                    .into_any_element()
            }
            ChatRow::Tools { key, calls } => {
                let open = self.open_tools.contains(&key);
                let failed = calls.iter().filter(|c| c.result.as_ref().is_some_and(|r| r.is_error)).count();
                let pending = calls.last().is_some_and(|c| c.result.is_none());
                let toggle_key = key.clone();
                v_flex()
                    .w_full()
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("chat-tools-{key}")))
                            .cursor_pointer()
                            .self_start()
                            .gap(px(8.0))
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(7.0))
                            .border_1()
                            .border_color(rgb(t.border))
                            .bg(rgb(t.bg_secondary))
                            .hover(|s| s.bg(rgb(t.bg_hover)))
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_secondary))
                            .child(div().text_color(rgb(t.text_muted)).child(if open { "▾" } else { "▸" }))
                            .child(model::tools_summary(&calls))
                            .when(failed > 0, |d| {
                                d.child(div().text_color(rgb(t.error)).child(format!("· {failed} failed")))
                            })
                            .when(pending, |d| d.child(div().text_color(rgb(t.term_blue)).child("· running")))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.open_tools.remove(&toggle_key) {
                                    this.open_tools.insert(toggle_key.clone());
                                }
                                cx.notify();
                            })),
                    )
                    .when(open, |d| {
                        d.child(
                            v_flex()
                                .w_full()
                                .rounded(px(7.0))
                                .border_1()
                                .border_color(rgb(t.border))
                                .overflow_hidden()
                                .children(calls.into_iter().map(|call| {
                                    let result = call.result.as_ref().map(|r| {
                                        let first = r.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
                                        (first, r.is_error)
                                    });
                                    v_flex()
                                        .px(px(10.0))
                                        .py(px(5.0))
                                        .border_b_1()
                                        .border_color(rgb(t.border))
                                        .bg(rgb(t.bg_secondary))
                                        .text_size(ui_text_ms(cx))
                                        .child(
                                            h_flex()
                                                .gap(px(10.0))
                                                .child(div().w(px(64.0)).flex_shrink_0().text_color(rgb(t.success)).child(call.name))
                                                .child(div().min_w_0().text_color(rgb(t.text_secondary)).truncate().child(call.summary)),
                                        )
                                        .when_some(result.filter(|(first, _)| !first.is_empty()), |d, (first, is_error)| {
                                            d.child(
                                                div()
                                                    .pl(px(74.0))
                                                    .truncate()
                                                    .text_color(rgb(if is_error { t.error } else { t.text_muted }))
                                                    .child(first),
                                            )
                                        })
                                }))
                        )
                    })
                    .into_any_element()
            }
        }
    }

    fn render_dialog(&mut self, dialog: ApiClaudeDialog, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let card = v_flex()
            .w_full()
            .gap(px(10.0))
            .p(px(14.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(rgb(crate::ui::tint_color(t.border, t.warning, 0.5)))
            .bg(rgb(crate::ui::tint_color(t.bg_secondary, t.warning, 0.08)));
        let heading = |label: &'static str| {
            div()
                .text_size(ui_text(11.0, cx))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(t.warning))
                .child(label)
        };
        let option_button = |id: String, label: String, selected: bool| {
            div()
                .id(SharedString::from(id))
                .cursor_pointer()
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(7.0))
                .border_1()
                .border_color(rgb(if selected { t.warning } else { crate::ui::tint_color(t.border, t.warning, 0.4) }))
                .bg(rgb(if selected { crate::ui::tint_color(t.bg_secondary, t.warning, 0.25) } else { t.bg_secondary }))
                .hover(|s| s.bg(rgb(t.bg_hover)))
                .text_size(ui_text_ms(cx))
                .text_color(rgb(t.text_primary))
                .child(label)
        };

        if let Some(questions) = model::dialog_questions(&dialog) {
            let questions = Rc::new(questions);
            let lone = questions.len() == 1 && !questions[0].multi_select;
            let all_picked = questions.iter().all(|q| {
                self.picks.get(&(dialog.id.clone(), q.question.clone())).is_some_and(|p| !p.is_empty())
            });
            let dialog = Rc::new(dialog);
            let mut card = card.child(heading("QUESTION"));
            for (qi, q) in questions.iter().enumerate() {
                let picked = self.picks.get(&(dialog.id.clone(), q.question.clone())).cloned().unwrap_or_default();
                card = card
                    .child(div().text_size(ui_text_md(cx)).text_color(rgb(t.text_primary)).child(q.question.clone()))
                    .child(h_flex().flex_wrap().gap(px(8.0)).children(q.options.iter().enumerate().map(|(oi, option)| {
                        let label = option.label.clone();
                        let (dialog, questions) = (dialog.clone(), questions.clone());
                        option_button(
                            format!("chat-q-{}-{qi}-{oi}", dialog.id),
                            format!("{} · {}", oi + 1, option.label),
                            picked.contains(&option.label),
                        )
                        .when_some(option.description.clone(), |d, desc| {
                            d.tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(desc.clone()).build(window, cx))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pick(&dialog, &questions, qi, label.clone(), cx);
                        }))
                    })));
            }
            if !lone {
                let (dialog, questions) = (dialog.clone(), questions.clone());
                card = card.child(
                    h_flex().justify_end().child(
                        okena_ui::button::button_primary(format!("chat-q-submit-{}", dialog.id), "Answer", &t)
                            .when(!all_picked, |d| d.opacity(0.5))
                            .on_click(cx.listener(move |this, _, _, cx| this.submit_picks(&dialog, &questions, cx))),
                    ),
                );
            }
            return card.into_any_element();
        }

        let id = dialog.id.clone();
        let (allow, always, deny) = (id.clone(), id.clone(), id.clone());
        card.child(heading("PERMISSION"))
            .child(
                div()
                    .text_size(ui_text_md(cx))
                    .text_color(rgb(t.text_primary))
                    .child(model::dialog_summary(&dialog)),
            )
            .child(
                h_flex()
                    .gap(px(8.0))
                    .child(option_button(format!("chat-allow-{id}"), "Allow".into(), false).on_click(cx.listener(
                        move |this, _, _, cx| this.decide(allow.clone(), ApiClaudeDecision::Allow { always: false }, cx),
                    )))
                    .child(option_button(format!("chat-always-{id}"), "Always allow".into(), false).on_click(cx.listener(
                        move |this, _, _, cx| this.decide(always.clone(), ApiClaudeDecision::Allow { always: true }, cx),
                    )))
                    .child(option_button(format!("chat-deny-{id}"), "Deny".into(), false).on_click(cx.listener(
                        move |this, _, _, cx| this.decide(deny.clone(), ApiClaudeDecision::Deny { message: None }, cx),
                    ))),
            )
            .into_any_element()
    }

    fn render_composer(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let sending = self.sending;
        v_flex()
            .w_full()
            .max_w(px(780.0))
            .mx_auto()
            .px(px(16.0))
            .pt(px(10.0))
            .pb(px(14.0))
            .gap(px(6.0))
            .child(
                v_flex()
                    .gap(px(6.0))
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(rgb(t.border_active))
                    .bg(rgb(t.bg_secondary))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "enter" && !event.keystroke.modifiers.shift {
                            cx.stop_propagation();
                            this.send(cx);
                        }
                    }))
                    .child(SimpleInput::new(&self.input).text_size(ui_text_md(cx)))
                    .child(
                        h_flex()
                            .gap(px(8.0))
                            .text_size(ui_text(11.0, cx))
                            .text_color(rgb(t.text_muted))
                            .child("⏎ send · ⇧⏎ new line")
                            .child(div().flex_1())
                            .child(
                                okena_ui::button::button_primary("agent-chat-send", if sending { "Sending…" } else { "Send" }, &t)
                                    .when(sending, |d| d.opacity(0.6))
                                    .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                            ),
                    ),
            )
            .when_some(self.note.clone(), |d, note| {
                d.child(div().text_size(ui_text_ms(cx)).text_color(rgb(t.text_muted)).child(note))
            })
    }
}
