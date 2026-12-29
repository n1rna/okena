//! What the user configures: `settings.json` → `automations` (the key keeps
//! its old name, so existing files and older clients still read it) and
//! `settings.json` → `tickets`.
//!
//! Schedules and triggers (cron and GitHub-run jobs, the Linear label intake,
//! PR auto-approve, Slack) no longer live here: they moved to cmd-twr, which
//! drives okena through the daemon's actions (ADR-0014). Their keys in an
//! existing file are ignored and dropped on the next save.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub use okena_core::agent_loop::LoopGoal;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutomationsConfig {
    /// Answer Claude's Fable-limit dialog by switching models and carrying
    /// on, so an agent nobody watches does not sit on it.
    pub fable_fallback: bool,
    /// Carrying agents' PRs through CI, review and merge.
    pub loops: LoopsConfig,
    /// The one agent per machine that sees and steers the others.
    pub orchestrator: crate::orchestrator::OrchestratorConfig,
    /// The agent that sorts every session into the fleet map.
    pub fleet_curator: crate::fleet::FleetCuratorConfig,
    /// The software factory: lines, spec owners, builders and revisions.
    pub factory: FactoryConfig,
    /// Long-lived agents kept one of each, known by a name (Jeff, Gholam).
    /// An entry with the id `orchestrator` names the orchestrator.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub residents: Vec<crate::residents::ResidentConfig>,
    /// The Linear label intake's settings, from before it moved to cmd-twr:
    /// read only for what [`TicketsConfig`] took over from it (the claim
    /// label prefix, the task connection, team → project), never written.
    #[serde(rename = "intake", skip_serializing)]
    pub legacy_intake: Option<LegacyIntake>,
}

/// `settings.automations.factory`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FactoryConfig {
    /// Off until the person turns it on, on each machine: the Fleet view,
    /// project runs and the studio are then as they are without a factory.
    pub enabled: bool,
}

impl Default for AutomationsConfig {
    fn default() -> Self {
        Self {
            fable_fallback: true,
            loops: LoopsConfig::default(),
            orchestrator: crate::orchestrator::OrchestratorConfig::default(),
            fleet_curator: crate::fleet::FleetCuratorConfig::default(),
            factory: FactoryConfig::default(),
            residents: Vec::new(),
            legacy_intake: None,
        }
    }
}

/// What a start of work on a ticket uses, whoever starts it: the Tasks pane,
/// an agent's `okena_start_work`, a project run, or cmd-twr through
/// `task_start_work`. `settings.json` → `tickets`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TicketsConfig {
    /// Claim labels are `<prefix>:running`, `<prefix>:done` and
    /// `<prefix>:failed` (ADR-0013).
    pub label_prefix: String,
    /// The task connection claims and project runs fall back to: its id.
    /// Empty is the first Linear one.
    pub connection: String,
    /// Where a team's tickets are built when nothing else says: a project id,
    /// name or path on this daemon, per team key, with `*` for any other
    /// team. Project runs read it.
    pub projects: BTreeMap<String, String>,
}

impl Default for TicketsConfig {
    fn default() -> Self {
        Self {
            label_prefix: DEFAULT_LABEL_PREFIX.into(),
            connection: String::new(),
            projects: BTreeMap::new(),
        }
    }
}

/// The claim label prefix when none is set.
pub const DEFAULT_LABEL_PREFIX: &str = "okena";

impl TicketsConfig {
    /// `<prefix>:<name>`.
    pub fn label(&self, name: &str) -> String {
        format!("{}:{name}", self.prefix())
    }

    /// The label prefix, never empty.
    pub fn prefix(&self) -> &str {
        match self.label_prefix.trim() {
            "" => DEFAULT_LABEL_PREFIX,
            p => p,
        }
    }

    /// The project for a ticket of `team`.
    pub fn project_for(&self, team: &str) -> Option<&str> {
        self.projects
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(team))
            .or_else(|| self.projects.get_key_value("*"))
            .map(|(_, v)| v.as_str())
            .filter(|v| !v.trim().is_empty())
    }

    /// Take over what the old intake settings held, for a file written
    /// before `tickets` existed. Only fields still at their default are
    /// filled, so a `tickets` written since always wins.
    pub fn adopt_legacy(&mut self, legacy: &LegacyIntake) {
        let default = Self::default();
        if self.label_prefix == default.label_prefix
            && let Some(p) = legacy.label_prefix.as_deref().map(str::trim)
            && !p.is_empty()
        {
            self.label_prefix = p.to_string();
        }
        if self.connection.is_empty()
            && let Some(c) = legacy.connection.as_deref().map(str::trim)
        {
            self.connection = c.to_string();
        }
        if self.projects.is_empty() {
            self.projects = legacy.projects.clone();
        }
    }
}

/// The part of the old `automations.intake` object `tickets` took over.
/// Everything else in it is ignored.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LegacyIntake {
    pub label_prefix: Option<String>,
    pub connection: Option<String>,
    pub projects: BTreeMap<String, String>,
}

/// The team key of a ticket key: `ENG` of `ENG-123`.
pub fn team_of(key: &str) -> &str {
    key.rsplit_once('-').map_or(key, |(team, _)| team)
}

/// The labels a finished ticket gets and loses: `<prefix>:done` or
/// `<prefix>:failed` in place of `<prefix>:running`.
pub fn outcome_labels(tickets: &TicketsConfig, done: bool) -> (Vec<String>, Vec<String>) {
    let add = tickets.label(if done { "done" } else { "failed" });
    (vec![add], vec![tickets.label("running")])
}

/// Loops: the supervisor that wakes an agent whenever its PR has something
/// new for it, until the PR is reviewed or merged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoopsConfig {
    /// Off: looped sessions are left alone, and no new loop can be set.
    pub enabled: bool,
    /// The goal of a loop set without one (`okena project loop --goal on`).
    pub default_goal: LoopGoal,
    /// An idle agent with its goal unmet is nudged after this long.
    pub stall_minutes: u32,
    /// Nudges per loop before it ends as failed. Waiting on reviewers or CI
    /// spends none.
    pub max_nudges: u32,
    pub merge: MergeConfig,
}

impl Default for LoopsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            default_goal: LoopGoal::Merged,
            stall_minutes: 20,
            max_nudges: 8,
            merge: MergeConfig::default(),
        }
    }
}

/// How a loop gets a PR reviewed and merged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MergeConfig {
    /// What auto-merge is armed with, for the `merged` goal.
    pub method: MergeMethod,
    /// GitHub logins asked to review, in turn across loops. Empty asks
    /// nobody: the PR waits for whoever GitHub or CODEOWNERS assign.
    pub reviewers: Vec<String>,
    /// Remind the reviewer after this long without a review.
    pub remind_minutes: u32,
    /// Tell you (notification and Slack) after this long without a review.
    pub escalate_minutes: u32,
    /// Ask for a review only once CI is green, so nobody reviews a red PR.
    pub wait_for_ci_before_review: bool,
}

impl Default for MergeConfig {
    fn default() -> Self {
        Self {
            method: MergeMethod::Squash,
            reviewers: Vec::new(),
            remind_minutes: 60,
            escalate_minutes: 240,
            wait_for_ci_before_review: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeMethod {
    #[default]
    Squash,
    Merge,
    Rebase,
}

impl MergeMethod {
    /// The `gh pr merge` flag.
    pub const fn flag(self) -> &'static str {
        match self {
            MergeMethod::Squash => "--squash",
            MergeMethod::Merge => "--merge",
            MergeMethod::Rebase => "--rebase",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tickets_find_a_teams_project() {
        let mut t = TicketsConfig::default();
        t.projects.insert("NAN".into(), "nance".into());
        t.projects.insert("*".into(), "other".into());
        assert_eq!(t.project_for("nan"), Some("nance"));
        assert_eq!(t.project_for("QBL"), Some("other"));
        assert_eq!(t.label("running"), "okena:running");
        t.label_prefix = "  ".into();
        assert_eq!(t.prefix(), "okena");
        assert_eq!(team_of("ENG-12"), "ENG");
    }

    #[test]
    fn loops_read_from_minimal_json() {
        let c: AutomationsConfig = serde_json::from_value(serde_json::json!({
            "loops": { "merge": { "method": "rebase", "reviewers": ["alice"] } },
        }))
        .unwrap();
        assert!(c.loops.enabled);
        assert_eq!(c.loops.stall_minutes, 20);
        assert_eq!(c.loops.max_nudges, 8);
        assert_eq!(c.loops.merge.method.flag(), "--rebase");
        assert_eq!(c.loops.merge.remind_minutes, 60);
        assert!(c.loops.merge.wait_for_ci_before_review);
    }

    /// A file from before schedules and triggers moved to cmd-twr still
    /// loads: what is kept reads as before, the rest is ignored and not
    /// written back, and the intake's prefix, connection and projects are
    /// there for `tickets` to take over.
    #[test]
    fn an_old_automations_object_loads_and_drops_what_moved_out() {
        let c: AutomationsConfig = serde_json::from_value(serde_json::json!({
            "enabled": true,
            "jobs": [ { "name": "x", "trigger": { "kind": "schedule", "cron": "@daily" },
                        "run": { "kind": "prompt", "prompt": "hi" }, "loop": "reviewed" } ],
            "intake": { "enabled": true, "label_prefix": "bot", "connection": "lin-1",
                        "projects": { "NAN": "nance" }, "triggers": [ { "name": "build" } ] },
            "auto_approve": { "enabled": true, "authors": ["alice"] },
            "slack": { "channel": "C1", "events": { "approved": true } },
            "main_pull": { "enabled": true },
            "fable_fallback": false,
            "orchestrator": { "enabled": true },
            "loops": { "stall_minutes": 5 },
        }))
        .unwrap();
        assert!(!c.fable_fallback);
        assert!(c.orchestrator.enabled);
        assert_eq!(c.loops.stall_minutes, 5);
        let legacy = c.legacy_intake.clone().expect("the old intake is read");
        let mut t = TicketsConfig::default();
        t.adopt_legacy(&legacy);
        assert_eq!(t.label_prefix, "bot");
        assert_eq!(t.connection, "lin-1");
        assert_eq!(t.project_for("NAN"), Some("nance"));
        let back = serde_json::to_value(&c).unwrap();
        for gone in [
            "enabled",
            "jobs",
            "intake",
            "auto_approve",
            "slack",
            "main_pull",
        ] {
            assert!(back.get(gone).is_none(), "{gone} is written back: {back}");
        }
    }

    #[test]
    fn tickets_set_since_win_over_the_old_intake() {
        let mut t = TicketsConfig {
            label_prefix: "mine".into(),
            ..TicketsConfig::default()
        };
        t.adopt_legacy(&LegacyIntake {
            label_prefix: Some("bot".into()),
            ..LegacyIntake::default()
        });
        assert_eq!(t.label_prefix, "mine");
    }
}
