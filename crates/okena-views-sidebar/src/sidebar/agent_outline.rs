//! The Agents list's order, without drawing it: every live agent session of
//! the space showing, in the order the list draws them, under the heading it
//! draws them under, and whether it is in view at all (a folded group or
//! project hides it).
//!
//! One answer for every place that walks the agents in a row, so they agree
//! with the list on screen: Next/Previous Agent step through the rows in view,
//! and the Cmd+P switcher lists every row under the same headings. The
//! project-grouped view's headings are "Open" and its projects; the Active
//! view's are "Needs you", "Open" and "Recent". okena's own agents come after,
//! under "System", and snoozed sessions last.

use gpui::App;
use std::collections::{HashMap, HashSet};

use super::Sidebar;
use super::active_agents_view::placed_map;
use super::agents_section::SessionRow;
use crate::agent_card::AgentTier;
use okena_workspace::state::AgentSortMode;
use okena_workspace::state::active_agents;
use okena_workspace::state::agent_groups;

/// One agent session in the Agents list's order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineRow {
    /// The session's project id.
    pub id: String,
    /// How far under its group's top session it is drawn.
    pub depth: usize,
    /// The heading it is drawn under: "Open" or a project's name in the
    /// grouped view, "Needs you", "Open" or "Recent" in the Active view.
    /// Empty for the orchestrators on top.
    pub section: String,
    /// Whether the list shows it now: not in a folded group, a folded
    /// project, a closed "Finished" section, or past the Active view's idle
    /// cutoff. Next Agent stops only at these; the switcher lists them all.
    pub shown: bool,
    /// Whether it, or an agent in one of its panes, waits on you: what Next
    /// Waiting Agent stops at. A review its running parent takes is not.
    pub needs_you: bool,
}

/// A group's rows as the grouped view draws them, before the heading is known.
struct Placed {
    id: String,
    depth: usize,
    shown: bool,
    needs_you: bool,
}

/// The heading of the orchestrators drawn on top, tied to no repo.
const TOP_SECTION: &str = "";

/// The heading of the Custom view's one list.
const CUSTOM_SECTION: &str = "Agents";

/// The section okena's own agents are listed under: the System row.
const SYSTEM_SECTION: &str = "System";

/// The section the group of the session on screen is drawn under, on top.
const OPEN_SECTION: &str = "Open";

/// The section snoozed sessions are listed under, out of view.
const SNOOZED_SECTION: &str = "Snoozed";

/// The Active view's strip of the agents that wait on you.
const NEEDS_YOU_SECTION: &str = "Needs you";

/// The Active view's cards below the open one.
const RECENT_SECTION: &str = "Recent";

/// The section idle sessions past the Active view's cutoff are listed under,
/// out of view, so the switcher still finds them.
const OLDER_SECTION: &str = "Older";

impl Sidebar {
    /// The live agent sessions of the space showing, in the order the Agents
    /// list draws them, in the view it is on.
    /// The snoozed ones come last, under "Snoozed", out of view.
    pub fn agent_outline(&self, cx: &App) -> Vec<OutlineRow> {
        let view = self.agent_list_view(cx);
        let mut out = if view.is_active() {
            self.active_outline(cx)
        } else if view.is_custom() {
            self.custom_outline(cx)
        } else {
            self.grouped_outline(cx)
        };
        let system_open = self.system_agents_open;
        let system: Vec<OutlineRow> = self
            .live_system_agents(cx)
            .into_iter()
            .map(|row| OutlineRow {
                needs_you: row.wants_attention(),
                id: row.info.id,
                depth: 0,
                section: SYSTEM_SECTION.to_string(),
                shown: system_open,
            })
            .collect();
        out.extend(system);
        out.extend(
            self.snoozed_sessions(cx)
                .into_iter()
                .map(|(id, _, _)| OutlineRow {
                    id,
                    depth: 0,
                    section: SNOOZED_SECTION.to_string(),
                    shown: false,
                    needs_you: false,
                }),
        );
        out
    }

    /// Every live session as a row, in `live_agent_order`, with what the
    /// outline needs filled in.
    fn outline_rows(&self, cx: &App) -> Vec<SessionRow> {
        let workspace = self.workspace.read(cx);
        let focused = self.focus_manager.read(cx).focused_project_id().cloned();
        let projects = &workspace.data().projects;
        self.live_agent_order(workspace, cx)
            .into_iter()
            .filter_map(|placed| {
                let p = workspace.project(&placed.id)?;
                let mut row =
                    self.live_session_row(p, p.agent_role()?, workspace, focused.as_deref(), cx);
                row.depth = placed.depth;
                row.pinned = placed.pinned;
                row.repos = okena_workspace::state::agent_links::session_repos(p, projects)
                    .into_iter()
                    .filter_map(|id| Some((id.clone(), workspace.project(&id)?.name.clone())))
                    .collect();
                Some(row)
            })
            .collect()
    }

    /// Whether the session `id` waits on you, as Next Waiting Agent judges
    /// it: its own agent or one in its panes asks something, and it is not a
    /// review its running parent takes.
    pub(super) fn session_needs_you(&self, id: &str, cx: &App) -> bool {
        let workspace = self.workspace.read(cx);
        let Some((p, role)) = workspace
            .project(id)
            .and_then(|p| Some((p, p.agent_role()?)))
        else {
            return false;
        };
        let parent_takes = p
            .started_by
            .as_deref()
            .and_then(|id| workspace.project(id))
            .filter(|parent| !parent.is_closed())
            .and_then(|parent| Some((parent, parent.agent_role()?)))
            .is_some_and(|(parent, role)| {
                agent_groups::parent_takes_reports(
                    self.live_session_row(parent, role, workspace, None, cx).card,
                )
            });
        self.live_session_row(p, role, workspace, None, cx)
            .tier_for_you(parent_takes)
            == AgentTier::NeedsYou
    }

    /// The project-grouped view: the orchestrators tied to no repo on top,
    /// then the group of the session on screen under "Open", then a heading
    /// per project (in the window's order, no-project last), each with its orchestrator,
    /// its pinned groups, then the rest.
    fn grouped_outline(&self, cx: &App) -> Vec<OutlineRow> {
        let rows = self.outline_rows(cx);
        let folds: HashSet<String> = self
            .sidebar_tree(cx)
            .map(|tree| tree.collapsed_agent_groups.clone())
            .unwrap_or_default();

        struct Bucket {
            id: Option<String>,
            name: String,
            lead: Vec<Placed>,
            pinned: Vec<Placed>,
            rest: Vec<Placed>,
        }
        let mut top: Vec<Placed> = Vec::new();
        let mut open: Vec<Placed> = Vec::new();
        let mut buckets: Vec<Bucket> = Vec::new();
        let mut i = 0;
        while i < rows.len() {
            let root = &rows[i];
            let (placed, used) = self.outline_group(&rows[i..], false, true, &folds, cx);
            let used = used.max(1);
            let repo = root.repos.first().cloned();
            let has_focus = rows[i..i + used].iter().any(|row| row.focused);
            i += used;
            if root.orchestrator && repo.is_none() {
                top.extend(placed);
                continue;
            }
            // Out of its project, on top, like the list draws it.
            let by_hand = self.section_sort(repo.as_ref().map_or("", |(id, _)| id), cx)
                == AgentSortMode::Custom;
            if !root.orchestrator && has_focus && !by_hand {
                open.extend(placed);
                continue;
            }
            let id = repo.as_ref().map(|(id, _)| id.clone());
            let at = match buckets.iter().position(|b| b.id == id) {
                Some(at) => at,
                None => {
                    buckets.push(Bucket {
                        id,
                        name: repo.map_or_else(|| "No project".to_string(), |(_, name)| name),
                        lead: Vec::new(),
                        pinned: Vec::new(),
                        rest: Vec::new(),
                    });
                    buckets.len() - 1
                }
            };
            let bucket = &mut buckets[at];
            let into = if root.orchestrator {
                &mut bucket.lead
            } else if root.pinned {
                &mut bucket.pinned
            } else {
                &mut bucket.rest
            };
            into.extend(placed);
        }
        self.sort_sections(&mut buckets, |b| (b.id.as_deref(), &b.name), cx);

        let row = |placed: Placed, section: &str, shown: bool| OutlineRow {
            id: placed.id,
            depth: placed.depth,
            section: section.to_string(),
            shown: shown && placed.shown,
            needs_you: placed.needs_you,
        };
        let mut out: Vec<OutlineRow> = top.into_iter().map(|p| row(p, TOP_SECTION, true)).collect();
        out.extend(open.into_iter().map(|p| row(p, OPEN_SECTION, true)));
        for bucket in buckets {
            let folded = folds.contains(&format!("project:{}", bucket.id.as_deref().unwrap_or("")));
            let name = bucket.name;
            out.extend(
                bucket
                    .lead
                    .into_iter()
                    .chain(bucket.pinned)
                    .chain(bucket.rest)
                    .map(|p| row(p, &name, !folded)),
            );
        }
        out
    }

    /// The Custom view: every group in the user's own order, the one on
    /// screen where it was put.
    fn custom_outline(&self, cx: &App) -> Vec<OutlineRow> {
        let rows = self.outline_rows(cx);
        let folds: HashSet<String> = self
            .sidebar_tree(cx)
            .map(|tree| tree.collapsed_agent_groups.clone())
            .unwrap_or_default();
        let mut out = Vec::new();
        let mut i = 0;
        while i < rows.len() {
            let (placed, used) = self.outline_group(&rows[i..], false, true, &folds, cx);
            out.extend(placed.into_iter().map(|p| OutlineRow {
                id: p.id,
                depth: p.depth,
                section: CUSTOM_SECTION.to_string(),
                shown: p.shown,
                needs_you: p.needs_you,
            }));
            i += used.max(1);
        }
        out
    }

    /// The group whose top session is `rows[0]`, in the order its card and
    /// member lines are drawn, and how many of `rows` it took. Members the
    /// list draws are first, then the "Finished" section's, then the ones it
    /// hides, out of view. The same placing as `render_agent_subgroup`.
    fn outline_group(
        &self,
        rows: &[SessionRow],
        parent_takes: bool,
        shown: bool,
        folds: &HashSet<String>,
        cx: &App,
    ) -> (Vec<Placed>, usize) {
        let root = &rows[0];
        // Under a top session, a member's review is its parent's to take.
        let takes_below = if root.depth == 0 {
            agent_groups::parent_takes_reports(root.card)
        } else {
            parent_takes
        };
        let mut members: Vec<(Vec<Placed>, agent_groups::Member)> = Vec::new();
        let mut used = 1;
        while used < rows.len() && rows[used].depth > root.depth {
            let (placed, consumed) =
                self.outline_group(&rows[used..], takes_below, true, folds, cx);
            let consumed = consumed.max(1);
            let subtree = &rows[used..used + consumed];
            let member = agent_groups::Member {
                tier: subtree
                    .iter()
                    .map(|r| r.tier_for_you(takes_below))
                    .min()
                    .unwrap_or(AgentTier::Idle),
                with_parent: false,
                finished: subtree.iter().all(|r| r.finished),
            };
            members.push((placed, member));
            used += consumed;
        }
        let mut out = vec![Placed {
            id: root.info.id.clone(),
            depth: root.depth,
            shown,
            needs_you: self.session_needs_you(&root.info.id, cx),
        }];
        let infos: Vec<agent_groups::Member> = members.iter().map(|(_, m)| *m).collect();
        let folded = folds.contains(&root.info.id);
        let places =
            agent_groups::place_members(&infos, folded, self.finished_open.contains(&root.info.id));
        let (mut listed, mut finished, mut hidden) = (Vec::new(), Vec::new(), Vec::new());
        for ((placed, _), place) in members.into_iter().zip(places) {
            let (into, in_view) = match place {
                agent_groups::Place::Listed => (&mut listed, true),
                agent_groups::Place::Finished => (&mut finished, true),
                agent_groups::Place::Hidden => (&mut hidden, false),
            };
            into.extend(placed.into_iter().map(|mut p| {
                p.shown &= shown && in_view;
                p
            }));
        }
        out.extend(listed);
        out.extend(finished);
        out.extend(hidden);
        (out, used)
    }

    /// The Active view: the agents in its "Needs you" strip, most recent
    /// first; the group of the session on screen under "Open"; the other
    /// groups as its cards are ordered (busy first, then most recent, a
    /// topic's groups together) under "Recent"; then the idle ones past its
    /// cutoff, out of view. A session already listed is not listed again.
    fn active_outline(&self, cx: &App) -> Vec<OutlineRow> {
        let now = okena_ui::ago::now_millis();
        let (groups, list, open, needs_you) = self.collect_active_agents(now, cx);
        // As last drawn, while the pointer holds the list still.
        let order = if self.active_agents_order.is_empty() {
            list.rows
        } else {
            self.active_agents_order.clone()
        };
        let map = placed_map(self.workspace.read(cx).projects(), cx);
        let topic_of_session: HashMap<&str, &str> = map
            .iter()
            .flat_map(|map| map.topics.iter())
            .flat_map(|topic| {
                topic
                    .sessions
                    .iter()
                    .map(move |s| (s.as_str(), topic.id.as_str()))
            })
            .collect();
        let blocks = active_agents::gather_topics(&order, |group| {
            super::active_agents_view::topic_of_group(&groups, group, |id| {
                topic_of_session.get(id).map(|topic| topic.to_string())
            })
        });
        let blocks =
            active_agents::heads_first(blocks, |group| groups.get(group)?.first()?.part?.head());
        let (first, rest) = active_agents::open_block_first(blocks, open.as_deref());
        // A block's groups, and whether they are drawn: not in a folded topic.
        let block_groups = |block: active_agents::ActiveBlock| -> (Vec<String>, bool) {
            match block {
                active_agents::ActiveBlock::Single((_, id)) => (vec![id], true),
                active_agents::ActiveBlock::Topic { topic, rows } => (
                    rows.into_iter().map(|(_, id)| id).collect(),
                    !self.topic_folded(&topic, cx),
                ),
            }
        };
        let folds: HashSet<String> = self
            .sidebar_tree(cx)
            .map(|tree| tree.collapsed_agent_groups.clone())
            .unwrap_or_default();

        let mut seen: HashSet<String> = HashSet::new();
        let mut out: Vec<OutlineRow> = Vec::new();
        for line in &needs_you {
            if seen.insert(line.session.clone()) {
                out.push(OutlineRow {
                    id: line.session.clone(),
                    depth: 0,
                    section: NEEDS_YOU_SECTION.to_string(),
                    shown: true,
                    needs_you: true,
                });
            }
        }
        let sections = first
            .into_iter()
            .map(|block| (OPEN_SECTION, block))
            .chain(rest.into_iter().map(|block| (RECENT_SECTION, block)));
        for (section, block) in sections {
            let (roots, drawn) = block_groups(block);
            for root in roots {
                let Some(rows) = groups.get(&root).filter(|rows| !rows.is_empty()) else {
                    continue;
                };
                let (placed, _) = self.outline_group(rows, false, drawn, &folds, cx);
                for p in placed {
                    if seen.insert(p.id.clone()) {
                        out.push(OutlineRow {
                            id: p.id,
                            depth: p.depth,
                            section: section.to_string(),
                            shown: p.shown,
                            needs_you: p.needs_you,
                        });
                    }
                }
            }
        }
        let workspace = self.workspace.read(cx);
        for placed in self.live_agent_order(workspace, cx) {
            if seen.insert(placed.id.clone()) {
                out.push(OutlineRow {
                    needs_you: self.session_needs_you(&placed.id, cx),
                    id: placed.id,
                    depth: placed.depth,
                    section: OLDER_SECTION.to_string(),
                    shown: false,
                });
            }
        }
        out
    }
}
