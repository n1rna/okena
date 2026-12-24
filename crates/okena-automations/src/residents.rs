//! Residents: long-lived agents this machine keeps one of each, known by a
//! name. `settings.json` → `automations.residents`.
//!
//! The orchestrator is the built-in resident: while
//! `automations.orchestrator.enabled` it comes first, and an entry with the id
//! `orchestrator` only gives it a name, role, colour and shape; how it runs stays
//! `automations.orchestrator`'s. See `docs/reference/residents.md`.

use std::collections::HashSet;

use okena_core::residents::{ApiResident, ORCHESTRATOR_ID, Shape, resident_color};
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
    /// Its face's outline: `blob` (the default), `square`, `hexagon`, `drop`,
    /// `cat` or `ghost`.
    #[serde(skip_serializing_if = "Shape::is_default")]
    pub shape: Shape,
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
            shape: self.shape,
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

/// An id for a new resident called `name`, not used in `list`: the name in
/// lower case with dashes, numbered when taken. A name with no latin letters
/// or digits gives `resident`.
pub fn new_id(name: &str, list: &[ResidentConfig]) -> String {
    let mut slug = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    // Room for a number under `valid_id`'s 40.
    slug.truncate(32);
    let slug = match slug.trim_end_matches('-') {
        "" => "resident",
        s => s,
    };
    let taken = |id: &str| id == ORCHESTRATOR_ID || list.iter().any(|r| r.id == id);
    if !taken(slug) {
        return slug.to_string();
    }
    (2u32..)
        .map(|n| format!("{slug}-{n}"))
        .find(|id| !taken(id))
        .unwrap_or_else(|| slug.to_string())
}

/// Put what a form holds into `list`: a new resident when `editing` is
/// `None` (its id is made from its name), else in place of the one with that
/// id. The orchestrator's entry only names it, so it may not be there yet
/// and may have no name.
pub fn save_resident(
    list: &mut Vec<ResidentConfig>,
    mut resident: ResidentConfig,
    editing: Option<&str>,
) -> Result<(), String> {
    if resident.name.trim().is_empty() && editing != Some(ORCHESTRATOR_ID) {
        return Err("A resident needs a name.".into());
    }
    let Some(id) = editing else {
        resident.id = new_id(&resident.name, list);
        list.push(resident);
        return Ok(());
    };
    resident.id = id.to_string();
    match list.iter_mut().find(|r| r.id == id) {
        Some(slot) => *slot = resident,
        None if id == ORCHESTRATOR_ID => list.push(resident),
        None => return Err("This resident was removed in the meantime.".into()),
    }
    Ok(())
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
                shape: entry.map(|r| r.shape).unwrap_or_default(),
            });
        }
        out.extend(self.residents().into_iter().map(ResidentConfig::to_api));
        out
    }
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
    fn a_new_residents_id_is_valid_and_its_own() {
        let list = vec![resident("jeff", "Jeff"), resident("jeff-2", "Jeff")];
        assert_eq!(new_id("Jeff", &list), "jeff-3");
        assert_eq!(new_id("  Admin & Mail! ", &list), "admin-mail");
        assert_eq!(new_id("Orchestrator", &list), "orchestrator-2");
        assert_eq!(new_id("غلام", &list), "resident");
        for name in ["Jeff", "غلام", &"long name ".repeat(20)] {
            assert!(valid_id(&new_id(name, &list)), "{name}");
        }
    }

    #[test]
    fn saving_adds_replaces_in_place_and_never_revives_a_removed_one() {
        let mut list = vec![resident("jeff", "Jeff"), resident("sara", "Sara")];
        save_resident(&mut list, resident("", "Gholam"), None).unwrap();
        save_resident(&mut list, resident("", "Geoffrey"), Some("jeff")).unwrap();
        let got: Vec<_> = list.iter().map(|r| (r.id.as_str(), r.name.as_str())).collect();
        assert_eq!(got, [("jeff", "Geoffrey"), ("sara", "Sara"), ("gholam", "Gholam")]);
        assert!(save_resident(&mut list, resident("", " "), None).is_err());
        assert!(save_resident(&mut list, resident("", "X"), Some("gone")).is_err());
        assert_eq!(list.len(), 3);
        save_resident(&mut list, resident("", ""), Some(ORCHESTRATOR_ID)).unwrap();
        assert_eq!(list[3].id, ORCHESTRATOR_ID);
    }

    #[test]
    fn the_orchestrator_leads_and_takes_its_name_from_its_entry() {
        let mut config = AutomationsConfig {
            residents: vec![
                resident("jeff", "Jeff"),
                ResidentConfig {
                    role: "Steers the others".into(),
                    shape: Shape::Cat,
                    ..resident("orchestrator", "Otto")
                },
            ],
            ..Default::default()
        };
        let all = config.api_residents();
        let names: Vec<_> = all.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Otto", "Jeff"]);
        assert_eq!(all[0].id, "orchestrator");
        assert_eq!(all[0].role, "Steers the others");
        assert_eq!([all[0].shape, all[1].shape], [Shape::Cat, Shape::Blob]);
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
            "residents": [{"id": "jeff", "name": "Jeff", "color": "#56b6c2", "shape": "ghost"}]
        }))
        .unwrap();
        assert_eq!(config.residents[0].color.as_deref(), Some("#56b6c2"));
        let back = serde_json::to_value(&config).unwrap();
        assert_eq!(
            back["residents"][0],
            serde_json::json!({"id": "jeff", "name": "Jeff", "color": "#56b6c2", "shape": "ghost"})
        );
    }
}
