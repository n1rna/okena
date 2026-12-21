//! The setup checklist of a machine: what `MachineSetupStatus` replies.
//!
//! The daemon runs the checks (`okena-daemon-core/src/machines/setup.rs`);
//! the CLI (`okena setup status`), the web client and the `setup-okena` skill
//! read the same rows. See `docs/reference/devbox.md` § Setup checklist.

use serde::{Deserialize, Serialize};

/// Where one row of the checklist stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupState {
    /// Nothing left to do.
    Done,
    /// The person has to do what `hint` says.
    Todo,
    /// The check could not be made, or what it needs is not installed.
    Error,
    /// Not set up, and okena works without it.
    Optional,
}

impl SetupState {
    /// The word on the wire and in the CLI's output.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Todo => "todo",
            Self::Error => "error",
            Self::Optional => "optional",
        }
    }

    /// Whether a row in this state keeps the setup from being finished.
    pub fn blocks(self) -> bool {
        matches!(self, Self::Todo | Self::Error)
    }
}

/// One check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupRow {
    /// Stable id: `github`, `git_identity`, `agent`, `projects`, `tasks`,
    /// `automations` (loops and the orchestrator), `secrets`.
    pub id: String,
    /// What the row is called to a person.
    pub title: String,
    pub state: SetupState,
    /// One line of what was found. Never a secret's value.
    #[serde(default)]
    pub detail: String,
    /// The one thing to do next: a command, or a place in Settings. Empty
    /// when the row is done.
    #[serde(default)]
    pub hint: String,
}

/// The reply of `MachineSetupStatus`: the rows in checklist order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupStatus {
    pub rows: Vec<SetupRow>,
}

impl SetupStatus {
    /// No row is `todo` or `error`.
    pub fn finished(&self) -> bool {
        !self.rows.iter().any(|row| row.state.blocks())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_todo_and_error_keep_setup_unfinished() {
        let row = |state| SetupRow {
            id: "x".into(),
            title: "X".into(),
            state,
            detail: String::new(),
            hint: String::new(),
        };
        let of = |states: &[SetupState]| SetupStatus {
            rows: states.iter().map(|s| row(*s)).collect(),
        };
        assert!(of(&[]).finished());
        assert!(of(&[SetupState::Done, SetupState::Optional]).finished());
        assert!(!of(&[SetupState::Done, SetupState::Todo]).finished());
        assert!(!of(&[SetupState::Optional, SetupState::Error]).finished());
    }

    #[test]
    fn states_are_snake_case_on_the_wire() {
        for state in [
            SetupState::Done,
            SetupState::Todo,
            SetupState::Error,
            SetupState::Optional,
        ] {
            assert_eq!(
                serde_json::to_value(state).expect("serialize"),
                state.as_str()
            );
        }
    }
}
