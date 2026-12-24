//! Who a resident is: its face (shape and colour), name, role and
//! instructions. The last step of adding one in the agent launcher, and the
//! top of the form that edits one (`resident_dialog`).

use crate::theme::{theme, with_alpha};
use crate::ui::tokens::{ui_text, ui_text_ms};
use crate::views::components::SimpleInput;
use crate::views::components::source_editor::BriefInput;
use gpui::prelude::*;
use gpui::*;
use gpui_component::tooltip::Tooltip;
use gpui_component::{h_flex, v_flex};
use okena_automations::residents::ResidentConfig;
use okena_core::api::ActionRequest;
use okena_core::residents::{
    Mood, ORCHESTRATOR_COLOR, ORCHESTRATOR_ID, PALETTE, Shape, resident_color,
};
use okena_transport::remote_action::RemoteActionClient;
use okena_ui::simple_input::SimpleInputState;

/// The residents in a machine's `GetSettings` reply. An error rather than an
/// empty list when they cannot be read: the list is written back whole.
fn residents_in(settings: &serde_json::Value) -> Result<Vec<ResidentConfig>, String> {
    match &settings["automations"]["residents"] {
        serde_json::Value::Null => Ok(Vec::new()),
        list => serde_json::from_value(list.clone())
            .map_err(|e| format!("Could not read this machine's residents: {e}")),
    }
}

pub(super) fn read_residents(client: &RemoteActionClient) -> Result<Vec<ResidentConfig>, String> {
    let settings = client
        .post_action(ActionRequest::GetSettings)?
        .ok_or("The machine sent no settings.")?;
    residents_in(&settings)
}

pub(super) fn write_residents(
    client: &RemoteActionClient,
    list: &[ResidentConfig],
) -> Result<(), String> {
    client.post_action(ActionRequest::SetSettings {
        patch: serde_json::json!({ "automations": { "residents": list } }),
    })?;
    Ok(())
}

/// Take the resident `id` off a machine's list.
pub(super) fn forget_resident(client: &RemoteActionClient, id: &str) -> Result<(), String> {
    let mut list = read_residents(client)?;
    list.retain(|r| r.id != id);
    write_residents(client, &list)
}

/// Whether a daemon refused an action because it does not know it: its okena
/// is older than the action.
pub(crate) fn is_unknown_action(error: &str) -> bool {
    error.contains("unknown variant")
}

pub(super) const TOO_OLD: &str =
    "The okena on that machine is too old for residents. Update it to 0.29 or later first.";

/// A labelled text field, the look of every one in these forms.
pub(super) fn labelled_field(
    label: &'static str,
    input: &Entity<SimpleInputState>,
    cx: &App,
) -> Div {
    let t = theme(cx);
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(4.0))
        .child(field_label(label, cx))
        .child(
            okena_ui::input::input_container(&t, None)
                .w_full()
                .px(px(8.0))
                .py(px(5.0))
                .child(SimpleInput::new(input).text_size(ui_text(13.0, cx))),
        )
}

pub(super) fn field_label(label: &'static str, cx: &App) -> Div {
    div()
        .text_size(ui_text_ms(cx))
        .text_color(rgb(theme(cx).text_secondary))
        .child(label)
}

pub enum ResidentIdentityEvent {
    /// Enter in one of its text fields.
    Submit,
}

pub struct ResidentIdentity {
    /// The resident it is about; `None` for one being added, whose id comes
    /// from its name.
    id: Option<String>,
    name: Entity<SimpleInputState>,
    role: Entity<SimpleInputState>,
    prompt: BriefInput,
    /// `None`: one picked by its id.
    color: Option<String>,
    shape: Shape,
    /// Put the cursor in the name on the next frame.
    focus_name: bool,
}

impl EventEmitter<ResidentIdentityEvent> for ResidentIdentity {}

impl ResidentIdentity {
    pub fn new(id: Option<String>, cx: &mut Context<Self>) -> Self {
        let input = |placeholder: &str, cx: &mut Context<Self>| {
            let input = cx.new(|cx| SimpleInputState::new(cx).placeholder(placeholder));
            // The face follows what is typed.
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            input
        };
        Self {
            id,
            name: input("Jeff", cx),
            role: input("Butler", cx),
            prompt: BriefInput::new(
                "Keep my worktrees tidy, close what is merged, tell me what is stale.",
            ),
            color: None,
            shape: Shape::default(),
            focus_name: true,
        }
    }

    /// Whether this is the orchestrator, which is only named here.
    pub fn is_orchestrator(&self) -> bool {
        self.id.as_deref() == Some(ORCHESTRATOR_ID)
    }

    pub fn set_name(&mut self, name: String, cx: &mut Context<Self>) {
        self.name.update(cx, |i, cx| i.set_value(name, cx));
    }

    /// Show what `r` is configured with.
    pub fn fill(&mut self, r: &ResidentConfig, cx: &mut Context<Self>) {
        self.set_name(r.name.clone(), cx);
        self.role.update(cx, |i, cx| i.set_value(r.role.clone(), cx));
        self.prompt = BriefInput::new("What it looks after").with_value(r.prompt.clone());
        self.color = r.color.clone();
        self.shape = r.shape;
        cx.notify();
    }

    /// Put the cursor back in the name.
    pub fn focus_name(&mut self, cx: &mut Context<Self>) {
        self.focus_name = true;
        cx.notify();
    }

    /// What it holds, as a resident with no id, project, model or agent yet.
    pub fn resident(&self, cx: &App) -> Result<ResidentConfig, String> {
        let text = |input: &Entity<SimpleInputState>| input.read(cx).value().trim().to_string();
        let name = text(&self.name);
        if name.is_empty() && !self.is_orchestrator() {
            return Err("A resident needs a name.".into());
        }
        Ok(ResidentConfig {
            name,
            role: text(&self.role),
            color: self.color.clone(),
            shape: self.shape,
            prompt: self.prompt.value(cx).trim().to_string(),
            ..Default::default()
        })
    }

    /// The colour its face has: the one picked, else its id's.
    fn shown_color(&self, cx: &App) -> String {
        let id = self.id.clone().unwrap_or_else(|| {
            okena_automations::residents::new_id(self.name.read(cx).value(), &[])
        });
        resident_color(&id, self.color.as_deref())
    }

    fn render_shapes(&self, color: &str, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        h_flex().gap(px(4.0)).children(Shape::ALL.map(|shape| {
            let selected = shape == self.shape;
            div()
                .id(SharedString::from(format!("resident-shape-{}", shape.id())))
                .debug_selector(move || format!("resident-shape-{}", shape.id()))
                .cursor_pointer()
                .p(px(4.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(if selected {
                    rgb(t.border_active)
                } else {
                    with_alpha(t.border, 0.0).into()
                })
                .when(selected, |d| d.bg(rgb(t.bg_selection)))
                .when(!selected, |d| d.hover(|s| s.bg(rgb(t.bg_hover))))
                .child(
                    img(okena_views_sidebar::resident_face(shape, color, Mood::Idle))
                        .size(px(28.0)),
                )
                .tooltip(move |window, cx| Tooltip::new(shape.label()).build(window, cx))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        this.shape = shape;
                        cx.notify();
                    }),
                )
        }))
    }

    fn render_colors(&self, shown: &str, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        h_flex().gap(px(4.0)).children(
            PALETTE
                .into_iter()
                .chain([ORCHESTRATOR_COLOR])
                .map(|color| {
                    let selected = shown == color;
                    div()
                        .id(SharedString::from(format!("resident-color-{color}")))
                        .debug_selector(move || format!("resident-color-{color}"))
                        .cursor_pointer()
                        .size(px(22.0))
                        .rounded_full()
                        .border_2()
                        .border_color(if selected {
                            rgb(t.text_primary)
                        } else {
                            with_alpha(t.border, 0.0).into()
                        })
                        .p(px(2.0))
                        .child(
                            div()
                                .size_full()
                                .rounded_full()
                                .bg(rgb(u32::from_str_radix(&color[1..], 16).unwrap_or(0))),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _window, cx| {
                                this.color = Some(color.to_string());
                                cx.notify();
                            }),
                        )
                })
                .collect::<Vec<_>>(),
        )
    }
}

impl Render for ResidentIdentity {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prompt.ensure(window, cx);
        if std::mem::take(&mut self.focus_name) {
            self.name.update(cx, |i, cx| i.focus(window, cx));
        }
        let color = self.shown_color(cx);
        let submit = cx.listener(|_, event: &KeyDownEvent, _window, cx| {
            if event.keystroke.key == "enter" {
                cx.stop_propagation();
                cx.emit(ResidentIdentityEvent::Submit);
            }
        });
        v_flex()
            .w_full()
            .gap(px(14.0))
            .child(
                h_flex()
                    .gap(px(16.0))
                    .items_center()
                    .child(
                        img(okena_views_sidebar::resident_face(self.shape, &color, Mood::Idle))
                            .size(px(72.0))
                            .flex_shrink_0(),
                    )
                    .child(
                        v_flex()
                            .gap(px(6.0))
                            .child(self.render_shapes(&color, cx))
                            .child(self.render_colors(&color, cx)),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(12.0))
                    .items_start()
                    .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "tab" {
                            cx.stop_propagation();
                            let in_name =
                                this.name.read(cx).focus_handle(cx).is_focused(window);
                            let next = if in_name { &this.role } else { &this.name };
                            next.update(cx, |i, cx| i.focus(window, cx));
                        }
                    }))
                    .on_key_down(submit)
                    .child(labelled_field("Name", &self.name, cx))
                    .child(labelled_field("Role (optional)", &self.role, cx)),
            )
            .when(!self.is_orchestrator(), |d| {
                d.child(
                    v_flex()
                        .gap(px(4.0))
                        .child(field_label("Instructions (optional)", cx))
                        .child(self.prompt.render(96.0, cx)),
                )
            })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{is_unknown_action, residents_in};
    use serde_json::json;

    #[test]
    fn residents_that_cannot_be_read_are_an_error_not_an_empty_list() {
        assert!(residents_in(&json!({})).unwrap().is_empty());
        let one = json!({ "automations": { "residents": [{ "id": "jeff", "name": "Jeff" }] } });
        assert_eq!(residents_in(&one).unwrap()[0].id, "jeff");
        assert!(residents_in(&json!({ "automations": { "residents": "jeff" } })).is_err());
    }

    #[test]
    fn an_older_daemons_refusal_is_told_from_any_other() {
        // As a 0.26 daemon answered `resident_open`.
        assert!(is_unknown_action(
            "Server returned 422 Unprocessable Entity: Failed to deserialize the JSON body into \
             the target type: action: unknown variant `resident_open`, expected one of …"
        ));
        assert!(!is_unknown_action("no project `api` on this machine"));
    }
}
