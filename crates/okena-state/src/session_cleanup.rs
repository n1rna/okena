//! What a parent agent may clean up of the sessions it started.
//!
//! A coordinator, a project run's lead or the orchestrator starts sessions
//! under itself (`started_by`). Once one of them has nothing left to do it is
//! *finished*: the parent is told so by `okena_list_sessions` and may close it
//! with `okena_close_sessions`, which also removes the checkouts it worked in
//! when that loses nothing. The sidebar files finished members of a group
//! apart from the ones still going.
//!
//! Pure: the daemon reads the workspace and the git state and asks these.

use okena_core::agent_activity::AgentActivity;
use okena_core::api::PrState;
use okena_core::harness::AgentState;

use crate::ProjectData;

/// Why a session counts as finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finished {
    /// Its agent reported `done`.
    ReportedDone,
    /// Every pull request it opened is merged or closed, and its agent is
    /// not working.
    PrsLanded,
}

impl Finished {
    pub fn reason(self) -> &'static str {
        match self {
            Finished::ReportedDone => "its agent reported done",
            Finished::PrsLanded => "its pull requests are merged or closed",
        }
    }
}

/// Whether a session has nothing left to do: its agent reported done, or all
/// its pull requests (at least one) landed while the agent is not working.
/// An agent that is working, asking something or blocked is never finished.
pub fn finished(
    state: Option<AgentState>,
    activity: Option<AgentActivity>,
    prs: impl IntoIterator<Item = PrState>,
) -> Option<Finished> {
    // Working, or wanting something other than a review: not finished.
    if matches!(
        activity,
        Some(
            AgentActivity::Working
                | AgentActivity::NeedsInput
                | AgentActivity::Blocked
                | AgentActivity::Unknown
        )
    ) {
        return None;
    }
    if state == Some(AgentState::Done) {
        return Some(Finished::ReportedDone);
    }
    if matches!(
        state,
        Some(AgentState::NeedsInput | AgentState::Blocked | AgentState::Unknown)
    ) {
        return None;
    }
    let mut any = false;
    for pr in prs {
        any = true;
        if !matches!(pr, PrState::Merged | PrState::Closed) {
            return None;
        }
    }
    any.then_some(Finished::PrsLanded)
}

/// Whether no other open session works on any of `session`'s tasks. Deleting
/// a task session takes every session on its task and the task's worktrees,
/// so only then does it take nobody else's work.
pub fn alone_on_its_tasks(projects: &[ProjectData], session: &ProjectData) -> bool {
    !projects.iter().any(|p| {
        p.id != session.id
            && p.is_any_agent_session()
            && !p.is_closed()
            && session.linked_tasks().any(|t| p.works_on(&t.id.external_id))
    })
}

/// The worktree projects `session` works in: the checkout it runs in, the
/// worktrees listed under it, and the worktrees cut for its tasks. A
/// coordinator over picked tasks (`repo_ids`) owns none: those are its
/// agents'. Never a main checkout.
pub fn checkouts_of<'a>(
    projects: &'a [ProjectData],
    session: &ProjectData,
) -> Vec<&'a ProjectData> {
    let coordinator = !session.repo_ids.is_empty();
    projects
        .iter()
        .filter(|p| p.id != session.id && p.worktree_info.is_some())
        .filter(|p| {
            p.path == session.path
                || session.worktree_ids.contains(&p.id)
                || (!coordinator
                    && p.task_ref
                        .as_ref()
                        .is_some_and(|t| session.works_on(&t.id.external_id)))
        })
        .collect()
}

/// The checkouts that go when the sessions in `closing` close: those of
/// `session` that no other open session works in.
pub fn removable_checkouts<'a>(
    projects: &'a [ProjectData],
    session: &ProjectData,
    closing: &[&str],
) -> Vec<&'a ProjectData> {
    let others: Vec<&ProjectData> = projects
        .iter()
        .filter(|p| {
            p.is_any_agent_session()
                && !p.is_closed()
                && p.id != session.id
                && !closing.contains(&p.id.as_str())
        })
        .collect();
    checkouts_of(projects, session)
        .into_iter()
        .filter(|wt| {
            !others
                .iter()
                .any(|o| checkouts_of(projects, o).iter().any(|c| c.id == wt.id))
        })
        .collect()
}

/// Whether removing a checkout loses nothing: no uncommitted changes, and
/// its commits are on the remote (`unpushed` is `Some(0)`). With no remote
/// branch to compare against (`None`: deleted after the merge), a merged pull
/// request of the branch stands for it. Commits made after a merge are never
/// covered by it. The refusal says what would be lost.
pub fn safe_to_remove(dirty: bool, unpushed: Option<usize>, pr_merged: bool) -> Result<(), String> {
    if dirty {
        return Err("it has uncommitted changes".into());
    }
    match unpushed {
        Some(0) => Ok(()),
        None if pr_merged => Ok(()),
        Some(n) => Err(format!(
            "{n} commit{} not pushed",
            if n == 1 { " is" } else { "s are" }
        )),
        None => Err("its branch is not on the remote and no pull request of it was merged".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reported_done_is_finished_unless_it_works_again() {
        assert_eq!(
            finished(Some(AgentState::Done), Some(AgentActivity::Done), []),
            Some(Finished::ReportedDone)
        );
        assert_eq!(
            finished(Some(AgentState::Done), Some(AgentActivity::Working), []),
            None
        );
    }

    #[test]
    fn landed_pull_requests_finish_an_idle_agent() {
        let merged = [PrState::Merged, PrState::Closed];
        assert_eq!(
            finished(
                Some(AgentState::ReadyForReview),
                Some(AgentActivity::ReadyForReview),
                merged
            ),
            Some(Finished::PrsLanded)
        );
        assert_eq!(
            finished(
                Some(AgentState::Working),
                Some(AgentActivity::Waiting),
                [PrState::Merged]
            ),
            Some(Finished::PrsLanded)
        );
        // One still open, none at all, or an agent asking: not finished.
        assert_eq!(
            finished(
                None,
                Some(AgentActivity::Waiting),
                [PrState::Merged, PrState::Open]
            ),
            None
        );
        assert_eq!(finished(None, Some(AgentActivity::Waiting), []), None);
        assert_eq!(
            finished(Some(AgentState::NeedsInput), None, [PrState::Merged]),
            None
        );
        assert_eq!(
            finished(None, Some(AgentActivity::NeedsInput), [PrState::Merged]),
            None
        );
        assert_eq!(
            finished(
                Some(AgentState::Blocked),
                Some(AgentActivity::Blocked),
                [PrState::Merged]
            ),
            None
        );
    }

    fn session(id: &str, path: &str) -> ProjectData {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "path": path, "custom_session": "goal",
        }))
        .unwrap()
    }

    fn checkout(id: &str, path: &str) -> ProjectData {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "path": path,
            "worktree_info": {
                "parent_project_id": "repo", "main_repo_path": "/repo", "worktree_path": path,
            },
        }))
        .unwrap()
    }

    #[test]
    fn a_session_owns_the_checkout_it_runs_in_unless_another_open_one_does() {
        let a = session("a", "/wt/x");
        let b = session("b", "/wt/x");
        let wt = checkout("wt", "/wt/x");
        let other = checkout("other", "/wt/y");
        let projects = vec![a.clone(), b.clone(), wt, other];
        let ids = |v: Vec<&ProjectData>| v.into_iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(checkouts_of(&projects, &a)), vec!["wt"]);
        // `b` still works there, unless it closes too.
        assert!(removable_checkouts(&projects, &a, &["a"]).is_empty());
        assert_eq!(
            ids(removable_checkouts(&projects, &a, &["a", "b"])),
            vec!["wt"]
        );
    }

    #[test]
    fn removing_a_checkout_must_lose_nothing() {
        assert!(safe_to_remove(false, Some(0), false).is_ok());
        assert!(safe_to_remove(false, None, true).is_ok());
        assert!(
            safe_to_remove(false, Some(3), true)
                .unwrap_err()
                .contains("3 commits")
        );
        assert!(
            safe_to_remove(true, Some(0), true)
                .unwrap_err()
                .contains("uncommitted")
        );
        assert!(
            safe_to_remove(false, Some(2), false)
                .unwrap_err()
                .contains("2 commits")
        );
        assert!(safe_to_remove(false, None, false).is_err());
    }
}
