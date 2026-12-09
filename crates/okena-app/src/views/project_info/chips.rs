//! A checkout's git facts as chips, the same on the project info panel and on
//! the Projects overview's cards.

use super::GitFacts;
use crate::theme::theme;
use crate::views::components::worktree_card::{chip, pr_chip_style};
use gpui::*;

/// Branch, diff, divergence from upstream and the branch's PR, one chip each,
/// leaving out what is not there. The pipeline is left to the caller, which
/// knows whether its chip opens the checks list.
pub fn checkout_chips(git: &GitFacts, cx: &App) -> Vec<AnyElement> {
    let t = theme(cx);
    let mut chips = Vec::new();
    if let Some(branch) = &git.branch {
        chips.push(chip(branch.clone(), t.text_secondary, cx));
    }
    if git.has_changes() {
        chips.push(chip(
            format!("+{} −{}", git.lines_added, git.lines_removed),
            t.text_muted,
            cx,
        ));
    }
    if let Some(label) = divergence_label(git.ahead, git.behind) {
        chips.push(chip(label, t.warning, cx));
    }
    if let Some((number, state)) = &git.pr {
        let (color, label) = pr_chip_style(*number, state, &t);
        chips.push(chip(label, color, cx));
    }
    chips
}

/// `↑a ↓b` for a branch ahead of or behind its upstream; `None` when level
/// or without an upstream.
pub fn divergence_label(ahead: Option<usize>, behind: Option<usize>) -> Option<String> {
    match (ahead.unwrap_or(0), behind.unwrap_or(0)) {
        (0, 0) => None,
        (a, 0) => Some(format!("↑{a}")),
        (0, b) => Some(format!("↓{b}")),
        (a, b) => Some(format!("↑{a} ↓{b}")),
    }
}

#[cfg(test)]
mod tests {
    use super::divergence_label;

    #[test]
    fn divergence_says_only_what_is_off() {
        assert_eq!(divergence_label(None, None), None);
        assert_eq!(divergence_label(Some(0), Some(0)), None);
        assert_eq!(divergence_label(Some(2), Some(0)).as_deref(), Some("↑2"));
        assert_eq!(divergence_label(None, Some(3)).as_deref(), Some("↓3"));
        assert_eq!(divergence_label(Some(1), Some(4)).as_deref(), Some("↑1 ↓4"));
    }
}
