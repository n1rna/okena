//! Forms: the one an action asks for before it runs, and those that stay open
//! in the view, whose values survive the extension's refreshes.

use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::extension::{ExtForm, ExtInput, ExtNode, ExtView, InputKind};
use okena_ui::simple_input::SimpleInputState;
use okena_ui::theme::theme;
use okena_ui::tokens::ui_text_ms;
use okena_workspace::extensions_state::ClientExtension;
use okena_workspace::toast::ToastManager;

use crate::layout::merged;
use crate::pane::{ExtensionPane, Field};
use crate::render;

/// Where a field is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum At {
    /// In the form of the action being asked about.
    Pending(usize),
    /// In the open form with this key.
    Form(String, usize),
}

impl At {
    pub fn id(&self, part: &str) -> SharedString {
        match self {
            At::Pending(i) => format!("ext-form-{part}-{i}"),
            At::Form(key, i) => format!("ext-form-{key}-{part}-{i}"),
        }
        .into()
    }
}

/// The key of a form inside the row or card `item`; one in the view itself
/// goes by its own id.
pub(crate) fn form_key(owner: &str, item: &str, form: &ExtForm) -> String {
    format!("{owner}/{item}/{}", form.id)
}

fn forms(view: &ExtView) -> Vec<(String, &ExtForm)> {
    let mut found = Vec::new();
    for node in &view.nodes {
        match node {
            ExtNode::Form { form } => found.push((form.id.clone(), form)),
            ExtNode::Table { table } => found.extend(table.rows.iter().filter_map(|r| {
                let form = r.form.as_ref()?;
                Some((form_key(&table.id, &r.id, form), form))
            })),
            ExtNode::Board { board } => found.extend(board.cards.iter().filter_map(|c| {
                let form = c.form.as_ref()?;
                Some((form_key(&board.id, &c.id, form), form))
            })),
            _ => {}
        }
    }
    found
}

fn default_of(input: &ExtInput) -> String {
    match input.kind {
        InputKind::Toggle => (input.default.as_deref() == Some("true")).to_string(),
        InputKind::Select => input
            .default
            .clone()
            .filter(|d| input.options.contains(d))
            .or_else(|| input.options.first().cloned())
            .unwrap_or_default(),
        _ => input.default.clone().unwrap_or_default(),
    }
}

fn value_of(input: &ExtInput, field: &Field, cx: &App) -> String {
    match field {
        Field::Text(state) => state.read(cx).value().trim().to_string(),
        Field::Toggle(on) => on.to_string(),
        Field::Select(i) => input.options.get(*i).cloned().unwrap_or_default(),
        Field::File(sel) => sel.as_ref().map(|s| s.encoded.clone()).unwrap_or_default(),
    }
}

/// The values of `fields`, or why they cannot be sent.
pub(crate) fn collect(fields: &[(ExtInput, Field)], cx: &App) -> Result<Vec<(String, String)>, String> {
    let mut inputs = Vec::new();
    for (input, field) in fields {
        let value = value_of(input, field, cx);
        if input.required && value.is_empty() {
            return Err(format!("{} is required", input.label));
        }
        if input.kind == InputKind::Number && !value.is_empty() && value.parse::<f64>().is_err() {
            return Err(format!("{} must be a number", input.label));
        }
        inputs.push((input.key.clone(), value));
    }
    Ok(inputs)
}

impl ExtensionPane {
    pub(crate) fn make_field(input: &ExtInput, cx: &mut Context<Self>) -> Field {
        let default = default_of(input);
        match input.kind {
            InputKind::Toggle => Field::Toggle(default == "true"),
            InputKind::Select => {
                Field::Select(input.options.iter().position(|o| *o == default).unwrap_or(0))
            }
            InputKind::File | InputKind::Image => Field::File(None),
            _ => {
                let placeholder = input.placeholder.clone().unwrap_or_default();
                let multiline = input.kind == InputKind::Multiline;
                Field::Text(cx.new(|cx| {
                    let state = SimpleInputState::new(cx)
                        .placeholder(placeholder)
                        .default_value(default);
                    if multiline { state.multiline() } else { state }
                }))
            }
        }
    }

    pub(crate) fn field_mut(&mut self, at: &At) -> Option<&mut (ExtInput, Field)> {
        match at {
            At::Pending(i) => self.pending.as_mut()?.fields.get_mut(*i),
            At::Form(key, i) => self.forms.get_mut(key)?.get_mut(*i),
        }
    }

    /// Takes a refresh into the open forms: new defaults where the user has
    /// not typed, and forms that went away dropped.
    pub(crate) fn sync_forms(&mut self, view: &ExtView, cx: &mut Context<Self>) {
        let current: std::collections::HashMap<String, &ExtForm> = forms(view).into_iter().collect();
        self.forms.retain(|key, fields| {
            // A form whose fields changed is made again.
            current.get(key).is_some_and(|form| {
                form.inputs.len() == fields.len()
                    && form
                        .inputs
                        .iter()
                        .zip(fields.iter())
                        .all(|(new, (old, _))| new.key == old.key && new.kind == old.kind)
            })
        });
        for (key, fields) in &mut self.forms {
            let Some(form) = current.get(key) else { continue };
            for (new, (input, field)) in form.inputs.iter().zip(fields.iter_mut()) {
                if new == input {
                    continue;
                }
                let held = value_of(input, field, cx);
                let (old_default, new_default) = (default_of(input), default_of(new));
                let value = merged(&held, &old_default, &new_default).to_string();
                match field {
                    Field::Text(state) if value != held => {
                        state.update(cx, |state, cx| state.set_value(value, cx));
                    }
                    Field::Toggle(on) => *on = value == "true",
                    Field::Select(i) => *i = new.options.iter().position(|o| *o == value).unwrap_or(0),
                    _ => {}
                }
                *input = new.clone();
            }
        }
    }

    pub(crate) fn submit_form(&mut self, key: &str, action: &str, items: Vec<String>, cx: &mut Context<Self>) {
        let Some(fields) = self.forms.get(key) else { return };
        match collect(fields, cx) {
            Ok(given) => self.start_action_with(action, items, given, cx),
            Err(problem) => ToastManager::warning(problem, cx),
        }
    }
}

/// A form in the view: its fields, and a button for each action it submits to.
pub(crate) fn render_form(
    pane: &mut ExtensionPane,
    ext: &ClientExtension,
    key: String,
    form: &ExtForm,
    items: Vec<String>,
    cx: &mut Context<ExtensionPane>,
) -> AnyElement {
    let t = theme(cx);
    if !pane.forms.contains_key(&key) {
        let fields = form
            .inputs
            .iter()
            .map(|input| (input.clone(), ExtensionPane::make_field(input, cx)))
            .collect();
        pane.forms.insert(key.clone(), fields);
    }
    // Out of the pane while it is drawn, since the fields' listeners borrow it.
    let fields = pane.forms.remove(&key).unwrap_or_default();
    let edited = fields
        .iter()
        .any(|(input, field)| value_of(input, field, cx) != default_of(input).trim());
    let controls: Vec<AnyElement> = fields
        .iter()
        .enumerate()
        .map(|(i, (input, field))| render::form_field(&At::Form(key.clone(), i), input, field, &t, cx))
        .collect();
    pane.forms.insert(key.clone(), fields);

    let busy = pane.running.is_some();
    let buttons = form.submit.iter().filter_map(|id| ext.ext.action(id)).map(|action| {
        let (id, key, items) = (action.id.clone(), key.clone(), items.clone());
        // The form it would open is this one.
        let mut action = action.clone();
        action.label = action.label.trim_end_matches('…').to_string();
        render::action_button(format!("ext-form-{key}-submit-{id}"), &action, busy, &t, cx).when(!busy, |b| {
            b.on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.submit_form(&key, &id, items.clone(), cx)
            }))
        })
    });
    v_flex()
        .gap(px(10.0))
        .children(controls)
        .child(
            h_flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .children(buttons.collect::<Vec<_>>())
                .when(edited, |row| {
                    row.child(
                        div()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_muted))
                            .child("Edited"),
                    )
                }),
        )
        .into_any_element()
}
