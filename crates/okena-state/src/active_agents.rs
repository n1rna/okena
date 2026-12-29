//! The sidebar's **Active** agents view: one flat list of agent sessions, the
//! ones that need you on top, then the busy ones, then the quiet ones — and
//! the quiet ones that have been quiet for a long time left out.
//!
//! Pure: every input is passed in (what each agent is doing, its last
//! activity, the clock), so each rule is a unit test. The sidebar gathers one
//! [`ActiveAgent`] per live session from what it already mirrors from the
//! daemon and draws [`arrange`]'s answer; [`hold_order`] keeps the rows still
//! while the pointer is over the list.
//!
//! [`AgentTier::of`] is also what the agent cards are styled by, in both the
//! Active view and the project-grouped one, so a card's look and its place in
//! the list come from one classification.
//!
//! The Projects overview's cards list a repository's agents by the same
//! tiers and the same idle cutoff, through [`pick_for_card`]: every live
//! agent, a few recent ones, the rest behind a footer.

use crate::agent_tree::Head;
use okena_core::agent_activity::AgentActivity;

/// How long a quiet agent stays in the Active view by default: a day. Long
/// enough that yesterday's work is still there in the morning, short enough
/// that last week's finished sessions are not.
pub const DEFAULT_IDLE_CUTOFF_MS: u64 = 24 * 60 * 60 * 1000;

/// How much an agent asks of you, strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AgentTier {
    /// Waiting on you: a permission prompt or a question, ready for review,
    /// blocked, or a state this build does not know.
    NeedsYou,
    /// Busy; nothing needed from you.
    Working,
    /// Sitting at its prompt, done, or not running: nothing for you.
    Idle,
}

impl AgentTier {
    /// The tier an agent doing `activity` is in.
    ///
    /// `Waiting` — a turn that ended without the agent saying why — is idle,
    /// as it is everywhere else (`AgentActivity::wants_attention`): an agent
    /// that has asked nothing has not asked you anything.
    pub const fn of(activity: AgentActivity) -> Self {
        if activity.wants_attention() {
            AgentTier::NeedsYou
        } else if matches!(activity, AgentActivity::Working) {
            AgentTier::Working
        } else {
            AgentTier::Idle
        }
    }

    /// The section header the Active view puts above the tier.
    pub const fn label(self) -> &'static str {
        match self {
            AgentTier::NeedsYou => "Needs you",
            AgentTier::Working => "Working",
            AgentTier::Idle => "Recent",
        }
    }
}

/// One live agent session's inputs to the Active view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveAgent {
    pub id: String,
    pub activity: AgentActivity,
    /// Unix millis of its last meaningful activity; `None` when none was ever
    /// recorded.
    pub last_activity_at: Option<u64>,
}

/// The Active view's rows, and how many quiet agents it left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActiveList {
    /// In display order, each with its tier.
    pub rows: Vec<(AgentTier, String)>,
    /// Idle agents left out for having been quiet longer than the cutoff.
    pub hidden: usize,
}

/// Whether `agent` is left out of the list: an idle one last active more than
/// `cutoff_ms` before `now`.
///
/// Only idle agents are ever left out: one that needs you or is working is
/// what the view is for, however long ago it last stamped activity. An idle
/// agent with no recorded activity is kept, since nothing says it is old.
pub fn is_stale(agent: &ActiveAgent, now: u64, cutoff_ms: u64) -> bool {
    AgentTier::of(agent.activity) == AgentTier::Idle
        && agent
            .last_activity_at
            .is_some_and(|at| now.saturating_sub(at) > cutoff_ms)
}

/// Order `agents` for the Active view: by tier, then most recent activity
/// first (no activity last), then by id so equal agents never swap.
///
/// With `show_all` off, idle agents quiet for longer than `cutoff_ms` are
/// left out and counted in [`ActiveList::hidden`].
pub fn arrange(agents: Vec<ActiveAgent>, now: u64, cutoff_ms: u64, show_all: bool) -> ActiveList {
    arrange_keeping(agents, now, cutoff_ms, show_all, None)
}

/// [`arrange`], never leaving out the agent `keep`: the one open in the main
/// area, which the view lists however long it has been quiet.
pub fn arrange_keeping(
    agents: Vec<ActiveAgent>,
    now: u64,
    cutoff_ms: u64,
    show_all: bool,
    keep: Option<&str>,
) -> ActiveList {
    let (mut kept, hidden) = leave_out_stale(agents, now, cutoff_ms, show_all, keep);
    kept.sort_by(|(ta, a), (tb, b)| {
        ta.cmp(tb)
            // Larger (more recent) first; `None` is smallest, so last.
            .then_with(|| b.last_activity_at.cmp(&a.last_activity_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    ActiveList {
        rows: kept.into_iter().map(|(tier, a)| (tier, a.id)).collect(),
        hidden,
    }
}

/// The agents of `agents` to list, each with its tier, and how many quiet
/// ones were left out; `keep` never is.
fn leave_out_stale(
    agents: Vec<ActiveAgent>,
    now: u64,
    cutoff_ms: u64,
    show_all: bool,
    keep: Option<&str>,
) -> (Vec<(AgentTier, ActiveAgent)>, usize) {
    let mut hidden = 0;
    let mut kept = Vec::new();
    for agent in agents {
        if !show_all && keep != Some(agent.id.as_str()) && is_stale(&agent, now, cutoff_ms) {
            hidden += 1;
            continue;
        }
        kept.push((AgentTier::of(agent.activity), agent));
    }
    (kept, hidden)
}

/// Order `agents` by how recently they did something: the working ones
/// first (they are active now), then the rest most recently active first,
/// whatever they wait on (no activity last), then by id so equal agents
/// never swap. Leaves out quiet agents like [`arrange_keeping`], never `keep`.
///
/// What the sidebar's Active view lists by. An agent that needs you is not
/// moved up for it: the view lists those apart, in its "Needs you" strip,
/// so a review left for days does not push down the work going on now.
pub fn arrange_by_recency(
    agents: Vec<ActiveAgent>,
    now: u64,
    cutoff_ms: u64,
    show_all: bool,
    keep: Option<&str>,
) -> ActiveList {
    let (mut kept, hidden) = leave_out_stale(agents, now, cutoff_ms, show_all, keep);
    let busy = |tier: &AgentTier| *tier == AgentTier::Working;
    kept.sort_by(|(ta, a), (tb, b)| {
        busy(tb)
            .cmp(&busy(ta))
            .then_with(|| b.last_activity_at.cmp(&a.last_activity_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    ActiveList {
        rows: kept.into_iter().map(|(tier, a)| (tier, a.id)).collect(),
        hidden,
    }
}

/// The order to draw: `fresh` normally, or — while `hold` is set because the
/// pointer is over the list — the `previous` order, so no row moves away from
/// under the cursor.
///
/// While holding, a row keeps the place and the section it had; one that has
/// gone (closed, moved to another space) is dropped, and one that is new is
/// appended after the held rows in its fresh order. Rows are restyled live
/// all the same: only their places wait for the pointer to leave.
pub fn hold_order(
    previous: &[(AgentTier, String)],
    fresh: &[(AgentTier, String)],
    hold: bool,
) -> Vec<(AgentTier, String)> {
    if !hold || previous.is_empty() {
        return fresh.to_vec();
    }
    let mut out: Vec<(AgentTier, String)> = previous
        .iter()
        .filter(|(_, id)| fresh.iter().any(|(_, f)| f == id))
        .cloned()
        .collect();
    for row in fresh {
        if !previous.iter().any(|(_, id)| *id == row.1) {
            out.push(row.clone());
        }
    }
    out
}

/// A stretch of the Active view: one group on its own, or the groups on one
/// topic of the fleet curator's map, drawn together under its heading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActiveBlock {
    Single(ActiveRow),
    Topic { topic: String, rows: Vec<ActiveRow> },
}

/// `order` with the groups the curator put on one topic drawn together:
/// where the topic's first group is, the others follow it out of their
/// places, in their order. A topic with one group listed stays a single row,
/// a heading over one card says nothing the card does not. `topic_of` is a
/// group's topic by its id, `None` for one the map does not place.
pub fn gather_topics(
    order: &[ActiveRow],
    topic_of: impl Fn(&str) -> Option<String>,
) -> Vec<ActiveBlock> {
    let topics: Vec<Option<String>> = order.iter().map(|(_, id)| topic_of(id)).collect();
    let mut blocks: Vec<ActiveBlock> = Vec::new();
    let mut done = vec![false; order.len()];
    for i in 0..order.len() {
        if done[i] {
            continue;
        }
        done[i] = true;
        let Some(topic) = &topics[i] else {
            blocks.push(ActiveBlock::Single(order[i].clone()));
            continue;
        };
        let mut rows = vec![order[i].clone()];
        for j in i + 1..order.len() {
            if !done[j] && topics[j].as_ref() == Some(topic) {
                done[j] = true;
                rows.push(order[j].clone());
            }
        }
        blocks.push(if rows.len() == 1 {
            ActiveBlock::Single(rows.remove(0))
        } else {
            ActiveBlock::Topic {
                topic: topic.clone(),
                rows,
            }
        });
    }
    blocks
}

/// `blocks` with the groups that lead a topic first in it, by `head_of` a
/// group's top session: the spec agent, then the builder, then the rest in
/// their order.
pub fn heads_first(
    mut blocks: Vec<ActiveBlock>,
    head_of: impl Fn(&str) -> Option<Head>,
) -> Vec<ActiveBlock> {
    for block in &mut blocks {
        if let ActiveBlock::Topic { rows, .. } = block {
            rows.sort_by_key(|(_, id)| {
                let head = head_of(id);
                (head.is_none(), head)
            });
        }
    }
    blocks
}

/// `blocks` with the one holding the group `open` (the agent open in the
/// main area) taken out and returned apart, for the view to draw first: a
/// topic comes along whole, so the agents on the same work stay beside the
/// one you are looking at.
pub fn open_block_first(
    blocks: Vec<ActiveBlock>,
    open: Option<&str>,
) -> (Option<ActiveBlock>, Vec<ActiveBlock>) {
    let holds = |block: &ActiveBlock| match block {
        ActiveBlock::Single((_, id)) => Some(id.as_str()) == open,
        ActiveBlock::Topic { rows, .. } => rows.iter().any(|(_, id)| Some(id.as_str()) == open),
    };
    let mut rest = blocks;
    let first = rest.iter().position(holds).map(|at| rest.remove(at));
    (first, rest)
}

/// A row of the Active view: its tier and its group's id.
pub type ActiveRow = (AgentTier, String);

/// Most agents that are no longer live a Projects overview card lists
/// outright; older ones wait behind the card's "older agents" footer.
pub const CARD_RECENT_CAP: usize = 5;

/// Whether an agent doing `activity` is live: it needs you, it is working,
/// or it sits at its prompt waiting for a next turn. Done and stopped
/// sessions are not.
pub const fn is_live(activity: AgentActivity) -> bool {
    !matches!(AgentTier::of(activity), AgentTier::Idle)
        || matches!(activity, AgentActivity::Waiting)
}

/// What a Projects overview card lists of a repository's agents.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CardAgents {
    /// Listed outright, in display order: every live agent, then the most
    /// recent of the rest.
    pub shown: Vec<String>,
    /// Behind the footer, most recent first (never active last).
    pub older: Vec<String>,
}

/// Split a card's agents into the ones it lists and the older ones.
///
/// Every live agent ([`is_live`]) is listed, however long ago it last
/// stamped activity: the ones that need you first, then the working ones,
/// then the ones waiting at their prompt. After them come agents that are no
/// longer live but were active within `cutoff_ms` of `now`, most recent
/// first, at most `cap` of them. Everything else is older: quiet for longer
/// than the cutoff, never stamped any activity, or past the cap.
pub fn pick_for_card(agents: Vec<ActiveAgent>, now: u64, cutoff_ms: u64, cap: usize) -> CardAgents {
    let live_rank = |a: AgentActivity| match AgentTier::of(a) {
        AgentTier::NeedsYou => 0,
        AgentTier::Working => 1,
        AgentTier::Idle => 2,
    };
    let by_recency = |a: &ActiveAgent, b: &ActiveAgent| {
        b.last_activity_at
            .cmp(&a.last_activity_at)
            .then_with(|| a.id.cmp(&b.id))
    };
    let (mut live, rest): (Vec<ActiveAgent>, Vec<ActiveAgent>) =
        agents.into_iter().partition(|a| is_live(a.activity));
    live.sort_by(|a, b| {
        live_rank(a.activity)
            .cmp(&live_rank(b.activity))
            .then_with(|| by_recency(a, b))
    });
    let (mut recent, mut older): (Vec<ActiveAgent>, Vec<ActiveAgent>) =
        rest.into_iter().partition(|a| {
            a.last_activity_at
                .is_some_and(|at| now.saturating_sub(at) <= cutoff_ms)
        });
    recent.sort_by(by_recency);
    older.extend(recent.drain(cap.min(recent.len())..));
    older.sort_by(by_recency);
    CardAgents {
        shown: live.into_iter().chain(recent).map(|a| a.id).collect(),
        older: older.into_iter().map(|a| a.id).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 60 * 60 * 1000;
    const NOW: u64 = 1_000 * HOUR;

    fn agent(id: &str, activity: AgentActivity, at: Option<u64>) -> ActiveAgent {
        ActiveAgent {
            id: id.to_string(),
            activity,
            last_activity_at: at,
        }
    }

    fn ids(list: &[(AgentTier, String)]) -> Vec<&str> {
        list.iter().map(|(_, id)| id.as_str()).collect()
    }

    fn card(agents: Vec<ActiveAgent>, cap: usize) -> CardAgents {
        pick_for_card(agents, NOW, DEFAULT_IDLE_CUTOFF_MS, cap)
    }

    #[test]
    fn a_card_lists_every_live_agent_however_old() {
        let old = Some(NOW - 1000 * HOUR);
        let picked = card(
            vec![
                agent("asks", AgentActivity::NeedsInput, old),
                agent("busy", AgentActivity::Working, None),
                agent("prompt", AgentActivity::Waiting, old),
            ],
            0,
        );
        assert_eq!(picked.shown, ["asks", "busy", "prompt"]);
        assert!(picked.older.is_empty());
    }

    #[test]
    fn a_card_lists_quiet_agents_only_within_the_window() {
        let picked = card(
            vec![
                agent("today", AgentActivity::Stopped, Some(NOW - HOUR)),
                agent("edge", AgentActivity::Done, Some(NOW - 24 * HOUR)),
                agent("last-week", AgentActivity::Stopped, Some(NOW - 7 * 24 * HOUR)),
                agent("never", AgentActivity::Stopped, None),
            ],
            CARD_RECENT_CAP,
        );
        assert_eq!(picked.shown, ["today", "edge"]);
        assert_eq!(picked.older, ["last-week", "never"]);
    }

    #[test]
    fn a_card_caps_recent_agents_and_counts_the_rest_as_older() {
        let agents = (0..8)
            .map(|i| agent(&format!("s{i}"), AgentActivity::Stopped, Some(NOW - i * HOUR)))
            .chain([agent("old", AgentActivity::Stopped, Some(NOW - 100 * HOUR))])
            .collect();
        let picked = card(agents, 5);
        assert_eq!(picked.shown, ["s0", "s1", "s2", "s3", "s4"]);
        // Past the cap, then past the window, most recent first.
        assert_eq!(picked.older, ["s5", "s6", "s7", "old"]);
    }

    #[test]
    fn a_card_orders_needs_you_then_working_then_waiting_then_recent() {
        let picked = card(
            vec![
                agent("recent", AgentActivity::Done, Some(NOW)),
                agent("prompt", AgentActivity::Waiting, Some(NOW)),
                agent("busy-old", AgentActivity::Working, Some(NOW - 2 * HOUR)),
                agent("busy-new", AgentActivity::Working, Some(NOW - HOUR)),
                agent("blocked", AgentActivity::Blocked, Some(NOW - 3 * HOUR)),
            ],
            CARD_RECENT_CAP,
        );
        assert_eq!(
            picked.shown,
            ["blocked", "busy-new", "busy-old", "prompt", "recent"]
        );
    }

    #[test]
    fn a_card_with_only_old_agents_lists_none() {
        let picked = card(
            vec![
                agent("a", AgentActivity::Stopped, Some(NOW - 48 * HOUR)),
                agent("b", AgentActivity::Done, Some(NOW - 30 * HOUR)),
            ],
            CARD_RECENT_CAP,
        );
        assert!(picked.shown.is_empty());
        assert_eq!(picked.older, ["b", "a"]);
    }

    #[test]
    fn every_state_falls_in_one_tier() {
        use AgentActivity::*;
        for a in [NeedsInput, ReadyForReview, Blocked, Unknown] {
            assert_eq!(AgentTier::of(a), AgentTier::NeedsYou, "{a:?}");
        }
        assert_eq!(AgentTier::of(Working), AgentTier::Working);
        for a in [Waiting, Done, Stopped] {
            assert_eq!(AgentTier::of(a), AgentTier::Idle, "{a:?}");
        }
    }

    #[test]
    fn needs_you_outranks_working_outranks_idle() {
        let list = arrange(
            vec![
                agent("idle", AgentActivity::Done, Some(NOW)),
                agent("busy", AgentActivity::Working, Some(NOW - HOUR)),
                agent("asks", AgentActivity::NeedsInput, Some(NOW - 2 * HOUR)),
            ],
            NOW,
            DEFAULT_IDLE_CUTOFF_MS,
            false,
        );
        assert_eq!(ids(&list.rows), vec!["asks", "busy", "idle"]);
        assert_eq!(
            list.rows.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
            vec![AgentTier::NeedsYou, AgentTier::Working, AgentTier::Idle]
        );
    }

    #[test]
    fn within_a_tier_most_recent_first_and_never_active_last() {
        let list = arrange(
            vec![
                agent("old", AgentActivity::Blocked, Some(NOW - 3 * HOUR)),
                agent("never", AgentActivity::NeedsInput, None),
                agent("new", AgentActivity::ReadyForReview, Some(NOW - HOUR)),
            ],
            NOW,
            DEFAULT_IDLE_CUTOFF_MS,
            false,
        );
        assert_eq!(ids(&list.rows), vec!["new", "old", "never"]);
    }

    #[test]
    fn equal_agents_order_by_id_so_they_never_swap() {
        let a = agent("a", AgentActivity::Working, Some(NOW));
        let b = agent("b", AgentActivity::Working, Some(NOW));
        let one = arrange(vec![b.clone(), a.clone()], NOW, DEFAULT_IDLE_CUTOFF_MS, false);
        let two = arrange(vec![a, b], NOW, DEFAULT_IDLE_CUTOFF_MS, false);
        assert_eq!(ids(&one.rows), vec!["a", "b"]);
        assert_eq!(one, two);
    }

    #[test]
    fn idle_agents_past_the_cutoff_are_hidden_and_counted() {
        let list = arrange(
            vec![
                agent("fresh", AgentActivity::Done, Some(NOW - HOUR)),
                agent("stale", AgentActivity::Stopped, Some(NOW - 25 * HOUR)),
                agent("stale2", AgentActivity::Waiting, Some(NOW - 48 * HOUR)),
            ],
            NOW,
            DEFAULT_IDLE_CUTOFF_MS,
            false,
        );
        assert_eq!(ids(&list.rows), vec!["fresh"]);
        assert_eq!(list.hidden, 2);
    }

    #[test]
    fn the_cutoff_itself_is_still_shown() {
        let at_cutoff = agent("edge", AgentActivity::Done, Some(NOW - DEFAULT_IDLE_CUTOFF_MS));
        assert!(!is_stale(&at_cutoff, NOW, DEFAULT_IDLE_CUTOFF_MS));
        let past = agent("past", AgentActivity::Done, Some(NOW - DEFAULT_IDLE_CUTOFF_MS - 1));
        assert!(is_stale(&past, NOW, DEFAULT_IDLE_CUTOFF_MS));
    }

    #[test]
    fn an_old_agent_that_needs_you_or_works_is_never_hidden() {
        let list = arrange(
            vec![
                agent("asks", AgentActivity::NeedsInput, Some(NOW - 100 * HOUR)),
                agent("busy", AgentActivity::Working, Some(NOW - 100 * HOUR)),
            ],
            NOW,
            DEFAULT_IDLE_CUTOFF_MS,
            false,
        );
        assert_eq!(ids(&list.rows), vec!["asks", "busy"]);
        assert_eq!(list.hidden, 0);
    }

    #[test]
    fn an_idle_agent_with_no_recorded_activity_is_kept() {
        let list = arrange(
            vec![agent("new", AgentActivity::Waiting, None)],
            NOW,
            DEFAULT_IDLE_CUTOFF_MS,
            false,
        );
        assert_eq!(ids(&list.rows), vec!["new"]);
    }

    #[test]
    fn show_all_keeps_the_stale_ones_in_place() {
        let list = arrange(
            vec![
                agent("stale", AgentActivity::Stopped, Some(NOW - 30 * HOUR)),
                agent("fresh", AgentActivity::Done, Some(NOW - HOUR)),
            ],
            NOW,
            DEFAULT_IDLE_CUTOFF_MS,
            true,
        );
        assert_eq!(ids(&list.rows), vec!["fresh", "stale"]);
        assert_eq!(list.hidden, 0);
    }

    #[test]
    fn empty_is_empty() {
        assert_eq!(arrange(vec![], NOW, DEFAULT_IDLE_CUTOFF_MS, false), ActiveList::default());
    }

    fn rows(list: &[(AgentTier, &str)]) -> Vec<(AgentTier, String)> {
        list.iter().map(|(t, id)| (*t, id.to_string())).collect()
    }

    #[test]
    fn without_a_hold_the_fresh_order_wins() {
        let previous = rows(&[(AgentTier::Working, "a"), (AgentTier::NeedsYou, "b")]);
        let fresh = rows(&[(AgentTier::NeedsYou, "b"), (AgentTier::Working, "a")]);
        assert_eq!(hold_order(&previous, &fresh, false), fresh);
    }

    #[test]
    fn a_hold_keeps_rows_where_they_were() {
        // `b` started asking for input while the pointer was over the list:
        // it stays in its old place until the pointer leaves.
        let previous = rows(&[(AgentTier::Working, "a"), (AgentTier::Idle, "b")]);
        let fresh = rows(&[(AgentTier::NeedsYou, "b"), (AgentTier::Working, "a")]);
        assert_eq!(hold_order(&previous, &fresh, true), previous);
    }

    #[test]
    fn a_hold_drops_gone_rows_and_appends_new_ones() {
        let previous = rows(&[(AgentTier::Working, "a"), (AgentTier::Idle, "gone")]);
        let fresh = rows(&[
            (AgentTier::NeedsYou, "new"),
            (AgentTier::Working, "a"),
            (AgentTier::Idle, "new2"),
        ]);
        assert_eq!(
            hold_order(&previous, &fresh, true),
            rows(&[
                (AgentTier::Working, "a"),
                (AgentTier::NeedsYou, "new"),
                (AgentTier::Idle, "new2"),
            ])
        );
    }

    #[test]
    fn a_hold_with_nothing_held_yet_takes_the_fresh_order() {
        let fresh = rows(&[(AgentTier::Working, "a")]);
        assert_eq!(hold_order(&[], &fresh, true), fresh);
    }

    #[test]
    fn the_open_agent_is_never_hidden() {
        let day = DEFAULT_IDLE_CUTOFF_MS;
        let now = 10 * day;
        let agent = |id: &str, activity, at| ActiveAgent {
            id: id.into(),
            activity,
            last_activity_at: Some(at),
        };
        let agents = vec![
            agent("asks", AgentActivity::NeedsInput, now),
            agent("busy", AgentActivity::Working, now),
            agent("old", AgentActivity::Done, now - 3 * day),
        ];
        // Quiet for days: left out, unless it is the open one.
        assert_eq!(arrange(agents.clone(), now, day, false).hidden, 1);
        let list = arrange_keeping(agents, now, day, false, Some("old"));
        assert_eq!(list.hidden, 0);
    }

    #[test]
    fn by_recency_the_working_come_first_then_the_most_recent_whatever_they_wait_on() {
        let list = arrange_by_recency(
            vec![
                agent("review", AgentActivity::ReadyForReview, Some(NOW - 5 * HOUR)),
                agent("asks", AgentActivity::NeedsInput, Some(NOW - HOUR)),
                agent("done", AgentActivity::Done, Some(NOW - 2 * HOUR)),
                agent("busy", AgentActivity::Working, Some(NOW - 3 * HOUR)),
                agent("never", AgentActivity::Waiting, None),
            ],
            NOW,
            DEFAULT_IDLE_CUTOFF_MS,
            false,
            None,
        );
        assert_eq!(ids(&list.rows), vec!["busy", "asks", "done", "review", "never"]);
        // Quiet ones are left out as before, the kept one never.
        let day = DEFAULT_IDLE_CUTOFF_MS;
        let old = vec![agent("old", AgentActivity::Done, Some(NOW - 2 * day))];
        assert_eq!(arrange_by_recency(old.clone(), NOW, day, false, None).hidden, 1);
        assert_eq!(arrange_by_recency(old, NOW, day, false, Some("old")).hidden, 0);
    }

    #[test]
    fn a_topics_groups_are_drawn_together_where_its_first_one_is() {
        let row = |id: &str| (AgentTier::Idle, id.to_string());
        let order = vec![row("a"), row("b"), row("c"), row("d"), row("e")];
        let topic_of = |id: &str| match id {
            "a" | "d" => Some("spec-x".to_string()),
            "c" => Some("lonely".to_string()),
            _ => None,
        };
        assert_eq!(
            gather_topics(&order, topic_of),
            vec![
                ActiveBlock::Topic {
                    topic: "spec-x".into(),
                    rows: vec![row("a"), row("d")],
                },
                ActiveBlock::Single(row("b")),
                // Alone on its topic: no heading over one card.
                ActiveBlock::Single(row("c")),
                ActiveBlock::Single(row("e")),
            ]
        );
        // No map: the order as it was.
        let plain: Vec<ActiveBlock> = order.iter().cloned().map(ActiveBlock::Single).collect();
        assert_eq!(gather_topics(&order, |_| None), plain);

        // A topic's spec agent and builder are first in it.
        let blocks = super::heads_first(gather_topics(&order, |_| Some("t".into())), |id| {
            use crate::agent_tree::Head;
            match id == order[1].1 {
                true => Some(Head::Builder),
                false => (id == order[2].1).then_some(Head::Spec),
            }
        });
        let ActiveBlock::Topic { rows, .. } = &blocks[0] else {
            panic!("one topic");
        };
        assert_eq!(rows[..3], [order[2].clone(), order[1].clone(), order[0].clone()]);
    }

    #[test]
    fn the_open_agent_brings_its_whole_topic_first() {
        let row = |id: &str| (AgentTier::Idle, id.to_string());
        let topic = ActiveBlock::Topic {
            topic: "t".into(),
            rows: vec![row("a"), row("b")],
        };
        let blocks = vec![ActiveBlock::Single(row("x")), topic.clone(), ActiveBlock::Single(row("y"))];
        let (first, rest) = open_block_first(blocks.clone(), Some("b"));
        assert_eq!(first, Some(topic));
        assert_eq!(rest, vec![ActiveBlock::Single(row("x")), ActiveBlock::Single(row("y"))]);
        let (first, rest) = open_block_first(blocks.clone(), None);
        assert_eq!((first, rest), (None, blocks));
    }
}
