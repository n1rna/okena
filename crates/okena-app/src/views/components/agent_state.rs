//! What an agent session is doing, read the same way by every page that lists
//! sessions: Home, the Agents overview's search and the Projects overview's
//! cards.
//!
//! The state itself is the daemon's (`okena_core::agent_activity`); a client
//! adds only whether anything runs in the session, which it reads from its own
//! terminals registry.

use crate::theme::ThemeColors;
use crate::workspace::state::{ProjectData, Workspace};
use okena_core::agent_activity::AgentActivity;
use okena_views_sidebar::agent_card::card_state;

/// What `session` is doing: stopped when none of its terminals runs, else what
/// the daemon decided for the first running terminal it described.
///
/// `running` says whether a terminal id is alive in this client.
pub fn session_state(
    ws: &Workspace,
    session: &ProjectData,
    running: impl Fn(&str) -> bool,
) -> AgentActivity {
    let live: Vec<String> = session
        .layout
        .as_ref()
        .map(|l| l.collect_terminal_ids())
        .unwrap_or_default()
        .into_iter()
        .filter(|tid| running(tid))
        .collect();
    let activity = live
        .iter()
        .find_map(|tid| ws.agent_activity(&session.id, tid));
    card_state(!live.is_empty(), activity)
}

/// Wanting you first, then working, then the rest.
pub fn state_rank(state: AgentActivity) -> u8 {
    if state.wants_attention() {
        0
    } else if state == AgentActivity::Working {
        1
    } else {
        2
    }
}

/// The colour a state's dot and label are drawn in.
pub fn state_color(state: AgentActivity, t: &ThemeColors) -> u32 {
    match state {
        AgentActivity::NeedsInput | AgentActivity::ReadyForReview | AgentActivity::Unknown => {
            t.warning
        }
        AgentActivity::Blocked => t.error,
        AgentActivity::Working => t.success,
        AgentActivity::Waiting | AgentActivity::Done | AgentActivity::Stopped => t.text_muted,
    }
}
