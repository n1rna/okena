//! What the daemon remembers between ticks and across restarts:
//! `<profile>/automations_state.json`.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::loops::LoopState;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutomationsState {
    /// Looped sessions: running ones, and the newest finished.
    pub loops: Vec<LoopState>,
    /// The next turn in `loops.merge.reviewers`.
    pub reviewer_rotation: usize,
    /// This machine's orchestrator session and the wakes sessions set.
    pub orchestrator: crate::orchestrator::OrchestratorState,
    /// The fleet curator's session, the map it published and the snapshot
    /// it was last asked to sort.
    pub fleet: crate::fleet::FleetState,
    /// Lines, spec owners and spec revisions.
    pub factory: okena_core::factory::FactoryState,
    /// What `factory` held when the person turned the factory off, for when
    /// they turn it on again. Off, `factory` is empty, so nothing acts on it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub factory_off: Option<okena_core::factory::FactoryState>,
    /// Sessions that shaped a change and became its spec owner without being
    /// told yet: they are with the next message sent to them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub owners_untold: Vec<String>,
    /// Revisions their builder was told of, by id, so each is told once.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub revisions_told: Vec<String>,
    /// Messages kept back while their session asks the person something,
    /// oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub held_messages: Vec<HeldMessage>,
    /// Project runs: active ones, then the newest that ended.
    pub runs: Vec<okena_core::project_run::ProjectRun>,
}

/// A message for `session` that is typed once it no longer asks anything:
/// typed before, it would be taken for the answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldMessage {
    pub session: String,
    pub text: String,
    /// The change it is written to as spec owner, when it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<String>,
}

impl AutomationsState {
    /// The state at `path`; empty when it is missing or unreadable, which
    /// costs the loops' and runs' memory and nothing else.
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log::warn!(
                    "[automations] {} is unreadable, starting empty: {e}",
                    path.display()
                );
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    /// Write it whole, through a temporary file, so a crash never leaves half.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let tmp = path.with_extension("json.tmp");
        let mut text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        text.push('\n');
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips_through_a_file() {
        let dir = std::env::temp_dir().join(format!("okena-automations-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("automations_state.json");
        let state = AutomationsState {
            reviewer_rotation: 3,
            ..AutomationsState::default()
        };
        state.save(&path).unwrap();
        assert_eq!(AutomationsState::load(&path), state);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(AutomationsState::load(&path), AutomationsState::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A state file from before jobs and the intake moved out still loads,
    /// and keeps what is left.
    #[test]
    fn an_old_state_file_keeps_its_loops() {
        let state: AutomationsState = serde_json::from_value(serde_json::json!({
            "jobs": { "qa": { "github_seen": { "main.yml@main": [3, 2] } } },
            "intake": [ { "issue_id": "x" } ],
            "reviewer_rotation": 2,
        }))
        .unwrap();
        assert_eq!(state.reviewer_rotation, 2);
    }
}
