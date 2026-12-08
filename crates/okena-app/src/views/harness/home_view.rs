//! Home: what is going on, across every machine, on one page.
//!
//! Read-only over what okena already knows. The agents come from the
//! workspace mirror, which holds every connected machine's sessions; their
//! state is the daemon's, the same the sidebar shows. Background work,
//! schedules and auto-approve come from each machine's `automations_status`;
//! the pull requests with your name on them from the local daemon's `gh`
//! (`pull_requests_mine`). Refreshed while the page shows: the machines'
//! status every 30 s, the pull requests every two minutes, and both on the
//! Refresh button.

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::agent_activity::AgentActivity;
use okena_core::api::ActionRequest;
use okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
use serde_json::Value;

use crate::theme::{theme, with_alpha};
use crate::ui::tokens::{ui_text, ui_text_md, ui_text_ms};
use crate::views::host_route;

use super::{HarnessPane, HarnessSection};

/// How often the machines' status is read while Home shows.
const POLL: Duration = Duration::from_secs(30);
/// Every how many polls the pull requests are read too: GitHub is slower and
/// rate-limited, and a PR changes less often than an agent.
const PR_EVERY: u32 = 4;

/// The Home page's state.
#[derive(Default)]
pub(crate) struct HomeState {
    /// Each machine's `automations_status`, local first.
    pub(crate) machines: Vec<MachineStatus>,
    /// The local daemon's `pull_requests_mine`, once read.
    pub(crate) prs: Option<Result<Value, String>>,
    pub(crate) loading: bool,
    pub(crate) updated: Option<Instant>,
    /// Whether the poll loop runs, so a second show does not start another.
    pub(crate) polling: bool,
    /// The job whose Run now is in flight, as `machine/job`.
    pub(crate) running_job: Option<String>,
}

pub(crate) struct MachineStatus {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) status: Result<Value, String>,
}

/// One live agent session as Home lists it.
struct AgentLine {
    id: String,
    name: String,
    key: Option<String>,
    machine: String,
    state: AgentActivity,
    status: Option<String>,
}

impl HarnessPane {
    /// Read every machine's status, and the pull requests with `with_prs`.
    pub(super) fn refresh_home(&mut self, with_prs: bool, cx: &mut Context<Self>) {
        if self.home.loading {
            return;
        }
        let local = self.client.clone();
        let mut targets = vec![(
            local.connection_id().to_string(),
            host_route::host_name(local.connection_id(), cx),
            Ok(local.clone()),
        )];
        for (id, name) in host_route::connected_remotes(cx) {
            let client = host_route::client_for_host(&local, &id, cx);
            targets.push((id, name, client));
        }
        self.home.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let machines = crate::blocking::unblock(move || {
                targets
                    .into_iter()
                    .map(|(id, name, client)| MachineStatus {
                        id,
                        name,
                        status: client.and_then(|c| {
                            c.post_action(ActionRequest::AutomationsStatus)
                                .map(|v| v.unwrap_or(Value::Null))
                        }),
                    })
                    .collect::<Vec<_>>()
            })
            .await;
            let prs = if with_prs {
                Some(
                    crate::blocking::unblock(move || {
                        local
                            .post_action(ActionRequest::PullRequestsMine)
                            .map(|v| v.unwrap_or(Value::Null))
                    })
                    .await,
                )
            } else {
                None
            };
            let _ = this.update(cx, |this, cx| {
                this.home.machines = machines;
                if let Some(prs) = prs {
                    this.home.prs = Some(prs);
                }
                this.home.loading = false;
                this.home.updated = Some(Instant::now());
                cx.notify();
            });
        })
        .detach();
    }

    /// Read everything now, then keep it fresh while Home is the view on
    /// screen. One loop per pane, ending with it.
    pub(crate) fn show_home(&mut self, cx: &mut Context<Self>) {
        self.refresh_home(true, cx);
        if self.home.polling {
            return;
        }
        self.home.polling = true;
        cx.spawn(async move |this, cx| {
            let mut tick: u32 = 0;
            loop {
                cx.background_executor().timer(POLL).await;
                tick = tick.wrapping_add(1);
                let alive = this.update(cx, |this, cx| {
                    let showing = okena_workspace::harness_state::active_harness(this.window_id, cx)
                        == Some(HarnessSection::Home);
                    if showing {
                        this.refresh_home(tick.is_multiple_of(PR_EVERY), cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn run_job_now(&mut self, machine: String, job: String, cx: &mut Context<Self>) {
        let client = match host_route::client_for_host(&self.client, &machine, cx) {
            Ok(client) => client,
            Err(e) => {
                crate::views::panels::toast::ToastManager::error(e, cx);
                return;
            }
        };
        self.home.running_job = Some(format!("{machine}/{job}"));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = crate::blocking::unblock(move || {
                client.post_action(ActionRequest::AutomationsRun { job })
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.home.running_job = None;
                if let Err(e) = result {
                    crate::views::panels::toast::ToastManager::error(
                        format!("Could not run the job: {e}"),
                        cx,
                    );
                }
                this.refresh_home(false, cx);
            });
        })
        .detach();
    }

    /// Open a machine's web client in the browser.
    ///
    /// A pairing code is asked for first and put in the link, so the page
    /// signs itself in. A daemon gives one only to a caller on its own
    /// machine, which this is for the local daemon and for a box reached
    /// through an SSH tunnel; any other machine's page opens on its pairing
    /// screen, or straight in if this browser is already paired with it.
    fn open_web_ui(&mut self, machine: String, cx: &mut Context<Self>) {
        let Some((base, endpoint)) = host_route::web_ui_of(&machine, cx) else {
            crate::views::panels::toast::ToastManager::error(
                "This machine is not connected",
                cx,
            );
            return;
        };
        cx.spawn(async move |_this, _cx| {
            let code = crate::blocking::unblock(move || {
                okena_remote_server::local::request_pair_code(&endpoint).ok()
            })
            .await;
            let link = host_route::web_ui_link(&base, code.as_ref().map(|c| c.code.as_str()));
            okena_core::process::open_url(&link);
        })
        .detach();
    }

    /// Every live agent session, on every machine and in every space.
    fn home_agents(&self, cx: &App) -> Vec<AgentLine> {
        let ws = self.workspace.read(cx);
        let registry = self.terminals.lock();
        let mut agents: Vec<AgentLine> = ws
            .data()
            .projects
            .iter()
            .filter(|p| p.agent_role().is_some() && !p.is_closed())
            .map(|p| {
                let terminals = p
                    .layout
                    .as_ref()
                    .map(|l| l.collect_terminal_ids())
                    .unwrap_or_default();
                let live: Vec<&String> =
                    terminals.iter().filter(|t| registry.contains_key(*t)).collect();
                let activity = live.iter().find_map(|t| ws.agent_activity(&p.id, t));
                let state = okena_views_sidebar::agent_card::card_state(!live.is_empty(), activity);
                AgentLine {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    key: p.task_ref.as_ref().map(|t| t.display_key.clone()),
                    machine: p
                        .connection_id
                        .clone()
                        .unwrap_or_else(|| LOCAL_DAEMON_CONNECTION_ID.to_string()),
                    state,
                    status: p
                        .agent
                        .as_ref()
                        .and_then(|a| a.status.clone())
                        .filter(|s| !s.trim().is_empty()),
                }
            })
            .collect();
        agents.sort_by_key(|a| (state_rank(a.state), a.name.to_lowercase()));
        agents
    }

    fn machine_name(&self, id: &str, cx: &App) -> String {
        self.home
            .machines
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.name.clone())
            .unwrap_or_else(|| host_route::host_name(id, cx))
    }

    pub(super) fn render_home_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let agents = self.home_agents(cx);
        let working = agents.iter().filter(|a| a.state == AgentActivity::Working).count();
        let need_you = agents.iter().filter(|a| a.state.wants_attention()).count();
        let idle = agents.len() - working - need_you;
        let background = self.home_background(cx);
        let schedules = self.home_schedules();
        let (review, mine) = self.home_prs();

        let header = h_flex()
            .w_full()
            .items_center()
            .gap(px(12.0))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(ui_text(20.0, cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_primary))
                            .child("Home"),
                    )
                    .child(
                        div()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_muted))
                            .child(match (self.home.loading, self.home.updated) {
                                (true, _) => "Updating…".to_string(),
                                (false, Some(at)) => {
                                    format!("Updated {}", ago(at.elapsed().as_secs() as i64))
                                }
                                (false, None) => "Not read yet".to_string(),
                            }),
                    ),
            )
            .child(
                div()
                    .id("home-refresh")
                    .cursor_pointer()
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(rgb(t.border))
                    .hover(|s| s.bg(rgb(t.bg_hover)))
                    .text_size(ui_text_md(cx))
                    .text_color(rgb(t.text_primary))
                    .child("Refresh")
                    .on_click(cx.listener(|this, _, _window, cx| this.refresh_home(true, cx))),
            );

        let tiles = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(10.0))
            .child(stat_tile("Working", working, t.success, cx))
            .child(stat_tile("Need you", need_you, t.warning, cx))
            .child(stat_tile("Idle or done", idle, t.text_muted, cx))
            .child(stat_tile("In the background", background.len(), t.term_cyan, cx))
            .child(stat_tile("Scheduled", schedules.len(), t.term_magenta, cx))
            .child(stat_tile(
                "PRs to review",
                review.as_ref().map_or(0, |r| r.len()),
                t.warning,
                cx,
            ))
            .child(stat_tile(
                "Your open PRs",
                mine.as_ref().map_or(0, |m| m.len()),
                t.button_primary_bg,
                cx,
            ));

        let left = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(12.0))
            .child(self.render_needs_you(&agents, cx))
            .child(self.render_machines(&agents, cx))
            .child(card(
                "In the background",
                Some(background.len()),
                if background.is_empty() {
                    vec![empty_line("No loops, job sessions or held firings.", cx)]
                } else {
                    background
                },
                cx,
            ));
        let right = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(12.0))
            .child(self.render_prs(review, mine, cx))
            .child(self.render_schedules(schedules, cx));

        v_flex()
            .id("home-view")
            .debug_selector(|| "home-view".to_string())
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(1200.0))
                    .mx_auto()
                    .p(px(24.0))
                    .gap(px(16.0))
                    .child(header)
                    .child(tiles)
                    .child(
                        h_flex()
                            .w_full()
                            .items_start()
                            .gap(px(12.0))
                            .child(left)
                            .child(right),
                    ),
            )
            .into_any_element()
    }

    fn agent_row(&self, agent: &AgentLine, show_machine: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let color = state_color(agent.state, &t);
        let id = agent.id.clone();
        let machine = show_machine.then(|| self.machine_name(&agent.machine, cx));
        v_flex()
            .id(SharedString::from(format!("home-agent-{}", agent.id)))
            .debug_selector(|| format!("home-agent-{}", agent.id))
            .w_full()
            .min_w_0()
            .px(px(8.0))
            .py(px(5.0))
            .gap(px(2.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(t.bg_hover)))
            .on_click(cx.listener(move |this, _, _window, cx| {
                this.open_session(id.clone(), cx);
            }))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(7.0))
                    .child(div().flex_shrink_0().size(px(7.0)).rounded_full().bg(rgb(color)))
                    .children(agent.key.clone().filter(|k| *k != agent.name).map(|key| {
                        div()
                            .flex_shrink_0()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_muted))
                            .child(key)
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(ui_text_md(cx))
                            .text_color(rgb(t.text_primary))
                            .child(agent.name.clone()),
                    )
                    .children(machine.map(|m| chip(m, t.term_cyan, cx)))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(color))
                            .child(agent.state.label()),
                    ),
            )
            .children(agent.status.clone().map(|s| {
                div()
                    .pl(px(14.0))
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_secondary))
                    .child(s)
            }))
            .into_any_element()
    }

    fn render_needs_you(&self, agents: &[AgentLine], cx: &mut Context<Self>) -> AnyElement {
        let waiting: Vec<&AgentLine> = agents.iter().filter(|a| a.state.wants_attention()).collect();
        let several_machines = agents.iter().any(|a| a.machine != LOCAL_DAEMON_CONNECTION_ID);
        let rows: Vec<AnyElement> = if waiting.is_empty() {
            vec![empty_line("Nothing is waiting on you.", cx)]
        } else {
            waiting
                .into_iter()
                .map(|a| self.agent_row(a, several_machines, cx))
                .collect()
        };
        card("Needs you", None, rows, cx)
    }

    /// Per machine: whether it answers, and its agents by state, working
    /// ones listed.
    fn render_machines(&self, agents: &[AgentLine], cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let mut ids: Vec<String> = self.home.machines.iter().map(|m| m.id.clone()).collect();
        for a in agents {
            if !ids.contains(&a.machine) {
                ids.push(a.machine.clone());
            }
        }
        if ids.is_empty() {
            ids.push(LOCAL_DAEMON_CONNECTION_ID.to_string());
        }
        let blocks: Vec<AnyElement> = ids
            .into_iter()
            .map(|id| {
                let mine: Vec<&AgentLine> = agents.iter().filter(|a| a.machine == id).collect();
                let working: Vec<&&AgentLine> =
                    mine.iter().filter(|a| a.state == AgentActivity::Working).collect();
                let need = mine.iter().filter(|a| a.state.wants_attention()).count();
                let status = self.home.machines.iter().find(|m| m.id == id);
                let (dot, note) = match status.map(|m| &m.status) {
                    Some(Ok(_)) => (t.success, None),
                    Some(Err(e)) => (t.error, Some(e.clone())),
                    None => (t.text_muted, Some("not connected".to_string())),
                };
                let orchestrator = status
                    .and_then(|m| m.status.as_ref().ok())
                    .map(|s| &s["orchestrator"]["session"])
                    .filter(|s| s.is_object() && s["closed"].as_bool() != Some(true))
                    .map(|s| s["activity"].as_str().unwrap_or("running").to_string());
                let icon = if id == LOCAL_DAEMON_CONNECTION_ID {
                    "icons/laptop.svg"
                } else {
                    "icons/server.svg"
                };
                // Only a machine with a connection has an address to open.
                let web_ui = host_route::web_ui_of(&id, cx).is_some().then(|| {
                    let machine = id.clone();
                    h_flex()
                        .id(SharedString::from(format!("home-web-ui-{id}")))
                        .debug_selector(|| format!("home-web-ui-{id}"))
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_secondary))
                        .hover(|s| s.bg(rgb(t.bg_hover)).text_color(rgb(t.text_primary)))
                        .child(
                            svg()
                                .path("icons/external-link.svg")
                                .size(px(11.0))
                                .text_color(rgb(t.text_secondary)),
                        )
                        .child("Web UI")
                        .tooltip(|window, cx| {
                            gpui_component::tooltip::Tooltip::new(
                                "Open this machine's web client in the browser",
                            )
                            .build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.open_web_ui(machine.clone(), cx);
                        }))
                });
                v_flex()
                    .w_full()
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(7.0))
                            .child(svg().path(icon).size(px(13.0)).text_color(rgb(t.text_secondary)))
                            .child(
                                div()
                                    .text_size(ui_text_md(cx))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.text_primary))
                                    .child(self.machine_name(&id, cx)),
                            )
                            .child(div().size(px(6.0)).rounded_full().bg(rgb(dot)))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_size(ui_text_ms(cx))
                                    .text_color(rgb(t.text_muted))
                                    .child(format!(
                                        "{} agents · {} working · {} need you",
                                        mine.len(),
                                        working.len(),
                                        need
                                    )),
                            )
                            .children(web_ui),
                    )
                    .children(note.map(|n| {
                        div()
                            .pl(px(20.0))
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.error))
                            .child(n)
                    }))
                    .children(orchestrator.map(|activity| {
                        div()
                            .pl(px(20.0))
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.term_magenta))
                            .child(format!("orchestrator · {activity}"))
                    }))
                    .children(working.into_iter().map(|a| self.agent_row(a, false, cx)))
                    .into_any_element()
            })
            .collect();
        card("Machines", None, blocks, cx)
    }

    /// Loops in flight, sessions jobs started, firings held, intake.
    fn home_background(&self, cx: &App) -> Vec<AnyElement> {
        let t = theme(cx);
        let mut rows = Vec::new();
        for m in &self.home.machines {
            let Ok(status) = &m.status else { continue };
            for l in status["loops"]["loops"].as_array().into_iter().flatten() {
                if !l["finished_at"].is_null() {
                    continue;
                }
                let s = &l["summary"];
                let mut text = format!(
                    "{} · {} · {}",
                    l["name"].as_str().unwrap_or("a session"),
                    s["goal"].as_str().unwrap_or("loop"),
                    s["phase"].as_str().unwrap_or("").replace('_', " "),
                );
                if let Some(w) = s["waiting_on"].as_str().filter(|w| !w.is_empty()) {
                    text.push_str(&format!(" · waiting on {w}"));
                }
                rows.push(line_row("Loop", &text, &m.name, t.term_cyan, cx));
            }
            for job in status["jobs"].as_array().into_iter().flatten() {
                let name = job["name"].as_str().unwrap_or("a job");
                let open = job["open_sessions"].as_array().map_or(0, |s| s.len());
                if open > 0 {
                    let text = format!(
                        "{name} · {open} session{} open",
                        if open == 1 { "" } else { "s" }
                    );
                    rows.push(line_row("Job", &text, &m.name, t.term_magenta, cx));
                }
                if let Some(p) = job["pending"].as_object() {
                    let text = format!(
                        "{name} · held until its session is idle ({})",
                        p.get("trigger").and_then(Value::as_str).unwrap_or("firing")
                    );
                    rows.push(line_row("Held", &text, &m.name, t.warning, cx));
                }
                if let Some(e) = job["last_poll_error"].as_str() {
                    rows.push(line_row("Error", &format!("{name} · {e}"), &m.name, t.error, cx));
                }
            }
            if status["intake"]["enabled"].as_bool() == Some(true) {
                let entries = status["intake"]["entries"]
                    .as_object()
                    .map(|o| o.len())
                    .or_else(|| status["intake"]["entries"].as_array().map(|a| a.len()))
                    .unwrap_or(0);
                rows.push(line_row(
                    "Intake",
                    &format!("Linear label intake on · {entries} ticket(s) seen"),
                    &m.name,
                    t.text_secondary,
                    cx,
                ));
            }
        }
        rows
    }

    /// Every job, scheduled ones first by when they next run.
    fn home_schedules(&self) -> Vec<Schedule> {
        let mut out = Vec::new();
        for m in &self.home.machines {
            let Ok(status) = &m.status else { continue };
            for job in status["jobs"].as_array().into_iter().flatten() {
                let last = job["runs"].as_array().and_then(|r| r.first());
                out.push(Schedule {
                    machine: m.id.clone(),
                    machine_name: m.name.clone(),
                    id: job["id"].as_str().unwrap_or_default().to_string(),
                    name: job["name"].as_str().unwrap_or("job").to_string(),
                    enabled: job["enabled"].as_bool().unwrap_or(true),
                    next_run: job["next_run"].as_str().map(str::to_string),
                    last_run: last.map(|r| {
                        (
                            r["status"].as_str().unwrap_or("").replace('_', " "),
                            r["started_at"].as_str().unwrap_or("").to_string(),
                        )
                    }),
                    problem: job["problem"].as_str().map(str::to_string),
                });
            }
        }
        out.sort_by(|a, b| match (&a.next_run, &b.next_run) {
            (Some(x), Some(y)) => x.cmp(y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.name.cmp(&b.name),
        });
        out
    }

    fn render_schedules(&self, schedules: Vec<Schedule>, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let now = jiff::Timestamp::now();
        let rows: Vec<AnyElement> = if schedules.is_empty() {
            vec![empty_line("No automation jobs on any machine.", cx)]
        } else {
            schedules
                .into_iter()
                .map(|s| {
                    let when = match &s.next_run {
                        Some(at) => relative(at, now).unwrap_or_else(|| at.clone()),
                        None => "on its trigger".to_string(),
                    };
                    let last = s.last_run.as_ref().map(|(status, at)| {
                        format!(
                            "last {status} {}",
                            relative(at, now).unwrap_or_default()
                        )
                    });
                    let key = format!("{}/{}", s.machine, s.id);
                    let running = self.home.running_job.as_deref() == Some(key.as_str());
                    let (machine, job) = (s.machine.clone(), s.id.clone());
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .px(px(8.0))
                        .py(px(5.0))
                        .gap(px(8.0))
                        .items_center()
                        .when(!s.enabled, |d| d.opacity(0.55))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    h_flex()
                                        .gap(px(6.0))
                                        .items_center()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(ui_text_md(cx))
                                                .text_color(rgb(t.text_primary))
                                                .child(s.name.clone()),
                                        )
                                        .child(chip(s.machine_name.clone(), t.term_cyan, cx))
                                        .when(!s.enabled, |d| d.child(chip("off".into(), t.text_muted, cx))),
                                )
                                .child(
                                    div()
                                        .text_size(ui_text_ms(cx))
                                        .text_color(rgb(if s.problem.is_some() {
                                            t.error
                                        } else {
                                            t.text_muted
                                        }))
                                        .child(
                                            s.problem.clone().unwrap_or_else(|| {
                                                [Some(format!("next {when}")), last]
                                                    .into_iter()
                                                    .flatten()
                                                    .collect::<Vec<_>>()
                                                    .join(" · ")
                                            }),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("home-run-{key}")))
                                .flex_shrink_0()
                                .cursor_pointer()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .border_1()
                                .border_color(rgb(t.border))
                                .hover(|d| d.bg(rgb(t.bg_hover)))
                                .text_size(ui_text_ms(cx))
                                .text_color(rgb(t.text_secondary))
                                .child(if running { "Starting…" } else { "Run now" })
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    if this.home.running_job.is_none() {
                                        this.run_job_now(machine.clone(), job.clone(), cx);
                                    }
                                })),
                        )
                        .into_any_element()
                })
                .collect()
        };
        card("Schedules and jobs", None, rows, cx)
    }

    /// Review requests and your own, each `None` until read.
    fn home_prs(&self) -> (Option<Vec<Value>>, Option<Vec<Value>>) {
        match &self.home.prs {
            Some(Ok(v)) => (
                v["review_requested"].as_array().cloned(),
                v["authored"].as_array().cloned(),
            ),
            _ => (None, None),
        }
    }

    /// What auto-approve made of each PR on its last pass, by `repo#number`,
    /// with the machine that ran it.
    fn auto_approve_outcomes(&self) -> std::collections::HashMap<String, (String, String)> {
        let mut out = std::collections::HashMap::new();
        for m in &self.home.machines {
            let Ok(status) = &m.status else { continue };
            for item in status["auto_approve"]["last_pass"]["items"].as_array().into_iter().flatten() {
                if let (Some(pr), Some(outcome)) = (item["pr"].as_str(), item["outcome"].as_str()) {
                    out.insert(pr.to_string(), (outcome.to_string(), m.name.clone()));
                }
            }
        }
        out
    }

    fn auto_approve_line(&self) -> Option<String> {
        let on: Vec<&str> = self
            .home
            .machines
            .iter()
            .filter(|m| {
                m.status
                    .as_ref()
                    .is_ok_and(|s| s["auto_approve"]["enabled"].as_bool() == Some(true))
            })
            .map(|m| m.name.as_str())
            .collect();
        (!on.is_empty()).then(|| format!("Auto-approve runs on {}", on.join(", ")))
    }

    fn render_prs(
        &self,
        review: Option<Vec<Value>>,
        mine: Option<Vec<Value>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let outcomes = self.auto_approve_outcomes();
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(Err(e)) = &self.home.prs {
            rows.push(
                div()
                    .px(px(8.0))
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.error))
                    .child(format!("Could not read GitHub: {e}"))
                    .into_any_element(),
            );
        } else if self.home.prs.is_none() {
            rows.push(empty_line("Reading GitHub…", cx));
        }
        if let Some(review) = review {
            rows.push(subheading("Waiting on your review", review.len(), cx));
            if review.is_empty() {
                rows.push(empty_line("No review requests.", cx));
            }
            for pr in &review {
                let key = format!(
                    "{}#{}",
                    pr["repo"].as_str().unwrap_or_default(),
                    pr["number"].as_u64().unwrap_or_default()
                );
                let auto = outcomes
                    .get(&key)
                    .and_then(|(o, machine)| approve_label(o).map(|l| (l, machine.clone())));
                rows.push(self.pr_row(pr, true, auto, cx));
            }
            if let Some(line) = self.auto_approve_line() {
                rows.push(empty_line(&line, cx));
            }
        }
        if let Some(mine) = mine {
            rows.push(subheading("Yours", mine.len(), cx));
            if mine.is_empty() {
                rows.push(empty_line("No open pull requests.", cx));
            }
            for pr in &mine {
                rows.push(self.pr_row(pr, false, None, cx));
            }
        }
        card("Pull requests", None, rows, cx)
    }

    fn pr_row(
        &self,
        pr: &Value,
        show_author: bool,
        auto: Option<(&'static str, String)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let url = pr["url"].as_str().unwrap_or_default().to_string();
        let repo = pr["repo"].as_str().unwrap_or_default();
        let number = pr["number"].as_u64().unwrap_or_default();
        let (checks_label, checks_color) = match pr["checks"].as_str() {
            Some("SUCCESS") => ("checks pass", t.success),
            Some("FAILURE") | Some("ERROR") => ("checks fail", t.error),
            Some("PENDING") | Some("EXPECTED") => ("checks running", t.warning),
            _ => ("no checks", t.text_muted),
        };
        let review = match pr["review_decision"].as_str() {
            Some("APPROVED") => Some(("approved", t.success)),
            Some("CHANGES_REQUESTED") => Some(("changes requested", t.error)),
            Some("REVIEW_REQUIRED") => Some(("review required", t.text_muted)),
            _ => None,
        };
        let now = jiff::Timestamp::now();
        let updated = pr["updated_at"].as_str().and_then(|at| relative(at, now));
        let mut meta = vec![format!("{repo}#{number}")];
        if show_author && let Some(a) = pr["author"].as_str() {
            meta.push(a.to_string());
        }
        if let Some(u) = updated {
            meta.push(format!("updated {u}"));
        }
        v_flex()
            .id(SharedString::from(format!("home-pr-{repo}-{number}")))
            .w_full()
            .min_w_0()
            .px(px(8.0))
            .py(px(5.0))
            .gap(px(2.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(t.bg_hover)))
            .on_click(move |_, _window, cx| {
                if !url.is_empty() {
                    cx.open_url(&url);
                }
            })
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.0))
                    .when(pr["draft"].as_bool() == Some(true), |d| {
                        d.child(chip("draft".into(), t.text_muted, cx))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(ui_text_md(cx))
                            .text_color(rgb(t.text_primary))
                            .child(pr["title"].as_str().unwrap_or_default().to_string()),
                    )
                    .children(auto.map(|(label, machine)| {
                        chip(format!("auto-approve: {label}"), t.term_magenta, cx).id(
                            SharedString::from(format!("home-pr-auto-{repo}-{number}")),
                        )
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(format!(
                                "What auto-approve on {machine} made of it on its last pass"
                            ))
                            .build(window, cx)
                        })
                        .into_any_element()
                    })),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(8.0))
                    .text_size(ui_text_ms(cx))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(t.text_muted))
                            .child(meta.join(" · ")),
                    )
                    .child(div().flex_shrink_0().text_color(rgb(checks_color)).child(checks_label))
                    .children(review.map(|(label, color)| {
                        div().flex_shrink_0().text_color(rgb(color)).child(label)
                    })),
            )
            .into_any_element()
    }
}

struct Schedule {
    machine: String,
    machine_name: String,
    id: String,
    name: String,
    enabled: bool,
    next_run: Option<String>,
    last_run: Option<(String, String)>,
    problem: Option<String>,
}

/// Wanting you first, then working, then the rest.
fn state_rank(state: AgentActivity) -> u8 {
    if state.wants_attention() {
        0
    } else if state == AgentActivity::Working {
        1
    } else {
        2
    }
}

fn state_color(state: AgentActivity, t: &okena_ui::theme::ThemeColors) -> u32 {
    match state {
        AgentActivity::NeedsInput | AgentActivity::ReadyForReview | AgentActivity::Unknown => {
            t.warning
        }
        AgentActivity::Blocked => t.error,
        AgentActivity::Working => t.success,
        AgentActivity::Waiting | AgentActivity::Done | AgentActivity::Stopped => t.text_muted,
    }
}

/// What an auto-approve outcome says on a PR; `None` for one it was never
/// going to approve (an author not on its list).
fn approve_label(outcome: &str) -> Option<&'static str> {
    Some(match outcome {
        "approved" => "approved",
        "would_approve" => "would approve",
        "already_approved" => "already approved",
        "checks_pending" => "waiting on checks",
        "checks_failing" => "checks failing",
        "no_checks" => "no checks",
        "draft" => "draft",
        "author_not_allowed" => return None,
        o if o.starts_with("error") => "error",
        _ => return None,
    })
}

/// `seconds` ago, short.
fn ago(seconds: i64) -> String {
    match seconds {
        s if s < 10 => "just now".to_string(),
        s if s < 60 => format!("{s}s ago"),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 86_400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

/// An RFC 3339 time relative to `now`: "in 2h", "5m ago". Seconds may be
/// left out, as the schedules' next runs do.
fn relative(at: &str, now: jiff::Timestamp) -> Option<String> {
    let at: jiff::Timestamp = at.parse().ok()?;
    let delta = at.as_second() - now.as_second();
    if delta >= 0 {
        Some(match delta {
            d if d < 60 => "in under a minute".to_string(),
            d if d < 3600 => format!("in {}m", d / 60),
            d if d < 86_400 => format!("in {}h {}m", d / 3600, (d % 3600) / 60),
            d => format!("in {}d", d / 86_400),
        })
    } else {
        Some(ago(-delta))
    }
}

fn card(title: &str, count: Option<usize>, rows: Vec<AnyElement>, cx: &App) -> AnyElement {
    let t = theme(cx);
    v_flex()
        .w_full()
        .min_w_0()
        .p(px(12.0))
        .gap(px(6.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(rgb(t.border))
        .bg(rgb(t.bg_secondary))
        .child(
            h_flex()
                .px(px(4.0))
                .gap(px(6.0))
                .items_center()
                .child(
                    div()
                        .text_size(ui_text_md(cx))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(t.text_primary))
                        .child(title.to_string()),
                )
                .children(count.filter(|c| *c > 0).map(|c| {
                    div()
                        .px(px(6.0))
                        .rounded_full()
                        .bg(with_alpha(t.text_muted, 0.15))
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(t.text_secondary))
                        .child(c.to_string())
                })),
        )
        .children(rows)
        .into_any_element()
}

fn subheading(label: &str, count: usize, cx: &App) -> AnyElement {
    let t = theme(cx);
    div()
        .px(px(8.0))
        .pt(px(4.0))
        .text_size(ui_text_ms(cx))
        .text_color(rgb(t.text_muted))
        .child(format!("{label} · {count}"))
        .into_any_element()
}

fn empty_line(text: &str, cx: &App) -> AnyElement {
    let t = theme(cx);
    div()
        .px(px(8.0))
        .py(px(2.0))
        .text_size(ui_text_ms(cx))
        .text_color(rgb(t.text_muted))
        .child(text.to_string())
        .into_any_element()
}

fn chip(text: String, color: u32, cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .px(px(5.0))
        .rounded(px(3.0))
        .bg(with_alpha(color, 0.15))
        .text_size(ui_text_ms(cx))
        .text_color(rgb(color))
        .child(text)
}

fn line_row(kind: &str, text: &str, machine: &str, color: u32, cx: &App) -> AnyElement {
    let t = theme(cx);
    h_flex()
        .w_full()
        .min_w_0()
        .px(px(8.0))
        .py(px(4.0))
        .gap(px(8.0))
        .items_center()
        .child(chip(kind.to_string(), color, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(ui_text_md(cx))
                .text_color(rgb(t.text_primary))
                .child(text.to_string()),
        )
        .child(chip(machine.to_string(), t.term_cyan, cx))
        .into_any_element()
}

fn stat_tile(label: &str, value: usize, color: u32, cx: &App) -> AnyElement {
    let t = theme(cx);
    v_flex()
        .min_w(px(128.0))
        .flex_1()
        .px(px(14.0))
        .py(px(10.0))
        .gap(px(2.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(rgb(t.border))
        .bg(rgb(t.bg_secondary))
        .child(
            div()
                .text_size(ui_text(22.0, cx))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(if value == 0 { t.text_muted } else { color }))
                .child(value.to_string()),
        )
        .child(
            div()
                .text_size(ui_text_ms(cx))
                .text_color(rgb(t.text_secondary))
                .child(label.to_string()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    // Not `use super::*`: the gpui glob would shadow `#[test]` with
    // `gpui::test`, which expands into itself forever.
    use super::{ago, approve_label, relative};

    #[test]
    fn times_read_relative_to_now_both_ways() {
        let now: jiff::Timestamp = "2026-12-04T12:00:00Z".parse().unwrap();
        assert_eq!(relative("2026-12-04T14:30+01:00", now).as_deref(), Some("in 1h 30m"));
        assert_eq!(relative("2026-12-04T11:55:00Z", now).as_deref(), Some("5m ago"));
        assert_eq!(relative("2026-12-06T12:00:00Z", now).as_deref(), Some("in 2d"));
        assert_eq!(relative("not a time", now), None);
        assert_eq!(ago(3), "just now");
    }

    #[test]
    fn auto_approve_says_nothing_about_authors_it_does_not_approve() {
        assert_eq!(approve_label("checks_pending"), Some("waiting on checks"));
        assert_eq!(approve_label("author_not_allowed"), None);
        assert_eq!(approve_label("error: boom"), Some("error"));
    }
}
