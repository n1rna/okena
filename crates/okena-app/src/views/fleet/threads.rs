//! The factory's **Threads**: the open agent sessions that are not part of a
//! spec, as one list to go through, and the ways to start another agent. A
//! row opens its agent's terminal beside the list; nothing is typed here.

use super::factory::{small, tone};
use super::{FleetView, Page, collect};
use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::agent_activity::AgentActivity;
use okena_core::factory_floor::{Floor, FloorLine, Thread, ThreadsOf};
use okena_core::fleet::{Activity, Heat, heat_of};
use okena_core::harness::HarnessSection;
use okena_core::theme::ThemeColors;
use okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
use okena_ui::factory::{Tone, card, inset_bg, tile_bg};
use okena_ui::theme::with_alpha;
use okena_ui::tokens::ui_text;
use okena_workspace::requests::{NewAgentPrefill, OverlayRequest};
use std::time::Duration;

/// How long a new agent's terminal may take to reach this window, and how
/// often it is looked for.
const ARRIVAL_WAIT: Duration = Duration::from_secs(30);
const ARRIVAL_POLL: Duration = Duration::from_millis(200);
/// How long a start that says nothing keeps its button from starting another.
const STARTING: Duration = Duration::from_secs(10);

/// A row's columns are left out where they do not fit, the line first.
const TAG_FROM: f32 = 640.0;
const AGO_FROM: f32 = 480.0;
const WORD_FROM: f32 = 380.0;

/// What a row's element ids start with; also what a test finds it by.
fn id(prefix: &str, session: &str) -> String {
    format!("factory-{prefix}-{session}")
}

/// The state mark of the sidebar, in the factory's colours.
fn mark(thread: &Thread, t: &ThemeColors) -> AnyElement {
    let activity = match (&thread.activity, heat_of(&thread.activity)) {
        (_, Heat::NeedsYou) => AgentActivity::NeedsInput,
        (_, Heat::Working) => AgentActivity::Working,
        (Activity::InReview, _) => AgentActivity::Waiting,
        _ => AgentActivity::Stopped,
    };
    let key = id("mark", &thread.session);
    okena_views_sidebar::look::state_indicator(&key, activity, tone(thread.mood).color(t))
}

/// A thread's one muted line: its ticket, its repository, what it says.
fn about(thread: &Thread) -> String {
    let parts = [&thread.ticket, &thread.repo, &thread.doing];
    let parts = parts.into_iter().flatten().map(|p| p.trim());
    // A status of several lines is still one line here.
    let parts = parts
        .filter(|p| !p.is_empty())
        .map(|p| p.replace('\n', " "));
    parts.collect::<Vec<_>>().join(" · ")
}

/// How many, in amber, wait on the person; nothing when none does.
pub(super) fn waiting(n: usize, t: &ThemeColors) -> Option<Div> {
    (n > 0).then(|| {
        h_flex()
            .flex_none()
            .gap(px(5.0))
            .text_color(rgb(t.warning))
            .child(div().size(px(5.0)).rounded_full().bg(rgb(t.warning)))
            .child(n.to_string())
    })
}

fn title_of(line: &FloorLine) -> String {
    let line = line.line.as_ref();
    line.map_or_else(|| "Unsorted".to_string(), |l| l.title.clone())
}

impl FleetView {
    // ─── The switch ─────────────────────────────────────────────────────────

    /// **Specs** and **Threads**, each with how many and how many wait.
    pub(super) fn render_switch(
        &self,
        floor: &Floor,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let threads = matches!(self.page, Page::Threads(_));
        let pill = |label: &'static str, (waits, all): (usize, usize), on: bool, to: Page| {
            let key = format!("factory-show-{}", label.to_lowercase());
            h_flex()
                .id(SharedString::from(key.clone()))
                .debug_selector(move || key)
                .flex_none()
                .h(px(28.0))
                .px(px(13.0))
                .gap(px(8.0))
                .rounded(px(14.0))
                .cursor_pointer()
                .when(on, |d| d.bg(rgb(tile_bg(t))))
                .when(!on, |d| d.hover(|s| s.opacity(0.8)))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(if on { t.text_primary } else { t.text_muted }))
                        .child(label),
                )
                .child(div().text_color(rgb(t.text_muted)).child(all.to_string()))
                .children(waiting(waits, t))
                .on_click(cx.listener(move |this, _, _, cx| this.show(to.clone(), cx)))
        };
        h_flex()
            .flex_none()
            .p(px(3.0))
            .gap(px(2.0))
            .rounded(px(17.0))
            .bg(rgb(inset_bg(t)))
            .border_1()
            .border_color(with_alpha(t.text_primary, 0.08))
            .text_size(ui_text(12.5, cx))
            .child(pill("Specs", floor.waiting(), !threads, Page::Factory))
            .child(pill(
                "Threads",
                floor.threads_waiting(&ThreadsOf::All),
                threads,
                Page::Threads(ThreadsOf::All),
            ))
            .into_any_element()
    }

    // ─── The list ───────────────────────────────────────────────────────────

    /// The page of threads: those of one line where one is picked.
    pub(super) fn render_threads(
        &self,
        of: &ThreadsOf,
        floor: &Floor,
        width: f32,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let list = card(t).p(px(8.0)).gap(px(0.0));
        let list = if floor.threads_waiting(of).1 == 0 {
            let hint = "No threads open. A thread is an agent that is not part of a spec.";
            list.child(small(hint, t, cx).p(px(12.0)))
        } else {
            list.children(self.render_rows(of, floor, width - 16.0, t, cx))
        };
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(10.0))
            .children(self.render_filter(of, floor, t, cx))
            .child(list)
            .into_any_element()
    }

    /// The lines that have threads, to see one's only. Left out while there is
    /// nothing to choose.
    fn render_filter(
        &self,
        of: &ThreadsOf,
        floor: &Floor,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut choices = vec![("all".to_string(), "All".to_string(), ThreadsOf::All)];
        for line in floor.all() {
            let id = line.line.as_ref().map(|l| l.id.clone());
            let key = id.clone().unwrap_or_else(|| "unsorted".into());
            let to = ThreadsOf::Line(id);
            let (_, all) = floor.threads_waiting(&to);
            if all > 0 || to == *of {
                choices.push((key, format!("{} {all}", title_of(line)), to));
            }
        }
        if choices.len() < 3 && *of == ThreadsOf::All {
            return None;
        }
        let row = h_flex()
            .w_full()
            .flex_wrap()
            .px(px(10.0))
            .gap_x(px(16.0))
            .gap_y(px(4.0))
            .text_size(ui_text(12.0, cx));
        let choices = choices.into_iter().map(|(key, label, to)| {
            let key = id("threads-of", &key);
            div()
                .id(SharedString::from(key.clone()))
                .debug_selector(move || key)
                .cursor_pointer()
                .text_color(rgb(if to == *of {
                    t.text_primary
                } else {
                    t.text_muted
                }))
                .hover(|s| s.text_color(rgb(t.text_primary)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show(Page::Threads(to.clone()), cx);
                }))
        });
        Some(row.children(choices.collect::<Vec<_>>()).into_any_element())
    }

    /// A row per thread of `of`, in the order to go through them.
    pub(super) fn render_rows(
        &self,
        of: &ThreadsOf,
        floor: &Floor,
        width: f32,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let no_lines = floor.lines.is_empty();
        // A sub-agent on the line of who started it says it once.
        let mut said: Option<&str> = None;
        let mut rows = Vec::new();
        for (depth, thread) in floor.threads_of(of) {
            let line = thread.line.as_deref();
            let tag = match line {
                _ if no_lines => None,
                Some(line) if *of == ThreadsOf::All => {
                    let shown = depth == 0 || said != Some(line);
                    shown
                        .then(|| floor.line(Some(line)).map(title_of))
                        .flatten()
                }
                _ => None,
            };
            if depth == 0 || tag.is_some() {
                said = line;
            }
            let with = floor.threads.iter();
            let with = with.filter(|o| o.placed.work == thread.placed.work).count();
            rows.push(self.render_thread(thread, depth, tag, with, of, no_lines, width, t, cx));
        }
        rows
    }

    #[allow(clippy::too_many_arguments)]
    fn render_thread(
        &self,
        thread: &Thread,
        depth: usize,
        tag: Option<String>,
        with: usize,
        of: &ThreadsOf,
        no_lines: bool,
        width: f32,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = thread.session.clone();
        let key = id("thread", &session);
        let group = SharedString::from(key.clone());
        let selected = self.thread.as_ref() == Some(&session);
        let state = tone(thread.mood);
        let about = about(thread);
        let ago = match thread.last_active_ms {
            0 => String::new(),
            at => okena_ui::ago::format_ago(at, okena_ui::ago::now_millis()),
        };
        let reveal = selected.then(|| self.reveal_mark());
        let place = (width >= TAG_FROM && !no_lines)
            .then(|| self.render_tag(thread, tag, of, group.clone(), t, cx));
        let (opened, full) = (session.clone(), session.clone());
        let full_key = id("thread-full", &session);
        let row = h_flex()
            .id(group.clone())
            .debug_selector(move || key)
            .group(group)
            .relative()
            .w_full()
            .min_w_0()
            .h(px(44.0))
            .pl(px(10.0 + 24.0 * depth.min(3) as f32))
            .pr(px(6.0))
            .gap(px(12.0))
            .rounded(px(10.0))
            .cursor_pointer()
            .text_size(ui_text(12.0, cx))
            .text_color(rgb(t.text_muted))
            .map(|d| match selected {
                true => d.bg(rgb(tile_bg(t))),
                false => d.hover(|s| s.bg(with_alpha(t.text_primary, 0.05))),
            })
            .children(reveal)
            .child(mark(thread, t))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(ui_text(13.0, cx))
                            .text_color(rgb(t.text_primary))
                            .child(thread.name.clone()),
                    )
                    .when(!about.is_empty(), |d| {
                        d.child(div().truncate().child(about))
                    }),
            )
            .children(place)
            .when(width >= WORD_FROM, |d| {
                d.child(
                    div()
                        .flex_none()
                        .w(px(64.0))
                        .when(state != Tone::Quiet, |d| d.text_color(rgb(state.color(t))))
                        .child(thread.word.clone()),
                )
            })
            .when(width >= AGO_FROM, |d| {
                d.child(div().flex_none().w(px(72.0)).text_right().child(ago))
            })
            .child(
                div()
                    .id(SharedString::from(full_key.clone()))
                    .debug_selector(move || full_key)
                    .flex_none()
                    .size(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.0))
                    .hover(|s| s.bg(with_alpha(t.text_primary, 0.10)))
                    .child(
                        svg()
                            .path("icons/fullscreen.svg")
                            .size(px(12.0))
                            .text_color(rgb(t.text_muted)),
                    )
                    .tooltip(|window, cx| {
                        gpui_component::tooltip::Tooltip::new("Open in full").build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Not the row's click as well.
                        cx.stop_propagation();
                        this.open_session(&full, cx);
                    })),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_terminal(&opened, window, cx);
            }));
        let note = (with > 1).then(|| {
            let on = thread.ticket.as_deref().or(thread.repo.as_deref());
            format!("All {with} threads on {} go along.", on.unwrap_or("it"))
        });
        v_flex()
            .w_full()
            .min_w_0()
            .child(row)
            .children(
                self.render_places(&thread.session, &thread.placed, note, t, cx)
                    .map(|places| div().w_full().pl(px(36.0)).child(places)),
            )
            .into_any_element()
    }

    /// The line a thread is on, small; pressed, the lines to put it on. Where
    /// the list is one line's the name says nothing, so it shows only that
    /// the thread can be moved, and only under the pointer.
    fn render_tag(
        &self,
        thread: &Thread,
        tag: Option<String>,
        of: &ThreadsOf,
        group: SharedString,
        t: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let quiet = tag.is_none() && *of != ThreadsOf::Line(None);
        let named = tag.is_some();
        let label = tag.unwrap_or_else(|| match thread.line {
            Some(_) => "Move".into(),
            None => "Put on a line".into(),
        });
        let session = thread.session.clone();
        let key = id("place", &session);
        h_flex()
            .flex_none()
            .w(px(140.0))
            .justify_end()
            .child(
                div()
                    .id(SharedString::from(key.clone()))
                    .debug_selector(move || key)
                    .max_w_full()
                    .truncate()
                    .px(px(7.0))
                    .py(px(1.0))
                    .rounded(px(7.0))
                    .text_size(ui_text(11.5, cx))
                    .when(named, |d| d.bg(with_alpha(t.text_primary, 0.07)))
                    .when(quiet, |d| {
                        d.opacity(0.0).group_hover(group, |s| s.opacity(1.0))
                    })
                    .hover(|s| s.text_color(rgb(t.text_primary)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_places(&session, cx);
                    })),
            )
            .into_any_element()
    }

    /// Open or shut the choice of lines under `key`: a spec by its work, a
    /// thread by its session.
    pub(super) fn toggle_places(&mut self, key: &str, cx: &mut Context<Self>) {
        self.placing = (self.placing.as_deref() != Some(key)).then(|| key.to_string());
        cx.notify();
    }

    // ─── Keyboard ───────────────────────────────────────────────────────────

    /// The threads the page lists, by session, in order.
    fn listed(&self, cx: &App) -> Vec<String> {
        let of = match &self.page {
            Page::Threads(of) => of.clone(),
            Page::Line(id) => ThreadsOf::Line(id.clone()),
            Page::Factory | Page::Canvas => return Vec::new(),
        };
        let (floor, _) = self.floor(cx);
        let listed = floor.threads_of(&of).into_iter();
        listed.map(|(_, t)| t.session.clone()).collect()
    }

    /// Go to the thread below, or above. The first step is on the first one.
    pub(super) fn step_thread(&mut self, down: bool, cx: &mut Context<Self>) {
        let listed = self.listed(cx);
        let at = listed.iter().position(|s| Some(s) == self.thread.as_ref());
        let next = match (at, down) {
            (None, _) => 0,
            (Some(i), true) => (i + 1).min(listed.len() - 1),
            (Some(i), false) => i.saturating_sub(1),
        };
        if let Some(session) = listed.into_iter().nth(next) {
            self.thread = Some(session);
            self.reveal.set(true);
            cx.notify();
        }
    }

    /// The thread the keyboard is on, while the page lists it.
    pub(super) fn thread_at(&self, cx: &App) -> Option<String> {
        let at = self.thread.clone()?;
        self.listed(cx).contains(&at).then_some(at)
    }

    /// Drawn on the selected row: scrolls the page as far as it takes to show
    /// it, once after the keyboard moved there.
    fn reveal_mark(&self) -> AnyElement {
        const MARGIN: Pixels = px(24.0);
        let (reveal, scroll) = (self.reveal.clone(), self.scroll.clone());
        canvas(
            move |row, window, _| {
                if !reveal.take() {
                    return;
                }
                let page = scroll.bounds();
                let over = page.top() + MARGIN - row.top();
                let under = row.bottom() - (page.bottom() - MARGIN);
                let by = if over > px(0.0) {
                    over
                } else if under > px(0.0) {
                    -under
                } else {
                    return;
                };
                let at = scroll.offset();
                scroll.set_offset(point(at.x, (at.y + by).min(px(0.0))));
                window.refresh();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    // ─── Another agent ──────────────────────────────────────────────────────

    fn ask(&self, request: OverlayRequest, cx: &mut Context<Self>) {
        self.request_broker.update(cx, |broker, cx| {
            broker.push_overlay_request(request, cx);
        });
    }

    /// The app's launcher, as the sidebar's plus opens it.
    pub(super) fn new_agent(&self, cx: &mut Context<Self>) {
        self.ask(OverlayRequest::AgentLauncher, cx);
    }

    /// The New agent dialog, in the line's repository when its rules name
    /// exactly one.
    pub(super) fn new_agent_on_line(&self, line: &FloorLine, cx: &mut Context<Self>) {
        let mut prefill = NewAgentPrefill::default();
        if let Some(line) = &line.line {
            prefill.heading = Some(format!("New agent on {}", line.title));
            if let Some((machine, id)) = collect::repo_of(self.workspace.read(cx), line) {
                prefill.project_ids = vec![id];
                prefill.connection_id = Some(machine);
            }
        }
        self.ask(OverlayRequest::NewAgentDialog(Box::new(prefill)), cx);
    }

    /// Another agent on a spec: beside the one that builds it, in the same
    /// place, and its terminal once it is here. With nobody on the spec, the
    /// New agent dialog.
    pub(super) fn new_agent_on_spec(
        &mut self,
        work: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.starting.is_some() {
            return;
        }
        let (floor, collected) = self.floor(cx);
        let Some(spec) = floor.spec(work) else {
            return;
        };
        let Some(session) = spec.beside() else {
            let goal = match &spec.change {
                Some(change) => format!("Work on the OpenSpec change `{change}`. Read it first."),
                None => format!("Work on {}.", spec.title),
            };
            let group = spec.project.as_ref().map(|p| p.group.as_str());
            let prefill = NewAgentPrefill {
                heading: Some(format!("New agent on {}", spec.title)),
                goal,
                connection_id: group.and_then(|g| collected.run_machines.get(g).cloned()),
                ..Default::default()
            };
            return self.ask(OverlayRequest::NewAgentDialog(Box::new(prefill)), cx);
        };
        let on = collected.input.sessions.iter().find(|s| s.id == session);
        let machine = on.map_or(LOCAL_DAEMON_CONNECTION_ID, |s| s.machine.as_str());
        let Some(client) = self.client_for(machine, cx) else {
            crate::views::panels::toast::ToastManager::error(
                format!(
                    "{} is not connected",
                    crate::views::host_route::host_name(machine, cx)
                ),
                cx,
            );
            return;
        };
        self.starting = Some(work.to_string());
        cx.notify();
        let (view, window_handle) = (cx.entity().downgrade(), window.window_handle());
        crate::views::agent_beside::start_beside(
            client,
            session,
            spec.change.as_deref(),
            move |id, cx| {
                let _ = window_handle.update(cx, |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.starting = None;
                        this.open_when_here(id, window, cx);
                    });
                });
            },
            cx,
        );
        // One that failed says so in a toast, and not here.
        let work = work.to_string();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STARTING).await;
            let _ = this.update(cx, |this, cx| {
                if this.starting.as_ref() == Some(&work) {
                    this.starting = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Open the terminal of a session that was just started, as soon as this
    /// window has it. Given up when the person opened another one or left.
    fn open_when_here(&mut self, session: String, window: &mut Window, cx: &mut Context<Self>) {
        self.awaited = Some(session.clone());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..ARRIVAL_WAIT.as_millis() / ARRIVAL_POLL.as_millis() {
                let over = this.update_in(cx, |this, window, cx| {
                    if this.awaited.as_ref() != Some(&session) {
                        return true;
                    }
                    let here = this.is_showing(cx);
                    if here && !this.open_drawer(&session, window, cx) {
                        return false;
                    }
                    this.awaited = None;
                    true
                });
                if over.unwrap_or(true) {
                    return;
                }
                cx.background_executor().timer(ARRIVAL_POLL).await;
            }
            let _ = this.update(cx, |this, cx| {
                if this.awaited.take_if(|s| *s == session).is_some() {
                    crate::views::panels::toast::ToastManager::error(
                        "The agent started, but its terminal has not arrived yet",
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    /// Whether the window shows this view, with no studio over it.
    fn is_showing(&self, cx: &App) -> bool {
        use okena_workspace::harness_state::{active_harness, return_to};
        active_harness(self.window_id, cx) == Some(HarnessSection::Fleet)
            && return_to(self.window_id, cx).is_none()
    }
}
