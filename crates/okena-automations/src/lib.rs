//! What okena does to supervise coding agents on its own: loops that carry a
//! PR through CI, review and merge, the orchestrator that steers sessions,
//! the fleet curator, project runs, ticket claims and the Fable-limit
//! fallback.
//!
//! This crate is the pure part: configuration, the decisions each minute
//! makes and the state kept between minutes. The daemon's supervisor loop
//! does the I/O. Schedules and triggers (cron, GitHub runs, the Linear label
//! intake) are not okena's: cmd-twr runs them and drives okena through the
//! daemon's actions (ADR-0014). See `docs/reference/automations.md`.

pub mod claims;
pub mod config;
pub mod fable;
pub mod fleet;
pub mod loops;
pub mod orchestrator;
pub mod project_run;
pub mod residents;
pub mod review_request;
pub mod revisions;
pub mod state;

pub use config::*;
pub use fable::{FallbackKey, fable_fallback};

/// An open agent session, and whether its agent is idle.
#[derive(Clone, Debug, PartialEq)]
pub struct Live {
    /// The session's project id.
    pub session: String,
    /// Its agent is at its prompt, waiting for the next message: not working
    /// and not on a permission or question prompt.
    pub idle: bool,
}
