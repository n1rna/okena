//! Starting work on a Linear project from the Tasks view's project pane: its
//! builder, the orchestrator that gets it built (`FactoryCall::BuilderOpen`),
//! and, while it carries no change, an agent that shapes one
//! (`SpecBuildStart`). Each is one click and opens the agent's terminal; what
//! it should do is said there.
//! Without the software factory it is `project_launcher`'s form.
//! See `docs/reference/automations.md#builds`.

use super::HarnessPane;
use super::project_run::current;
use crate::theme::theme;
use crate::ui::tokens::{ui_text_md, ui_text_ms};
use crate::views::host_route;
use crate::views::panels::toast::ToastManager;
use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::api::ActionRequest;
use okena_core::factory::{BuildProject, BuilderAsk, FactoryCall};
use okena_core::harness::{builds_change, builds_project};
use okena_core::library::{LibraryOrigins, OriginType};
use okena_core::spec_work::SpecLink;
use okena_core::tasks::{Task, TaskGroup};
use std::time::Duration;

/// The project as an agent is told it: name, page, write-up, open tickets.
pub(super) fn project_context(group: &TaskGroup, description: Option<&str>, tasks: &[Task]) -> String {
    let mut out = format!("The Linear project \"{}\"", group.name);
    if let Some(url) = &group.url {
        out.push_str(&format!(" ({url})"));
    }
    out.push('.');
    match description.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => out.push_str(&format!("\n\nIts write-up:\n\n{d}")),
        None => out.push_str("\n\nIt has no write-up."),
    }
    let open: Vec<String> = tasks
        .iter()
        .filter(|t| !t.state.is_closed())
        .map(|t| format!("- {} {}", t.display_key, t.title))
        .collect();
    if open.is_empty() {
        out.push_str("\n\nIt has no open tickets.");
    } else {
        out.push_str(&format!("\n\nIts open tickets:\n{}", open.join("\n")));
    }
    out
}

/// What a spec session is told beyond the project's title.
fn spec_description(project: &str, container: &str) -> String {
    format!(
        "{project}\n\nThe project already exists: file the change's tickets in it \
         (`okena_create_task` with `container` set to `{container}`) rather than a new \
         project, and report it as the change's `linear_project`."
    )
}

/// The spec origin to shape a change in: the healthy one at the repository's
/// path. `None` leaves it to the machine's default origin.
pub(super) fn spec_root_for(origins: &LibraryOrigins, repo_path: &str) -> Option<String> {
    let repo_path = repo_path.trim_end_matches('/');
    origins
        .origins
        .iter()
        .find(|o| {
            o.origin_type == OriginType::Spec
                && o.healthy
                && o.path.trim_end_matches('/') == repo_path
        })
        .map(|o| o.key.clone())
}

/// How long a started session is waited for before its terminal is shown.
const SHOW_EVERY: Duration = Duration::from_millis(250);
const SHOW_TRIES: usize = 60;

/// What a click starts.
enum Start {
    Builder(BuilderAsk),
    Spec {
        title: String,
        description: String,
        repo_path: String,
        link: SpecLink,
    },
}

impl HarnessPane {
    /// The project's write-up, when it was read.
    pub(super) fn project_description(&self, group: &TaskGroup) -> Option<String> {
        self.tasks
            .projects
            .detail
            .as_ref()
            .filter(|d| d.group.id == group.id)
            .and_then(|d| d.description.clone())
    }

    /// The project's open builder (client id), on any machine.
    fn project_builder(&self, group: &TaskGroup, change: Option<&str>, cx: &App) -> Option<String> {
        let ws = self.workspace.read(cx);
        let pane = &self.tasks.projects.run;
        let led = (pane.loaded_for.as_deref() == Some(group.id.as_str()))
            .then(|| current(&pane.runs))
            .flatten()
            .filter(|(_, r)| r.status.is_active())
            .and_then(|(machine, r)| {
                let lead = r.lead.as_deref()?;
                let id = okena_transport::client::make_prefixed_id(machine, lead);
                ws.project(&id).or_else(|| ws.project(lead))
            })
            .filter(|p| !p.is_closed());
        let keys = [Some(builds_project(&group.id)), change.map(builds_change)];
        led.or_else(|| {
            ws.projects().iter().filter(|p| !p.is_closed()).find(|p| {
                let builds = p.agent.as_ref().and_then(|a| a.builds());
                builds.is_some() && keys.iter().any(|k| k.as_deref() == builds)
            })
        })
        .map(|p| p.id.clone())
    }

    /// Show the terminal of a session just started, once the mirror has it.
    fn show_agent_when_there(&self, id: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            for _ in 0..SHOW_TRIES {
                let shown = this.update(cx, |this, cx| {
                    let there = this.workspace.read(cx).project(&id).is_some_and(|p| {
                        let layout = p.layout.as_ref();
                        layout.is_some_and(|l| !l.collect_terminal_ids().is_empty())
                    });
                    if there {
                        this.open_session(id.clone(), cx);
                    }
                    there
                });
                if !matches!(shown, Ok(false)) {
                    return;
                }
                smol::Timer::after(SHOW_EVERY).await;
            }
        })
        .detach();
    }

    /// The machine a new builder goes to: the one the build is on already.
    fn build_machine(&self, group: &TaskGroup) -> String {
        let pane = &self.tasks.projects.run;
        (pane.loaded_for.as_deref() == Some(group.id.as_str()))
            .then(|| current(&pane.runs))
            .flatten()
            .filter(|(_, r)| r.status.is_active())
            .map(|(m, _)| m.clone())
            .unwrap_or_else(|| self.client.connection_id().to_string())
    }

    fn start_builder(&mut self, group: &TaskGroup, change: Option<String>, cx: &mut Context<Self>) {
        let machine = self.build_machine(group);
        let repo = self
            .default_run_repo(&machine, cx)
            .map(|id| okena_transport::client::strip_prefix(&id, &machine));
        let ask = BuilderAsk {
            change,
            root: None,
            project: Some(BuildProject {
                provider: self.tasks.provider.clone(),
                id: group.id.clone(),
                name: group.name.clone(),
                url: group.url.clone(),
            }),
            repo,
            session: None,
        };
        self.start_on_project(machine, Start::Builder(ask), cx);
    }

    fn start_project_spec(&mut self, group: &TaskGroup, tasks: &[Task], cx: &mut Context<Self>) {
        let machine = self.client.connection_id().to_string();
        let Some(repo_path) = self
            .default_run_repo(&machine, cx)
            .and_then(|id| self.workspace.read(cx).project(&id).map(|p| p.path.clone()))
        else {
            self.report_error(
                "Add the project's repository to okena first: the agent works in it",
                cx,
            );
            return;
        };
        let description = self.project_description(group);
        let context = project_context(group, description.as_deref(), tasks);
        let start = Start::Spec {
            title: group.name.clone(),
            // Linear's `container` takes the project by name; the link by page.
            description: spec_description(&context, &group.name),
            repo_path,
            link: SpecLink {
                linear_project: Some(group.url.clone().unwrap_or_else(|| group.name.clone())),
                ..Default::default()
            },
        };
        self.start_on_project(machine, start, cx);
    }

    fn start_on_project(&mut self, machine: String, start: Start, cx: &mut Context<Self>) {
        if self.tasks.projects.run.starting {
            return;
        }
        let client = match self.run_client(&machine, cx) {
            Ok(c) => c,
            Err(e) => {
                self.report_error(e, cx);
                return;
            }
        };
        self.tasks.projects.run.starting = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || match start {
                Start::Builder(ask) => client
                    .post_action(ActionRequest::Factory {
                        call: FactoryCall::BuilderOpen { ask },
                    })
                    .map(Option::unwrap_or_default),
                Start::Spec {
                    title,
                    description,
                    repo_path,
                    link,
                } => {
                    // Shape it in the repository's own OpenSpec tree when it
                    // has one, else the machine's default origin.
                    let root = client
                        .post_action(ActionRequest::LibraryOrigins)
                        .ok()
                        .flatten()
                        .and_then(|v| serde_json::from_value::<LibraryOrigins>(v).ok())
                        .and_then(|o| spec_root_for(&o, &repo_path))
                        .unwrap_or_default();
                    let reply = client
                        .post_action(ActionRequest::SpecBuildStart {
                            root,
                            title,
                            description,
                            sources: Vec::new(),
                            kind: None,
                            agent_command: None,
                            model: None,
                            context: Vec::new(),
                        })?
                        .unwrap_or_default();
                    if let Some(id) = reply["project_id"].as_str()
                        && let Err(e) = client.post_action(ActionRequest::AgentReportSpec {
                            project_id: id.to_string(),
                            spec: link,
                        })
                    {
                        // Best effort: the agent is up either way.
                        log::info!("[tasks] linking the session to its project: {e}");
                    }
                    Ok(reply)
                }
            })
            .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.tasks.projects.run.starting = false;
                    match result {
                        Ok(reply) => {
                            if let Some(note) = reply["note"].as_str() {
                                ToastManager::warning(
                                    format!("The orchestrator is open, without tickets: {note}"),
                                    cx,
                                );
                            }
                            if let Some(id) = reply["project_id"].as_str() {
                                let id = okena_transport::client::make_prefixed_id(&machine, id);
                                this.show_agent_when_there(id, cx);
                            }
                            this.load_runs(cx);
                        }
                        Err(e) if crate::views::agent_session::is_older_daemon(&e) => {
                            this.report_error(crate::views::agent_session::OLDER_DAEMON, cx)
                        }
                        Err(e) => this.report_error(format!("Could not start: {e}"), cx),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// The project's build, when there is one, then its orchestrator.
    pub(super) fn render_project_start(
        &self,
        group: &TaskGroup,
        change: Option<String>,
        tasks: &[Task],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let pane = &self.tasks.projects.run;
        let mut body = v_flex().w_full().min_w_0().gap(px(8.0));
        let shown = (pane.loaded_for.as_deref() == Some(group.id.as_str()))
            .then(|| current(&pane.runs))
            .flatten();
        if let Some((machine, run)) = shown {
            body = body.child(self.render_run_card(machine, run, cx));
        }
        let factory = okena_views_sidebar::factory_here(cx);
        if !factory && let Some(l) = &pane.launcher {
            let active = shown.is_some_and(|(_, r)| r.status.is_active());
            body = body.child(self.render_launcher(group, l, change.clone(), tasks, active, cx));
        }

        let button = |id: &'static str, icon: &'static str, label: &'static str, primary: bool| {
            let (bg, over, fg) = if primary {
                (
                    t.button_primary_bg,
                    t.button_primary_hover,
                    t.button_primary_fg,
                )
            } else {
                (t.bg_secondary, t.bg_hover, t.text_primary)
            };
            h_flex()
                .id(id)
                .flex_shrink_0()
                .cursor_pointer()
                .gap(px(6.0))
                .items_center()
                .px(px(12.0))
                .py(px(5.0))
                .rounded(px(5.0))
                .bg(rgb(bg))
                .hover(move |s| s.bg(rgb(over)))
                .text_size(ui_text_md(cx))
                .text_color(rgb(fg))
                .child(svg().path(icon).size(px(13.0)).text_color(rgb(fg)))
                .child(label)
        };
        let builder = self.project_builder(group, change.as_deref(), cx);
        let mut row = h_flex().gap(px(8.0)).flex_wrap().items_center();
        row = row.children(factory.then(|| match builder {
            Some(id) => button(
                "project-open-orchestrator",
                "icons/network.svg",
                "Open the orchestrator",
                true,
            )
            .on_click(cx.listener(move |this, _, _window, cx| this.open_session(id.clone(), cx))),
            None => {
                let (group, change) = (group.clone(), change.clone());
                button(
                    "project-start-orchestrator",
                    "icons/network.svg",
                    if pane.starting {
                        "Starting…"
                    } else {
                        "Start an orchestrator"
                    },
                    true,
                )
                .on_click(cx.listener(move |this, _, _window, cx| {
                    this.start_builder(&group, change.clone(), cx)
                }))
            }
        }));
        if factory && change.is_none() {
            let (group, tasks) = (group.clone(), tasks.to_vec());
            row = row.child(
                button(
                    "project-start-spec",
                    "icons/file-text.svg",
                    "Write a spec",
                    false,
                )
                .on_click(cx.listener(move |this, _, _window, cx| {
                    this.start_project_spec(&group, &tasks, cx)
                })),
            );
        }
        let studio = group.clone();
        row = row.child(
            button("project-run-studio", "icons/map.svg", "Studio", false).on_click(
                cx.listener(move |this, _, _window, cx| this.open_project_studio(&studio, cx)),
            ),
        );
        body = body.child(row);
        if !pane.older.is_empty() {
            let names: Vec<String> = pane
                .older
                .iter()
                .map(|m| host_route::host_name(m, cx))
                .collect();
            body = body.child(
                div()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child(format!("Update okena on {}.", names.join(", "))),
            );
        }
        body.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{LibraryOrigins, TaskGroup, project_context, spec_description, spec_root_for};

    #[test]
    fn the_agent_is_told_the_project_and_where_to_file_tickets() {
        let mut group = TaskGroup::new(
            okena_core::tasks::GroupAxis::Project,
            "p1",
            "GCP CI runners",
        );
        group.url = Some("https://linear.app/x/project/gcp".into());
        let context = project_context(&group, Some("Move CI to GCP."), &[]);
        assert!(context.contains("\"GCP CI runners\" (https://linear.app/x/project/gcp)"));
        assert!(context.contains("Move CI to GCP."));
        assert!(context.contains("no open tickets"));
        let spec = spec_description(&context, "GCP CI runners");
        assert!(spec.contains("rather than a new project"));
        assert!(spec.contains("`container` set to `GCP CI runners`"));
    }

    #[test]
    fn a_spec_is_shaped_in_the_repositorys_own_origin() {
        let origins: LibraryOrigins = serde_json::from_value(serde_json::json!({
            "origins": [
                {"key": "spec:path:/src/acme", "type": "spec", "kind": "project",
                 "name": "acme", "path": "/src/acme", "healthy": true},
                {"key": "spec:store:plans", "type": "spec", "kind": "store",
                 "name": "plans", "path": "/stores/plans", "healthy": true}
            ]
        }))
        .unwrap();
        assert_eq!(
            spec_root_for(&origins, "/src/acme/").as_deref(),
            Some("spec:path:/src/acme")
        );
        assert_eq!(spec_root_for(&origins, "/src/other"), None);
    }
}
