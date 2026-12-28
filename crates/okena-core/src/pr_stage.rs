//! Where an agent session's pull requests stand, in one word for its card.
//!
//! Read from the same list the session panel shows (`crate::session_assets`)
//! and the session's loop, so a card and the panel cannot disagree. It only
//! indicates: nothing is ordered, moved or closed by it.

use crate::agent_loop::{AgentLoop, LoopGoal};
use crate::api::{CiStatus, MergeState, PrInfo, PrState, ReviewDecision};
use crate::session_assets::SessionAsset;

/// How far the session's pull requests have got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PrStage {
    /// Open, with something left for the agent or CI: a draft, failing or
    /// running checks, conflicts, changes asked for, open review threads.
    Open,
    /// Nothing left for the agent: yours to review or merge.
    Ready,
    /// A loop is carrying it until it is merged.
    Looping,
    /// In GitHub's merge queue.
    Queued,
    /// Every pull request landed, at least one of them merged.
    Merged,
}

impl PrStage {
    pub const fn label(self) -> &'static str {
        match self {
            PrStage::Open => "PR open",
            PrStage::Ready => "PR ready for you",
            PrStage::Looping => "looping until merged",
            PrStage::Queued => "in the merge queue",
            PrStage::Merged => "merged",
        }
    }
}

/// The stage, and the pull requests it is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrProgress {
    pub stage: PrStage,
    /// Their numbers, as listed. Empty while a loop has no PR yet.
    pub numbers: Vec<u32>,
}

/// Where the session's pull requests stand. `None` without any, and when
/// all were closed unmerged.
///
/// Several count together, by the one with the most left to do: a session is
/// queued, ready or merged only when none of its PRs lags behind that.
pub fn pr_progress(assets: &[SessionAsset], looped: Option<&AgentLoop>) -> Option<PrProgress> {
    let prs: Vec<(&PrInfo, Option<CiStatus>)> = assets
        .iter()
        .filter_map(|a| Some((a.pr.as_ref()?, a.ci.as_ref().map(|ci| ci.status.clone()))))
        .collect();
    let open: Vec<_> = prs
        .iter()
        .filter(|(pr, _)| matches!(pr.state, PrState::Open | PrState::Draft))
        .collect();
    let numbers = |prs: &[&(&PrInfo, Option<CiStatus>)]| prs.iter().map(|(pr, _)| pr.number).collect();
    let looping = looped.is_some_and(|l| l.goal == LoopGoal::Merged && !l.phase.is_finished());

    if open.is_empty() {
        let merged: Vec<_> = prs.iter().filter(|(pr, _)| pr.state == PrState::Merged).collect();
        // The loop's own PR can be merged a tick before the loop says so.
        return match (merged.is_empty(), looping) {
            (false, _) => Some(PrProgress { stage: PrStage::Merged, numbers: numbers(&merged) }),
            (true, true) => Some(PrProgress { stage: PrStage::Looping, numbers: Vec::new() }),
            (true, false) => None,
        };
    }
    let stage = if open.iter().all(|(pr, _)| pr.merge_queue.is_some()) {
        PrStage::Queued
    } else if looping {
        PrStage::Looping
    } else if open.iter().all(|(pr, ci)| pr.merge_queue.is_some() || is_ready(pr, ci.as_ref())) {
        PrStage::Ready
    } else {
        PrStage::Open
    };
    Some(PrProgress { stage, numbers: numbers(&open) })
}

/// Nothing left for the agent on this PR. What okena could not read is never
/// taken as fine: unknown mergeability is not ready.
fn is_ready(pr: &PrInfo, ci: Option<&CiStatus>) -> bool {
    pr.state == PrState::Open
        && matches!(ci, None | Some(CiStatus::Success))
        && pr.readiness.as_ref().is_some_and(|r| {
            matches!(r.merge_state, MergeState::Clean | MergeState::Behind)
                && r.review_decision != Some(ReviewDecision::ChangesRequested)
                && r.unresolved_threads == 0
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_loop::LoopPhase;

    fn pr(number: u32, more: serde_json::Value) -> SessionAsset {
        let mut json = serde_json::json!({
            "url": "u", "state": "Open", "number": number,
            "readiness": { "merge_state": "clean" },
        });
        for (key, value) in more.as_object().unwrap() {
            json[key] = value.clone();
        }
        SessionAsset { pr: Some(serde_json::from_value(json).unwrap()), ..Default::default() }
    }

    fn stage(assets: &[SessionAsset], looped: Option<&AgentLoop>) -> Option<PrStage> {
        pr_progress(assets, looped).map(|p| p.stage)
    }

    fn queued() -> serde_json::Value {
        serde_json::json!({ "merge_queue": { "position": 1, "state": "Queued" } })
    }

    #[test]
    fn a_pr_with_nothing_left_for_the_agent_is_ready() {
        assert_eq!(stage(&[pr(1, serde_json::json!({}))], None), Some(PrStage::Ready));
        for left in [
            serde_json::json!({ "state": "Draft" }),
            serde_json::json!({ "readiness": null }),
            serde_json::json!({ "readiness": { "merge_state": "conflicting" } }),
            serde_json::json!({ "readiness": { "merge_state": "unknown" } }),
            serde_json::json!({ "readiness": { "merge_state": "clean", "unresolved_threads": 1 } }),
            serde_json::json!({
                "readiness": { "merge_state": "clean", "review_decision": "changes_requested" }
            }),
        ] {
            assert_eq!(stage(&[pr(1, left.clone())], None), Some(PrStage::Open), "{left}");
        }
    }

    #[test]
    fn checks_running_or_failing_are_not_ready() {
        for status in [CiStatus::Pending, CiStatus::Failure] {
            let mut asset = pr(1, serde_json::json!({}));
            asset.ci = Some(crate::api::CiCheckSummary {
                status,
                passed: 0,
                failed: 0,
                pending: 0,
                total: 1,
                checks: Vec::new(),
            });
            assert_eq!(stage(&[asset], None), Some(PrStage::Open));
        }
    }

    #[test]
    fn a_running_merge_loop_shows_until_the_pr_is_queued_or_merged() {
        let looped = AgentLoop { goal: LoopGoal::Merged, ..Default::default() };
        assert_eq!(stage(&[], Some(&looped)), Some(PrStage::Looping), "before its PR");
        assert_eq!(stage(&[pr(1, serde_json::json!({}))], Some(&looped)), Some(PrStage::Looping));
        assert_eq!(stage(&[pr(1, queued())], Some(&looped)), Some(PrStage::Queued));
        let merged = [pr(1, serde_json::json!({ "state": "Merged" }))];
        assert_eq!(stage(&merged, Some(&looped)), Some(PrStage::Merged));

        let ended = AgentLoop { phase: LoopPhase::Cancelled, ..looped.clone() };
        assert_eq!(stage(&[pr(1, serde_json::json!({}))], Some(&ended)), Some(PrStage::Ready));
        let review = AgentLoop { goal: LoopGoal::Reviewed, ..looped };
        assert_eq!(stage(&[], Some(&review)), None);
    }

    #[test]
    fn several_prs_count_by_the_one_with_the_most_left() {
        let merged = || pr(1, serde_json::json!({ "state": "Merged" }));
        let closed = || pr(2, serde_json::json!({ "state": "Closed" }));
        assert_eq!(stage(&[merged(), closed()], None), Some(PrStage::Merged));
        assert_eq!(stage(&[closed()], None), None);
        let progress = pr_progress(&[merged(), pr(3, serde_json::json!({}))], None).unwrap();
        assert_eq!((progress.stage, progress.numbers), (PrStage::Ready, vec![3]));
        assert_eq!(
            stage(&[pr(3, queued()), pr(4, serde_json::json!({ "state": "Draft" }))], None),
            Some(PrStage::Open)
        );
    }
}
