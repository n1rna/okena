//! The chat's message box: gpui-component's textarea (rope, undo, multiple
//! cursors, IME) growing with the message, with [`super::vim`] over it when
//! the `agent_chat_vim` setting is on.

use gpui::prelude::*;
use gpui::*;
use gpui_component::input::{
    Backspace, Copy, Delete, Enter, Escape, IndentInline, InputEvent, MoveDown, MoveUp, Textarea,
    TextareaState,
};

use std::collections::HashMap;
use std::sync::Arc;

use super::images::{self, Images};
use super::model::{self, SlashCommand};
use super::vim::{Buffer, Key, Mode, Vim};
use crate::theme::theme;
use crate::ui::tokens::{ui_text_md, ui_text_ms};
use crate::views::components::source_editor::sync_editor_colors;

/// How tall the box is when empty, and how far it grows before it scrolls, in
/// rows.
const MIN_ROWS: usize = 2;
const MAX_ROWS: usize = 14;
/// The padding gpui-component gives a textarea's text, taken back so the text
/// lines up with the conversation above it.
const TEXT_INSET: f32 = 10.0;
/// The command menu: how wide it is, how many rows it shows before it scrolls,
/// and how wide the description beside it gets.
const MENU_WIDTH: f32 = 280.0;
const MENU_ROWS: f32 = 10.0;
const MENU_NOTE_WIDTH: f32 = 300.0;

pub enum ComposerEvent {
    Changed,
    /// Enter.
    Submit,
    /// An Escape the editor had no use for.
    Escape,
}

/// The commands offered for the `/word` being typed, or the choices for the
/// word after one.
struct Menu {
    title: &'static str,
    /// Whether these are a command's choices.
    choices: bool,
    /// Where the word starts, with its slash, and the caret at its end.
    start: usize,
    caret: usize,
    /// The likeliest first. Never empty.
    found: Vec<SlashCommand>,
    selected: usize,
}

impl Menu {
    fn for_word(text: &str, caret: usize, commands: &[SlashCommand]) -> Option<Self> {
        let matching = |word: &str, of: &[SlashCommand]| -> Vec<SlashCommand> {
            model::matching_commands(word, of).into_iter().map(|at| of[at].clone()).collect()
        };
        let menu = if let Some((start, word)) = model::slash_word(text, caret) {
            let found = matching(word, commands);
            Self { title: "Commands", choices: false, start, caret, found, selected: 0 }
        } else {
            let (command, start, word) = model::choice_word(text, caret)?;
            let (title, choices) = model::choices(command)?;
            let choices: Vec<_> = choices
                .iter()
                .map(|(name, description)| SlashCommand {
                    name: name.to_string(),
                    description: description.to_string(),
                    in_terminal: false,
                })
                .collect();
            Self { title, choices: true, start, caret, found: matching(word, &choices), selected: 0 }
        };
        (!menu.found.is_empty()).then_some(menu)
    }

    /// What the entry at `at` is written as.
    fn word(&self, at: usize) -> Option<String> {
        let name = &self.found.get(at)?.name;
        Some(if self.choices { name.clone() } else { format!("/{name}") })
    }
}

pub struct Composer {
    placeholder: &'static str,
    /// Built on the first frame: it needs a window, and the chat has none.
    input: Option<Entity<TextareaState>>,
    /// A text to show as soon as there is a window to set it with.
    incoming: Option<String>,
    vim: Vim,
    images: Images,
    /// The user's own commands, then Claude's.
    commands: Vec<SlashCommand>,
    menu: Option<Menu>,
    /// The message a choice was just put in: complete, so nothing to offer.
    chosen: Option<String>,
    /// Where the menu's word was last painted.
    menu_at: Option<Point<Pixels>>,
    menu_scroll: ScrollHandle,
    _events: Option<Subscription>,
}

impl EventEmitter<ComposerEvent> for Composer {}

impl Composer {
    pub fn new(placeholder: &'static str) -> Self {
        Self {
            placeholder,
            input: None,
            incoming: None,
            vim: Vim::new(),
            images: Images::default(),
            commands: model::builtin_commands(),
            menu: None,
            chosen: None,
            menu_at: None,
            menu_scroll: ScrollHandle::new(),
            _events: None,
        }
    }

    pub fn value(&self, cx: &App) -> String {
        match (&self.incoming, &self.input) {
            (Some(text), _) => text.clone(),
            (None, Some(input)) => input.read(cx).value().to_string(),
            (None, None) => String::new(),
        }
    }

    pub fn set_value(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        self.images.keep_only(&text);
        self.incoming = Some(text);
        cx.notify();
    }

    pub fn commands(&self) -> &[SlashCommand] {
        &self.commands
    }

    /// Offer the user's `own` commands too, ahead of Claude's.
    pub fn add_commands(&mut self, own: Vec<SlashCommand>) {
        self.commands.retain(|c| !own.iter().any(|mine| mine.name == c.name));
        self.commands.splice(0..0, own);
        self.menu = None;
    }

    /// Follow the word at the caret after an edit: open, narrow or close the
    /// menu.
    fn update_menu(&mut self, cx: &App) {
        let buf = self.buffer(cx);
        let chosen = self.chosen.take().is_some_and(|text| text == buf.text);
        self.menu = (!chosen && !self.commanding(cx))
            .then(|| Menu::for_word(&buf.text, buf.cursor, &self.commands))
            .flatten();
        self.menu_scroll.scroll_to_item(0);
    }

    /// The menu, while the caret is still where it opened for.
    fn open_menu(&self, cx: &App) -> Option<&Menu> {
        self.menu.as_ref().filter(|menu| self.buffer(cx).cursor == menu.caret)
    }

    /// Move the menu's selection, around its ends. Returns whether it is open.
    fn select(&mut self, by: isize, cx: &mut Context<Self>) -> bool {
        if self.open_menu(cx).is_none() {
            return false;
        }
        if let Some(menu) = &mut self.menu {
            menu.selected = (menu.selected as isize + by).rem_euclid(menu.found.len() as isize) as usize;
            self.menu_scroll.scroll_to_item(menu.selected);
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    /// Write the entry at `at` in the menu in place of the word, a command with
    /// a space for what comes after it.
    fn accept(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(menu), Some(input)) = (self.menu.take(), self.input.clone()) else {
            return;
        };
        let Some(mut text) = menu.word(at) else {
            return;
        };
        if !menu.choices {
            text.push(' ');
        }
        input.update(cx, |input, cx| {
            input.set_selected_range(menu.start..menu.caret, cx);
            input.replace(text, window, cx);
            input.focus(window, cx);
        });
        self.chosen = menu.choices.then(|| self.value(cx));
        cx.notify();
    }

    /// Take the selected entry, if the menu is open. `typed_out` says whether
    /// to do so when the word already is that entry.
    fn accept_selected(&mut self, typed_out: bool, window: &mut Window, cx: &mut Context<Self>) {
        let word = self.buffer(cx);
        let Some(menu) = self.open_menu(cx) else {
            return;
        };
        if !typed_out && menu.word(menu.selected).as_deref() == word.text.get(menu.start..menu.caret) {
            return;
        }
        let selected = menu.selected;
        cx.stop_propagation();
        self.accept(selected, window, cx);
    }

    /// The images in `text`, by the character that stands for each.
    pub fn images_in(&self, text: &str) -> HashMap<char, Arc<Image>> {
        self.images.of(text)
    }

    /// Put the images of a paste where the text of one would go. Returns
    /// whether it held any.
    fn paste_images(&mut self, item: &ClipboardItem, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let pasted: String = images::from_clipboard(item)
            .into_iter()
            .filter_map(|image| self.images.add(image))
            .flat_map(|place| [place, ' '])
            .collect();
        let Some(input) = self.input.clone().filter(|_| !pasted.is_empty()) else {
            return false;
        };
        input.update(cx, |input, cx| input.replace(pasted, window, cx));
        true
    }

    /// Mark the characters that stand for images as such, wherever the last
    /// edit left them: moved, put back by an undo, or put twice from a register.
    fn mark_images(&self, cx: &mut Context<Self>) {
        let Some(input) = &self.input else {
            return;
        };
        let content = self.images.content(&input.read(cx).value());
        // Refused only while an input method composes; its end is a change too.
        input.update(cx, |input, cx| {
            let _ = input.set_tokens(content, cx);
        });
    }

    /// Put the keyboard in the box.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure(window, cx).update(cx, |input, cx| input.focus(window, cx));
    }

    /// The mode and the command typed so far, when vim is on.
    pub fn vim_status(&self, cx: &App) -> Option<(Mode, String)> {
        vim_on(cx).then(|| (self.vim.mode(), self.vim.partial()))
    }

    /// Build the textarea on the first frame, and hand it what came in since.
    fn ensure(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        let input = match &self.input {
            Some(input) => input.clone(),
            None => {
                let placeholder = self.placeholder;
                let input = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(MIN_ROWS, MAX_ROWS)
                        .submit_on_enter(true)
                        .placeholder(placeholder)
                });
                self._events = Some(cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
                    InputEvent::Change => {
                        this.mark_images(cx);
                        this.update_menu(cx);
                        cx.emit(ComposerEvent::Changed);
                        cx.notify();
                    }
                    InputEvent::PressEnter { shift: false, .. } => cx.emit(ComposerEvent::Submit),
                    _ => {}
                }));
                self.input = Some(input.clone());
                input
            }
        };
        if let Some(text) = self.incoming.take() {
            let end = text.len();
            self.vim.reset(&Buffer { text: text.clone(), cursor: end });
            input.update(cx, |input, cx| {
                input.set_value(text, window, cx);
                input.set_selected_range(end..end, cx);
            });
            cx.emit(ComposerEvent::Changed);
        }
        input
    }

    fn buffer(&self, cx: &App) -> Buffer {
        let Some(input) = &self.input else {
            return Buffer::default();
        };
        let input = input.read(cx);
        Buffer { text: input.value().to_string(), cursor: input.cursor() }
    }

    /// Run `command` on the text and show what it did.
    fn edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        command: impl FnOnce(&mut Vim, &mut Buffer),
    ) {
        let Some(input) = self.input.clone() else {
            return;
        };
        let before = self.buffer(cx);
        let on_screen = input.read(cx).selected_range();
        if self.vim.mode().is_visual() {
            if self.vim.selection(&before).0 != on_screen {
                self.vim.leave_visual();
            }
        } else if self.vim.mode() == Mode::Normal && !on_screen.is_empty() {
            self.vim.adopt_selection(&before.text, on_screen);
        }

        let mut after = before.clone();
        command(&mut self.vim, &mut after);

        let (selection, reversed) = self.vim.selection(&after);
        input.update(cx, |input, cx| {
            if before.text != after.text {
                let (old, new) = changed(&before.text, &after.text);
                input.set_selected_range(old, cx);
                input.replace(after.text[new].to_string(), window, cx);
            }
            input.set_selected_range_with_direction(selection, reversed, cx);
        });
        if let Some(text) = self.vim.take_yanked() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        cx.emit(ComposerEvent::Changed);
        cx.notify();
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        // Closing the menu is what it was for, though vim leaves insert too.
        let mut taken = self.open_menu(cx).is_some();
        self.menu = None;
        cx.notify();
        if vim_on(cx) {
            self.edit(window, cx, |vim, buf| taken |= vim.escape(buf));
        }
        if !taken {
            cx.emit(ComposerEvent::Escape);
        }
    }

    /// Ctrl+C, vim's other way out of a mode. Never more than that: pressed once
    /// too often it must not interrupt the agent, as Escape does.
    fn leave_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.menu = None;
        self.edit(window, cx, |vim, buf| {
            vim.escape(buf);
        });
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        if stroke.modifiers.control
            && let Some(by) = [("n", 1), ("p", -1)].iter().find(|(key, _)| *key == stroke.key).map(|(_, by)| *by)
            && self.select(by, cx)
        {
            return;
        }
        if !vim_on(cx) {
            return;
        }
        if stroke.modifiers.control && stroke.key == "[" {
            self.escape(window, cx);
            return;
        }
        if stroke.modifiers.control && stroke.key == "c" {
            self.leave_mode(window, cx);
            return;
        }
        if self.vim.mode() == Mode::Insert || stroke.modifiers.platform {
            return;
        }
        let single = |s: &str| {
            let mut chars = s.chars();
            chars.next().filter(|c| chars.next().is_none() && !c.is_control())
        };
        let key = if stroke.modifiers.control {
            single(&stroke.key).map(Key::Ctrl)
        } else {
            stroke.key_char.as_deref().and_then(single).or_else(|| single(&stroke.key)).map(Key::Char)
        };
        let Some(key) = key else {
            return;
        };
        cx.stop_propagation();
        self.press(key, window, cx);
    }

    fn press(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        let clipboard = matches!(key, Key::Char('p' | 'P'))
            .then(|| cx.read_from_clipboard().and_then(|item| item.text()))
            .flatten()
            .map(|text| self.images.without_lost(&text));
        self.edit(window, cx, |vim, buf| {
            if let Some(text) = clipboard {
                vim.set_clipboard(&text);
            }
            vim.key(key, buf);
        });
    }

    /// Whether a bare key is a command now rather than text.
    fn commanding(&self, cx: &App) -> bool {
        vim_on(cx) && self.vim.mode() != Mode::Insert
    }
}

fn vim_on(cx: &App) -> bool {
    crate::settings::settings(cx).agent_chat_vim
}

/// The part of `old` that differs and what `new` has there instead, so an edit
/// replaces what changed rather than the whole message.
fn changed(old: &str, new: &str) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
    let head: usize =
        old.chars().zip(new.chars()).take_while(|(a, b)| a == b).map(|(c, _)| c.len_utf8()).sum();
    let tail: usize = old[head..]
        .chars()
        .rev()
        .zip(new[head..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    (head..old.len() - tail, head..new.len() - tail)
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sync_editor_colors(cx);
        let input = self.ensure(window, cx);
        let t = theme(cx);
        let block = self.commanding(cx).then(|| {
            let buf = self.buffer(cx);
            let at = self.vim.caret(&buf);
            let width = buf.text[at..].chars().next().map_or(0, char::len_utf8);
            (at, at + width)
        });
        let caret_input = input.clone();
        let caret: Hsla = rgb(t.cursor).into();
        let images = self.images.clone();
        let this = cx.weak_entity();
        let menu = self.render_menu(&input, window, cx);
        div()
            .relative()
            .w_full()
            .capture_key_down(cx.listener(Self::on_key))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| this.escape(window, cx)))
            .capture_action(cx.listener(|this, _: &Copy, window, cx| {
                // Off macOS Ctrl+C is Copy, and stays that over selected text.
                let selected = this.input.as_ref().is_some_and(|i| !i.read(cx).selected_range().is_empty());
                if !cfg!(target_os = "macos") && vim_on(cx) && !selected {
                    this.leave_mode(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                // Without a menu it does nothing: a message needs no indents.
                cx.stop_propagation();
                this.accept_selected(true, window, cx);
            }))
            .capture_action(cx.listener(|this, enter: &Enter, window, cx| {
                // A command typed out in full is sent.
                if !enter.shift && !enter.secondary {
                    this.accept_selected(false, window, cx);
                }
            }))
            // The box passes on the Enter it submits with; unhandled, it would
            // be typed as a newline after all.
            .on_action(|_: &Enter, _, _| {})
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.select(-1, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.select(1, cx);
            }))
            .capture_action(cx.listener(|this, _: &Backspace, window, cx| {
                if this.commanding(cx) {
                    cx.stop_propagation();
                    this.press(Key::Char('h'), window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Delete, window, cx| {
                if this.commanding(cx) {
                    cx.stop_propagation();
                    this.press(Key::Char('x'), window, cx);
                }
            }))
            .child(
                div().mx(px(-TEXT_INSET)).child(
                    Textarea::new(&input)
                        .appearance(false)
                        .token(move |token, _, _| {
                            images::chip(images.get(token.token().id()), token.is_selected(), token.line_height(), &t)
                        })
                        .on_paste(move |item, window, cx| {
                            this.update(cx, |this, cx| this.paste_images(item, window, cx)).unwrap_or(false)
                        })
                        .text_size(ui_text_md(cx))
                        .text_color(rgb(t.text_primary)),
                ),
            )
            .when_some(block, |d, (from, to)| {
                // Painted after the text, so it reads this frame's layout.
                d.child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, cx| {
                            let input = caret_input.read(cx);
                            if !input.focus_handle(cx).is_focused(window) {
                                return;
                            }
                            let Some(start) = input.range_to_bounds(&(from..from)) else {
                                return;
                            };
                            let height = start.size.height;
                            let width = input
                                .range_to_bounds(&(from..to))
                                .filter(|b| b.size.height == height && b.size.width > px(1.0))
                                .map_or(height * 0.4, |b| b.size.width);
                            window.paint_quad(fill(
                                Bounds::new(start.origin, size(width, height)),
                                caret.opacity(0.5),
                            ));
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .children(menu)
    }
}

impl Composer {
    /// The command menu, above the word it is for, and the selected entry's
    /// description beside it.
    fn render_menu(&self, input: &Entity<TextareaState>, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.open_menu(cx)?;
        if !input.focus_handle(cx).is_focused(window) {
            return None;
        }
        let t = theme(cx);
        let row = ui_text_ms(cx) * 1.9;
        let start = menu.start;
        let (this, measured) = (cx.weak_entity(), input.clone());
        // Where the word is, is known once the text is laid out: a frame later
        // than the menu opens, and again whenever it moves.
        let measure = canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                let at = measured.read(cx).range_to_bounds(&(start..start)).map(|b| b.origin);
                let Some(this) = this.upgrade().filter(|this| this.read(cx).menu_at != at) else {
                    return;
                };
                window.defer(cx, move |_, cx| {
                    this.update(cx, |this, cx| {
                        this.menu_at = at;
                        cx.notify();
                    })
                });
            },
        )
        .absolute()
        .size_full();

        let panel = |d: Div| {
            d.rounded(px(6.0)).border_1().border_color(rgb(t.border)).bg(rgb(t.bg_secondary)).shadow_md()
        };
        let popup = self.menu_at.map(|at| {
            let selected = menu.found.get(menu.selected);
            let mut note = selected.map(|c| c.description.clone()).filter(|d| !d.is_empty());
            if let Some(note) = note.as_mut().filter(|_| selected.is_some_and(|c| c.in_terminal && model::choices(&c.name).is_none())) {
                note.push_str(". Opens in the terminal");
            }
            // On the side with room for it.
            let beside = px(MENU_WIDTH + MENU_NOTE_WIDTH + 16.0);
            let on_right = at.x + beside <= window.viewport_size().width;
            let note = note.filter(|_| on_right || at.x >= px(MENU_NOTE_WIDTH + 16.0));
            let rows = menu.found.iter().enumerate().map(|(i, command)| {
                    div()
                        .id(("chat-command", i))
                        .flex_shrink_0()
                        .h(row)
                        .line_height(row)
                        .px(px(6.0))
                        .rounded(px(4.0))
                        .truncate()
                        .cursor_pointer()
                        .when(i == menu.selected, |d| d.bg(rgb(t.bg_selection)))
                        .child(command.name.clone())
                        .on_mouse_move(cx.listener(move |this, _, _, cx| {
                            if let Some(menu) = this.menu.as_mut().filter(|menu| menu.selected != i) {
                                menu.selected = i;
                                cx.notify();
                            }
                        }))
                        // On the press, before it takes the focus from the box.
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                window.prevent_default();
                                this.accept(i, window, cx);
                            }),
                        )
            });
            deferred(
                anchored()
                    .position(at - point(px(0.0), px(6.0)))
                    .anchor(Anchor::BottomLeft)
                    .snap_to_window_with_margin(px(8.0))
                    .child(
                        panel(div())
                            .occlude()
                            .relative()
                            .w(px(MENU_WIDTH))
                            .p(px(4.0))
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_primary))
                            .child(div().px(px(6.0)).pb(px(2.0)).text_color(rgb(t.text_muted)).child(menu.title))
                            .child(
                                div()
                                    .id("chat-commands")
                                    .flex()
                                    .flex_col()
                                    .max_h(row * MENU_ROWS)
                                    .overflow_y_scroll()
                                    .track_scroll(&self.menu_scroll)
                                    .children(rows),
                            )
                            .when_some(note, |d, note| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(-1.0))
                                        .w(px(MENU_NOTE_WIDTH))
                                        .flex()
                                        .map(|d| match on_right {
                                            true => d.left(px(MENU_WIDTH + 6.0)),
                                            false => d.right(px(MENU_WIDTH + 6.0)).justify_end(),
                                        })
                                        .child(
                                            panel(div())
                                                .max_w_full()
                                                .px(px(10.0))
                                                .py(px(6.0))
                                                .text_color(rgb(t.text_secondary))
                                                .child(div().line_clamp(8).child(note)),
                                        ),
                                )
                            }),
                    ),
            )
            .with_priority(1)
        });
        Some(div().absolute().size_full().child(measure).children(popup).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    // Not `use super::*`: the gpui glob would shadow `#[test]`.
    use super::{Composer, ComposerEvent, changed};
    use crate::settings::{GlobalSettings, SettingsState};
    use crate::theme::{AppTheme, GlobalTheme, ThemeMode};
    use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn only_what_changed_is_replaced() {
        for (old, new) in [("one two", "one three"), ("aaa", "aa"), ("", "x"), ("é", "è"), ("ab", "ab")] {
            let (from, to) = changed(old, new);
            let mut text = old.to_string();
            text.replace_range(from, &new[to]);
            assert_eq!(text, new);
        }
    }

    /// A focused box in a window, and the names of what it emitted.
    fn open(cx: &mut TestAppContext, vim: bool) -> (Entity<Composer>, Rc<RefCell<Vec<&'static str>>>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            let theme = cx.new(|_| AppTheme::new(ThemeMode::Dark, true));
            cx.set_global(GlobalTheme(theme));
            let mut settings = okena_workspace::settings::AppSettings::default();
            settings.agent_chat_vim = vim;
            let settings = cx.new(|_| SettingsState::new(settings));
            cx.set_global(GlobalSettings(settings));
            cx.set_global(okena_ui::tokens::GlobalUiFontSize(|_| 13.0));
        });
        let (composer, vcx) = cx.add_window_view(|_, _| Composer::new("Reply"));
        let events = Rc::new(RefCell::new(Vec::new()));
        let seen = events.clone();
        vcx.update(|_, cx| {
            cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
                seen.borrow_mut().push(match event {
                    ComposerEvent::Changed => return,
                    ComposerEvent::Submit => "submit",
                    ComposerEvent::Escape => "escape",
                });
            })
            .detach();
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| composer.update(cx, |c, cx| c.focus(window, cx)));
        (composer, events, vcx)
    }

    fn text(composer: &Entity<Composer>, vcx: &mut VisualTestContext) -> String {
        vcx.run_until_parked();
        vcx.update(|_, cx| composer.read(cx).value(cx))
    }

    #[gpui::test]
    fn vim_keys_edit_the_message_and_enter_sends_it(cx: &mut TestAppContext) {
        let (composer, events, vcx) = open(cx, true);
        vcx.simulate_input("fix the bug");
        vcx.simulate_keystrokes("shift-enter");
        vcx.simulate_input("now");
        assert_eq!(text(&composer, vcx), "fix the bug\nnow");

        // Back up a line, change a word, repeat nothing, delete the last line.
        vcx.simulate_keystrokes("escape g g w c w");
        vcx.simulate_input("this");
        vcx.simulate_keystrokes("escape");
        assert_eq!(text(&composer, vcx), "fix this bug\nnow");
        vcx.simulate_keystrokes("j d d");
        assert_eq!(text(&composer, vcx), "fix this bug");
        vcx.simulate_keystrokes("u");
        assert_eq!(text(&composer, vcx), "fix this bug\nnow");
        vcx.simulate_keystrokes("backspace");
        assert_eq!(text(&composer, vcx), "fix this bug\nnow", "a motion, not an edit");

        // Visual, through the clipboard.
        vcx.simulate_keystrokes("g g v e y");
        assert_eq!(vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("fix"));

        assert!(events.borrow().is_empty());
        vcx.simulate_keystrokes("escape");
        assert_eq!(*events.borrow(), ["escape"], "nothing to leave, so the chat may interrupt");
        vcx.simulate_keystrokes("enter");
        assert_eq!(*events.borrow(), ["escape", "submit"], "sent once");

        // What the chat does once it is sent: an empty box, ready to type in.
        vcx.update(|_, cx| composer.update(cx, |c, cx| c.set_value("", cx)));
        vcx.run_until_parked();
        vcx.simulate_input("next");
        assert_eq!(text(&composer, vcx), "next");
    }

    #[gpui::test]
    fn without_vim_it_is_a_plain_box(cx: &mut TestAppContext) {
        let (composer, events, vcx) = open(cx, false);
        vcx.simulate_input("dd");
        vcx.simulate_keystrokes("escape");
        vcx.simulate_input("dw");
        vcx.simulate_keystrokes("tab");
        assert_eq!(text(&composer, vcx), "dddw");
        assert_eq!(*events.borrow(), ["escape"]);
    }

    #[gpui::test]
    fn ctrl_c_leaves_insert_mode_and_never_reaches_the_agent(cx: &mut TestAppContext) {
        let (composer, events, vcx) = open(cx, true);
        vcx.simulate_input("one two");
        vcx.simulate_keystrokes("ctrl-c");
        assert_eq!(vcx.update(|_, cx| composer.read(cx).vim.mode()), super::Mode::Normal);
        // A half-typed command is dropped, and once more does nothing.
        vcx.simulate_keystrokes("d ctrl-c ctrl-c b x");
        assert_eq!(text(&composer, vcx), "one wo");
        assert!(events.borrow().is_empty());
    }

    #[gpui::test]
    fn a_slash_anywhere_offers_commands_to_pick_with_the_keyboard(cx: &mut TestAppContext) {
        let (composer, events, vcx) = open(cx, true);
        let offered = |vcx: &mut VisualTestContext| {
            vcx.run_until_parked();
            vcx.update(|_, cx| {
                let composer = composer.read(cx);
                let menu = composer.open_menu(cx)?;
                Some(menu.found[menu.selected].name.clone())
            })
        };
        vcx.simulate_input("then /co");
        assert_eq!(offered(vcx).as_deref(), Some("compact"));
        vcx.simulate_keystrokes("down");
        assert_eq!(offered(vcx).as_deref(), Some("context"));
        vcx.simulate_keystrokes("ctrl-n ctrl-p up");
        assert_eq!(offered(vcx).as_deref(), Some("compact"));
        vcx.simulate_keystrokes("enter");
        assert_eq!(text(&composer, vcx), "then /compact ");
        assert_eq!(offered(vcx), None);
        assert!(events.borrow().is_empty(), "picked, not sent");

        // Escape closes it without interrupting Claude, and leaves insert mode.
        vcx.simulate_input("/mo");
        assert_eq!(offered(vcx).as_deref(), Some("model"));
        vcx.simulate_keystrokes("escape");
        assert_eq!(offered(vcx), None);
        assert_eq!(vcx.update(|_, cx| composer.read(cx).vim.mode()), super::Mode::Normal);
        assert!(events.borrow().is_empty());

        // A command typed out in full goes on Enter.
        vcx.update(|_, cx| composer.update(cx, |c, cx| c.set_value("", cx)));
        vcx.run_until_parked();
        vcx.simulate_input("/clear");
        vcx.simulate_keystrokes("enter");
        assert_eq!(text(&composer, vcx), "/clear");
        assert_eq!(*events.borrow(), ["submit"]);
        events.borrow_mut().clear();

        // A command with choices goes on to those; the choice completes it.
        vcx.update(|_, cx| composer.update(cx, |c, cx| c.set_value("", cx)));
        vcx.run_until_parked();
        vcx.simulate_input("/eff");
        vcx.simulate_keystrokes("enter");
        assert_eq!(offered(vcx).as_deref(), Some("low"));
        vcx.simulate_input("h");
        assert_eq!(offered(vcx).as_deref(), Some("high"));
        vcx.simulate_keystrokes("tab");
        assert_eq!(text(&composer, vcx), "/effort high");
        assert_eq!(offered(vcx), None);
        assert!(events.borrow().is_empty());
        vcx.simulate_keystrokes("enter");
        assert_eq!(*events.borrow(), ["submit"]);
    }

    /// An image is a letter to every edit, and an undo brings back the image.
    #[gpui::test]
    fn a_pasted_image_is_edited_like_a_letter(cx: &mut TestAppContext) {
        let (composer, _, vcx) = open(cx, true);
        let paste = if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-v" };
        let marked = |vcx: &mut VisualTestContext| {
            vcx.run_until_parked();
            vcx.update(|_, cx| {
                let composer = composer.read(cx);
                let text = composer.value(cx);
                let chips = composer.input.as_ref().map_or(0, |i| i.read(cx).tokens().len());
                assert_eq!(chips, text.chars().filter(|c| composer.images_in(&text).contains_key(c)).count());
                (text.chars().map(|c| if c > '\u{fffff}' { '#' } else { c }).collect::<String>(), chips)
            })
        };
        vcx.simulate_input("see ");
        let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, vec![1]);
        vcx.write_to_clipboard(gpui::ClipboardItem::new_image(&image));
        vcx.simulate_keystrokes(paste);
        vcx.simulate_input("ok");
        assert_eq!(marked(vcx), ("see # ok".into(), 1));

        // To the image, delete it, bring it back, then put it twice.
        vcx.simulate_keystrokes("escape b h h x");
        assert_eq!(marked(vcx), ("see  ok".into(), 0));
        vcx.simulate_keystrokes("u");
        assert_eq!(marked(vcx), ("see # ok".into(), 1));
        vcx.simulate_keystrokes("x p $ p");
        assert_eq!(marked(vcx), ("see  #ok#".into(), 2));

        // Sent: the register's image is gone with its message.
        vcx.update(|_, cx| composer.update(cx, |c, cx| c.set_value("", cx)));
        vcx.simulate_keystrokes("escape p");
        assert_eq!(marked(vcx), ("".into(), 0));
    }

    /// Several cursors type at once, as in Zed.
    #[gpui::test]
    fn a_cursor_added_below_types_too(cx: &mut TestAppContext) {
        let (composer, _, vcx) = open(cx, true);
        vcx.simulate_input("a");
        vcx.simulate_keystrokes("shift-enter");
        vcx.simulate_input("b");
        // The textarea's own keys: Linux desktops reserve ctrl-alt-arrows.
        let above = if cfg!(target_os = "macos") {
            "cmd-alt-up"
        } else if cfg!(target_os = "windows") {
            "ctrl-alt-up"
        } else {
            "shift-alt-up"
        };
        vcx.simulate_keystrokes(above);
        vcx.simulate_input("!");
        assert_eq!(text(&composer, vcx), "a!\nb!");
    }
}
