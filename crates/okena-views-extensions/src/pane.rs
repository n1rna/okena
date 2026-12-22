//! An extension's own view: what it last returned, drawn natively, with its
//! actions.
//!
//! The pane holds only presentation state — how tables are arranged, which
//! tree items are open, the form of an action in progress. The extension's
//! data comes from the daemon's snapshot through [`ExtensionsState`], so a
//! refresh re-renders without losing any of it.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::api::ActionRequest;
use okena_core::extension::{
    ApiExtension, ExtActionDef, ExtActionOutcome, ExtInput, ExtNode, ExtRunState, InputKind,
    MAX_FILE_INPUT_BYTES, encode_file_input, is_image_filename_or_mime, sanitize_open_url,
};
use okena_markdown::MarkdownDocument;
use okena_ui::button::{button, button_primary};
use okena_ui::menu::{context_menu_panel, menu_item_with_color};
use okena_ui::modal::{modal_backdrop, modal_content};
use okena_ui::simple_input::{InputChangedEvent, SimpleInputState};
use okena_ui::theme::{ThemeColors, theme};
use okena_ui::tokens::{ui_text, ui_text_md, ui_text_ms, ui_text_sm};
use okena_workspace::extensions_state::{
    ClientExtension, ExtensionsState, extensions_entity, split_key,
};
use okena_workspace::request_broker::RequestBroker;
use okena_workspace::requests::WorkbenchRequest;
use okena_workspace::toast::ToastManager;

use crate::detail::{Opened, Shot, find_item, render_panel, title_of};
use crate::form::{At, collect};
use crate::layout::{neighbour, offered};
use crate::render;
use crate::table::TableState;

/// What happens around the action the user clicked.
pub(crate) struct PendingAction {
    pub action: ExtActionDef,
    pub items: Vec<String>,
    pub fields: Vec<(ExtInput, Field)>,
    /// Inputs that need no asking: a view form's values, or the column a card
    /// was dropped in.
    pub given: Vec<(String, String)>,
    /// The form was filled (or there was none); a destructive action asks here.
    pub confirming: bool,
}

#[derive(Clone)]
pub(crate) struct FileSelection {
    pub filename: String,
    pub size_bytes: usize,
    pub encoded: String,
    pub preview: Option<Arc<Image>>,
}

pub(crate) enum Field {
    Text(Entity<SimpleInputState>),
    Toggle(bool),
    Select(usize),
    File(Option<FileSelection>),
}

pub(crate) struct Running {
    pub label: String,
    pub items: usize,
}

/// How far a tree has been opened by the user.
#[derive(Default)]
pub(crate) struct TreeState {
    /// Items the user toggled away from the extension's own `expanded`.
    pub toggled: HashMap<String, bool>,
    pub selected: Option<String>,
}

/// The actions of a row or card, at the pointer.
pub(crate) struct ActionMenu {
    pub target: Opened,
    pub position: Point<Pixels>,
}

/// Something the pane asks the app to do that the pane cannot do alone.
pub enum ExtensionPaneEvent {
    /// Launch an agent session from an action's outcome.
    AgentLaunch {
        extension: Arc<ClientExtension>,
        outcome: Box<ExtActionOutcome>,
    },
    /// Open an agent session the extension started, by its project id.
    OpenSession { project_id: String },
}

impl EventEmitter<ExtensionPaneEvent> for ExtensionPane {}

pub struct ExtensionPane {
    pub(crate) key: String,
    request_broker: Entity<RequestBroker>,
    pub(crate) tables: HashMap<String, TableState>,
    pub(crate) filters: HashMap<String, Entity<SimpleInputState>>,
    pub(crate) trees: HashMap<String, TreeState>,
    /// Whether sections the user touched are collapsed, by title.
    pub(crate) sections: HashMap<String, bool>,
    /// The tab chosen in each tab bar.
    pub(crate) tabs: HashMap<String, String>,
    /// What the user typed in the forms that stay open.
    pub(crate) forms: HashMap<String, Vec<(ExtInput, Field)>>,
    /// The row or card in the side panel.
    pub(crate) opened: Option<Opened>,
    pub(crate) menu: Option<ActionMenu>,
    /// Cards dropped in another column, by board and card, until the refresh
    /// that says where they are.
    pub(crate) moved: HashMap<(String, String), String>,
    /// Images by path and revision.
    pub(crate) shots: HashMap<(String, String), Shot>,
    pub(crate) enlarged: Option<Arc<Image>>,
    pub(crate) docs: HashMap<u64, Rc<MarkdownDocument>>,
    /// The table the keys move in: the last one clicked, else the first.
    pub(crate) active_table: Option<String>,
    /// The tables drawn, with their rows in the order shown.
    pub(crate) shown_tables: Vec<(String, Vec<String>)>,
    /// The cursor moved by key, and its row has to scroll into view.
    pub(crate) reveal_cursor: bool,
    pub(crate) focus: FocusHandle,
    pub(crate) scroll: ScrollHandle,
    /// Too narrow for the side panel beside the view.
    narrow: bool,
    refreshed_at: Option<u64>,
    pub(crate) pending: Option<PendingAction>,
    pub(crate) running: Option<Running>,
    pub(crate) last_result: Option<(bool, String)>,
    /// Refusals already dismissed, by timestamp.
    dismissed_refusals: HashSet<u64>,
    /// Badges for the items agent sessions were started from.
    pub(crate) agent_badges: crate::AgentBadgesFn,
    _extensions: Option<Subscription>,
}

impl ExtensionPane {
    pub fn new(
        key: String,
        request_broker: Entity<RequestBroker>,
        agent_badges: crate::AgentBadgesFn,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = extensions_entity(cx).map(|entity| {
            cx.observe(&entity, |this: &mut Self, _, cx| {
                this.on_extensions_changed(cx);
                cx.notify();
            })
        });
        Self {
            key,
            request_broker,
            tables: HashMap::new(),
            filters: HashMap::new(),
            trees: HashMap::new(),
            sections: HashMap::new(),
            tabs: HashMap::new(),
            forms: HashMap::new(),
            opened: None,
            menu: None,
            moved: HashMap::new(),
            shots: HashMap::new(),
            enlarged: None,
            docs: HashMap::new(),
            active_table: None,
            shown_tables: Vec::new(),
            reveal_cursor: false,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            narrow: false,
            refreshed_at: None,
            pending: None,
            running: None,
            last_result: None,
            dismissed_refusals: HashSet::new(),
            agent_badges,
            _extensions: subscription,
        }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub(crate) fn extension(&self, cx: &App) -> Option<Arc<ClientExtension>> {
        extensions_entity(cx).and_then(|e| e.read(cx).get(&self.key))
    }

    /// Keeps selections, forms and the side panel to what still exists.
    fn on_extensions_changed(&mut self, cx: &mut Context<Self>) {
        let Some(ext) = self.extension(cx) else {
            return;
        };
        let Some(view) = &ext.ext.view else {
            return;
        };
        for node in &view.nodes {
            if let ExtNode::Table { table } = node
                && let Some(state) = self.tables.get_mut(&table.id)
            {
                state.retain_rows(table);
            }
        }
        if self.opened.as_ref().is_some_and(|o| find_item(view, o).is_none()) {
            self.opened = None;
        }
        if self.menu.as_ref().is_some_and(|m| find_item(view, &m.target).is_none()) {
            self.menu = None;
        }
        if ext.ext.refreshed_at_ms != self.refreshed_at {
            self.refreshed_at = ext.ext.refreshed_at_ms;
            self.moved.clear();
        }
        self.sync_forms(view, cx);
    }

    pub(crate) fn open_menu(&mut self, owner: &str, item: &str, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some(ActionMenu {
            target: Opened {
                owner: owner.into(),
                item: item.into(),
            },
            position,
        });
        cx.notify();
    }

    /// A card was dropped in another column.
    pub(crate) fn move_card(&mut self, board: &str, card: &str, column: &str, action: &str, cx: &mut Context<Self>) {
        self.moved.insert((board.into(), card.into()), column.into());
        let given = vec![("column".to_string(), column.to_string())];
        self.start_action_with(action, vec![card.to_string()], given, cx);
    }

    /// Keys work while the pane itself has the focus, so typing in a field
    /// stays typing.
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            if event.keystroke.key == "escape" {
                self.cancel_pending(cx);
                cx.stop_propagation();
            }
            return;
        }
        let modifiers = event.keystroke.modifiers;
        if !self.focus.is_focused(window) || modifiers.platform || modifiers.control || modifiers.alt {
            return;
        }
        let table = self
            .active_table
            .as_ref()
            .and_then(|id| self.shown_tables.iter().find(|(shown, _)| shown == id))
            .or(self.shown_tables.first())
            .cloned();
        let handled = match (event.keystroke.key.as_str(), table) {
            ("escape", _) => {
                // The topmost thing first.
                let closed = self.enlarged.take().is_some()
                    || self.menu.take().is_some()
                    || self.opened.take().is_some();
                closed
                    || self.tables.values_mut().any(|state| {
                        let any = !state.selected.is_empty();
                        state.selected.clear();
                        any
                    })
            }
            (key @ ("down" | "j" | "up" | "k"), Some((id, rows))) => {
                let step = if matches!(key, "down" | "j") { 1 } else { -1 };
                let state = self.tables.entry(id.clone()).or_default();
                let next = neighbour(&rows, state.focused.as_deref(), step).cloned();
                if let Some(row) = next {
                    state.focused = Some(row.clone());
                    self.reveal_cursor = true;
                    if self.opened.is_some() {
                        self.opened = Some(Opened { owner: id, item: row });
                    }
                }
                true
            }
            (key @ ("enter" | "x" | "space"), Some((id, _))) => {
                let state = self.tables.entry(id.clone()).or_default();
                match state.focused.clone() {
                    Some(row) if key == "enter" => {
                        self.toggle_opened(&id, &row, cx);
                        true
                    }
                    Some(row) if self.selectable(&id, cx) => {
                        self.tables.entry(id).or_default().toggle_selected(&row);
                        true
                    }
                    _ => false,
                }
            }
            ("/", Some((id, _))) => match self.filters.get(&id).cloned() {
                Some(input) => {
                    input.update(cx, |input, cx| input.focus(window, cx));
                    true
                }
                None => false,
            },
            _ => false,
        };
        if handled {
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Whether the rows of the table `id` can be picked for bulk actions.
    fn selectable(&self, id: &str, cx: &App) -> bool {
        self.extension(cx).is_some_and(|ext| {
            ext.ext.view.as_ref().is_some_and(|view| {
                view.nodes.iter().any(|node| {
                    matches!(node, ExtNode::Table { table } if table.id == id && !table.bulk_actions.is_empty())
                })
            })
        })
    }

    /// The filter box of the table `id`, made on first use.
    pub(crate) fn filter_input(
        &mut self,
        id: &str,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> Entity<SimpleInputState> {
        if let Some(input) = self.filters.get(id) {
            return input.clone();
        }
        let placeholder = placeholder.to_string();
        let input = cx.new(|cx| SimpleInputState::new(cx).placeholder(placeholder));
        let table_id = id.to_string();
        cx.subscribe(&input, move |this: &mut Self, input, _: &InputChangedEvent, cx| {
            let value = input.read(cx).value().to_string();
            this.tables.entry(table_id.clone()).or_default().filter = value;
            cx.notify();
        })
        .detach();
        self.filters.insert(id.to_string(), input.clone());
        input
    }

    // ─── Commands to the daemon ─────────────────────────────────────────────

    pub(crate) fn post(
        &self,
        action: ActionRequest,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Option<serde_json::Value>, String>, &mut Context<Self>) + 'static,
    ) {
        let client = split_key(&self.key)
            .and_then(|(connection, _)| extensions_entity(cx)?.read(cx).client(connection));
        cx.spawn(async move |this, cx| {
            let result = match client {
                Some(client) => smol::unblock(move || client.post_action(action)).await,
                None => Err("the daemon running this extension is not connected".to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                done(this, result, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(ext) = self.extension(cx) else { return };
        self.post(ActionRequest::ExtensionRefresh { id: ext.ext.id.clone() }, cx, |_, result, cx| {
            if let Err(e) = result {
                ToastManager::error(format!("Refresh failed: {e}"), cx);
            }
        });
    }

    pub(crate) fn recheck(&mut self, cx: &mut Context<Self>) {
        let Some(ext) = self.extension(cx) else { return };
        self.post(ActionRequest::ExtensionRecheck { id: ext.ext.id.clone() }, cx, |_, result, cx| {
            if let Err(e) = result {
                ToastManager::error(format!("Re-check failed: {e}"), cx);
            }
        });
    }

    /// The Extensions page, with this extension's details open.
    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        let key = self.key.clone();
        self.request_broker.update(cx, |broker, cx| {
            broker.push_workbench_request(WorkbenchRequest::OpenExtensionsPage { open: Some(key) }, cx);
        });
    }

    pub(crate) fn open_session(&mut self, project_id: String, cx: &mut Context<Self>) {
        cx.emit(ExtensionPaneEvent::OpenSession { project_id });
    }

    /// The user clicked an action: ask for its inputs and, if it is
    /// destructive, for confirmation, then run it.
    pub(crate) fn start_action(&mut self, action_id: &str, items: Vec<String>, cx: &mut Context<Self>) {
        self.start_action_with(action_id, items, Vec::new(), cx);
    }

    /// [`start_action`](Self::start_action) with some inputs already filled
    /// in; it asks only for the others.
    pub(crate) fn start_action_with(
        &mut self,
        action_id: &str,
        items: Vec<String>,
        given: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        if self.running.is_some() {
            return;
        }
        let Some(ext) = self.extension(cx) else { return };
        let Some(action) = ext.ext.action(action_id).cloned() else {
            ToastManager::error(format!("{} has no action `{action_id}`", ext.ext.name), cx);
            return;
        };
        let fields = action
            .inputs
            .iter()
            .filter(|input| !given.iter().any(|(key, _)| *key == input.key))
            .map(|input| (input.clone(), Self::make_field(input, cx)))
            .collect::<Vec<_>>();
        if fields.is_empty() && !action.destructive {
            self.run(action, items, given, cx);
        } else {
            self.pending = Some(PendingAction {
                confirming: fields.is_empty(),
                action,
                items,
                fields,
                given,
            });
            cx.notify();
        }
    }

    pub(crate) fn clear_file(&mut self, at: &At, cx: &mut Context<Self>) {
        if let Some((_, Field::File(value))) = self.field_mut(at) {
            *value = None;
            cx.notify();
        }
    }

    pub(crate) fn set_file_bytes(
        &mut self,
        at: &At,
        filename: String,
        mime: String,
        bytes: Vec<u8>,
        format: Option<ImageFormat>,
        cx: &mut Context<Self>,
    ) {
        let Some((input, Field::File(slot))) = self.field_mut(at) else {
            return;
        };
        if input.kind == InputKind::Image && !is_image_filename_or_mime(&filename, &mime) {
            ToastManager::warning(format!("{} expects an image file", input.label), cx);
            return;
        }
        let encoded = match encode_file_input(&mime, &filename, &bytes) {
            Ok(encoded) => encoded,
            Err(e) => {
                ToastManager::warning(format!("{}: {e}", input.label), cx);
                return;
            }
        };
        let resolved_format = format.or_else(|| image_format_from_name(&filename, &mime));
        let size_bytes = bytes.len();
        let preview = resolved_format.map(|fmt| Arc::new(Image::from_bytes(fmt, bytes)));
        *slot = Some(FileSelection {
            filename,
            size_bytes,
            encoded,
            preview,
        });
        cx.notify();
    }

    pub(crate) fn set_file_from_path(
        &mut self,
        at: At,
        path: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        let filename = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "upload.bin".to_string());
        let mime = mime_from_path(&path).to_string();
        let format = image_format_from_name(&filename, &mime);
        cx.spawn(async move |this, cx| {
            let loaded = smol::unblock(move || -> Result<Vec<u8>, String> {
                let meta = std::fs::metadata(&path)
                    .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
                if !meta.is_file() {
                    return Err(format!("{} is not a file", path.display()));
                }
                if meta.len() > MAX_FILE_INPUT_BYTES as u64 {
                    return Err(format!(
                        "file is larger than {} MB",
                        MAX_FILE_INPUT_BYTES / (1024 * 1024)
                    ));
                }
                std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))
            })
            .await;
            let _ = this.update(cx, |this, cx| match loaded {
                Ok(bytes) => this.set_file_bytes(&at, filename, mime, bytes, format, cx),
                Err(e) => ToastManager::warning(e, cx),
            });
        })
        .detach();
    }

    pub(crate) fn paste_file_from_clipboard(&mut self, at: &At, cx: &mut Context<Self>) {
        let Some(clipboard) = cx.read_from_clipboard() else {
            ToastManager::warning("Clipboard is empty", cx);
            return;
        };
        if let Some(image) = clipboard.entries().iter().find_map(|entry| match entry {
            ClipboardEntry::Image(img) => Some(img.clone()),
            _ => None,
        }) {
            let ext = ext_for_image_format(image.format);
            let filename = format!("clipboard.{ext}");
            let mime = image.format.mime_type().to_string();
            self.set_file_bytes(
                at,
                filename,
                mime,
                image.bytes,
                Some(image.format),
                cx,
            );
            return;
        }
        if let Some(text) = clipboard.text() {
            let trimmed = text.trim().trim_matches(|c| c == '"' || c == '\'');
            let candidate = trimmed.strip_prefix("file://").unwrap_or(trimmed);
            let path = std::path::PathBuf::from(candidate);
            if path.is_absolute() && path.is_file() {
                self.set_file_from_path(at.clone(), path, cx);
                return;
            }
        }
        ToastManager::warning("Clipboard has no image or file path", cx);
    }

    pub(crate) fn pick_file(&mut self, at: &At, window: &mut Window, cx: &mut Context<Self>) {
        let at = at.clone();
        let prompt = self.field_mut(&at).map(|(input, _)| format!("Choose {}", input.label));
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: prompt.map(Into::into),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(first) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    this.set_file_from_path(at, first, cx);
                });
            }
        })
        .detach();
    }

    pub(crate) fn cancel_pending(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        // A card waiting on the answer goes back to its column.
        self.moved.clear();
        cx.notify();
    }

    /// The form's Run (or the confirmation's): check required fields, then
    /// confirm a destructive action, then run.
    pub(crate) fn submit_pending(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.as_mut() else { return };
        let inputs = match collect(&pending.fields, cx) {
            Ok(inputs) => inputs,
            Err(problem) => {
                ToastManager::warning(problem, cx);
                return;
            }
        };
        if pending.action.destructive && !pending.confirming {
            pending.confirming = true;
            cx.notify();
            return;
        }
        let Some(pending) = self.pending.take() else { return };
        let inputs = pending.given.into_iter().chain(inputs).collect();
        self.run(pending.action, pending.items, inputs, cx);
    }

    fn run(
        &mut self,
        action: ExtActionDef,
        items: Vec<String>,
        inputs: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let Some(ext) = self.extension(cx) else { return };
        self.running = Some(Running {
            label: action.label.clone(),
            items: items.len(),
        });
        self.last_result = None;
        cx.notify();
        let request = ActionRequest::ExtensionRunAction {
            id: ext.ext.id.clone(),
            action_id: action.id.clone(),
            items,
            inputs,
        };
        self.post(request, cx, move |this, result, cx| {
            this.running = None;
            let outcome = result.and_then(|value| {
                serde_json::from_value::<ExtActionOutcome>(value.unwrap_or_default())
                    .map_err(|e| format!("unexpected reply: {e}"))
            });
            match outcome {
                Ok(outcome) => {
                    let message = outcome
                        .message
                        .clone()
                        .unwrap_or_else(|| format!("{} finished", action.label));
                    if let Some(url) = outcome
                        .open_url
                        .as_deref()
                        .and_then(sanitize_open_url)
                    {
                        okena_core::process::open_url(&url);
                    }
                    if outcome.agent.is_some() {
                        cx.emit(ExtensionPaneEvent::AgentLaunch {
                            extension: ext.clone(),
                            outcome: Box::new(outcome.clone()),
                        });
                    }
                    if outcome.message.is_some() || outcome.agent.is_none() {
                        ToastManager::success(message.clone(), cx);
                        this.last_result = Some((true, message));
                    }
                }
                Err(e) => {
                    this.moved.clear();
                    let message = format!("{} failed: {e}", action.label);
                    ToastManager::error(message.clone(), cx);
                    this.last_result = Some((false, message));
                }
            }
        });
    }

    /// The user's answer to an agent's destructive call.
    pub(crate) fn answer(&mut self, confirmation: &str, approve: bool, cx: &mut Context<Self>) {
        let Some(ext) = self.extension(cx) else { return };
        let request = ActionRequest::ExtensionConfirm {
            id: ext.ext.id.clone(),
            confirmation: confirmation.to_string(),
            approve,
        };
        self.post(request, cx, |_, result, cx| {
            if let Err(e) = result {
                ToastManager::error(e, cx);
            }
        });
    }

    pub(crate) fn dismiss_refusals(&mut self, ext: &ApiExtension, cx: &mut Context<Self>) {
        self.dismissed_refusals.extend(ext.refusals.iter().map(|r| r.at_ms));
        cx.notify();
    }

    // ─── Rendering ──────────────────────────────────────────────────────────

    fn render_header(&self, ext: &ClientExtension, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let e = &ext.ext;
        let title = e.view_title.clone().unwrap_or_else(|| e.name.clone());
        let subtitle = if ext.local {
            format!("{} {}", e.name, e.version)
        } else {
            format!("{} {} · on {}", e.name, e.version, ext.connection_name)
        };
        let refreshed = match (e.refreshing, e.refreshed_at_ms) {
            (true, _) => "Refreshing…".to_string(),
            (false, Some(at)) => format!("Updated {}", okena_ui::ago::format_ago(at, okena_ui::ago::now_millis())),
            (false, None) => String::new(),
        };
        h_flex()
            .px(px(16.0))
            .py(px(10.0))
            .gap(px(12.0))
            .border_b_1()
            .border_color(rgb(t.border))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(ui_text(15.0, cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_primary))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(ui_text_sm(cx))
                            .text_color(rgb(t.text_muted))
                            .child(subtitle),
                    ),
            )
            .when_some(self.running.as_ref(), |row, running| {
                row.child(
                    div()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_secondary))
                        .child(if running.items > 1 {
                            format!("Running {} on {} rows…", running.label, running.items)
                        } else {
                            format!("Running {}…", running.label)
                        }),
                )
            })
            .child(
                div()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child(refreshed),
            )
            .child(
                button("ext-refresh", "Refresh", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(
                button("ext-settings", "Settings", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
            )
            .into_any_element()
    }

    /// Why nothing (or not everything) is showing: missing tools, missing
    /// configuration, a failure, refusals, the last refresh's error.
    fn render_banners(&self, ext: &ApiExtension, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = theme(cx);
        let mut out = Vec::new();
        match &ext.state {
            ExtRunState::MissingTools => {
                let mut panel = banner("ext-missing-tools", t.warning, &t)
                    .child(banner_title(
                        format!("{} needs tools that are missing", ext.name),
                        &t,
                        cx,
                    ))
                    .child(banner_text(
                        "Nothing runs until they are installed. Install them, then re-check.",
                        &t,
                        cx,
                    ));
                for tool in ext.tools.iter().filter(|tool| !tool.ok) {
                    panel = panel.child(
                        v_flex()
                            .gap(px(2.0))
                            .pt(px(6.0))
                            .child(
                                div()
                                    .text_size(ui_text_md(cx))
                                    .text_color(rgb(t.text_primary))
                                    .child(format!(
                                        "{} — {}",
                                        tool.name,
                                        tool.problem.clone().unwrap_or_default()
                                    )),
                            )
                            .when(!tool.install_hint.is_empty(), |d| {
                                d.child(render::code_line(format!("Install: {}", tool.install_hint), &t, cx))
                            }),
                    );
                }
                out.push(
                    panel
                        .child(
                            h_flex().pt(px(8.0)).child(
                                button_primary("ext-recheck", "Re-check", &t)
                                    .on_click(cx.listener(|this, _, _, cx| this.recheck(cx))),
                            ),
                        )
                        .into_any_element(),
                );
            }
            ExtRunState::NeedsConfig { missing } => {
                let labels: Vec<String> = missing
                    .iter()
                    .map(|key| {
                        ext.config_schema
                            .iter()
                            .find(|f| &f.key == key)
                            .map_or(key.clone(), |f| f.label.clone())
                    })
                    .collect();
                out.push(
                    banner("ext-needs-config", t.warning, &t)
                        .child(banner_title(format!("{} needs configuring", ext.name), &t, cx))
                        .child(banner_text(format!("Set: {}", labels.join(", ")), &t, cx))
                        .child(
                            h_flex().pt(px(8.0)).child(
                                button_primary("ext-configure", "Configure", &t)
                                    .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
                            ),
                        )
                        .into_any_element(),
                );
            }
            ExtRunState::Failed { message } => out.push(
                banner("ext-failed", t.error, &t)
                    .child(banner_title(format!("{} failed to start", ext.name), &t, cx))
                    .child(banner_text(message.clone(), &t, cx))
                    .child(
                        h_flex().pt(px(8.0)).child(
                            button("ext-retry", "Try again", &t)
                                .on_click(cx.listener(|this, _, _, cx| this.recheck(cx))),
                        ),
                    )
                    .into_any_element(),
            ),
            ExtRunState::Disabled => out.push(
                banner("ext-disabled", t.text_muted, &t)
                    .child(banner_title(format!("{} is turned off", ext.name), &t, cx))
                    .child(banner_text("Turn it on from the Extensions page.", &t, cx))
                    .into_any_element(),
            ),
            _ => {}
        }

        for request in &ext.pending_confirmations {
            let target = match request.items.len() {
                0 => String::new(),
                1 => format!(" on {}", request.items[0]),
                n => format!(" on {n} items"),
            };
            let (yes, no) = (request.id.clone(), request.id.clone());
            out.push(
                banner("ext-pending-confirm", t.warning, &t)
                    .child(banner_title(
                        format!("An agent asks to run {}{target}", request.action_label),
                        &t,
                        cx,
                    ))
                    .child(banner_text(
                        "It is marked destructive, so it waits for you. Declining tells the agent no.",
                        &t,
                        cx,
                    ))
                    .child(
                        h_flex()
                            .pt(px(8.0))
                            .gap(px(8.0))
                            .child(
                                render::danger_button("ext-confirm-yes", format!("Run {}", request.action_label), &t)
                                    .on_click(cx.listener(move |this, _, _, cx| this.answer(&yes, true, cx))),
                            )
                            .child(
                                button("ext-confirm-no", "Decline", &t)
                                    .on_click(cx.listener(move |this, _, _, cx| this.answer(&no, false, cx))),
                            ),
                    )
                    .into_any_element(),
            );
        }

        let refusals: Vec<_> = ext
            .refusals
            .iter()
            .filter(|r| !self.dismissed_refusals.contains(&r.at_ms))
            .collect();
        if !refusals.is_empty() {
            let mut panel = banner("ext-refusals", t.error, &t).child(banner_title(
                "okena refused what this extension asked for",
                &t,
                cx,
            ));
            for refusal in refusals.iter().rev().take(3) {
                panel = panel.child(banner_text(refusal.message.clone(), &t, cx));
            }
            let ext_for_dismiss = ext.clone();
            out.push(
                panel
                    .child(
                        h_flex().pt(px(8.0)).child(
                            button("ext-refusals-dismiss", "Dismiss", &t).on_click(cx.listener(
                                move |this, _, _, cx| this.dismiss_refusals(&ext_for_dismiss, cx),
                            )),
                        ),
                    )
                    .into_any_element(),
            );
        }
        if let Some(error) = &ext.refresh_error {
            out.push(
                banner("ext-refresh-error", t.error, &t)
                    .child(banner_title("The last refresh failed", &t, cx))
                    .child(banner_text(error.clone(), &t, cx))
                    .into_any_element(),
            );
        }
        if let Some((ok, message)) = &self.last_result {
            out.push(
                banner("ext-last-result", if *ok { t.success } else { t.error }, &t)
                    .child(banner_text(message.clone(), &t, cx))
                    .into_any_element(),
            );
        }
        out
    }

    /// What an action is about to run on, by title: ids mean nothing to people.
    pub(crate) fn target_of(&self, ext: &ApiExtension, items: &[String]) -> String {
        match items {
            [] => String::new(),
            [id] => {
                let title = ext.view.as_ref().and_then(|view| title_of(view, id));
                format!(": {}", title.unwrap_or_else(|| id.clone()))
            }
            _ => format!(" on {} rows", items.len()),
        }
    }

    fn render_pending(&self, ext: &ApiExtension, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.pending.as_ref()?;
        let t = theme(cx);
        let action = &pending.action;
        let target = self.target_of(ext, &pending.items);
        let mut body = v_flex().gap(px(10.0)).p(px(16.0)).w(px(460.0)).child(
            div()
                .text_size(ui_text(15.0, cx))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(t.text_primary))
                .child(format!("{}{target}", action.label)),
        );
        if !action.description.is_empty() {
            body = body.child(banner_text(action.description.clone(), &t, cx));
        }
        if pending.confirming {
            body = body.child(
                div()
                    .text_size(ui_text_md(cx))
                    .text_color(rgb(if action.destructive { t.error } else { t.text_secondary }))
                    .child(if action.destructive {
                        format!(
                            "{} marks this as something that cannot be undone. Go ahead?",
                            ext.name
                        )
                    } else {
                        "Go ahead?".to_string()
                    }),
            );
            if pending.items.len() > 1 {
                body = body.child(banner_text({
                    let view = ext.view.as_ref();
                    let titles = pending.items.iter().map(|id| {
                        view.and_then(|view| title_of(view, id)).unwrap_or_else(|| id.clone())
                    });
                    titles.collect::<Vec<_>>().join(", ")
                }, &t, cx));
            }
        } else {
            for (index, (input, field)) in pending.fields.iter().enumerate() {
                body = body.child(render::form_field(&At::Pending(index), input, field, &t, cx));
            }
        }
        let confirm_label = if pending.confirming && action.destructive {
            format!("Yes, {}", action.label)
        } else {
            action.label.clone()
        };
        let confirm = if pending.confirming && action.destructive {
            render::danger_button("ext-pending-run", confirm_label, &t)
        } else {
            button_primary("ext-pending-run", confirm_label, &t)
        };
        body = body.child(
            h_flex()
                .justify_end()
                .gap(px(8.0))
                .pt(px(4.0))
                .child(
                    button("ext-pending-cancel", "Cancel", &t)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_pending(cx))),
                )
                .child(confirm.on_click(cx.listener(|this, _, _, cx| this.submit_pending(cx)))),
        );
        // Over the view and its panel, whichever was drawn last.
        Some(
            modal_backdrop("ext-pending-backdrop", &t)
                .items_start()
                .pt(px(80.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.cancel_pending(cx)),
                )
                .child(modal_content("ext-pending", &t).child(body))
                .into_any_element(),
        )
    }

    fn render_menu(&self, ext: &ClientExtension, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let item = find_item(ext.ext.view.as_ref()?, &menu.target)?;
        let t = theme(cx);
        let actions = offered(item.all_actions, item.own_actions, |id| ext.ext.action(id));
        if actions.is_empty() {
            return None;
        }
        let entries: Vec<_> = actions
            .into_iter()
            .map(|action| {
                let (id, row) = (action.id.clone(), menu.target.item.clone());
                let (text, icon) = if action.destructive {
                    (t.error, t.error)
                } else {
                    (t.text_primary, t.text_muted)
                };
                menu_item_with_color(
                    SharedString::from(format!("ext-menu-{id}")),
                    render::action_icon(action).unwrap_or("icons/chevron-right.svg"),
                    action.label.clone(),
                    text,
                    icon,
                    &t,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.start_action(&id, vec![row.clone()], cx)
                }))
            })
            .collect();
        let close = |this: &mut Self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>| {
            this.menu = None;
            cx.notify();
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(close))
                .on_mouse_down(MouseButton::Right, cx.listener(close))
                .child(
                    deferred(
                        anchored()
                            .position(menu.position)
                            .snap_to_window()
                            .child(context_menu_panel("ext-menu", &t).min_w(px(190.0)).children(entries)),
                    )
                    .with_priority(1),
                )
                .into_any_element(),
        )
    }

    fn render_enlarged(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let image = self.enlarged.clone()?;
        let t = theme(cx);
        Some(
            modal_backdrop("ext-enlarged-backdrop", &t)
                .p(px(24.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.enlarged = None;
                        cx.notify();
                    }),
                )
                .child(img(image).size_full().object_fit(ObjectFit::Contain))
                .into_any_element(),
        )
    }

    /// Notes whether the pane has room for the side panel beside the view.
    fn measure(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (entity, was) = (cx.entity().downgrade(), self.narrow);
        canvas(
            move |bounds, window, _| {
                let narrow = bounds.size.width < px(PANEL_BESIDE);
                if narrow != was {
                    window.on_next_frame(move |_, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            this.narrow = narrow;
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

/// The side panel's width, and the least the pane needs to show it beside
/// the view instead of over it.
const PANEL_WIDTH: f32 = 420.0;
const PANEL_BESIDE: f32 = 820.0;

fn banner(id: &'static str, accent: u32, t: &ThemeColors) -> Div {
    let _ = id;
    v_flex()
        .mx(px(16.0))
        .mt(px(12.0))
        .p(px(12.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(rgb(accent))
        .bg(rgb(t.bg_secondary))
}

fn banner_title(text: impl Into<SharedString>, t: &ThemeColors, cx: &App) -> Div {
    div()
        .text_size(ui_text_md(cx))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(t.text_primary))
        .child(text.into())
}

fn banner_text(text: impl Into<SharedString>, t: &ThemeColors, cx: &App) -> Div {
    div()
        .text_size(ui_text_ms(cx))
        .text_color(rgb(t.text_secondary))
        .child(text.into())
}

impl Render for ExtensionPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let Some(ext) = self.extension(cx) else {
            return v_flex()
                .size_full()
                .bg(rgb(t.bg_primary))
                .items_center()
                .justify_center()
                .child(okena_ui::empty_state::empty_state(
                    "This extension is no longer installed.",
                    &t,
                    cx,
                ))
                .into_any_element();
        };
        let header = self.render_header(&ext, cx);
        let banners = self.render_banners(&ext.ext, cx);
        let pending = self.render_pending(&ext.ext, cx);
        let menu = self.render_menu(&ext, cx);
        let enlarged = self.render_enlarged(cx);
        self.shown_tables.clear();
        let mut panel = None;
        let body = match &ext.ext.view {
            Some(view) if !matches!(ext.ext.state, ExtRunState::Disabled) => {
                let view = view.clone();
                let badges = (self.agent_badges)(&ext, cx);
                panel = render_panel(self, &ext, &view, cx);
                render::node(self, &ext, &view, view.root, &badges, &mut HashSet::new(), cx)
            }
            _ if matches!(ext.ext.state, ExtRunState::Starting) => {
                render::loading("Starting…", &t, cx)
            }
            _ => div().into_any_element(),
        };
        v_flex()
            .relative()
            .size_full()
            .bg(rgb(t.bg_primary))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(header)
            .child(
                h_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(self.measure(cx))
                    .child(
                        div()
                            .id("ext-body")
                            .track_scroll(&self.scroll)
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .child(v_flex().children(banners).child(div().p(px(16.0)).child(body))),
                    )
                    .children(panel.map(|panel| {
                        let frame = div().h_full().occlude().border_color(rgb(t.border));
                        if self.narrow {
                            frame.absolute().inset_0().child(panel)
                        } else {
                            frame.w(px(PANEL_WIDTH)).flex_shrink_0().border_l_1().child(panel)
                        }
                    })),
            )
            .children(menu)
            .children(enlarged)
            .children(pending)
            .into_any_element()
    }
}

/// Reads the list outside a render, for callers without a pane.
pub fn extension_by_key(key: &str, cx: &App) -> Option<Arc<ClientExtension>> {
    extensions_entity(cx).and_then(|e: Entity<ExtensionsState>| e.read(cx).get(key))
}

fn ext_for_image_format(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Webp => "webp",
        ImageFormat::Gif => "gif",
        ImageFormat::Svg => "svg",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Tiff => "tiff",
        ImageFormat::Ico => "ico",
        ImageFormat::Pnm => "pnm",
    }
}

fn mime_from_path(path: &std::path::Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "tiff" | "tif" => "image/tiff",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "txt" | "md" => "text/plain",
        _ => "application/octet-stream",
    }
}

pub(crate) fn image_format_from_name(filename: &str, mime: &str) -> Option<ImageFormat> {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/png" => return Some(ImageFormat::Png),
        "image/jpeg" | "image/jpg" => return Some(ImageFormat::Jpeg),
        "image/webp" => return Some(ImageFormat::Webp),
        "image/gif" => return Some(ImageFormat::Gif),
        "image/svg+xml" => return Some(ImageFormat::Svg),
        "image/bmp" => return Some(ImageFormat::Bmp),
        "image/tiff" => return Some(ImageFormat::Tiff),
        "image/x-icon" | "image/vnd.microsoft.icon" => return Some(ImageFormat::Ico),
        _ => {}
    }
    let ext = filename
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::Webp),
        "gif" => Some(ImageFormat::Gif),
        "svg" => Some(ImageFormat::Svg),
        "bmp" => Some(ImageFormat::Bmp),
        "tiff" | "tif" => Some(ImageFormat::Tiff),
        "ico" => Some(ImageFormat::Ico),
        _ => None,
    }
}
