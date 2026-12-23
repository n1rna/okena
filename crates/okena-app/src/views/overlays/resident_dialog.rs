//! Adding, editing and removing a resident, and making a running agent one or
//! turning it back (`docs/reference/residents.md`).
//!
//! Residents live in their machine's settings (`automations.residents`), which
//! its daemon owns. The dialog reads them, changes the list and writes it
//! back, all when it saves, so what someone else changed while it was open is
//! kept. The sidebar's row follows on the next snapshot.

use crate::keybindings::Cancel;
use crate::theme::{theme, with_alpha};
use crate::ui::tokens::{ui_text, ui_text_md, ui_text_ms};
use crate::views::components::SimpleInput;
use crate::views::components::source_editor::BriefInput;
use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_automations::residents::{ResidentConfig, save_resident};
use okena_core::api::ActionRequest;
use okena_core::residents::{Mood, ORCHESTRATOR_COLOR, ORCHESTRATOR_ID, PALETTE, resident_color};
use okena_transport::remote_action::RemoteActionClient;
use okena_ui::modal::{modal_backdrop, modal_content, modal_header};
use okena_ui::simple_input::SimpleInputState;

/// How many projects are offered under the project field.
const SUGGESTIONS: usize = 5;

/// Which job the dialog is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResidentDialogMode {
    Add,
    Edit {
        id: String,
    },
    Remove {
        id: String,
        name: String,
        /// Its open sessions' ids on its machine, closed with it.
        sessions: Vec<String>,
    },
    /// Make a running session a resident's.
    Adopt {
        /// The session's id on its machine.
        project_id: String,
        name: String,
    },
    /// Turn a resident's session back into an ordinary agent.
    Release {
        id: String,
        name: String,
        sessions: Vec<String>,
    },
}

/// A project of the machine, offered as where a resident runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectChoice {
    pub name: String,
    pub path: String,
}

pub enum ResidentDialogEvent {
    Close,
}

/// The residents in a machine's `GetSettings` reply. An error rather than an
/// empty list when they cannot be read: the list is written back whole.
fn residents_in(settings: &serde_json::Value) -> Result<Vec<ResidentConfig>, String> {
    match &settings["automations"]["residents"] {
        serde_json::Value::Null => Ok(Vec::new()),
        list => serde_json::from_value(list.clone())
            .map_err(|e| format!("Could not read this machine's residents: {e}")),
    }
}

fn read_residents(client: &RemoteActionClient) -> Result<Vec<ResidentConfig>, String> {
    let settings = client
        .post_action(ActionRequest::GetSettings)?
        .ok_or("The machine sent no settings.")?;
    residents_in(&settings)
}

fn write_residents(client: &RemoteActionClient, list: &[ResidentConfig]) -> Result<(), String> {
    client.post_action(ActionRequest::SetSettings {
        patch: serde_json::json!({ "automations": { "residents": list } }),
    })?;
    Ok(())
}

/// The projects whose name or path has `query` in it, nothing once it names
/// one exactly.
fn suggestions<'a>(projects: &'a [ProjectChoice], query: &str) -> Vec<&'a ProjectChoice> {
    let query = query.trim().to_lowercase();
    if query.is_empty() || project_known(projects, &query) {
        return Vec::new();
    }
    let mut found: Vec<_> = projects
        .iter()
        .filter(|p| p.name.to_lowercase().contains(&query) || p.path.to_lowercase().contains(&query))
        .collect();
    found.sort_by_key(|p| !p.name.to_lowercase().starts_with(&query));
    found.truncate(SUGGESTIONS);
    found
}

fn project_known(projects: &[ProjectChoice], value: &str) -> bool {
    projects
        .iter()
        .any(|p| p.name.eq_ignore_ascii_case(value) || p.path.eq_ignore_ascii_case(value))
}

/// What the project field is filled with for `choice`: its name, or its path
/// when another project has the same name.
fn project_value(projects: &[ProjectChoice], choice: &ProjectChoice) -> String {
    let same = projects.iter().filter(|p| p.name == choice.name).count();
    if same > 1 {
        choice.path.clone()
    } else {
        choice.name.clone()
    }
}

fn opt(text: String) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

pub struct ResidentDialog {
    focus_handle: FocusHandle,
    client: RemoteActionClient,
    mode: ResidentDialogMode,
    projects: Vec<ProjectChoice>,
    name: Entity<SimpleInputState>,
    role: Entity<SimpleInputState>,
    prompt: BriefInput,
    project: Entity<SimpleInputState>,
    model: Entity<SimpleInputState>,
    agent_command: Entity<SimpleInputState>,
    /// `None`: one picked by its id.
    color: Option<String>,
    /// The project it was configured with, kept valid while untouched: it may
    /// be an id, which the field does not offer.
    configured_project: String,
    /// The resident being edited is read before its form shows.
    loading: bool,
    focused_once: bool,
    busy: bool,
    error: Option<String>,
}

impl EventEmitter<ResidentDialogEvent> for ResidentDialog {}

impl ResidentDialog {
    pub fn new(
        client: RemoteActionClient,
        mode: ResidentDialogMode,
        projects: Vec<ProjectChoice>,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = |placeholder: &str, cx: &mut Context<Self>| {
            let input = cx.new(|cx| SimpleInputState::new(cx).placeholder(placeholder));
            // The face and the project suggestions follow what is typed.
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            input
        };
        let mut dialog = Self {
            focus_handle: cx.focus_handle(),
            client,
            projects,
            name: input("Jeff", cx),
            role: input("Butler", cx),
            prompt: BriefInput::new(
                "Keep my worktrees tidy, close what is merged, tell me what is stale.",
            ),
            project: input("The first project on this machine", cx),
            model: input("The agent's default", cx),
            agent_command: input("The default agent", cx),
            color: None,
            configured_project: String::new(),
            loading: matches!(mode, ResidentDialogMode::Edit { .. }),
            mode,
            focused_once: false,
            busy: false,
            error: None,
        };
        match dialog.mode.clone() {
            ResidentDialogMode::Edit { id } => dialog.load(id, cx),
            ResidentDialogMode::Adopt { name, .. } => {
                dialog.name.update(cx, |i, cx| i.set_value(name, cx));
            }
            _ => {}
        }
        dialog
    }

    /// Whether this edits the orchestrator, which is only named here.
    fn is_orchestrator(&self) -> bool {
        matches!(&self.mode, ResidentDialogMode::Edit { id } if id == ORCHESTRATOR_ID)
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(ResidentDialogEvent::Close);
    }

    fn load(&mut self, id: String, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || read_residents(&client)).await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    match result {
                        Ok(list) => match list.into_iter().find(|r| r.id == id) {
                            Some(r) => {
                                this.fill(r, cx);
                                this.loading = false;
                            }
                            None if id == ORCHESTRATOR_ID => this.loading = false,
                            None => this.error = Some("This resident was removed.".into()),
                        },
                        Err(e) => this.error = Some(e),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn fill(&mut self, r: ResidentConfig, cx: &mut Context<Self>) {
        for (input, value) in [
            (&self.name, r.name),
            (&self.role, r.role),
            (&self.project, r.project.clone()),
            (&self.model, r.model.unwrap_or_default()),
            (&self.agent_command, r.agent_command.unwrap_or_default()),
        ] {
            input.update(cx, |i, cx| i.set_value(value, cx));
        }
        self.configured_project = r.project;
        self.color = r.color;
        // Not shown while loading, so its editor is not built yet and opens
        // with this.
        self.prompt = BriefInput::new("What it looks after").with_value(r.prompt);
    }

    /// What the form holds. Its id is left for `save_resident`.
    fn resident(&self, cx: &App) -> Result<ResidentConfig, String> {
        let text = |input: &Entity<SimpleInputState>| input.read(cx).value().trim().to_string();
        let project = text(&self.project);
        if !project.is_empty()
            && project != self.configured_project.trim()
            && !project_known(&self.projects, &project)
        {
            return Err(format!("There is no project `{project}` on this machine."));
        }
        let name = text(&self.name);
        if name.is_empty() && !self.is_orchestrator() {
            return Err("A resident needs a name.".into());
        }
        Ok(ResidentConfig {
            id: String::new(),
            name,
            role: text(&self.role),
            color: self.color.clone(),
            prompt: self.prompt.value(cx).trim().to_string(),
            project,
            model: opt(text(&self.model)),
            agent_command: opt(text(&self.agent_command)),
        })
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.loading {
            return;
        }
        type Job = Box<dyn FnOnce(RemoteActionClient) -> Result<(), String> + Send>;
        let job: Job = match self.mode.clone() {
            ResidentDialogMode::Remove { id, sessions, .. } => Box::new(move |client| {
                // Its sessions first: once it is off the list nothing in the
                // sidebar leads to them, and a failure here keeps it.
                for project_id in sessions {
                    client.post_action(ActionRequest::AgentClose { project_id })?;
                }
                let mut list = read_residents(&client)?;
                list.retain(|r| r.id != id);
                write_residents(&client, &list)
            }),
            ResidentDialogMode::Release { id, sessions, .. } => Box::new(move |client| {
                // As above: back in the lists before its face goes.
                for project_id in sessions {
                    client.post_action(ActionRequest::ResidentRelease { project_id })?;
                }
                let mut list = read_residents(&client)?;
                list.retain(|r| r.id != id);
                write_residents(&client, &list)
            }),
            mode => {
                let resident = match self.resident(cx) {
                    Ok(r) => r,
                    Err(e) => {
                        self.error = Some(e);
                        cx.notify();
                        return;
                    }
                };
                let (editing, adopting) = match mode {
                    ResidentDialogMode::Edit { id } => (Some(id), None),
                    ResidentDialogMode::Adopt { project_id, .. } => (None, Some(project_id)),
                    _ => (None, None),
                };
                Box::new(move |client| {
                    let name = resident.name.clone();
                    let mut list = read_residents(&client)?;
                    save_resident(&mut list, resident, editing.as_deref())?;
                    write_residents(&client, &list)?;
                    let (Some(project_id), Some(id)) =
                        (adopting, list.last().map(|r| r.id.clone()))
                    else {
                        return Ok(());
                    };
                    // Its face is there before its card goes. Refused, the
                    // resident just added for it goes again.
                    let adopted = client.post_action(ActionRequest::ResidentAdopt {
                        project_id,
                        resident: id.clone(),
                        name,
                    });
                    if let Err(e) = adopted {
                        let mut list = read_residents(&client)?;
                        list.retain(|r| r.id != id);
                        write_residents(&client, &list)?;
                        return Err(e);
                    }
                    Ok(())
                })
            }
        };
        let client = self.client.clone();
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || job(client)).await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.busy = false;
                    match result {
                        Ok(()) => this.close(cx),
                        Err(e) => this.error = Some(e),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// A labelled text field. Enter saves from any of them.
    fn field(
        &self,
        label: &'static str,
        input: &Entity<SimpleInputState>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = theme(cx);
        v_flex()
            .gap(px(4.0))
            .child(self.label(label, cx))
            .child(
                okena_ui::input::input_container(&t, None)
                    .w_full()
                    .px(px(8.0))
                    .py(px(5.0))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                        if event.keystroke.key == "enter" {
                            cx.stop_propagation();
                            this.submit(cx);
                        }
                    }))
                    .child(SimpleInput::new(input).text_size(ui_text(13.0, cx))),
            )
    }

    fn label(&self, label: &'static str, cx: &App) -> Div {
        div()
            .text_size(ui_text_ms(cx))
            .text_color(rgb(theme(cx).text_secondary))
            .child(label)
    }

    /// The face as it will look, and the colours it can have.
    fn render_colors(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let id = match &self.mode {
            ResidentDialogMode::Edit { id } => id.clone(),
            // The id it would get, so the preview is the colour it would get.
            _ => okena_automations::residents::new_id(self.name.read(cx).value(), &[]),
        };
        let shown = resident_color(&id, self.color.as_deref());
        let swatches = PALETTE
            .into_iter()
            .chain([ORCHESTRATOR_COLOR])
            .map(|color| {
                let selected = shown == color;
                div()
                    .id(SharedString::from(format!("resident-color-{color}")))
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
            .collect::<Vec<_>>();
        h_flex()
            .gap(px(12.0))
            .items_center()
            .child(img(okena_views_sidebar::resident_face(&shown, Mood::Idle)).size(px(44.0)))
            .child(
                v_flex()
                    .gap(px(4.0))
                    .child(self.label("Colour", cx))
                    .child(h_flex().gap(px(4.0)).children(swatches)),
            )
            .into_any_element()
    }

    fn render_project(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let query = self.project.read(cx).value().to_string();
        let found: Vec<AnyElement> = suggestions(&self.projects, &query)
            .into_iter()
            .enumerate()
            .map(|(ix, p)| {
                let value = project_value(&self.projects, p);
                h_flex()
                    .id(("resident-project", ix))
                    .cursor_pointer()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .hover(|s| s.bg(rgb(t.bg_hover)))
                    .text_size(ui_text_ms(cx))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(rgb(t.text_primary))
                            .child(p.name.clone()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(t.text_muted))
                            .child(p.path.clone()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            let value = value.clone();
                            this.project.update(cx, |i, cx| i.set_value(value, cx));
                        }),
                    )
                    .into_any_element()
            })
            .collect();
        self.field("Runs in project (optional)", &self.project, cx)
            .children(found)
            .into_any_element()
    }

    fn render_form(&self, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let hint_size = ui_text_ms(cx);
        let hint = move |text: &'static str| {
            div()
                .text_size(hint_size)
                .text_color(rgb(t.text_muted))
                .child(text)
        };
        let edit_hint = matches!(self.mode, ResidentDialogMode::Edit { .. }).then(|| {
            hint(
                "If it is running, it keeps its conversation. New instructions, project, \
                 model and agent apply once you close its session and open it again.",
            )
        });
        let start_hint = match self.mode {
            ResidentDialogMode::Add => {
                Some(hint("It is added asleep. Click its face to start it."))
            }
            ResidentDialogMode::Adopt { .. } => Some(hint(
                "The agent runs on and keeps its conversation. It is not told: the \
                 instructions, project, model and agent are for its next session, if this \
                 one is closed.",
            )),
            _ => None,
        };
        let form = v_flex()
            .gap(px(14.0))
            .child(
                h_flex()
                    .gap(px(12.0))
                    .items_start()
                    .child(self.field("Name", &self.name, cx).flex_1().min_w_0())
                    .child(
                        self.field("Role (optional)", &self.role, cx)
                            .flex_1()
                            .min_w_0(),
                    ),
            )
            .child(self.render_colors(cx));
        if self.is_orchestrator() {
            return form.child(hint(
                "How the orchestrator runs is set in Settings → Automations.",
            ));
        }
        form.child(
            v_flex()
                .gap(px(4.0))
                .child(self.label("Instructions (optional)", cx))
                .child(self.prompt.render(120.0, cx)),
        )
        .child(self.render_project(cx))
        .child(
            h_flex()
                .gap(px(12.0))
                .items_start()
                .child(
                    self.field("Model (optional)", &self.model, cx)
                        .flex_1()
                        .min_w_0(),
                )
                .child(
                    self.field("Agent command (optional)", &self.agent_command, cx)
                        .flex_1()
                        .min_w_0(),
                ),
        )
        .children(edit_hint)
        .children(start_hint)
    }
}

impl Focusable for ResidentDialog {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ResidentDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let removing = matches!(self.mode, ResidentDialogMode::Remove { .. });
        let confirming = removing || matches!(self.mode, ResidentDialogMode::Release { .. });
        let form = !confirming && !self.loading;
        if form {
            self.prompt.ensure(window, cx);
        }
        if form && !self.focused_once {
            self.focused_once = true;
            self.name.update(cx, |i, cx| i.focus(window, cx));
        } else if !self.focus_handle.contains_focused(window, cx) {
            window.focus(&self.focus_handle, cx);
        }

        let (title, subtitle, confirm) = match &self.mode {
            ResidentDialogMode::Add => (
                "New resident".to_string(),
                "A long-lived agent you know by name, above the sidebar's lists.",
                "Add resident",
            ),
            ResidentDialogMode::Edit { .. } => (
                "Edit resident".to_string(),
                "Its face changes at once.",
                "Save",
            ),
            ResidentDialogMode::Remove { name, .. } => (
                format!("Remove {name}?"),
                "Takes it off the sidebar and out of this machine's settings.",
                "Remove",
            ),
            ResidentDialogMode::Adopt { .. } => (
                "Make this agent a resident".to_string(),
                "It moves from the list to a face above it.",
                "Make resident",
            ),
            ResidentDialogMode::Release { name, .. } => (
                format!("Turn {name} back into a normal agent?"),
                "It moves from its face back to the list.",
                "Turn back",
            ),
        };

        let mut body = v_flex().gap(px(14.0)).p(px(16.0));
        if let ResidentDialogMode::Remove { sessions, .. } = &self.mode {
            body = body.child(
                div()
                    .text_size(ui_text_md(cx))
                    .text_color(rgb(t.text_primary))
                    .child(if sessions.is_empty() {
                        "It has no open session. Files on disk are not touched."
                    } else {
                        "Its session is closed and its agent stops. You can still find the \
                         session in the Agents history. Files on disk are not touched."
                    }),
            );
        } else if confirming {
            body = body.child(
                div()
                    .text_size(ui_text_md(cx))
                    .text_color(rgb(t.text_primary))
                    .child(
                        "Its agent runs on with its conversation, and can be renamed again. \
                         Its role, colour and instructions as a resident are deleted.",
                    ),
            );
        } else if form {
            body = body.child(self.render_form(cx));
        } else if self.error.is_none() {
            body = body.child(
                div()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child("Reading this resident…"),
            );
        }
        if let Some(error) = self.error.clone() {
            body = body.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(4.0))
                    .bg(with_alpha(t.error, 0.1))
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.error))
                    .child(error),
            );
        }

        modal_backdrop("resident-dialog-backdrop", &t)
            .track_focus(&self.focus_handle)
            .key_context("ResidentDialog")
            .on_action(cx.listener(|this, _: &Cancel, _window, cx| this.close(cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _window, cx| this.close(cx)),
            )
            .child(
                modal_content("resident-dialog", &t)
                    .w(px(520.0))
                    .max_h(px(660.0))
                    .child(modal_header(
                        title,
                        Some(subtitle),
                        &t,
                        cx,
                        cx.listener(|this, _, _window, cx| this.close(cx)),
                    ))
                    .child(
                        div()
                            .id("resident-dialog-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(px(8.0))
                            .px(px(16.0))
                            .py(px(12.0))
                            .border_t_1()
                            .border_color(rgb(t.border))
                            .child(
                                div()
                                    .id("resident-dialog-cancel")
                                    .cursor_pointer()
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(rgb(t.border))
                                    .text_size(ui_text_md(cx))
                                    .text_color(rgb(t.text_secondary))
                                    .child("Cancel")
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _window, cx| this.close(cx)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("resident-dialog-confirm")
                                    .cursor_pointer()
                                    .px(px(14.0))
                                    .py(px(6.0))
                                    .rounded(px(4.0))
                                    .bg(rgb(if removing {
                                        t.error
                                    } else {
                                        t.button_primary_bg
                                    }))
                                    .when(self.loading, |d| d.opacity(0.5))
                                    .text_size(ui_text_md(cx))
                                    .text_color(rgb(t.button_primary_fg))
                                    .child(if self.busy { "Working…" } else { confirm })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _window, cx| this.submit(cx)),
                                    ),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    // By name: `super::*` would bring gpui's `test` attribute with it.
    use super::{ProjectChoice, project_value, residents_in, suggestions};
    use serde_json::json;

    fn project(name: &str, path: &str) -> ProjectChoice {
        ProjectChoice {
            name: name.into(),
            path: path.into(),
        }
    }

    #[test]
    fn residents_that_cannot_be_read_are_an_error_not_an_empty_list() {
        assert!(residents_in(&json!({})).unwrap().is_empty());
        let one = json!({ "automations": { "residents": [{ "id": "jeff", "name": "Jeff" }] } });
        assert_eq!(residents_in(&one).unwrap()[0].id, "jeff");
        assert!(residents_in(&json!({ "automations": { "residents": "jeff" } })).is_err());
    }

    #[test]
    fn projects_are_suggested_until_one_is_named() {
        let projects = [
            project("my-api", "/w/my-api"),
            project("api", "/w/api"),
            project("api-docs", "/w/api-docs"),
        ];
        let names = |q: &str| -> Vec<String> {
            suggestions(&projects, q).iter().map(|p| p.name.clone()).collect()
        };
        assert_eq!(names("ap"), ["api", "api-docs", "my-api"]);
        assert!(names("api").is_empty());
        assert!(names("").is_empty());
        assert!(names("nope").is_empty());
    }

    #[test]
    fn a_name_two_projects_share_is_filled_in_as_the_path() {
        let projects = [project("api", "/a/api"), project("api", "/b/api"), project("web", "/web")];
        assert_eq!(project_value(&projects, &projects[1]), "/b/api");
        assert_eq!(project_value(&projects, &projects[2]), "web");
    }
}
