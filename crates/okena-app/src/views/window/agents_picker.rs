//! The Agents overview's bar: which agents the overview shows, picked from a
//! searchable list.
//!
//! The overview is opt-in (`WindowState::agents_in_view`): an agent is in it
//! when the user added it here or from its right-click menu in the sidebar,
//! or started it from this window. The list puts what needs you first and
//! folds each agent's sub-agents under it, since the parent drives them.

use std::collections::{HashMap, HashSet};

use gpui::prelude::*;
use gpui::*;
use gpui_component::{h_flex, v_flex};
use okena_ui::simple_input::{InputChangedEvent, SimpleInput, SimpleInputState};
use okena_ui::theme::theme;
use okena_ui::tokens::{ui_text_md, ui_text_ms};
use okena_workspace::state::active_agents::AgentTier;

use crate::workspace::focus::FocusManager;
use crate::workspace::state::{ProjectData, WindowId, Workspace};
use okena_terminal::TerminalsRegistry;

/// One agent session the picker lists.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PickerEntry {
    pub id: String,
    pub name: String,
    pub tier: AgentTier,
    /// The session that started it, when that one is listed too.
    pub parent: Option<String>,
    pub in_view: bool,
}

/// A line of the picker's list.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PickerRow {
    Heading(&'static str),
    /// An entry, by index, and how far under its parent it sits.
    Agent { index: usize, depth: usize },
}

const TIERS: [(AgentTier, &str); 3] = [
    (AgentTier::NeedsYou, "Needs you"),
    (AgentTier::Working, "Working"),
    (AgentTier::Idle, "Recent"),
];

/// The picker's lines for `entries` (in the sidebar's order) and the search
/// `query`. Without a query: each tier's top-level agents, each followed by
/// its sub-agents, indented. With one: the agents whose name holds it, flat,
/// still by tier.
pub(crate) fn picker_rows(entries: &[PickerEntry], query: &str) -> Vec<PickerRow> {
    let query = query.trim().to_lowercase();
    let mut rows = Vec::new();
    let index_of: HashMap<&str, usize> =
        entries.iter().enumerate().map(|(i, e)| (e.id.as_str(), i)).collect();
    let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, entry) in entries.iter().enumerate() {
        if let Some(parent) = &entry.parent {
            children.entry(parent.as_str()).or_default().push(i);
        }
    }
    // Shared by every tier, so an agent is listed once.
    let mut seen = HashSet::new();
    for (tier, heading) in TIERS {
        let mut tier_rows = Vec::new();
        if query.is_empty() {
            for (i, entry) in entries.iter().enumerate() {
                if entry.tier == tier && is_root(i, entries, &index_of) {
                    push_tree(i, 0, entries, &children, &mut seen, &mut tier_rows);
                }
            }
        } else {
            tier_rows.extend(
                entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| e.tier == tier && e.name.to_lowercase().contains(&query))
                    .map(|(index, _)| PickerRow::Agent { index, depth: 0 }),
            );
        }
        if !tier_rows.is_empty() {
            rows.push(PickerRow::Heading(heading));
            rows.extend(tier_rows);
        }
    }
    rows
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
    rows: &mut Vec<PickerRow>,
) {
    // A loop in who started whom must not hang the list.
    if !seen.insert(index) {
        return;
    }
    rows.push(PickerRow::Agent { index, depth });
    for &child in children.get(entries[index].id.as_str()).into_iter().flatten() {
        push_tree(child, depth + 1, entries, children, seen, rows);
    }
}

/// Every live agent session in the active space, in the sidebar's order, as
/// the picker lists it for `window_id`.
pub(crate) fn picker_entries(
    workspace: &Workspace,
    terminals: &TerminalsRegistry,
    window_id: WindowId,
) -> Vec<PickerEntry> {
    let live: Vec<&ProjectData> = workspace
        .projects_in_active_space()
        .filter(|p| p.is_any_agent_session() && !p.is_closed())
        .collect();
    let listed: HashSet<&str> = live.iter().map(|p| p.id.as_str()).collect();
    let data = workspace.data();
    live.iter()
        .map(|p| PickerEntry {
            id: p.id.clone(),
            name: p.name.clone(),
            tier: AgentTier::of(
                session_activity(workspace, terminals, p)
                    .unwrap_or(okena_core::agent_activity::AgentActivity::Stopped),
            ),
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

    fn render_panel(&mut self, entries: &[PickerEntry], cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let query = self.search.read(cx).value().to_string();
        let rows = picker_rows(entries, &query);
        let needing: Vec<String> = entries
            .iter()
            .filter(|e| e.tier == AgentTier::NeedsYou && !e.in_view)
            .map(|e| e.id.clone())
            .collect();
        let any_in_view = entries.iter().any(|e| e.in_view);

        let action = |id: &'static str, label: &'static str, enabled: bool| {
            div()
                .id(id)
                .debug_selector(|| id.to_string())
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(4.0))
                .text_size(ui_text_ms(cx))
                .text_color(rgb(if enabled { t.text_secondary } else { t.text_muted }))
                .when(!enabled, |d| d.opacity(0.5))
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(rgb(t.bg_hover)).text_color(rgb(t.text_primary)))
                })
                .child(label)
        };

        let list: Vec<AnyElement> = rows
            .into_iter()
            .map(|row| match row {
                PickerRow::Heading(label) => div()
                    .px(px(10.0))
                    .pt(px(8.0))
                    .pb(px(2.0))
                    .text_size(ui_text_ms(cx))
                    .text_color(rgb(t.text_muted))
                    .child(label)
                    .into_any_element(),
                PickerRow::Agent { index, depth } => {
                    let entry = &entries[index];
                    let (id, shown) = (entry.id.clone(), entry.in_view);
                    let dot = match entry.tier {
                        AgentTier::NeedsYou => t.warning,
                        AgentTier::Working => t.term_blue,
                        AgentTier::Idle => t.text_muted,
                    };
                    h_flex()
                        .id(SharedString::from(format!("agents-picker-row-{id}")))
                        .debug_selector(|| format!("agents-picker-row-{}", entry.id))
                        .w_full()
                        .min_w_0()
                        .gap(px(8.0))
                        .items_center()
                        .pl(px(10.0 + 16.0 * depth as f32))
                        .pr(px(10.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(t.bg_hover)))
                        .child(
                            div()
                                .flex_shrink_0()
                                .size(px(14.0))
                                .rounded(px(3.0))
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
                                .when(!shown, |d| d.border_color(rgb(t.text_muted))),
                        )
                        .child(div().flex_shrink_0().size(px(7.0)).rounded_full().bg(rgb(dot)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(ui_text_md(cx))
                                .text_color(rgb(if depth > 0 { t.text_secondary } else { t.text_primary }))
                                .child(entry.name.clone()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_in_view(std::slice::from_ref(&id), !shown, cx);
                        }))
                        .into_any_element()
                }
            })
            .collect();
        let empty = list.is_empty();

        v_flex()
            .id("agents-picker-panel")
            .occlude()
            .w(px(380.0))
            .max_h(px(520.0))
            .bg(rgb(t.bg_primary))
            .border_1()
            .border_color(rgb(t.border))
            .rounded(px(8.0))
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
                div()
                    .p(px(8.0))
                    .border_b_1()
                    .border_color(rgb(t.border))
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(rgb(t.border))
                            .bg(rgb(t.bg_secondary))
                            .child(SimpleInput::new(&self.search).text_size(ui_text_md(cx))),
                    ),
            )
            .child(
                h_flex()
                    .px(px(6.0))
                    .py(px(4.0))
                    .gap(px(4.0))
                    .border_b_1()
                    .border_color(rgb(t.border))
                    .child(action("agents-picker-needing", "Add all that need you", !needing.is_empty()).when(
                        !needing.is_empty(),
                        |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                this.set_in_view(&needing, true, cx);
                            }))
                        },
                    ))
                    .child(div().flex_1())
                    .child(action("agents-picker-clear", "Clear", any_in_view).when(any_in_view, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.clear(cx)))
                    })),
            )
            .child(
                div()
                    .id("agents-picker-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(4.0))
                    .children(list)
                    .when(empty, |d| {
                        d.child(
                            div()
                                .p(px(16.0))
                                .text_size(ui_text_md(cx))
                                .text_color(rgb(t.text_muted))
                                .child(if query.trim().is_empty() {
                                    "No agents running in this space."
                                } else {
                                    "No agent matches."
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
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_open(window, cx))),
                    )
                    .children(panel.map(|panel| {
                        deferred(anchored().snap_to_window().child(div().pt(px(26.0)).child(panel)))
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
    use super::{PickerEntry, PickerRow, picker_rows};
    use okena_workspace::state::active_agents::AgentTier;

    fn entry(id: &str, tier: AgentTier, parent: Option<&str>) -> PickerEntry {
        PickerEntry {
            id: id.into(),
            name: format!("agent {id}"),
            tier,
            parent: parent.map(str::to_string),
            in_view: false,
        }
    }

    #[test]
    fn agents_are_listed_by_tier_with_sub_agents_under_their_parent() {
        let entries = vec![
            entry("lead", AgentTier::Working, None),
            entry("ask", AgentTier::NeedsYou, None),
            entry("child", AgentTier::NeedsYou, Some("lead")),
            entry("grandchild", AgentTier::Idle, Some("child")),
            entry("idle", AgentTier::Idle, None),
        ];
        let rows = picker_rows(&entries, "");
        assert_eq!(
            rows,
            vec![
                PickerRow::Heading("Needs you"),
                PickerRow::Agent { index: 1, depth: 0 },
                PickerRow::Heading("Working"),
                PickerRow::Agent { index: 0, depth: 0 },
                // A sub-agent goes with its parent, whatever its own tier.
                PickerRow::Agent { index: 2, depth: 1 },
                PickerRow::Agent { index: 3, depth: 2 },
                PickerRow::Heading("Recent"),
                PickerRow::Agent { index: 4, depth: 0 },
            ]
        );
    }

    #[test]
    fn a_search_lists_matching_agents_flat() {
        let mut entries = vec![
            entry("a", AgentTier::Working, None),
            entry("b", AgentTier::NeedsYou, Some("a")),
            entry("c", AgentTier::Idle, None),
        ];
        entries[1].name = "Fix login".into();
        entries[2].name = "login page".into();
        assert_eq!(
            picker_rows(&entries, "  LOGIN "),
            vec![
                PickerRow::Heading("Needs you"),
                PickerRow::Agent { index: 1, depth: 0 },
                PickerRow::Heading("Recent"),
                PickerRow::Agent { index: 2, depth: 0 },
            ]
        );
        assert_eq!(picker_rows(&entries, "nothing"), vec![]);
    }

    #[test]
    fn a_loop_in_who_started_whom_lists_each_agent_once() {
        let entries = vec![
            entry("a", AgentTier::Working, Some("b")),
            entry("b", AgentTier::Working, Some("a")),
        ];
        assert_eq!(
            picker_rows(&entries, ""),
            vec![
                PickerRow::Heading("Working"),
                PickerRow::Agent { index: 0, depth: 0 },
                PickerRow::Agent { index: 1, depth: 1 },
            ]
        );
    }
}
