//! Agents grouped as one piece of work.
//!
//! A group is an agent session together with everything listed under it:
//! the sessions [`crate::agent_tree`] puts below it (started beside it, on
//! its task's sub-tasks, on the same task or the same OpenSpec change), and
//! the *pane agents* of each — an agent someone opened in another pane of a
//! session's window, which has its own terminal and state but no session of
//! its own.
//!
//! Pure, like `active_agents`: the sidebar gathers what it mirrors from the
//! daemon and draws these answers; the daemon uses [`split_panes`] to keep a
//! session's report on its own agent's pane.

use crate::active_agents::{ActiveAgent, AgentTier};
use okena_core::agent_activity::AgentActivity;

/// Which panes of a session run which agent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneSplit {
    /// The session's own agent: its agent pane while that runs, or — for a
    /// session with no agent pane — the first pane running an agent.
    pub lead: Option<String>,
    /// Every other pane running an agent, in layout order: the pane agents.
    pub others: Vec<String>,
}

/// Split a session's panes into its own agent and its pane agents.
///
/// `has_agent_pane` says the layout marks a pane as the session's agent;
/// `agent_pane` is that pane's terminal while it runs. A session with an agent
/// pane never takes another pane as its lead, even while its own agent is
/// stopped: a `claude` opened beside a stopped agent is a guest in the
/// window, not the session's agent. `terminals` is the layout's terminals in
/// order; `runs_agent` says which of them run an agent.
pub fn split_panes(
    has_agent_pane: bool,
    agent_pane: Option<&str>,
    terminals: &[String],
    runs_agent: impl Fn(&str) -> bool,
) -> PaneSplit {
    let mut split = PaneSplit::default();
    if has_agent_pane {
        split.lead = agent_pane.map(str::to_string);
    }
    for terminal in terminals {
        if Some(terminal.as_str()) == split.lead.as_deref() || !runs_agent(terminal) {
            continue;
        }
        if !has_agent_pane && split.lead.is_none() {
            split.lead = Some(terminal.clone());
        } else {
            split.others.push(terminal.clone());
        }
    }
    split
}

/// The session at the top of `id`'s group by who started whom: follow
/// `started_by` (as `starter_of` reads it, for live sessions only) up as far
/// as it goes. `id` itself when nothing started it. A loop in the records
/// stops at the first session seen twice.
pub fn umbrella_of(id: &str, starter_of: impl Fn(&str) -> Option<String>) -> String {
    let mut seen = vec![id.to_string()];
    let mut at = id.to_string();
    while let Some(next) = starter_of(&at) {
        if seen.contains(&next) || seen.len() > 32 {
            break;
        }
        seen.push(next.clone());
        at = next;
    }
    at
}

/// What the action that starts another agent in a session's group is called
/// there: after the work the session is on, which the new agent shares.
pub fn start_label(on_spec: bool, on_task: bool) -> &'static str {
    match (on_spec, on_task) {
        (true, _) => "New agent on this spec",
        (false, true) => "New agent on this task",
        (false, false) => "New agent beside it",
    }
}

/// A group in list order: its top session and the rest, depth-first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub root: String,
    /// Everything listed under the root, in list order, with its depth
    /// (1 for the root's own members).
    pub members: Vec<(String, usize)>,
}

/// Cut a depth-ordered list (`agent_tree` / `agent_order` order: every
/// session followed by what sits under it, one deeper) into groups.
pub fn groups_of(rows: &[(String, usize)]) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for (id, depth) in rows {
        match groups.last_mut() {
            Some(group) if *depth > 0 => group.members.push((id.clone(), *depth)),
            _ => groups.push(Group {
                root: id.clone(),
                members: Vec::new(),
            }),
        }
    }
    groups
}

/// The member that sets how a group is drawn and where it goes: the one that
/// asks most of you, the most recently active among those, the first listed
/// on a tie. `None` for no members.
pub fn lead_of(members: &[ActiveAgent]) -> Option<&ActiveAgent> {
    members.iter().enumerate().min_by(|(ia, a), (ib, b)| {
        AgentTier::of(a.activity)
            .cmp(&AgentTier::of(b.activity))
            .then_with(|| b.last_activity_at.cmp(&a.last_activity_at))
            .then_with(|| ia.cmp(ib))
    })
    .map(|(_, member)| member)
}

/// A group as one entry of the Active view: under its root's id, doing what
/// its [`lead_of`] does, last active when any member last was.
///
/// So a group lands in "Needs you" when any agent in it needs you, and is
/// never left out as quiet while one of them works. `members` includes the
/// root.
pub fn as_entry(root: &str, members: &[ActiveAgent]) -> Option<ActiveAgent> {
    let lead = lead_of(members)?;
    Some(ActiveAgent {
        id: root.to_string(),
        activity: lead.activity,
        last_activity_at: members.iter().filter_map(|m| m.last_activity_at).max(),
    })
}

/// A group as one entry of the Active view's recency order
/// (`active_agents::arrange_by_recency`): like [`as_entry`], but working
/// when any member works, which puts it with the work going on now. A
/// member that needs you does not move the group: the view lists those
/// members apart.
pub fn as_recent_entry(root: &str, members: &[ActiveAgent]) -> Option<ActiveAgent> {
    let mut entry = as_entry(root, members)?;
    if members.iter().any(|m| m.activity == AgentActivity::Working) {
        entry.activity = AgentActivity::Working;
    }
    Some(entry)
}

/// Whether a group's top session can take its members' reports: its agent
/// runs. A group whose parent is stopped has nobody to hand them to, so they
/// come to you as before.
pub fn parent_takes_reports(root: AgentActivity) -> bool {
    !matches!(root, AgentActivity::Stopped)
}

/// What a member of a group shows *you*, given whether its parent takes its
/// reports ([`parent_takes_reports`]).
///
/// A parent started its members and is briefed to review and clean up after
/// them, so a member that is ready for review is the parent's to look at:
/// to you it is waiting, and it does not put the group in "Needs you". One
/// that is blocked or asks something still comes to you: a parent cannot
/// grant a permission or always unblock a build.
pub fn shown_to_you(activity: AgentActivity, parent_takes_reports: bool) -> AgentActivity {
    match activity {
        AgentActivity::ReadyForReview if parent_takes_reports => AgentActivity::Waiting,
        other => other,
    }
}

/// One member of a group, as its fold row and fold see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Member {
    /// Its tier for you, after [`shown_to_you`].
    pub tier: AgentTier,
    /// Ready for review, with its parent to look at it.
    pub with_parent: bool,
    /// Nothing left to do (`session_cleanup::finished`): listed apart, for
    /// its parent or you to close.
    pub finished: bool,
}

/// Where a member is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Among the group's members.
    Listed,
    /// In the group's "Finished" section.
    Finished,
    /// Not drawn: the group, or its finished section, is folded.
    Hidden,
}

/// Where each member of a group goes. Open, every member is listed but the
/// finished ones, which go to their own section, shown only when
/// `finished_open`. Folded, only the members that need you stay in view: a
/// folded group is one line, and nothing you have to look at hides in it.
pub fn place_members(members: &[Member], folded: bool, finished_open: bool) -> Vec<Place> {
    members
        .iter()
        .map(|m| {
            if m.tier == AgentTier::NeedsYou {
                Place::Listed
            } else if folded {
                Place::Hidden
            } else if m.finished {
                if finished_open {
                    Place::Finished
                } else {
                    Place::Hidden
                }
            } else {
                Place::Listed
            }
        })
        .collect()
}

/// What a group's fold row says: how many agents are in it beside the top
/// one, then — of those not finished — how many need you, work, and are
/// ready for the parent's review, and how many are finished.
pub fn fold_summary(members: &[Member]) -> String {
    let count = |f: &dyn Fn(&Member) -> bool| members.iter().filter(|m| f(m)).count();
    let noun = if members.len() == 1 {
        "agent"
    } else {
        "agents"
    };
    let mut parts = vec![format!("{} {noun}", members.len())];
    let needs = count(&|m| m.tier == AgentTier::NeedsYou);
    let working = count(&|m| m.tier == AgentTier::Working);
    let ready = count(&|m| m.with_parent && !m.finished && m.tier == AgentTier::Idle);
    let finished = count(&|m| m.finished && m.tier != AgentTier::NeedsYou);
    if needs > 0 {
        parts.push(format!(
            "{needs} need{} you",
            if needs == 1 { "s" } else { "" }
        ));
    }
    if working > 0 {
        parts.push(format!("{working} working"));
    }
    if ready > 0 {
        parts.push(format!("{ready} to review"));
    }
    if finished > 0 {
        parts.push(format!("{finished} finished"));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_agent_pane_leads_and_other_agents_are_pane_agents() {
        let split = split_panes(true, Some("a"), &ids(&["x", "a", "b", "c"]), |t| t != "c");
        assert_eq!(split.lead.as_deref(), Some("a"));
        assert_eq!(split.others, ids(&["x", "b"]));
    }

    #[test]
    fn a_stopped_agent_pane_does_not_hand_its_place_to_a_guest() {
        let split = split_panes(true, None, &ids(&["x"]), |_| true);
        assert_eq!(split.lead, None);
        assert_eq!(split.others, ids(&["x"]));
    }

    #[test]
    fn without_an_agent_pane_the_first_agent_leads() {
        let split = split_panes(false, None, &ids(&["shell", "a", "b"]), |t| t != "shell");
        assert_eq!(split.lead.as_deref(), Some("a"));
        assert_eq!(split.others, ids(&["b"]));
    }

    #[test]
    fn plain_shells_are_nobodys_agents() {
        let split = split_panes(true, Some("a"), &ids(&["a", "s"]), |t| t == "a");
        assert!(split.others.is_empty());
    }

    #[test]
    fn the_umbrella_is_the_top_of_the_started_by_chain() {
        let starter = |id: &str| match id {
            "c" => Some("b".to_string()),
            "b" => Some("a".to_string()),
            _ => None,
        };
        assert_eq!(umbrella_of("c", starter), "a");
        assert_eq!(umbrella_of("a", starter), "a");
        let looped = |id: &str| match id {
            "x" => Some("y".to_string()),
            _ => Some("x".to_string()),
        };
        // Terminates; which of the two it stops at does not matter.
        assert!(["x", "y"].contains(&umbrella_of("x", looped).as_str()));
    }

    #[test]
    fn the_start_action_names_the_shared_work() {
        assert_eq!(start_label(true, true), "New agent on this spec");
        assert_eq!(start_label(false, true), "New agent on this task");
        assert_eq!(start_label(false, false), "New agent beside it");
    }

    #[test]
    fn a_depth_list_cuts_into_groups() {
        let rows = vec![
            ("a".to_string(), 0),
            ("a1".to_string(), 1),
            ("a11".to_string(), 2),
            ("b".to_string(), 0),
        ];
        let groups = groups_of(&rows);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].root, "a");
        assert_eq!(
            groups[0].members,
            vec![("a1".to_string(), 1), ("a11".to_string(), 2)]
        );
        assert!(groups[1].members.is_empty());
    }

    fn agent(id: &str, activity: AgentActivity, at: Option<u64>) -> ActiveAgent {
        ActiveAgent {
            id: id.into(),
            activity,
            last_activity_at: at,
        }
    }

    #[test]
    fn the_member_that_needs_you_leads_the_group() {
        let members = [
            agent("root", AgentActivity::Done, Some(50)),
            agent("busy", AgentActivity::Working, Some(40)),
            agent("asks", AgentActivity::NeedsInput, Some(10)),
        ];
        assert_eq!(lead_of(&members).map(|m| m.id.as_str()), Some("asks"));
        let entry = as_entry("root", &members).expect("an entry");
        assert_eq!(entry.id, "root");
        assert_eq!(entry.activity, AgentActivity::NeedsInput);
        assert_eq!(entry.last_activity_at, Some(50));
    }

    #[test]
    fn on_a_tie_the_most_recent_then_the_first_leads() {
        let members = [
            agent("a", AgentActivity::Working, Some(10)),
            agent("b", AgentActivity::Working, Some(20)),
            agent("c", AgentActivity::Working, Some(20)),
        ];
        assert_eq!(lead_of(&members).map(|m| m.id.as_str()), Some("b"));
        assert_eq!(lead_of(&[]), None);
    }

    #[test]
    fn a_working_member_keeps_a_quiet_group_in_the_active_view() {
        // The root has been idle for a week; a member works. The entry is
        // working, so the cutoff for quiet agents does not drop it.
        let members = [
            agent("root", AgentActivity::Done, Some(1)),
            agent("m", AgentActivity::Working, None),
        ];
        let entry = as_entry("root", &members).expect("an entry");
        assert_eq!(AgentTier::of(entry.activity), AgentTier::Working);
    }

    fn member(tier: AgentTier, with_parent: bool, finished: bool) -> Member {
        Member {
            tier,
            with_parent,
            finished,
        }
    }

    #[test]
    fn a_running_parent_takes_its_members_reviews_but_not_their_questions() {
        assert_eq!(
            shown_to_you(AgentActivity::ReadyForReview, true),
            AgentActivity::Waiting
        );
        for a in [
            AgentActivity::NeedsInput,
            AgentActivity::Blocked,
            AgentActivity::Unknown,
        ] {
            assert_eq!(shown_to_you(a, true), a, "{a:?}");
        }
        // A stopped parent takes nothing.
        assert!(!parent_takes_reports(AgentActivity::Stopped));
        assert_eq!(
            shown_to_you(AgentActivity::ReadyForReview, false),
            AgentActivity::ReadyForReview
        );
    }

    #[test]
    fn a_folded_group_shows_only_what_needs_you() {
        let members = [
            member(AgentTier::Idle, true, false),
            member(AgentTier::NeedsYou, false, false),
            member(AgentTier::Working, false, false),
            member(AgentTier::Idle, false, true),
        ];
        use Place::*;
        assert_eq!(
            place_members(&members, true, true),
            [Hidden, Listed, Hidden, Hidden]
        );
        assert_eq!(
            place_members(&members, false, false),
            [Listed, Listed, Listed, Hidden]
        );
        assert_eq!(
            place_members(&members, false, true),
            [Listed, Listed, Listed, Finished]
        );
    }

    #[test]
    fn the_fold_row_counts_what_is_in_the_group() {
        let members = [
            member(AgentTier::Idle, true, false),
            member(AgentTier::Idle, true, false),
            member(AgentTier::NeedsYou, false, false),
            member(AgentTier::Working, false, false),
            member(AgentTier::Idle, true, true),
            member(AgentTier::Idle, false, false),
        ];
        assert_eq!(
            fold_summary(&members),
            "6 agents · 1 needs you · 1 working · 2 to review · 1 finished"
        );
        assert_eq!(
            fold_summary(&[member(AgentTier::Idle, false, false)]),
            "1 agent"
        );
    }
}
