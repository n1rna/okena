//! How the sidebar's Agents list looks (`sidebar.agent_list`): the view it
//! starts in, what a card shows, and what one project does differently.

use okena_state::{AgentListView, AgentSortMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The view the Agents list has in every window until one is switched. Custom
/// order is not offered: it is a list arranged by hand, window by window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentListDefaultView {
    Activity,
    ProjectName,
    #[default]
    ProjectActivity,
}

impl AgentListDefaultView {
    pub const ALL: [Self; 3] = [Self::ProjectActivity, Self::ProjectName, Self::Activity];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Activity => "Activity",
            Self::ProjectName => "Project (by name)",
            Self::ProjectActivity => "Project (by activity)",
        }
    }

    /// The layout and sort it stands for.
    pub const fn parts(self) -> (AgentListView, AgentSortMode) {
        match self {
            Self::Activity => (AgentListView::Active, AgentSortMode::Activity),
            Self::ProjectName => (AgentListView::ByProject, AgentSortMode::Name),
            Self::ProjectActivity => (AgentListView::ByProject, AgentSortMode::Activity),
        }
    }
}

/// One thing a card shows or offers, on or off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentCardPart {
    Agent,
    Status,
    Ticket,
    PullRequest,
    Settle,
    Snooze,
    DeleteMerged,
}

impl AgentCardPart {
    pub const FIELDS: [Self; 4] = [Self::Agent, Self::Status, Self::Ticket, Self::PullRequest];
    pub const ACTIONS: [Self; 3] = [Self::Settle, Self::Snooze, Self::DeleteMerged];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Status => "status",
            Self::Ticket => "ticket",
            Self::PullRequest => "pull-request",
            Self::Settle => "settle",
            Self::Snooze => "snooze",
            Self::DeleteMerged => "delete-merged",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Agent => "Agent Type",
            Self::Status => "Status",
            Self::Ticket => "Ticket",
            Self::PullRequest => "Pull Request",
            Self::Settle => "Settle",
            Self::Snooze => "Snooze 1 Hour",
            Self::DeleteMerged => "Delete Once Merged",
        }
    }

    pub const fn describe(self) -> &'static str {
        match self {
            Self::Agent => "Which coding agent runs in it: Claude, Codex, opencode, …",
            Self::Status => "Its state in a word and what it last said. One that needs you always says so",
            Self::Ticket => "The key of the ticket it works on",
            Self::PullRequest => "Its pull request, coloured by how far it is",
            Self::Settle => "On an agent that asks for you: mark it seen until it does something new",
            Self::Snooze => "Put it away for an hour",
            Self::DeleteMerged => "Once its pull requests are merged: delete it and its worktrees",
        }
    }

    /// Whether it is on while nothing says otherwise.
    const fn default_on(self) -> bool {
        !matches!(self, Self::Settle | Self::Snooze)
    }
}

/// The parts somebody chose; one left out follows what is above it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCardParts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settle: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snooze: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_merged: Option<bool>,
}

impl AgentCardParts {
    fn slot(&mut self, part: AgentCardPart) -> &mut Option<bool> {
        match part {
            AgentCardPart::Agent => &mut self.agent,
            AgentCardPart::Status => &mut self.status,
            AgentCardPart::Ticket => &mut self.ticket,
            AgentCardPart::PullRequest => &mut self.pull_request,
            AgentCardPart::Settle => &mut self.settle,
            AgentCardPart::Snooze => &mut self.snooze,
            AgentCardPart::DeleteMerged => &mut self.delete_merged,
        }
    }

    pub fn get(mut self, part: AgentCardPart) -> Option<bool> {
        *self.slot(part)
    }

    pub fn set(&mut self, part: AgentCardPart, on: Option<bool>) {
        *self.slot(part) = on;
    }
}

/// What one project does differently.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentListOverride {
    /// How its agents are sorted under it, whatever the window's sort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<AgentSortMode>,
    #[serde(default, flatten)]
    pub card: AgentCardParts,
}

/// `sidebar.agent_list`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentListSettings {
    #[serde(default)]
    pub default_view: AgentListDefaultView,
    #[serde(default)]
    pub card: AgentCardParts,
    /// By project id. An agent follows the project it is listed under.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<String, AgentListOverride>,
}

impl AgentListSettings {
    /// Nothing chosen: left out of the settings file.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether a card shows `part`, for an agent of `project`.
    pub fn shows(&self, part: AgentCardPart, project: Option<&str>) -> bool {
        project
            .and_then(|id| self.projects.get(id)?.card.get(part))
            .or_else(|| self.card.get(part))
            .unwrap_or(part.default_on())
    }

    /// How the agents of `project` are sorted under it, in a list sorted by
    /// `general`.
    pub fn sort_in(&self, project: &str, general: AgentSortMode) -> AgentSortMode {
        self.projects.get(project).and_then(|own| own.sort).unwrap_or(general)
    }

    /// Change what `project` does differently, forgetting one that no longer
    /// differs in anything.
    pub fn override_project(&mut self, id: &str, change: impl FnOnce(&mut AgentListOverride)) {
        let mut own = self.projects.get(id).copied().unwrap_or_default();
        change(&mut own);
        if own == AgentListOverride::default() {
            self.projects.remove(id);
        } else {
            self.projects.insert(id.to_string(), own);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_overrides_the_general_choice_and_that_the_default() {
        let mut s = AgentListSettings::default();
        assert!(s.shows(AgentCardPart::Ticket, Some("api")));
        assert!(!s.shows(AgentCardPart::Snooze, None), "off until turned on");
        s.card.set(AgentCardPart::Ticket, Some(false));
        s.override_project("api", |o| o.card.set(AgentCardPart::Ticket, Some(true)));
        assert!(s.shows(AgentCardPart::Ticket, Some("api")));
        assert!(!s.shows(AgentCardPart::Ticket, Some("web")));
        assert!(!s.shows(AgentCardPart::Ticket, None));
    }

    #[test]
    fn a_project_back_on_the_defaults_is_forgotten() {
        let mut s = AgentListSettings::default();
        s.override_project("api", |o| o.sort = Some(AgentSortMode::Name));
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["projects"], serde_json::json!({ "api": { "sort": "name" } }));
        assert_eq!(serde_json::from_value::<AgentListSettings>(json).unwrap(), s);
        s.override_project("api", |o| o.sort = None);
        assert_eq!(s, AgentListSettings::default());
    }
}
