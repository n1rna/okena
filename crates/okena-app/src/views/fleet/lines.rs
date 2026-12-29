//! The person's lines, edited from the factory: the form for one line, and
//! the edits it and the line page send. Lines live on the desktop's own
//! daemon; its answer is the whole new book, shown at once.

use super::{FleetView, Page};
use gpui::*;
use okena_core::api::ActionRequest;
use okena_core::factory::FactoryCall;
use okena_core::factory_floor::{Placement, line_id, rule_entries};
use okena_core::lines::{Line, LineBook, LineEdit};
use okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
use okena_ui::simple_input::SimpleInputState;
use okena_views_sidebar::GlobalFactory;

/// The form of one line: a new one, or the one its page shows.
pub(super) struct LineForm {
    /// `None` while the line does not exist yet.
    pub id: Option<String>,
    pub title: Entity<SimpleInputState>,
    pub summary: Entity<SimpleInputState>,
    pub projects: Entity<SimpleInputState>,
    pub changes: Entity<SimpleInputState>,
    pub labels: Entity<SimpleInputState>,
    pub tickets: Entity<SimpleInputState>,
    pub words: Entity<SimpleInputState>,
    pub repos: Entity<SimpleInputState>,
}

impl LineForm {
    /// Its fields, each with its label, in the order drawn.
    pub fn fields(&self) -> [(&'static str, &Entity<SimpleInputState>); 8] {
        [
            ("Name", &self.title),
            ("About", &self.summary),
            ("Projects", &self.projects),
            ("Specs", &self.changes),
            ("Tickets", &self.tickets),
            ("Labels", &self.labels),
            ("Words", &self.words),
            ("Repositories", &self.repos),
        ]
    }

    /// The edit the form stands for; `None` without a name.
    fn edit(&self, book: &LineBook, cx: &App) -> Option<LineEdit> {
        let text = |f: &Entity<SimpleInputState>| {
            let words: Vec<&str> = f.read(cx).value().split_whitespace().collect();
            words.join(" ")
        };
        let list = |f: &Entity<SimpleInputState>| rule_entries(f.read(cx).value());
        let title = text(&self.title);
        if title.is_empty() {
            return None;
        }
        Some(LineEdit::Put {
            id: self.id.clone().unwrap_or_else(|| line_id(&title, book)),
            summary: text(&self.summary),
            projects: list(&self.projects),
            changes: list(&self.changes),
            labels: list(&self.labels),
            tickets: list(&self.tickets),
            words: list(&self.words),
            repos: list(&self.repos),
            title,
        })
    }
}

impl FleetView {
    /// The person's lines, empty until the local daemon answered.
    pub(super) fn book(&self, cx: &App) -> LineBook {
        cx.try_global::<GlobalFactory>()
            .and_then(|g| g.book())
            .cloned()
            .unwrap_or_default()
    }

    /// The lines to lay work out on: the person's, or while there never were
    /// any, the groups of the curator's map. The local daemon makes the first
    /// lines from those; one that is too old to keep lines never does. Such a
    /// group is not in [`Self::book`], so nothing on it can be edited.
    pub(super) fn shown_book(&self, cx: &App) -> LineBook {
        let mut book = self.book(cx);
        if let Some(map) = self.map()
            && book.seed(&map.areas)
        {
            book.proposals =
                okena_automations::fleet::lay_on_lines(&mut map.clone(), &book, None).0;
        }
        book
    }

    /// Open the form: for `line`, or for a new one.
    pub(super) fn open_form(
        &mut self,
        line: Option<&Line>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut field = |hint: &str, value: String| {
            let hint = hint.to_string();
            cx.new(|cx| {
                SimpleInputState::new(cx)
                    .placeholder(hint)
                    // Long rules wrap instead of running out of the field;
                    // Enter still saves.
                    .multiline()
                    .submit_on_enter()
                    .default_value(value)
            })
        };
        let line_or = line.cloned().unwrap_or_default();
        let form = LineForm {
            id: line.map(|l| l.id.clone()),
            title: field("Receivables", line_or.title),
            summary: field("What this line is for", line_or.summary),
            projects: field(
                "Projects by name, with commas",
                line_or.rules.projects.join(", "),
            ),
            changes: field("Words in a spec's name", line_or.rules.changes.join(", ")),
            labels: field("Ticket labels", line_or.rules.labels.join(", ")),
            tickets: field(
                "Teams, like NAC, or single tickets",
                line_or.rules.tickets.join(", "),
            ),
            words: field(
                "Words in a ticket's title or an agent's name",
                line_or.rules.words.join(", "),
            ),
            repos: field("Repositories by name", line_or.rules.repos.join(", ")),
        };
        form.title.update(cx, |f, cx| f.focus(window, cx));
        self.form = Some(form);
        self.removing = false;
        cx.notify();
    }

    pub(super) fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Save the form. A new line opens once the daemon has it.
    pub(super) fn save_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else {
            return;
        };
        let new = form.id.is_none();
        let Some(edit) = form.edit(&self.book(cx), cx) else {
            crate::views::panels::toast::ToastManager::error("Give the line a name first", cx);
            return;
        };
        let id = match &edit {
            LineEdit::Put { id, .. } => id.clone(),
            _ => return,
        };
        self.edit_lines(
            vec![edit],
            move |this, cx| {
                this.form = None;
                if new {
                    this.show(Page::Line(Some(id)), cx);
                }
                // The form had the keyboard.
                this.take_focus(cx);
            },
            cx,
        );
    }

    /// Put work on `line`, or with `None` let the rules decide again. Either
    /// way every other pin it has goes, whichever id it was pinned by.
    pub(super) fn pin(&mut self, placed: &Placement, line: Option<String>, cx: &mut Context<Self>) {
        let edit = LineEdit::Place {
            ids: placed.ids.clone(),
            line,
        };
        self.edit_lines(vec![edit], |this, _| this.placing = None, cx);
    }

    /// Send `edits` one after the other, show the book that comes back, and
    /// run `done`. Stops at the first that is refused, and says why.
    pub(super) fn edit_lines(
        &mut self,
        edits: Vec<LineEdit>,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.saving || edits.is_empty() {
            return;
        }
        self.saving = true;
        cx.notify();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                let mut book = Err("nothing to change".to_string());
                for edit in edits {
                    let call = FactoryCall::EditLines { edit };
                    let reply = client.post_action(ActionRequest::Factory { call })?;
                    book = serde_json::from_value::<LineBook>(reply.unwrap_or_default())
                        .map_err(|e| e.to_string());
                }
                book
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.saving = false;
                    match result {
                        Ok(book) => {
                            show_book(book, cx);
                            done(this, cx);
                        }
                        Err(e) => crate::views::panels::toast::ToastManager::error(refused(&e), cx),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }
}

/// Why the lines did not change, as a person reads it.
fn refused(e: &str) -> String {
    if crate::views::agent_session::is_older_daemon(e) {
        return crate::views::agent_session::OLDER_DAEMON.to_string();
    }
    format!("Could not change the lines: {e}")
}

/// Make `book` the lines every view shows, ahead of the next read.
pub(super) fn show_book(book: LineBook, cx: &mut App) {
    crate::views::factory_mirror::change(LOCAL_DAEMON_CONNECTION_ID, cx, |state| {
        state.book = book;
    });
}

#[cfg(test)]
mod tests {
    use super::refused;

    #[test]
    fn an_older_daemon_is_named_and_not_quoted() {
        let old = refused("unknown variant `factory`, expected one of `get_state`");
        assert_eq!(old, crate::views::agent_session::OLDER_DAEMON);
        assert_eq!(
            refused("no such line"),
            "Could not change the lines: no such line"
        );
    }
}
