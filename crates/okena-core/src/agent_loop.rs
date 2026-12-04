//! A loop: okena carrying an agent session's pull request to a goal.
//!
//! The daemon's automations loop watches a looped session's PR and wakes its
//! agent when something new needs it (red CI, review threads, conflicts). What
//! a client is shown of that is [`AgentLoop`], on the session; the
//! supervisor's own bookkeeping stays in the daemon. See
//! `docs/reference/automations.md#loops`.

use serde::{Deserialize, Serialize};

/// Where a loop stops.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopGoal {
    /// Approved, CI green, no unresolved review threads.
    #[default]
    Reviewed,
    /// Merged on GitHub. Auto-merge is armed and reviewers are chased.
    Merged,
}

impl LoopGoal {
    pub const fn label(self) -> &'static str {
        match self {
            LoopGoal::Reviewed => "reviewed",
            LoopGoal::Merged => "merged",
        }
    }

    /// `reviewed` or `merged`, any case.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "reviewed" | "review" => Some(LoopGoal::Reviewed),
            "merged" | "merge" => Some(LoopGoal::Merged),
            _ => None,
        }
    }
}

/// How far a loop has got. The last four end it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopPhase {
    /// No pull request yet.
    #[default]
    Implementing,
    /// A pull request, but CI has not finished on it yet.
    PrOpen,
    /// CI has reported; working through failures and reviews.
    CiAndReviews,
    /// `reviewed` reached.
    Done,
    /// The PR merged.
    Merged,
    /// Ended without reaching the goal: budget spent, PR closed unmerged.
    Failed,
    /// Stopped by a person, or the session went away.
    Cancelled,
}

impl LoopPhase {
    pub const fn is_finished(self) -> bool {
        matches!(
            self,
            LoopPhase::Done | LoopPhase::Merged | LoopPhase::Failed | LoopPhase::Cancelled
        )
    }

    pub const fn label(self) -> &'static str {
        match self {
            LoopPhase::Implementing => "implementing",
            LoopPhase::PrOpen => "PR open",
            LoopPhase::CiAndReviews => "CI + reviews",
            LoopPhase::Done => "done",
            LoopPhase::Merged => "merged",
            LoopPhase::Failed => "failed",
            LoopPhase::Cancelled => "cancelled",
        }
    }
}

/// What a session's card shows of its loop. Written by the daemon only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentLoop {
    pub goal: LoopGoal,
    pub phase: LoopPhase,
    /// Nudges sent to the agent, against `max_nudges`.
    #[serde(default)]
    pub nudges: u32,
    #[serde(default)]
    pub max_nudges: u32,
    /// Who the loop is waiting on while nothing is for the agent: `ci`,
    /// `reviewer`, `merge`, or `agent`. `None` once it has ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<String>,
    /// Why it ended, or what it last did, in a few words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The PR it follows, once found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
}
