//! The fleet map: what the fleet curator agent makes of everything going on.
//!
//! The desktop hands the curator a [`FleetSnapshot`] (every agent session in
//! the active space, across machines, with its tickets, change, pull
//! requests and state). The curator reads it, looks further where it needs
//! to, and publishes a [`FleetMap`]: the work clustered into [`Area`]s of
//! [`MapTopic`]s, each with what it is, where it stands and what is left.
//! A topic outlives its sessions until the curator calls it done.
//!
//! Pure data and its checks. The daemon keeps both (`automations_state.json`),
//! the curator reads and writes them through `okena mcp`, and the fleet view
//! draws the map with the sessions' live state over it (`crate::fleet`).
//! See `docs/reference/fleet.md`.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Most areas a map may have: past this it is a list, not a map.
pub const MAX_AREAS: usize = 12;
/// Most topics a map may have.
pub const MAX_TOPICS: usize = 120;
/// Longest title, in characters.
pub const TITLE_MAX: usize = 80;
/// Longest summary or next step, in characters.
pub const TEXT_MAX: usize = 400;

/// The area for work on none of the person's lines, once there are lines
/// (`crate::lines`).
pub const UNSORTED: &str = "unsorted";

/// Whether an area id means [`UNSORTED`], however it is written.
pub fn is_unsorted(id: &str) -> bool {
    id.trim_start_matches('_').eq_ignore_ascii_case(UNSORTED)
}

/// Where a piece of work stands, as the curator judges it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicState {
    /// The person has to do something: answer, decide, review, merge.
    NeedsYou,
    /// Agents are on it.
    InProgress,
    /// Stuck on something outside it: another ticket, a person, a service.
    Blocked,
    /// Its part is done for now and waits on others: review, CI, a deploy.
    Waiting,
    /// Unfinished with nobody on it: a closed session's leftovers, an open
    /// PR, a started ticket, a change not archived.
    ToFinish,
    /// Finished. Kept a while so it can be seen going.
    Done,
}

impl TopicState {
    pub const fn label(self) -> &'static str {
        match self {
            TopicState::NeedsYou => "Needs you",
            TopicState::InProgress => "In progress",
            TopicState::Blocked => "Blocked",
            TopicState::Waiting => "Waiting",
            TopicState::ToFinish => "To finish",
            TopicState::Done => "Done",
        }
    }
}

/// Something a topic is about, that a card can link to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TopicLink {
    /// A task manager's project, by provider and group id (as the snapshot's
    /// tickets name it).
    Project {
        provider: String,
        id: String,
        #[serde(default)]
        name: String,
    },
    /// A ticket, by its key.
    Ticket {
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    /// An OpenSpec change, by id.
    Change { id: String },
    /// A pull request, by URL.
    Pr {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    /// A repository, by name.
    Repo { name: String },
    /// Anything else worth a click.
    Url { url: String, label: String },
}

impl TopicLink {
    /// What a chip for it says.
    pub fn label(&self) -> String {
        match self {
            TopicLink::Project { name, id, .. } if name.is_empty() => format!("project {id}"),
            TopicLink::Project { name, .. } => name.clone(),
            TopicLink::Ticket { key, .. } => key.clone(),
            TopicLink::Change { id } => id.clone(),
            TopicLink::Pr { url, .. } => match url.rsplit_once("/pull/") {
                Some((_, n)) => format!("#{n}"),
                None => "PR".to_string(),
            },
            TopicLink::Repo { name } => name.clone(),
            TopicLink::Url { label, .. } => label.clone(),
        }
    }

    /// Where a click goes, when it goes to the browser.
    pub fn url(&self) -> Option<&str> {
        match self {
            TopicLink::Ticket { url, .. } => url.as_deref(),
            TopicLink::Pr { url, .. } | TopicLink::Url { url, .. } => Some(url),
            _ => None,
        }
    }
}

/// A cluster of topics: a product area, an initiative, a theme.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Area {
    /// Stable across sorts: a short slug.
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// One piece of work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapTopic {
    /// Stable across sorts: a short slug, kept while it is the same work.
    pub id: String,
    /// The [`Area`] it is in, by id.
    pub area: String,
    pub title: String,
    /// What the work is and where it stands, in a sentence or two.
    pub summary: String,
    pub state: TopicState,
    /// What is left, or the next step and whose it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// Its sessions, by the ids the snapshot gave them.
    #[serde(default)]
    pub sessions: Vec<String>,
    #[serde(default)]
    pub links: Vec<TopicLink>,
}

/// What the curator publishes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetMap {
    /// The areas, most important first.
    pub areas: Vec<Area>,
    /// The topics; inside an area, in the order to show them.
    pub topics: Vec<MapTopic>,
    /// One line on the whole fleet, for the top of the view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headline: Option<String>,
    /// Lines the curator thinks are missing. A topic it puts on one names
    /// its id as the `area`; the daemon turns them into suggestions
    /// ([`crate::lines::LineIdea`]) and keeps none here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_lines: Vec<crate::lines::Line>,
    /// Unix millis the daemon received it. Set by the daemon.
    #[serde(default)]
    pub published_at: u64,
}

impl FleetMap {
    /// Check a map the curator sent, saying what to fix. Every topic names a
    /// known area; ids are unique; text is not empty and not too long; a
    /// session is on at most one topic.
    pub fn validate(&self) -> Result<(), String> {
        if self.areas.len() > MAX_AREAS {
            return Err(format!(
                "{} areas; keep it to {MAX_AREAS} or fewer by merging the small ones",
                self.areas.len()
            ));
        }
        self.validate_content()
    }

    /// [`Self::validate`] without the limit on areas, for a map whose areas
    /// are the person's lines: how many those are is not the curator's to fix.
    pub fn validate_content(&self) -> Result<(), String> {
        if self.topics.len() > MAX_TOPICS {
            return Err(format!(
                "{} topics; keep it to {MAX_TOPICS} or fewer: drop old done ones, merge small ones",
                self.topics.len()
            ));
        }
        let mut areas = HashSet::new();
        for area in &self.areas {
            check_id("area", &area.id)?;
            check_text(&format!("area `{}` title", area.id), &area.title, TITLE_MAX)?;
            if !areas.insert(area.id.as_str()) {
                return Err(format!("area `{}` is listed twice", area.id));
            }
        }
        let mut topics = HashSet::new();
        let mut sessions: HashSet<&str> = HashSet::new();
        for topic in &self.topics {
            check_id("topic", &topic.id)?;
            if !topics.insert(topic.id.as_str()) {
                return Err(format!("topic `{}` is listed twice", topic.id));
            }
            if !areas.contains(topic.area.as_str()) {
                return Err(format!(
                    "topic `{}` is in area `{}`, which is not in `areas`",
                    topic.id, topic.area
                ));
            }
            check_text(
                &format!("topic `{}` title", topic.id),
                &topic.title,
                TITLE_MAX,
            )?;
            check_text(
                &format!("topic `{}` summary", topic.id),
                &topic.summary,
                TEXT_MAX,
            )?;
            if let Some(next) = &topic.next {
                check_text(&format!("topic `{}` next", topic.id), next, TEXT_MAX)?;
            }
            for session in &topic.sessions {
                if !sessions.insert(session.as_str()) {
                    return Err(format!(
                        "session `{session}` is on two topics; put it on the one it works on"
                    ));
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn check_id(what: &str, id: &str) -> Result<(), String> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{what} id `{id}`: use a short slug of letters, digits and - _ . :"
        ))
    }
}

pub(crate) fn check_text(what: &str, text: &str, max: usize) -> Result<(), String> {
    let n = text.trim().chars().count();
    if n == 0 {
        Err(format!("{what} is empty"))
    } else if n > max {
        Err(format!("{what} has {n} characters; keep it under {max}"))
    } else {
        Ok(())
    }
}

/// A task manager's project a ticket is in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotProject {
    pub provider: String,
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotTicket {
    pub key: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<SnapshotProject>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotPr {
    pub url: String,
    /// `open`, `draft`, `merged` or `closed`.
    pub state: String,
}

/// One agent session, as the desktop sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotSession {
    /// The id to name it by in the map.
    pub id: String,
    pub name: String,
    /// The machine it runs on, by name.
    pub machine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tickets: Vec<SnapshotTicket>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prs: Vec<SnapshotPr>,
    /// `needs you`, `working`, `waiting` or `quiet`.
    pub state: String,
    /// What it reports doing, or what it asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
    /// The session that started it, by snapshot id when it is in the
    /// snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<String>,
    /// How long it has been idle, in words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub idle: String,
    pub last_active_ms: u64,
}

/// A project run on some machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRun {
    pub project: SnapshotProject,
    pub machine: String,
    pub sessions: Vec<String>,
    pub done: u32,
    pub total: u32,
}

/// What the desktop hands the curator.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetSnapshot {
    /// The space it is of, by name.
    pub space: String,
    pub sessions: Vec<SnapshotSession>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<SnapshotRun>,
    /// Unix millis it was taken.
    pub taken_at: u64,
}

impl FleetSnapshot {
    /// What would make the curator sort again, as a short hash: which
    /// sessions there are and what they are on. Not their state from minute
    /// to minute: the view draws that live over the map. Stable across
    /// builds (FNV-1a), since the daemon keeps the last one between them.
    pub fn fingerprint(&self) -> String {
        let mut parts: Vec<String> = self
            .sessions
            .iter()
            .map(|s| {
                let tickets: Vec<&str> = s.tickets.iter().map(|t| t.key.as_str()).collect();
                let prs: Vec<String> = s
                    .prs
                    .iter()
                    .map(|p| format!("{}={}", p.url, p.state))
                    .collect();
                format!(
                    "{}|{}|{}|{}|{}|{}",
                    s.id,
                    s.name,
                    s.repo.as_deref().unwrap_or(""),
                    tickets.join(","),
                    s.change.as_deref().unwrap_or(""),
                    prs.join(",")
                )
            })
            .collect();
        parts.sort();
        parts.push(self.space.clone());
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in parts.join("\n").bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        format!("{hash:016x}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn topic(id: &str, area: &str, sessions: &[&str]) -> MapTopic {
        MapTopic {
            id: id.into(),
            area: area.into(),
            title: format!("Title {id}"),
            summary: "What it is.".into(),
            state: TopicState::InProgress,
            next: None,
            sessions: sessions.iter().map(|s| s.to_string()).collect(),
            links: vec![],
        }
    }

    fn map(topics: Vec<MapTopic>) -> FleetMap {
        FleetMap {
            areas: vec![Area {
                id: "harness".into(),
                title: "Harness".into(),
                summary: None,
            }],
            topics,
            headline: None,
            new_lines: Vec::new(),
            published_at: 0,
        }
    }

    #[test]
    fn a_good_map_passes_and_each_mistake_is_named() {
        assert_eq!(
            map(vec![topic("fleet", "harness", &["s1"])]).validate(),
            Ok(())
        );
        let unknown_area = map(vec![topic("fleet", "mobile", &[])]).validate();
        assert!(unknown_area.unwrap_err().contains("area `mobile`"));
        let twice = map(vec![
            topic("a", "harness", &["s1"]),
            topic("b", "harness", &["s1"]),
        ]);
        assert!(
            twice
                .validate()
                .unwrap_err()
                .contains("`s1` is on two topics")
        );
        let dup = map(vec![topic("a", "harness", &[]), topic("a", "harness", &[])]);
        assert!(dup.validate().unwrap_err().contains("listed twice"));
        let mut empty = topic("a", "harness", &[]);
        empty.summary = "  ".into();
        assert!(
            map(vec![empty])
                .validate()
                .unwrap_err()
                .contains("summary is empty")
        );
        assert!(map(vec![topic("a b", "harness", &[])]).validate().is_err());
    }

    #[test]
    fn a_map_reads_the_json_the_curator_writes() {
        let json = serde_json::json!({
            "areas": [{ "id": "harness", "title": "Harness" }],
            "topics": [{
                "id": "fleet-view", "area": "harness", "title": "Fleet view",
                "summary": "A canvas of all work.", "state": "to_finish",
                "next": "Merge #12 once CI is green.",
                "sessions": ["remote:devbox:abc"],
                "links": [
                    { "kind": "pr", "url": "https://github.com/o/r/pull/12" },
                    { "kind": "project", "provider": "linear", "id": "p9", "name": "Fleet" },
                    { "kind": "ticket", "key": "NAN-1" }
                ]
            }]
        });
        let map: FleetMap = serde_json::from_value(json).expect("reads");
        assert_eq!(map.validate(), Ok(()));
        let t = &map.topics[0];
        assert_eq!(t.state, TopicState::ToFinish);
        assert_eq!(t.links[0].label(), "#12");
        assert_eq!(t.links[1].label(), "Fleet");
        assert_eq!(t.links[0].url(), Some("https://github.com/o/r/pull/12"));
    }

    #[test]
    fn the_fingerprint_follows_what_sessions_are_on_not_their_state() {
        let session = |state: &str, pr: &str| SnapshotSession {
            id: "s1".into(),
            name: "builder".into(),
            machine: "mac".into(),
            repo: Some("okena".into()),
            tickets: vec![],
            change: None,
            prs: vec![SnapshotPr {
                url: "u".into(),
                state: pr.into(),
            }],
            state: state.into(),
            doing: Some(state.into()),
            started_by: None,
            idle: String::new(),
            last_active_ms: 1,
        };
        let snap = |s: SnapshotSession| FleetSnapshot {
            space: "work".into(),
            sessions: vec![s],
            runs: vec![],
            taken_at: 0,
        };
        let a = snap(session("working", "open")).fingerprint();
        assert_eq!(a, snap(session("quiet", "open")).fingerprint());
        assert_ne!(a, snap(session("working", "merged")).fingerprint());
        assert_eq!(a.len(), 16);
    }
}
