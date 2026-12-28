//! The Agents overview's bar: which agents the overview shows, picked from a
//! searchable list.
//!
//! The overview is opt-in (`WindowState::agents_in_view`): an agent is in it
//! when the user added it here or from its right-click menu in the sidebar,
//! or started it from this window. The list is laid out like the sidebar's
//! Active view: what needs you on top, then each agent with its sub-agents
//! under it, by recency, the ones on one curator topic in a box together.

use std::collections::{HashMap, HashSet};

use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_core::agent_activity::AgentActivity;
use okena_ui::simple_input::{InputChangedEvent, SimpleInput, SimpleInputState};
use okena_ui::theme::theme;
use okena_ui::tokens::{ui_text_md, ui_text_ms};
use okena_views_sidebar::look;
use okena_workspace::state::active_agents::{self, ActiveAgent, AgentTier};

use crate::workspace::focus::FocusManager;
use crate::workspace::state::{ProjectData, WindowId, Workspace};
use okena_terminal::TerminalsRegistry;

/// One agent session the picker lists.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PickerEntry {
    pub id: String,
    pub name: String,
    /// What its own agent is doing; stopped when nothing runs.
    pub activity: AgentActivity,
    /// Unix millis of its last meaningful activity.
    pub last_activity_at: Option<u64>,
    /// The session that started it, when that one is listed too.
    pub parent: Option<String>,
    pub in_view: bool,
}

impl PickerEntry {
    fn tier(&self) -> AgentTier {
        AgentTier::of(self.activity)
    }
}

/// An agent and the sub-agents it started, as `(entry index, depth)` in
/// drawing order: the agent first.
pub(crate) type PickerGroup = Vec<(usize, usize)>;

/// A stretch of the picker's list, as in the sidebar's Active view: a group
/// on its own, or the groups the fleet curator put on one topic, together.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PickerBlock {
    Group(PickerGroup),
    Topic {
        topic: String,
        groups: Vec<PickerGroup>,
    },
}

/// What the picker lists, laid out like the sidebar's Active view.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PickerList {
    /// The agents that need you, flat, most recent first: the strip on top.
    pub needs_you: Vec<usize>,
    /// Every group, working ones first, then by last activity, gathered by
    /// curator topic.
    pub blocks: Vec<PickerBlock>,
}

/// The picker's list for `entries` and the search `query`. Without a query,
/// the sidebar's layout: what needs you on top, then each agent with its
/// sub-agents under it, by recency, the ones on one curator topic
/// (`topic_of`, by session id) together. With one: the agents whose name
/// holds it, flat, by recency.
pub(crate) fn picker_list(
    entries: &[PickerEntry],
    query: &str,
    topic_of: impl Fn(&str) -> Option<String>,
) -> PickerList {
    let query = query.trim().to_lowercase();
    let recency = |indices: &[usize]| ActiveAgent {
        id: entries[indices[0]].id.clone(),
        // A group is working while any of it works, as in the sidebar.
        activity: if indices
            .iter()
            .any(|&i| entries[i].activity == AgentActivity::Working)
        {
            AgentActivity::Working
        } else {
            entries[indices[0]].activity
        },
        last_activity_at: indices
            .iter()
            .filter_map(|&i| entries[i].last_activity_at)
            .max(),
    };
    let in_order = |groups: Vec<PickerGroup>| -> Vec<PickerGroup> {
        let agents = groups
            .iter()
            .map(|g| recency(&g.iter().map(|(i, _)| *i).collect::<Vec<_>>()))
            .collect();
        let order = active_agents::arrange_by_recency(agents, 0, 0, true, None);
        let mut groups: HashMap<String, PickerGroup> = groups
            .into_iter()
            .map(|g| (entries[g[0].0].id.clone(), g))
            .collect();
        order
            .rows
            .into_iter()
            .filter_map(|(_, id)| groups.remove(&id))
            .collect()
    };

    if !query.is_empty() {
        let matches = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name.to_lowercase().contains(&query))
            .map(|(i, _)| vec![(i, 0)])
            .collect();
        return PickerList {
            needs_you: Vec::new(),
            blocks: in_order(matches)
                .into_iter()
                .map(PickerBlock::Group)
                .collect(),
        };
    }

    let index_of: HashMap<&str, usize> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.as_str(), i))
        .collect();
    let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, entry) in entries.iter().enumerate() {
        if let Some(parent) = &entry.parent {
            children.entry(parent.as_str()).or_default().push(i);
        }
    }
    let mut seen = HashSet::new();
    let mut groups: Vec<PickerGroup> = Vec::new();
    for i in 0..entries.len() {
        if is_root(i, entries, &index_of) {
            let mut group = Vec::new();
            push_tree(i, 0, entries, &children, &mut seen, &mut group);
            if !group.is_empty() {
                groups.push(group);
            }
        }
    }
    let groups = in_order(groups);

    // A group is on the topic of the first of its sessions the map places.
    let group_topic: HashMap<String, String> = groups
        .iter()
        .filter_map(|g| {
            let topic = g.iter().find_map(|(i, _)| topic_of(&entries[*i].id))?;
            Some((entries[g[0].0].id.clone(), topic))
        })
        .collect();
    let rows: Vec<active_agents::ActiveRow> = groups
        .iter()
        .map(|g| (entries[g[0].0].tier(), entries[g[0].0].id.clone()))
        .collect();
    let mut by_id: HashMap<String, PickerGroup> = groups
        .into_iter()
        .map(|g| (entries[g[0].0].id.clone(), g))
        .collect();
    let blocks = active_agents::gather_topics(&rows, |id| group_topic.get(id).cloned())
        .into_iter()
        .filter_map(|block| match block {
            active_agents::ActiveBlock::Single((_, id)) => {
                by_id.remove(&id).map(PickerBlock::Group)
            }
            active_agents::ActiveBlock::Topic { topic, rows } => Some(PickerBlock::Topic {
                topic,
                groups: rows
                    .into_iter()
                    .filter_map(|(_, id)| by_id.remove(&id))
                    .collect(),
            }),
        })
        .collect();

    let mut needs_you: Vec<usize> = (0..entries.len())
        .filter(|&i| entries[i].tier() == AgentTier::NeedsYou)
        .collect();
    needs_you.sort_by(|&a, &b| {
        entries[b]
            .last_activity_at
            .cmp(&entries[a].last_activity_at)
            .then_with(|| entries[a].id.cmp(&entries[b].id))
    });
    PickerList { needs_you, blocks }
}

/// Whether entry `i` heads a tree: it has no parent listed, or following its
/// parents loops back without reaching one that has none (a loop in who
/// started whom), in which case the loop's first entry heads it.
fn is_root(i: usize, entries: &[PickerEntry], index_of: &HashMap<&str, usize>) -> bool {
    let mut chain = vec![i];
    let mut at = i;
    while let Some(parent) = entries[at].parent.as_deref().and_then(|p| index_of.get(p)) {
        if chain.contains(parent) {
            return chain.iter().min() == Some(&i);
        }
        chain.push(*parent);
        at = *parent;
    }
    at == i
}

fn push_tree(
    index: usize,
    depth: usize,
    entries: &[PickerEntry],
    children: &HashMap<&str, Vec<usize>>,
    seen: &mut HashSet<usize>,
    rows: &mut PickerGroup,
) {
    // A loop in who started whom must not hang the list.
    if !seen.insert(index) {
        return;
    }
    rows.push((index, depth));
    for &child in children
        .get(entries[index].id.as_str())
        .into_iter()
        .flatten()
    {
        push_tree(child, depth + 1, entries, children, seen, rows);
    }
}

/// Every live agent session in the active space, as the picker lists it for
/// `window_id`. okena's own agents are left out, as the sidebar leaves them
/// out of your agents.
pub(crate) fn picker_entries(
    workspace: &Workspace,
    terminals: &TerminalsRegistry,
    window_id: WindowId,
) -> Vec<PickerEntry> {
    let live: Vec<&ProjectData> = workspace
        .projects_in_active_space()
        .filter(|p| p.is_any_agent_session() && !p.is_closed())
        .filter(|p| !okena_views_sidebar::is_system_agent(workspace, p))
        .collect();
    let listed: HashSet<&str> = live.iter().map(|p| p.id.as_str()).collect();
    let data = workspace.data();
    live.iter()
        .map(|p| PickerEntry {
            id: p.id.clone(),
            name: p.name.clone(),
            activity: session_activity(workspace, terminals, p).unwrap_or(AgentActivity::Stopped),
            last_activity_at: p.last_activity_at,
            parent: p
                .started_by
                .clone()
                .filter(|parent| parent != &p.id && listed.contains(parent.as_str())),
            in_view: data.agent_in_view(window_id, &p.id),
        })
        .collect()
}

/// What a session's own agent is doing, as the sidebar's card reads it: its
/// lead pane's activity, `None` while that is not running.
pub(crate) fn session_activity(
    workspace: &Workspace,
    terminals: &TerminalsRegistry,
    p: &ProjectData,
) -> Option<okena_core::agent_activity::AgentActivity> {
    let registry = terminals.lock();
    let split = p.pane_split(|tid| {
        registry.contains_key(tid) && workspace.agent_activity(&p.id, tid).is_some()
    });
    let lead = split.lead?;
    if !registry.contains_key(&lead) {
        return None;
    }
    // Running with nothing reported yet reads as working, as on a card.
    Some(
        workspace
            .agent_activity(&p.id, &lead)
            .unwrap_or(okena_core::agent_activity::AgentActivity::Working),
    )
}

/// The bar above the Agents overview and its picker.
pub struct AgentsPicker {
    workspace: Entity<Workspace>,
    focus_manager: Entity<FocusManager>,
    terminals: TerminalsRegistry,
    window_id: WindowId,
    open: bool,
    search: Entity<SimpleInputState>,
    _search_changed: Subscription,
}

impl AgentsPicker {
    pub fn new(
        workspace: Entity<Workspace>,
        focus_manager: Entity<FocusManager>,
        terminals: TerminalsRegistry,
        window_id: WindowId,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| SimpleInputState::new(cx).placeholder("Search agents…"));
        let search_changed = cx.subscribe(&search, |_, _, _: &InputChangedEvent, cx| cx.notify());
        Self {
            workspace,
            focus_manager,
            terminals,
            window_id,
            open: false,
            search,
            _search_changed: search_changed,
        }
    }

    fn toggle_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = !self.open;
        if self.open {
            self.search.update(cx, |s, cx| {
                s.set_value("", cx);
                s.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn set_in_view(&mut self, ids: &[String], shown: bool, cx: &mut Context<Self>) {
        let (workspace, window_id) = (self.workspace.clone(), self.window_id);
        self.focus_manager.update(cx, |fm, cx| {
            workspace.update(cx, |ws, cx| {
                for id in ids {
                    ws.set_agent_in_view(fm, window_id, id, shown, cx);
                }
            });
        });
        cx.notify();
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        let (workspace, window_id) = (self.workspace.clone(), self.window_id);
        self.focus_manager.update(cx, |fm, cx| {
            workspace.update(cx, |ws, cx| {
                ws.replace_agents_in_view(fm, window_id, HashSet::new(), cx);
            });
        });
        cx.notify();
    }

    /// One agent's line: its state mark, name, state and how long ago on
    /// the left, whether it is in view on the right. `section` keeps the
    /// ids apart, since an agent that needs you is listed twice.
    fn render_line(
        &self,
        entry: &PickerEntry,
        depth: usize,
        section: &'static str,
        now: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let (id, shown) = (entry.id.clone(), entry.in_view);
        let state = entry.activity;
        let color = look::state_color(state, &t);
        let attention = entry.tier() == AgentTier::NeedsYou;
        let ago = entry
            .last_activity_at
            .map(|at| okena_ui::ago::format_ago(at, now));
        let selector = format!("agents-picker-{section}-{id}");
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .w_full()
            .min_w_0()
            .gap(px(8.0))
            .items_center()
            .pl(px(8.0 + 14.0 * depth as f32))
            .pr(px(8.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .when(shown, |d| {
                d.bg(okena_ui::theme::with_alpha(t.button_primary_bg, 0.12))
            })
            .hover(|s| s.bg(rgb(t.bg_hover)))
            .child(look::state_indicator(
                &format!("picker-{section}-{id}"),
                state,
                color,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(okena_ui::tokens::ui_text(
                        if depth > 0 { 12.5 } else { 13.0 },
                        cx,
                    ))
                    .when(attention, |d| d.font_weight(FontWeight::MEDIUM))
                    .text_color(rgb(if depth > 0 {
                        t.text_secondary
                    } else {
                        t.text_primary
                    }))
                    .child(entry.name.clone()),
            )
            .when(attention, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .text_size(ui_text_ms(cx))
                        .text_color(rgb(color))
                        .child(state.label()),
                )
            })
            .children(ago.map(|ago| {
                div()
                    .flex_shrink_0()
                    .text_size(okena_ui::tokens::ui_text(10.5, cx))
                    .font_family("monospace")
                    .text_color(rgb(t.text_muted))
                    .child(ago)
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(14.0))
                    .rounded(px(4.0))
                    .border_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(shown, |d| {
                        d.border_color(rgb(t.button_primary_bg))
                            .bg(rgb(t.button_primary_bg))
                            .child(
                                svg()
                                    .path("icons/check.svg")
                                    .size(px(10.0))
                                    .text_color(rgb(t.button_primary_fg)),
                            )
                    })
                    .when(!shown, |d| d.border_color(rgb(t.border_active))),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_in_view(std::slice::from_ref(&id), !shown, cx);
            }))
            .into_any_element()
    }

    /// An agent with its sub-agents: the agent's line, then theirs on a
    /// guide line, as in the sidebar.
    fn render_group(
        &self,
        entries: &[PickerEntry],
        group: &PickerGroup,
        now: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let mut lines = group.iter();
        let Some(&(head, _)) = lines.next() else {
            return div().into_any_element();
        };
        let subs: Vec<AnyElement> = lines
            .map(|&(i, depth)| self.render_line(&entries[i], depth - 1, "row", now, cx))
            .collect();
        v_flex()
            .w_full()
            .min_w_0()
            .child(self.render_line(&entries[head], 0, "row", now, cx))
            .when(!subs.is_empty(), |d| {
                d.child(
                    v_flex()
                        .ml(px(14.0))
                        .pl(px(4.0))
                        .border_l_1()
                        .border_color(rgb(t.border))
                        .children(subs),
                )
            })
            .into_any_element()
    }

    /// The groups on one curator topic, in a framed box under its title, as
    /// in the sidebar.
    fn render_topic(
        &self,
        topic: &okena_core::fleet_map::MapTopic,
        groups: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use okena_core::fleet_map::TopicState;
        let t = theme(cx);
        let state_color = match topic.state {
            TopicState::NeedsYou => t.warning,
            TopicState::Blocked => t.error,
            TopicState::InProgress => t.success,
            TopicState::Waiting | TopicState::ToFinish | TopicState::Done => t.text_muted,
        };
        let count = groups.len();
        let id = topic.id.clone();
        v_flex()
            .w_full()
            .min_w_0()
            .my(px(2.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(rgb(t.border))
            .bg(okena_ui::theme::with_alpha(t.bg_header, 0.6))
            .child(
                h_flex()
                    .debug_selector(move || format!("agents-picker-topic-{id}"))
                    .w_full()
                    .min_w_0()
                    .px(px(8.0))
                    .py(px(5.0))
                    .gap(px(6.0))
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(t.border))
                    .child(
                        svg()
                            .path("icons/folder.svg")
                            .flex_shrink_0()
                            .size(px(12.0))
                            .text_color(rgb(state_color)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(okena_ui::tokens::ui_text(12.5, cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text_primary))
                            .child(topic.title.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_muted))
                            .child(format!("{count} agents")),
                    ),
            )
            .child(v_flex().p(px(3.0)).children(groups))
            .into_any_element()
    }

    /// A section's heading, like the sidebar's: an uppercase label, and its
    /// count on the right.
    fn render_heading(
        &self,
        label: &'static str,
        count: usize,
        urgent: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        h_flex()
            .debug_selector(move || format!("agents-picker-heading-{label}"))
            .px(px(8.0))
            .pt(px(8.0))
            .pb(px(3.0))
            .items_center()
            .child(look::section_label(label, cx).when(urgent, |d| d.text_color(rgb(t.warning))))
            .child(div().flex_1())
            .child(
                div()
                    .px(px(4.0))
                    .rounded(px(4.0))
                    .text_size(okena_ui::tokens::ui_text(10.5, cx))
                    .font_family("monospace")
                    .when(urgent, |d| {
                        d.bg(rgb(t.warning)).text_color(rgb(t.bg_primary))
                    })
                    .when(!urgent, |d| d.text_color(rgb(t.text_muted)))
                    .child(count.to_string()),
            )
            .into_any_element()
    }

    fn render_panel(&mut self, entries: &[PickerEntry], cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let query = self.search.read(cx).value().to_string();
        let searching = !query.trim().is_empty();
        let map = okena_views_sidebar::placed_map(self.workspace.read(cx).projects(), cx);
        let topic_of_session: HashMap<String, String> = map
            .iter()
            .flat_map(|map| map.topics.iter())
            .flat_map(|topic| topic.sessions.iter().map(|s| (s.clone(), topic.id.clone())))
            .collect();
        let list = picker_list(entries, &query, |id| topic_of_session.get(id).cloned());
        let now = okena_ui::ago::now_millis();
        let needing: Vec<String> = entries
            .iter()
            .filter(|e| e.tier() == AgentTier::NeedsYou && !e.in_view)
            .map(|e| e.id.clone())
            .collect();
        let any_in_view = entries.iter().any(|e| e.in_view);

        let mut body: Vec<AnyElement> = Vec::new();
        if !list.needs_you.is_empty() {
            body.push(self.render_heading("Needs you", list.needs_you.len(), true, cx));
            for &i in &list.needs_you {
                body.push(self.render_line(&entries[i], 0, "needs", now, cx));
            }
        }
        if !list.blocks.is_empty() {
            let groups: usize = list
                .blocks
                .iter()
                .map(|b| match b {
                    PickerBlock::Group(_) => 1,
                    PickerBlock::Topic { groups, .. } => groups.len(),
                })
                .sum();
            body.push(self.render_heading(
                if searching { "Matches" } else { "Recent" },
                groups,
                false,
                cx,
            ));
        }
        for block in &list.blocks {
            match block {
                PickerBlock::Group(group) => body.push(self.render_group(entries, group, now, cx)),
                PickerBlock::Topic { topic, groups } => {
                    let drawn: Vec<AnyElement> = groups
                        .iter()
                        .map(|g| self.render_group(entries, g, now, cx))
                        .collect();
                    match map
                        .as_ref()
                        .and_then(|m| m.topics.iter().find(|tp| &tp.id == topic))
                    {
                        Some(topic) => body.push(self.render_topic(topic, drawn, cx)),
                        None => body.extend(drawn),
                    }
                }
            }
        }
        let action = |id: &'static str, label: &'static str, enabled: bool| {
            div()
                .id(id)
                .debug_selector(|| id.to_string())
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(4.0))
                .text_size(ui_text_ms(cx))
                .text_color(rgb(if enabled {
                    t.text_secondary
                } else {
                    t.text_muted
                }))
                .when(!enabled, |d| d.opacity(0.5))
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(rgb(t.bg_hover)).text_color(rgb(t.text_primary)))
                })
                .child(label)
        };

        let empty = body.is_empty();

        v_flex()
            .id("agents-picker-panel")
            .occlude()
            .w(px(440.0))
            .max_h(px(560.0))
            .bg(rgb(t.bg_primary))
            .border_1()
            .border_color(rgb(t.border))
            .rounded(px(10.0))
            .shadow_xl()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.open = false;
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.open = false;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(
                div().p(px(8.0)).child(
                    h_flex()
                        .gap(px(7.0))
                        .items_center()
                        .px(px(9.0))
                        .h(px(30.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(rgb(t.border))
                        .bg(rgb(t.bg_secondary))
                        .child(
                            svg()
                                .path("icons/search.svg")
                                .flex_shrink_0()
                                .size(px(13.0))
                                .text_color(rgb(t.text_muted)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(SimpleInput::new(&self.search).text_size(ui_text_md(cx))),
                        ),
                ),
            )
            .child(
                h_flex()
                    .px(px(6.0))
                    .pb(px(4.0))
                    .gap(px(4.0))
                    .border_b_1()
                    .border_color(rgb(t.border))
                    .child(
                        action(
                            "agents-picker-needing",
                            "Add all that need you",
                            !needing.is_empty(),
                        )
                        .when(!needing.is_empty(), |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                this.set_in_view(&needing, true, cx);
                            }))
                        }),
                    )
                    .child(div().flex_1())
                    .child(
                        action("agents-picker-clear", "Clear", any_in_view)
                            .when(any_in_view, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| this.clear(cx)))
                            }),
                    ),
            )
            .child(
                v_flex()
                    .id("agents-picker-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(6.0))
                    .pb(px(8.0))
                    .gap(px(1.0))
                    .children(body)
                    .when(empty, |d| {
                        d.child(
                            div()
                                .p(px(16.0))
                                .text_size(ui_text_md(cx))
                                .text_color(rgb(t.text_muted))
                                .child(if searching {
                                    "No agent matches."
                                } else {
                                    "No agents running in this space."
                                }),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for AgentsPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let entries = {
            let workspace = self.workspace.read(cx);
            picker_entries(workspace, &self.terminals, self.window_id)
        };
        let shown = entries.iter().filter(|e| e.in_view).count();
        let panel = self.open.then(|| self.render_panel(&entries, cx));
        h_flex()
            .id("agents-view-bar")
            .w_full()
            .flex_shrink_0()
            .px(px(8.0))
            .py(px(4.0))
            .gap(px(8.0))
            .items_center()
            .border_b_1()
            .border_color(rgb(t.border))
            .child(
                div()
                    .relative()
                    .child(
                        h_flex()
                            .id("agents-in-view-button")
                            .debug_selector(|| "agents-in-view-button".to_string())
                            .gap(px(6.0))
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .text_size(ui_text_ms(cx))
                            .text_color(rgb(t.text_secondary))
                            .when(self.open, |d| d.bg(rgb(t.bg_hover)))
                            .hover(|s| s.bg(rgb(t.bg_hover)).text_color(rgb(t.text_primary)))
                            .child(format!("Agents in view · {shown} of {}", entries.len()))
                            .child(
                                svg()
                                    .path("icons/chevron-down.svg")
                                    .size(px(10.0))
                                    .text_color(rgb(t.text_muted)),
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_open(window, cx)),
                            ),
                    )
                    .children(panel.map(|panel| {
                        deferred(
                            anchored()
                                .snap_to_window()
                                .child(div().pt(px(26.0)).child(panel)),
                        )
                        .with_priority(1)
                    })),
            )
            .child(
                div()
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .truncate()
                    .child("Agents you start here join it; sub-agents stay with their parent."),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{PickerBlock, PickerEntry, PickerList, picker_list};
    use okena_core::agent_activity::AgentActivity;

    fn entry(id: &str, activity: AgentActivity, at: u64, parent: Option<&str>) -> PickerEntry {
        PickerEntry {
            id: id.into(),
            name: format!("agent {id}"),
            activity,
            last_activity_at: Some(at),
            parent: parent.map(str::to_string),
            in_view: false,
        }
    }

    fn no_topic(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn groups_are_listed_by_recency_with_what_needs_you_on_top() {
        let entries = vec![
            entry("lead", AgentActivity::Waiting, 10, None),
            entry("ask", AgentActivity::NeedsInput, 50, None),
            // A working sub-agent makes its whole group working.
            entry("child", AgentActivity::Working, 5, Some("lead")),
            entry("grandchild", AgentActivity::NeedsInput, 40, Some("child")),
            entry("idle", AgentActivity::Done, 90, None),
        ];
        assert_eq!(
            picker_list(&entries, "", no_topic),
            PickerList {
                // Every agent that needs you, sub-agents too, newest first.
                needs_you: vec![1, 3],
                blocks: vec![
                    PickerBlock::Group(vec![(0, 0), (2, 1), (3, 2)]),
                    PickerBlock::Group(vec![(4, 0)]),
                    // Not moved up for needing you: the strip shows it.
                    PickerBlock::Group(vec![(1, 0)]),
                ],
            }
        );
    }

    #[test]
    fn groups_on_one_curator_topic_are_listed_together() {
        let entries = vec![
            entry("a", AgentActivity::Waiting, 90, None),
            entry("b", AgentActivity::Waiting, 80, None),
            entry("c", AgentActivity::Waiting, 70, None),
        ];
        let topic = |id: &str| (id == "a" || id == "c").then(|| "t1".to_string());
        assert_eq!(
            picker_list(&entries, "", topic).blocks,
            vec![
                PickerBlock::Topic {
                    topic: "t1".into(),
                    groups: vec![vec![(0, 0)], vec![(2, 0)]],
                },
                PickerBlock::Group(vec![(1, 0)]),
            ]
        );
    }

    #[test]
    fn a_search_lists_matching_agents_flat() {
        let mut entries = vec![
            entry("a", AgentActivity::Working, 10, None),
            entry("b", AgentActivity::NeedsInput, 30, Some("a")),
            entry("c", AgentActivity::Done, 20, None),
        ];
        entries[1].name = "Fix login".into();
        entries[2].name = "login page".into();
        assert_eq!(
            picker_list(&entries, "  LOGIN ", no_topic),
            PickerList {
                needs_you: vec![],
                blocks: vec![
                    PickerBlock::Group(vec![(1, 0)]),
                    PickerBlock::Group(vec![(2, 0)])
                ],
            }
        );
        assert_eq!(
            picker_list(&entries, "nothing", no_topic),
            PickerList::default()
        );
    }

    #[test]
    fn a_loop_in_who_started_whom_lists_each_agent_once() {
        let entries = vec![
            entry("a", AgentActivity::Working, 1, Some("b")),
            entry("b", AgentActivity::Working, 1, Some("a")),
        ];
        assert_eq!(
            picker_list(&entries, "", no_topic).blocks,
            vec![PickerBlock::Group(vec![(0, 0), (1, 1)])]
        );
    }
}
