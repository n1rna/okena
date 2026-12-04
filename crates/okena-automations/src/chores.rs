//! What an unattended box does for itself: carry an agent past the Fable
//! limit, and keep each main checkout's default branch current.

use serde::{Deserialize, Serialize};

/// Keep main checkouts current.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MainPullConfig {
    pub enabled: bool,
    pub interval_minutes: u32,
    /// Projects by name, id or path. Empty is every project that is not a
    /// worktree.
    pub projects: Vec<String>,
}

impl Default for MainPullConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_minutes: 30,
            projects: Vec::new(),
        }
    }
}

/// What to press on Claude's "You've reached your Fable limit" dialog to
/// switch models and continue the turn: the row's number when the dialog
/// numbers its rows, else Enter, since that row is the default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FallbackKey {
    Digit(char),
    Enter,
}

/// Whether `screen` shows the Fable-limit dialog, and how to take its
/// switch-and-continue row. Only the bottom of the screen is read: the
/// dialog sits there, and the same words higher up are scrollback that has
/// already been answered.
pub fn fable_fallback(screen: &str) -> Option<FallbackKey> {
    let lines: Vec<&str> = screen.lines().collect();
    let tail = &lines[lines.len().saturating_sub(20)..];
    let limit = tail.iter().any(|l| {
        let l = l.to_ascii_lowercase();
        l.contains("reached your fable limit") || l.contains("fable limit reached")
    });
    if !limit {
        return None;
    }
    let row = tail
        .iter()
        .find(|l| l.to_ascii_lowercase().contains("switch to") && l.contains("continue"))?;
    let digit = row
        .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
        .chars()
        .next()
        .filter(char::is_ascii_digit);
    Some(digit.map_or(FallbackKey::Enter, FallbackKey::Digit))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIALOG: &str = "\
⏺ Working on the migration…

 You've reached your Fable limit · resets Mon 9:00

 ❯ 1. Switch to Opus and continue
   2. Stop and wait for the limit to reset
";

    #[test]
    fn the_dialog_is_answered_with_its_switch_row() {
        assert_eq!(fable_fallback(DIALOG), Some(FallbackKey::Digit('1')));
    }

    #[test]
    fn an_unnumbered_dialog_takes_its_default_row() {
        let screen = "You've reached your Fable limit\n> Switch to Opus and continue\n  Wait";
        assert_eq!(fable_fallback(screen), Some(FallbackKey::Enter));
    }

    #[test]
    fn talk_about_the_limit_is_not_the_dialog() {
        assert_eq!(fable_fallback("We reached your Fable limit yesterday."), None);
        // Answered long ago, scrolled up out of the bottom of the screen.
        let old = format!("{DIALOG}{}", "\n".repeat(30));
        assert_eq!(fable_fallback(&old), None);
    }
}
