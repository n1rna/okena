//! The fleet curator: one agent session per machine that sorts every session
//! the desktop sees into the fleet map (`okena_core::fleet_map`).
//!
//! The pure part: its configuration, what the daemon keeps between asks, and
//! what to tell the curator when it is asked again. The daemon's
//! `automations/fleet.rs` does the I/O. See `docs/reference/fleet.md`.

use okena_core::fleet_map::{FleetMap, FleetSnapshot};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// `settings.automations.fleet_curator`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FleetCuratorConfig {
    /// Off: the Fleet view sorts by its own rules, and no curator is
    /// started.
    pub enabled: bool,
    /// Model for its session. `None` runs the brief's (`sonnet`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Agent CLI to launch. `None` uses `harness.agent_command`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_command: Option<String>,
    /// The project its session runs in: id, name or path. Empty is the
    /// first project that is not a worktree, as for the orchestrator.
    pub project: String,
    /// The fewest minutes between two sorts the desktop asks for on its own.
    /// **Re-sort** is not held to it.
    pub min_minutes: u32,
}

impl Default for FleetCuratorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            model: None,
            agent_command: None,
            project: String::new(),
            min_minutes: 5,
        }
    }
}

/// What the daemon keeps of the fleet between asks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FleetState {
    /// This machine's curator session, once started.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curator: Option<String>,
    /// The map it last published.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map: Option<FleetMap>,
    /// The snapshot it was last asked to sort.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<FleetSnapshot>,
    /// That snapshot's fingerprint, which the desktop compares its own with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// Unix seconds of the last ask.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asked_at: Option<i64>,
    /// Unix seconds the curator was last told to sort (or started).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub told_at: Option<i64>,
    /// Why it is to sort, while that has not been told yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
}

impl FleetState {
    /// Keep `snapshot` as the one to sort, and say why it is asked: what
    /// changed since the last one, in words for the curator.
    pub fn ask(&mut self, snapshot: FleetSnapshot, now: i64) -> String {
        let reason = match (&self.snapshot, &self.map) {
            (Some(before), Some(_)) => change(before, &snapshot),
            _ => "first sort".to_string(),
        };
        self.fingerprint = Some(snapshot.fingerprint());
        self.snapshot = Some(snapshot);
        self.asked_at = Some(now);
        self.pending = Some(reason.clone());
        reason
    }

    /// The reason to tell the curator now, if one waits and its agent is
    /// idle; taken, so it is told once.
    pub fn take_pending(&mut self, idle: bool, now: i64) -> Option<String> {
        if !idle {
            return None;
        }
        let reason = self.pending.take()?;
        self.told_at = Some(now);
        Some(reason)
    }

    /// Whether a sort is under way: asked or told since the map came.
    pub fn sorting(&self) -> bool {
        let published = self
            .map
            .as_ref()
            .map_or(0, |m| (m.published_at / 1000) as i64);
        self.pending.is_some() || self.told_at.is_some_and(|t| t > published)
    }
}

/// What changed between two snapshots, in a line: sessions that came and
/// went, and ones whose tickets, change or pull requests moved.
pub fn change(before: &FleetSnapshot, after: &FleetSnapshot) -> String {
    let ids = |s: &FleetSnapshot| -> HashSet<String> {
        s.sessions.iter().map(|s| s.id.clone()).collect()
    };
    let (old, new) = (ids(before), ids(after));
    let came: Vec<&str> = after
        .sessions
        .iter()
        .filter(|s| !old.contains(&s.id))
        .map(|s| s.name.as_str())
        .collect();
    let went = old.difference(&new).count();
    let moved: Vec<&str> = after
        .sessions
        .iter()
        .filter(|s| {
            before.sessions.iter().any(|b| {
                b.id == s.id
                    && (b.tickets != s.tickets
                        || b.change != s.change
                        || b.prs != s.prs
                        || b.name != s.name)
            })
        })
        .map(|s| s.name.as_str())
        .collect();
    let mut parts = Vec::new();
    if !came.is_empty() {
        parts.push(format!("new: {}", came.join(", ")));
    }
    if went > 0 {
        parts.push(format!("{went} closed"));
    }
    if !moved.is_empty() {
        parts.push(format!("changed: {}", moved.join(", ")));
    }
    if parts.is_empty() {
        "asked to sort again".to_string()
    } else {
        parts.join("; ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use okena_core::fleet_map::{SnapshotPr, SnapshotSession};

    fn session(id: &str, pr: &str) -> SnapshotSession {
        SnapshotSession {
            id: id.into(),
            name: format!("agent {id}"),
            machine: "mac".into(),
            repo: None,
            tickets: vec![],
            change: None,
            prs: vec![SnapshotPr {
                url: "u".into(),
                state: pr.into(),
            }],
            state: "working".into(),
            doing: None,
            started_by: None,
            idle: String::new(),
            last_active_ms: 0,
        }
    }

    fn snap(sessions: Vec<SnapshotSession>) -> FleetSnapshot {
        FleetSnapshot {
            space: "work".into(),
            sessions,
            runs: vec![],
            taken_at: 0,
        }
    }

    #[test]
    fn an_ask_is_told_once_when_the_curator_is_idle() {
        let mut state = FleetState::default();
        assert_eq!(
            state.ask(snap(vec![session("a", "open")]), 100),
            "first sort"
        );
        assert!(state.sorting());
        assert_eq!(state.take_pending(false, 110), None, "busy: wait");
        assert_eq!(state.take_pending(true, 120).as_deref(), Some("first sort"));
        assert_eq!(state.take_pending(true, 130), None, "told once");
        assert!(state.sorting(), "told, no map since");
        state.map = Some(FleetMap {
            published_at: 140_000,
            ..Default::default()
        });
        assert!(!state.sorting());
        assert_eq!(
            state.fingerprint,
            Some(snap(vec![session("a", "open")]).fingerprint())
        );
    }

    #[test]
    fn a_later_ask_says_what_changed() {
        let mut state = FleetState {
            map: Some(FleetMap::default()),
            ..Default::default()
        };
        state.ask(snap(vec![session("a", "open"), session("b", "open")]), 0);
        let reason = state.ask(snap(vec![session("a", "merged"), session("c", "open")]), 10);
        assert_eq!(reason, "new: agent c; 1 closed; changed: agent a");
        let reason = state.ask(snap(vec![session("a", "merged"), session("c", "open")]), 20);
        assert_eq!(reason, "asked to sort again");
    }
}
