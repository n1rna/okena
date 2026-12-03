//! What a firing does, given the job's open sessions, and what its agent is
//! told.

use crate::config::{Job, OnConflict};
use crate::github::{RunEvent, event_block};
use crate::state::JobState;

/// An open session of the job.
#[derive(Clone, Debug, PartialEq)]
pub struct Live {
    /// The session's project id.
    pub session: String,
    /// Its agent is at its prompt, waiting for the next message: not working
    /// and not on a permission or question prompt.
    pub idle: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    /// Start a session, closing these first.
    Launch { close: Vec<String>, note: String },
    /// Leave the open one alone; nothing happens.
    Skip,
    /// Send the firing to this session now.
    Append { session: String },
    /// Keep the firing until this session's agent goes idle.
    Hold { session: String },
}

/// What a firing does. `live` is oldest first.
pub fn decide(job: &Job, state: &JobState, live: &[Live]) -> Decision {
    let Some(newest) = live.last() else {
        return Decision::Launch {
            close: Vec::new(),
            note: String::new(),
        };
    };
    let all = || live.iter().map(|l| l.session.clone()).collect::<Vec<_>>();
    match job.on_conflict {
        OnConflict::Stack => Decision::Launch {
            close: Vec::new(),
            note: String::new(),
        },
        OnConflict::Skip => Decision::Skip,
        OnConflict::Restart => Decision::Launch {
            close: all(),
            note: format!("closed {} open session(s)", live.len()),
        },
        OnConflict::Append => {
            if job.append_limit > 0 && state.append_count >= job.append_limit {
                Decision::Launch {
                    close: all(),
                    note: format!("append limit {} reached", job.append_limit),
                }
            } else if newest.idle {
                Decision::Append {
                    session: newest.session.clone(),
                }
            } else {
                Decision::Hold {
                    session: newest.session.clone(),
                }
            }
        }
    }
}

/// The first message of a new session: the job's content, with the events
/// that fired it. A one-line slash command takes the events as its
/// arguments, on the same line.
pub fn launch_prompt(content: &str, events: &[RunEvent]) -> String {
    if events.is_empty() {
        return content.to_string();
    }
    let block = event_block(events);
    let content = content.trim();
    if content.starts_with('/') && !content.contains('\n') {
        format!("{content} {block}")
    } else {
        format!("{content}\n\n{block}")
    }
}

/// The message sent into an open session: what fired, then what to do.
///
/// The job's own `append_prompt`, or the `automation-append` partial
/// when it has none; the daemon renders either before it is sent.
pub fn append_template(job: &Job) -> &str {
    if job.append_prompt.trim().is_empty() {
        "{>automation-append}"
    } else {
        job.append_prompt.trim()
    }
}

/// The message sent into an open session: what fired, then `prompt` (the
/// rendered [`append_template`]).
pub fn append_message(
    job: &Job,
    trigger: &str,
    minute: &str,
    events: &[RunEvent],
    prompt: &str,
) -> String {
    let context = if events.is_empty() {
        format!(
            "[automation] {} fired again ({trigger}, {minute}).",
            job.name
        )
    } else {
        event_block(events)
    };
    format!("{context}\n\n{}", prompt.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(id: &str, idle: bool) -> Live {
        Live {
            session: id.into(),
            idle,
        }
    }

    fn job(on_conflict: OnConflict) -> Job {
        Job {
            name: "QA".into(),
            on_conflict,
            ..Job::default()
        }
    }

    #[test]
    fn nothing_open_launches() {
        let d = decide(&job(OnConflict::Skip), &JobState::default(), &[]);
        assert!(matches!(d, Decision::Launch { close, .. } if close.is_empty()));
    }

    #[test]
    fn each_policy_handles_an_open_session() {
        let s = JobState::default();
        let open = [live("a", false), live("b", true)];
        assert_eq!(decide(&job(OnConflict::Skip), &s, &open), Decision::Skip);
        assert!(
            matches!(decide(&job(OnConflict::Stack), &s, &open), Decision::Launch { close, .. } if close.is_empty())
        );
        assert!(
            matches!(decide(&job(OnConflict::Restart), &s, &open), Decision::Launch { close, .. } if close == ["a", "b"])
        );
        assert_eq!(
            decide(&job(OnConflict::Append), &s, &open),
            Decision::Append {
                session: "b".into()
            }
        );
        assert_eq!(
            decide(&job(OnConflict::Append), &s, &[live("a", false)]),
            Decision::Hold {
                session: "a".into()
            }
        );
    }

    #[test]
    fn the_append_limit_restarts() {
        let j = Job {
            append_limit: 2,
            ..job(OnConflict::Append)
        };
        let s = JobState {
            append_count: 2,
            ..JobState::default()
        };
        assert!(
            matches!(decide(&j, &s, &[live("a", true)]), Decision::Launch { close, note } if close == ["a"] && note.contains("limit 2"))
        );
    }

    #[test]
    fn messages() {
        assert_eq!(launch_prompt("/staging-qa", &[]), "/staging-qa");
        let j = job(OnConflict::Append);
        assert_eq!(
            append_message(&j, "schedule", "2026-12-02 09:00", &[], " Carry on. "),
            "[automation] QA fired again (schedule, 2026-12-02 09:00).\n\nCarry on."
        );
        assert_eq!(append_template(&j), "{>automation-append}");
    }
}
