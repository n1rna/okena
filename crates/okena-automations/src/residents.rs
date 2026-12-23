//! Residents: long-lived agents this machine keeps one of each, known by a
//! name. `settings.json` → `automations.residents`.
//!
//! The orchestrator is the built-in resident: while
//! `automations.orchestrator.enabled` it comes first, and an entry with the id
//! `orchestrator` only gives it a name, role and colour; how it runs stays
//! `automations.orchestrator`'s. See `docs/reference/residents.md`.

use std::collections::{BTreeMap, HashSet};

use okena_core::residents::{ApiResident, ORCHESTRATOR_ID, resident_color};
use serde::{Deserialize, Serialize};

use crate::AutomationsConfig;

/// One resident as configured.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResidentConfig {
    /// Stable id: lower-case letters, digits, `-` and `_`. Its session is
    /// found by it, so changing it starts a new resident.
    pub id: String,
    /// What it is called: its session's name, which its agent cannot change.
    pub name: String,
    /// A few words on what it does, shown under its name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub role: String,
    /// Its face's colour, `#rrggbb`. None: one picked by its id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Who it is and what it looks after: the first message its session is
    /// started with, after a line naming it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub prompt: String,
    /// The project its session runs in: id, name or path. Empty is the one
    /// the orchestrator would run in.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub project: String,
    /// Model for its session. None: the agent CLI's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Agent CLI to launch. None: `harness.agent_command`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_command: Option<String>,
}

impl ResidentConfig {
    /// As clients are sent it.
    pub fn to_api(&self) -> ApiResident {
        ApiResident {
            id: self.id.clone(),
            name: self.name.trim().to_string(),
            role: self.role.trim().to_string(),
            color: resident_color(&self.id, self.color.as_deref()),
        }
    }

    /// The first message its session starts with.
    pub fn first_message(&self) -> String {
        let name = self.name.trim();
        let mut text = match self.role.trim() {
            "" => format!("You are {name}, a resident agent on this machine."),
            role => format!("You are {name}, a resident agent on this machine: {role}."),
        };
        text.push_str(
            " You are long-lived: one session that people come back to, not one task. \
             Your session's name is fixed, so do not rename it.",
        );
        if !self.prompt.trim().is_empty() {
            text.push_str("\n\n");
            text.push_str(self.prompt.trim());
        }
        text
    }
}

/// Whether `id` can name a resident.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

impl AutomationsConfig {
    /// The configured residents that can run, in order: each with a valid id
    /// and a name, the first of each id, never the orchestrator's (which
    /// [`Self::api_residents`] adds).
    pub fn residents(&self) -> Vec<&ResidentConfig> {
        let mut seen = HashSet::new();
        self.residents
            .iter()
            .filter(|r| valid_id(&r.id) && r.id != ORCHESTRATOR_ID && !r.name.trim().is_empty())
            .filter(|r| seen.insert(r.id.as_str()))
            .collect()
    }

    /// The configured resident `id`, when it can run.
    pub fn resident(&self, id: &str) -> Option<&ResidentConfig> {
        self.residents().into_iter().find(|r| r.id == id)
    }

    /// Every resident as clients are sent it: the orchestrator first while it
    /// is enabled, named by its entry when there is one, then the rest.
    pub fn api_residents(&self) -> Vec<ApiResident> {
        let mut out = Vec::new();
        if self.orchestrator.enabled {
            let entry = self.residents.iter().find(|r| r.id == ORCHESTRATOR_ID);
            let name = entry
                .map(|r| r.name.trim())
                .filter(|n| !n.is_empty())
                .unwrap_or("Orchestrator");
            out.push(ApiResident {
                id: ORCHESTRATOR_ID.to_string(),
                name: name.to_string(),
                role: entry
                    .map(|r| r.role.trim().to_string())
                    .filter(|r| !r.is_empty())
                    .unwrap_or_else(|| "Orchestrator".to_string()),
                color: resident_color(ORCHESTRATOR_ID, entry.and_then(|r| r.color.as_deref())),
            });
        }
        out.extend(self.residents().into_iter().map(ResidentConfig::to_api));
        out
    }
}

/// The sessions of this machine's residents, by resident id, once opened.
/// The orchestrator's is `OrchestratorState::session`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResidentsState {
    pub sessions: BTreeMap<String, String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resident(id: &str, name: &str) -> ResidentConfig {
        ResidentConfig {
            id: id.into(),
            name: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_orchestrator_leads_and_takes_its_name_from_its_entry() {
        let mut config = AutomationsConfig::default();
        config.residents = vec![
            resident("jeff", "Jeff"),
            ResidentConfig {
                role: "Steers the others".into(),
                ..resident("orchestrator", "Otto")
            },
        ];
        let all = config.api_residents();
        let names: Vec<_> = all.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Otto", "Jeff"]);
        assert_eq!(all[0].id, "orchestrator");
        assert_eq!(all[0].role, "Steers the others");
        // Its entry never makes it a second, configured resident.
        assert!(config.resident("orchestrator").is_none());

        config.orchestrator.enabled = false;
        let ids: Vec<_> = config.api_residents().into_iter().map(|r| r.id).collect();
        assert_eq!(ids, ["jeff"]);
    }

    #[test]
    fn a_resident_without_an_id_or_name_or_seen_before_is_left_out() {
        let mut config = AutomationsConfig::default();
        config.orchestrator.enabled = false;
        config.residents = vec![
            resident("jeff", "Jeff"),
            resident("jeff", "Jeff again"),
            resident("", "Nobody"),
            resident("Bad Id", "Bad"),
            resident("gholam", "  "),
            resident("gholam", "Gholam"),
        ];
        let names: Vec<_> = config.api_residents().into_iter().map(|r| r.name).collect();
        assert_eq!(names, ["Jeff", "Gholam"]);
    }

    #[test]
    fn its_first_message_names_it_and_carries_its_prompt() {
        let jeff = ResidentConfig {
            role: "Butler".into(),
            prompt: "Keep my worktrees tidy.".into(),
            ..resident("jeff", "Jeff")
        };
        let text = jeff.first_message();
        assert!(text.starts_with("You are Jeff, a resident agent on this machine: Butler."));
        assert!(text.ends_with("Keep my worktrees tidy."));
    }

    #[test]
    fn residents_round_trip_in_settings() {
        let config: AutomationsConfig = serde_json::from_value(serde_json::json!({
            "residents": [{"id": "jeff", "name": "Jeff", "color": "#56b6c2"}]
        }))
        .unwrap();
        assert_eq!(config.residents[0].color.as_deref(), Some("#56b6c2"));
        let back = serde_json::to_value(&config).unwrap();
        assert_eq!(
            back["residents"][0],
            serde_json::json!({"id": "jeff", "name": "Jeff", "color": "#56b6c2"})
        );
    }
}
