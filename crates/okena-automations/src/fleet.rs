//! The fleet curator: one agent session per machine that sorts every session
//! the desktop sees into the fleet map (`okena_core::fleet_map`).
//!
//! The pure part: its configuration, what the daemon keeps between asks, and
//! what to tell the curator when it is asked again. The daemon's
//! `automations/fleet.rs` does the I/O. See `docs/reference/fleet.md`.

use okena_core::fleet::TopicKey;
use okena_core::fleet_map::{
    Area, FleetMap, FleetSnapshot, MapTopic, TopicLink, UNSORTED, is_unsorted,
};
use okena_core::lines::{Line, LineBook, LineIdea, LineProposal, PlacedBy, WorkFacts, place};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// `settings.automations.fleet_curator`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FleetCuratorConfig {
    /// Off: the Fleet view sorts by its own rules, and no curator is
    /// started.
    pub enabled: bool,
    /// Model for its session. `None` runs the brief's (`sonnet`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Agent CLI to launch. `None` uses `harness.agent_command`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_command: Option<String>,
    /// The project its session runs in: id, name or path. Empty is the
    /// first project that is not a worktree, as for the orchestrator.
    pub project: String,
    /// The fewest minutes between two sorts the desktop asks for on its own.
    /// **Re-sort** is not held to it.
    pub min_minutes: u32,
}

impl Default for FleetCuratorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            model: None,
            agent_command: None,
            project: String::new(),
            min_minutes: 5,
        }
    }
}

/// What the daemon keeps of the fleet between asks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FleetState {
    /// This machine's curator session, once started.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curator: Option<String>,
    /// The map it last published.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map: Option<FleetMap>,
    /// The snapshot it was last asked to sort.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<FleetSnapshot>,
    /// That snapshot's fingerprint, which the desktop compares its own with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// Unix seconds of the last ask.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asked_at: Option<i64>,
    /// Unix seconds the curator was last told to sort (or started).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub told_at: Option<i64>,
    /// Why it is to sort, while that has not been told yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
}

impl FleetState {
    /// Keep `snapshot` as the one to sort, and say why it is asked: what
    /// changed since the last one, in words for the curator.
    pub fn ask(&mut self, snapshot: FleetSnapshot, now: i64) -> String {
        let reason = match (&self.snapshot, &self.map) {
            (Some(before), Some(_)) => change(before, &snapshot),
            _ => "first sort".to_string(),
        };
        self.fingerprint = Some(snapshot.fingerprint());
        self.snapshot = Some(snapshot);
        self.asked_at = Some(now);
        self.pending = Some(reason.clone());
        reason
    }

    /// The reason to tell the curator now, if one waits and its agent is
    /// idle; taken, so it is told once.
    pub fn take_pending(&mut self, idle: bool, now: i64) -> Option<String> {
        if !idle {
            return None;
        }
        let reason = self.pending.take()?;
        self.told_at = Some(now);
        Some(reason)
    }

    /// Whether a sort is under way: asked or told since the map came.
    pub fn sorting(&self) -> bool {
        let published = self
            .map
            .as_ref()
            .map_or(0, |m| (m.published_at / 1000) as i64);
        self.pending.is_some() || self.told_at.is_some_and(|t| t > published)
    }
}

/// What changed between two snapshots, in a line: sessions that came and
/// went, and ones whose tickets, change or pull requests moved.
pub fn change(before: &FleetSnapshot, after: &FleetSnapshot) -> String {
    let ids = |s: &FleetSnapshot| -> HashSet<String> {
        s.sessions.iter().map(|s| s.id.clone()).collect()
    };
    let (old, new) = (ids(before), ids(after));
    let came: Vec<&str> = after
        .sessions
        .iter()
        .filter(|s| !old.contains(&s.id))
        .map(|s| s.name.as_str())
        .collect();
    let went = old.difference(&new).count();
    let moved: Vec<&str> = after
        .sessions
        .iter()
        .filter(|s| {
            before.sessions.iter().any(|b| {
                b.id == s.id
                    && (b.tickets != s.tickets
                        || b.change != s.change
                        || b.prs != s.prs
                        || b.name != s.name)
            })
        })
        .map(|s| s.name.as_str())
        .collect();
    let mut parts = Vec::new();
    if !came.is_empty() {
        parts.push(format!("new: {}", came.join(", ")));
    }
    if went > 0 {
        parts.push(format!("{went} closed"));
    }
    if !moved.is_empty() {
        parts.push(format!("changed: {}", moved.join(", ")));
    }
    if parts.is_empty() {
        "asked to sort again".to_string()
    } else {
        parts.join("; ")
    }
}

/// Refuse a map with a topic in an area that is not one of the person's
/// lines, saying where the topics may go.
pub fn check_lines(map: &FleetMap, book: &LineBook) -> Result<(), String> {
    let strays: Vec<String> = map
        .topics
        .iter()
        .filter(|t| book.line(&t.area).is_none() && !is_unsorted(&t.area))
        .filter(|t| !map.new_lines.iter().any(|l| l.id == t.area))
        .map(|t| format!("`{}` in `{}`", t.id, t.area))
        .collect();
    if strays.is_empty() {
        return Ok(());
    }
    let lines: Vec<String> = book.lines.iter().map(|l| format!("`{}`", l.id)).collect();
    Err(format!(
        "the areas are the person's lines, and these topics are in none: {}. Put each on \
         one of {}, on a line you suggest in `new_lines`, or in `{UNSORTED}` when none fits",
        strays.join(", "),
        lines.join(", "),
    ))
}

/// Take the lines the curator suggests out of `map`, each with the work it
/// put there that no pin or rule places. That work is unsorted until the
/// person answers. One they said no to, or have already, is not suggested;
/// nor is one with nothing on it.
pub fn take_ideas(
    map: &mut FleetMap,
    book: &LineBook,
    snapshot: Option<&FleetSnapshot>,
) -> Vec<LineIdea> {
    let mut ideas: Vec<LineIdea> = std::mem::take(&mut map.new_lines)
        .into_iter()
        .filter(|l| book.line(&l.id).is_none() && !is_unsorted(&l.id))
        .map(|line| LineIdea {
            line,
            work: Vec::new(),
        })
        .collect();
    for topic in &mut map.topics {
        let Some(idea) = ideas.iter_mut().find(|i| i.line.id == topic.area) else {
            continue;
        };
        topic.area = UNSORTED.to_string();
        let facts = facts_of(topic, snapshot);
        if matches!(
            place(book, &facts),
            Some((_, PlacedBy::Pin | PlacedBy::Rule))
        ) {
            continue;
        }
        let work = strongest(topic, &facts);
        if !idea.work.iter().any(|(id, _)| *id == work) {
            idea.work.push((work, topic.title.clone()));
        }
    }
    ideas.retain(|i| !i.work.is_empty() && !book.dismissed.contains(&i.line.id));
    ideas
}

/// Refuse suggested lines that could not be kept as they are.
pub fn check_new_lines(new: &[Line]) -> Result<(), String> {
    for line in new {
        LineBook::default().apply(line.clone().into())?;
    }
    Ok(())
}

/// Lay `map` out on the person's lines. Its areas become the lines, as the
/// person named and ordered them, and [`UNSORTED`] when a topic is in it. A
/// topic goes where a pin or a rule puts it; where only the curator puts it,
/// that is a proposal, unless the person said no to it before: then it is
/// unsorted. Returns the proposals and the ids of the topics that moved.
/// With no lines the map stays as it is.
pub fn lay_on_lines(
    map: &mut FleetMap,
    book: &LineBook,
    snapshot: Option<&FleetSnapshot>,
) -> (Vec<LineProposal>, Vec<String>) {
    let mut proposals: Vec<LineProposal> = Vec::new();
    let mut moved = Vec::new();
    if book.lines.is_empty() {
        return (proposals, moved);
    }
    for topic in &mut map.topics {
        let facts = facts_of(topic, snapshot);
        let refused = |line: &str| {
            facts
                .ids
                .iter()
                .any(|w| book.rejected.contains(&(w.clone(), line.to_string())))
        };
        let line = match place(book, &facts) {
            Some((line, PlacedBy::Pin | PlacedBy::Rule)) => line.id.clone(),
            _ if book.line(&topic.area).is_none() || refused(&topic.area) => UNSORTED.to_string(),
            _ => {
                let work = strongest(topic, &facts);
                // Two topics on the same work share its line: the first says.
                match proposals.iter().find(|p| p.work == work) {
                    Some(first) => first.line.clone(),
                    None => {
                        proposals.push(LineProposal {
                            work,
                            title: topic.title.clone(),
                            line: topic.area.clone(),
                        });
                        topic.area.clone()
                    }
                }
            }
        };
        if line != topic.area {
            if !(line == UNSORTED && is_unsorted(&topic.area)) {
                moved.push(topic.id.clone());
            }
            topic.area = line;
        }
    }
    map.areas = book
        .lines
        .iter()
        .map(|l| Area {
            id: l.id.clone(),
            title: l.title.clone(),
            summary: (!l.summary.is_empty()).then(|| l.summary.clone()),
        })
        .collect();
    if map.topics.iter().any(|t| t.area == UNSORTED) {
        map.areas.push(Area {
            id: UNSORTED.into(),
            title: "Unsorted".into(),
            summary: None,
        });
    }
    (proposals, moved)
}

/// What is known of a topic's work: what it links to, and what all its
/// sessions share. The topic's own id is first, so a pin on it wins over one
/// on something it links to.
fn facts_of(topic: &MapTopic, snapshot: Option<&FleetSnapshot>) -> WorkFacts {
    let sessions: Vec<_> = snapshot
        .iter()
        .flat_map(|s| &s.sessions)
        .filter(|s| topic.sessions.contains(&s.id))
        .collect();
    let mut changes = Vec::new();
    let mut project_ids = Vec::new();
    let mut tickets = Vec::new();
    let mut projects = Vec::new();
    let mut repo = None;
    for link in &topic.links {
        match link {
            TopicLink::Change { id } => changes.push(id.clone()),
            TopicLink::Project { provider, id, name } => {
                project_ids.push(
                    TopicKey::Project {
                        provider: provider.clone(),
                        group: id.clone(),
                    }
                    .id(),
                );
                projects.extend([id.clone(), name.clone()]);
            }
            TopicLink::Ticket { key, .. } => {
                tickets.push(TopicKey::Ticket { key: key.clone() }.id());
                projects.extend(
                    snapshot
                        .iter()
                        .flat_map(|s| &s.sessions)
                        .flat_map(|s| &s.tickets)
                        .filter(|t| t.key.eq_ignore_ascii_case(key))
                        .filter_map(|t| t.project.as_ref())
                        .flat_map(|p| [p.id.clone(), p.name.clone()]),
                );
            }
            TopicLink::Repo { name } => repo = repo.or(Some(name.clone())),
            TopicLink::Pr { .. } | TopicLink::Url { .. } => {}
        }
    }
    if changes.is_empty() {
        changes.extend(shared(sessions.iter().map(|s| s.change.as_ref())));
    }
    projects.retain(|p| !p.trim().is_empty());
    let spec = !changes.is_empty();
    let mut keys: Vec<String> = Vec::new();
    for key in topic
        .links
        .iter()
        .filter_map(|l| match l {
            TopicLink::Ticket { key, .. } => Some(key),
            _ => None,
        })
        .chain(
            sessions
                .iter()
                .flat_map(|s| s.tickets.iter().map(|t| &t.key)),
        )
    {
        if !keys.contains(key) {
            keys.push(key.clone());
        }
    }
    let mut ids = vec![
        TopicKey::Curated {
            id: topic.id.clone(),
        }
        .id(),
    ];
    ids.extend(
        changes
            .iter()
            .map(|id| TopicKey::Change { id: id.clone() }.id()),
    );
    ids.extend(project_ids);
    ids.extend(tickets);
    WorkFacts {
        ids,
        projects,
        change: changes.into_iter().next(),
        labels: snapshot
            .iter()
            .flat_map(|s| &s.sessions)
            .flat_map(|s| &s.tickets)
            .filter(|t| keys.iter().any(|k| k.eq_ignore_ascii_case(&t.key)))
            .flat_map(|t| t.labels.clone())
            .collect(),
        // As the factory has it: a spec does not go by what its agents are
        // called.
        texts: if spec {
            Vec::new()
        } else {
            std::iter::once(topic.title.clone())
                .chain(sessions.iter().map(|s| s.name.clone()))
                .chain(
                    sessions
                        .iter()
                        .flat_map(|s| s.tickets.iter().map(|t| t.title.clone())),
                )
                .collect()
        },
        tickets: keys,
        repo: repo.or_else(|| shared(sessions.iter().map(|s| s.repo.as_ref()))),
        starter: None,
    }
}

/// The id a topic's work is proposed under: its change, project or ticket,
/// which outlive the topic, else the topic.
fn strongest(topic: &MapTopic, facts: &WorkFacts) -> String {
    facts.ids.get(1).cloned().unwrap_or_else(|| {
        TopicKey::Curated {
            id: topic.id.clone(),
        }
        .id()
    })
}

/// The one value they all have; `None` when they differ or one has none.
fn shared<'a>(mut values: impl Iterator<Item = Option<&'a String>>) -> Option<String> {
    let first = values.next()??;
    values.all(|v| v == Some(first)).then(|| first.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use okena_core::fleet_map::{SnapshotPr, SnapshotSession, TopicState};
    use okena_core::lines::{LineEdit, LineRules};

    fn session(id: &str, pr: &str) -> SnapshotSession {
        SnapshotSession {
            id: id.into(),
            name: format!("agent {id}"),
            machine: "mac".into(),
            repo: None,
            tickets: vec![],
            change: None,
            prs: vec![SnapshotPr {
                url: "u".into(),
                state: pr.into(),
            }],
            state: "working".into(),
            doing: None,
            started_by: None,
            idle: String::new(),
            last_active_ms: 0,
        }
    }

    fn snap(sessions: Vec<SnapshotSession>) -> FleetSnapshot {
        FleetSnapshot {
            space: "work".into(),
            sessions,
            runs: vec![],
            taken_at: 0,
        }
    }

    #[test]
    fn an_ask_is_told_once_when_the_curator_is_idle() {
        let mut state = FleetState::default();
        assert_eq!(
            state.ask(snap(vec![session("a", "open")]), 100),
            "first sort"
        );
        assert!(state.sorting());
        assert_eq!(state.take_pending(false, 110), None, "busy: wait");
        assert_eq!(state.take_pending(true, 120).as_deref(), Some("first sort"));
        assert_eq!(state.take_pending(true, 130), None, "told once");
        assert!(state.sorting(), "told, no map since");
        state.map = Some(FleetMap {
            published_at: 140_000,
            ..Default::default()
        });
        assert!(!state.sorting());
        assert_eq!(
            state.fingerprint,
            Some(snap(vec![session("a", "open")]).fingerprint())
        );
    }

    #[test]
    fn a_later_ask_says_what_changed() {
        let mut state = FleetState {
            map: Some(FleetMap::default()),
            ..Default::default()
        };
        state.ask(snap(vec![session("a", "open"), session("b", "open")]), 0);
        let reason = state.ask(snap(vec![session("a", "merged"), session("c", "open")]), 10);
        assert_eq!(reason, "new: agent c; 1 closed; changed: agent a");
        let reason = state.ask(snap(vec![session("a", "merged"), session("c", "open")]), 20);
        assert_eq!(reason, "asked to sort again");
    }

    fn put(id: &str, title: &str, rules: LineRules) -> LineEdit {
        LineEdit::Put {
            id: id.into(),
            title: title.into(),
            summary: String::new(),
            projects: rules.projects,
            changes: rules.changes,
            labels: rules.labels,
            tickets: rules.tickets,
            words: rules.words,
            repos: rules.repos,
        }
    }

    fn book() -> LineBook {
        let mut b = LineBook::default();
        b.apply(put("erp", "ERP", LineRules::default())).unwrap();
        b.apply(put(
            "tools",
            "Internal tools",
            LineRules {
                repos: vec!["okena".into()],
                ..Default::default()
            },
        ))
        .unwrap();
        b
    }

    fn topic(id: &str, area: &str, links: Vec<TopicLink>) -> MapTopic {
        MapTopic {
            id: id.into(),
            area: area.into(),
            title: format!("Title {id}"),
            summary: "What it is.".into(),
            state: TopicState::InProgress,
            next: None,
            sessions: vec![],
            links,
        }
    }

    fn change_link(id: &str) -> TopicLink {
        TopicLink::Change { id: id.into() }
    }

    fn areas(map: &FleetMap) -> Vec<(&str, &str)> {
        map.areas
            .iter()
            .map(|a| (a.id.as_str(), a.title.as_str()))
            .collect()
    }

    #[test]
    fn a_map_cannot_rename_drop_reorder_or_invent_a_line() {
        let mut map = FleetMap {
            areas: vec![
                Area {
                    id: "tools".into(),
                    title: "Renamed".into(),
                    summary: Some("Rewritten".into()),
                },
                Area {
                    id: "invented".into(),
                    title: "Invented".into(),
                    summary: None,
                },
            ],
            topics: vec![topic("a", "tools", vec![])],
            ..Default::default()
        };
        let lines = [("erp", "ERP"), ("tools", "Internal tools")];
        lay_on_lines(&mut map, &book(), None);
        assert_eq!(areas(&map), lines);
        assert_eq!(map.areas[1].summary, None);

        map.topics.push(topic("b", "_Unsorted", vec![]));
        assert_eq!(check_lines(&map, &book()), Ok(()));
        let (_, moved) = lay_on_lines(&mut map, &book(), None);
        assert!(moved.is_empty());
        assert_eq!(map.topics[1].area, UNSORTED);
        assert_eq!(areas(&map).last(), Some(&(UNSORTED, "Unsorted")));

        map.topics.push(topic("c", "invented", vec![]));
        let e = check_lines(&map, &book()).unwrap_err();
        assert!(
            e.contains("`c` in `invented`") && e.contains("`erp`"),
            "{e}"
        );
    }

    #[test]
    fn a_pin_and_a_rule_win_over_the_curator_and_the_rest_is_proposed() {
        let mut b = book();
        b.apply(LineEdit::Pin {
            work: "change:pinned".into(),
            line: Some("tools".into()),
        })
        .unwrap();
        let project = TopicLink::Project {
            provider: "linear".into(),
            id: "p1".into(),
            name: "Banks".into(),
        };
        let ticket = TopicLink::Ticket {
            key: "NAN-1".into(),
            url: None,
        };
        let mut ruled = topic("ruled", "erp", vec![]);
        ruled.sessions = vec!["s1".into()];
        let mut on_okena = session("s1", "open");
        on_okena.repo = Some("okena".into());
        let mut map = FleetMap {
            topics: vec![
                topic("pinned", "erp", vec![change_link("pinned")]),
                ruled,
                topic(
                    "spec",
                    "erp",
                    vec![ticket.clone(), project.clone(), change_link("add-x")],
                ),
                topic("banks", "erp", vec![ticket.clone(), project]),
                topic("login", "erp", vec![ticket]),
                topic("chat", "erp", vec![]),
            ],
            ..Default::default()
        };
        let (proposals, moved) = lay_on_lines(&mut map, &b, Some(&snap(vec![on_okena])));
        assert_eq!(moved, ["pinned", "ruled"]);
        assert_eq!(map.topics[0].area, "tools");
        assert_eq!(map.topics[1].area, "tools");
        let works: Vec<&str> = proposals.iter().map(|p| p.work.as_str()).collect();
        assert_eq!(
            works,
            [
                "change:add-x",
                "project:linear:p1",
                "ticket:NAN-1",
                "topic:chat"
            ]
        );
        assert!(proposals.iter().all(|p| p.line == "erp"));
    }

    #[test]
    fn a_rejected_line_is_not_proposed_again() {
        let mut b = book();
        let mut map = FleetMap {
            topics: vec![topic("x", "erp", vec![change_link("add-x")])],
            ..Default::default()
        };
        b.proposals = lay_on_lines(&mut map, &b, None).0;
        b.apply(LineEdit::Answer {
            work: "change:add-x".into(),
            line: "erp".into(),
            yes: false,
        })
        .unwrap();
        let (proposals, moved) = lay_on_lines(&mut map, &b, None);
        assert!(proposals.is_empty());
        assert_eq!(moved, ["x"]);
        assert_eq!(map.topics[0].area, UNSORTED);

        // Another line may still be proposed for it.
        map.topics[0].area = "tools".into();
        let (proposals, _) = lay_on_lines(&mut map, &b, None);
        assert_eq!(proposals[0].line, "tools");
    }

    #[test]
    fn without_lines_the_map_is_the_curators() {
        let mut map = FleetMap {
            areas: vec![Area {
                id: "harness".into(),
                title: "Harness".into(),
                summary: None,
            }],
            topics: vec![topic("a", "harness", vec![])],
            ..Default::default()
        };
        let before = map.clone();
        let (proposals, moved) = lay_on_lines(&mut map, &LineBook::default(), None);
        assert!(proposals.is_empty() && moved.is_empty());
        assert_eq!(map, before);
    }

    #[test]
    fn a_line_the_curator_misses_is_suggested_with_its_work_once() {
        let mut b = book();
        let topic = |id: &str, area: &str, key: &str| -> MapTopic {
            serde_json::from_value(serde_json::json!({
                "id": id, "area": area, "title": id, "summary": "s", "state": "in_progress",
                "links": [{ "kind": "ticket", "key": key, "url": "" }],
            }))
            .unwrap()
        };
        let sent = FleetMap {
            topics: vec![
                topic("one", "small", "NAC-1"),
                topic("two", "small", "NAC-2"),
            ],
            new_lines: vec![Line {
                id: "small".into(),
                title: "Small tickets".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(check_lines(&sent, &b).is_ok());
        b.pins.insert("ticket:NAC-2".into(), b.lines[0].id.clone());
        let mut map = sent.clone();
        let ideas = take_ideas(&mut map, &b, None);
        assert!(map.new_lines.is_empty());
        assert_eq!(ideas.len(), 1);
        assert_eq!(
            ideas[0].work,
            [("ticket:NAC-1".to_string(), "one".to_string())]
        );
        lay_on_lines(&mut map, &b, None);
        assert_eq!(map.topics[0].area, UNSORTED);
        assert_eq!(map.topics[1].area, b.lines[0].id);
        b.dismissed.insert("small".into());
        assert!(take_ideas(&mut sent.clone(), &b, None).is_empty());
        assert!(check_new_lines(&[Line::default()]).is_err());
    }
}
