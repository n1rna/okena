//! The fleet: every piece of work in a space, as topics with their agents.
//!
//! A **topic** is a piece of work a group of agent sessions shares: a Linear
//! project, a spec change, a ticket, a repository, or nothing in particular.
//! Every session goes under exactly one, decided by [`topic_of`]; a session
//! another session started goes under its starter's topic, as a child row.
//! Topics are placed in lanes by how much they want you ([`Heat`]).
//!
//! Pure and GPUI-free, like `agent_studio` and `project_studio`: the client
//! turns what its mirror knows into a [`FleetInput`], and draws the
//! [`FleetGraph`] [`assemble`] makes of it where [`layout`] puts it.

use crate::agent_studio::Urgency;
use crate::fleet_map::{FleetMap, TopicLink, TopicState};
use std::collections::{HashMap, HashSet};

/// How long a session at its prompt stays [`Heat::Waiting`] before it is
/// [`Heat::Quiet`].
pub const QUIET_AFTER_MS: u64 = 60 * 60 * 1000;

/// The piece of work a session belongs to. Also the topic card's identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TopicKey {
    /// A task manager's project (a Linear project), by provider and group id.
    Project { provider: String, group: String },
    /// An OpenSpec change, by id.
    Change { id: String },
    /// A ticket outside any project, by its human key.
    Ticket { key: String },
    /// Work in a repository with no ticket or change, by repository name.
    Repo { name: String },
    /// Sessions with no repository at all.
    Loose,
    /// A topic of the fleet curator's map, by its id.
    Curated { id: String },
}

impl TopicKey {
    /// The small word over a topic card's title.
    pub fn kind_label(&self) -> &'static str {
        match self {
            TopicKey::Project { .. } => "Project",
            TopicKey::Change { .. } => "Spec change",
            TopicKey::Ticket { .. } => "Ticket",
            TopicKey::Repo { .. } => "Repository",
            TopicKey::Loose => "Loose",
            TopicKey::Curated { .. } => "Topic",
        }
    }

    /// A stable string for element ids and anything kept per topic.
    pub fn id(&self) -> String {
        match self {
            TopicKey::Project { provider, group } => format!("project:{provider}:{group}"),
            TopicKey::Change { id } => format!("change:{id}"),
            TopicKey::Ticket { key } => format!("ticket:{key}"),
            TopicKey::Repo { name } => format!("repo:{name}"),
            TopicKey::Loose => "loose".to_string(),
            TopicKey::Curated { id } => format!("topic:{id}"),
        }
    }
}

/// How much a session, or a topic, wants you. Hottest first, so the derived
/// order sorts lanes left to right and `min` is the hottest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Heat {
    NeedsYou,
    Working,
    Waiting,
    Quiet,
}

impl Heat {
    pub const ALL: [Heat; 4] = [Heat::NeedsYou, Heat::Working, Heat::Waiting, Heat::Quiet];

    pub const fn label(self) -> &'static str {
        match self {
            Heat::NeedsYou => "Needs you",
            Heat::Working => "Working",
            Heat::Waiting => "Waiting",
            Heat::Quiet => "Quiet",
        }
    }
}

/// What a session is doing, as far as the fleet cares. The client decides it
/// from the session's activity, report, assets and loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Activity {
    /// A person has to act, and how urgently.
    NeedsYou(Urgency),
    /// The agent is under way.
    Working,
    /// Ready for review, or an open PR / a loop carries its work on.
    InReview,
    /// At its prompt or stopped, quiet for `idle_ms`.
    Idle { idle_ms: u64 },
}

/// The [`Heat`] of one session's activity.
pub fn heat_of(activity: &Activity) -> Heat {
    match activity {
        Activity::NeedsYou(_) => Heat::NeedsYou,
        Activity::Working => Heat::Working,
        Activity::InReview => Heat::Waiting,
        Activity::Idle { idle_ms } if *idle_ms < QUIET_AFTER_MS => Heat::Waiting,
        Activity::Idle { .. } => Heat::Quiet,
    }
}

/// A task manager's project, as a ticket's group names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectRef {
    pub provider: String,
    pub group: String,
    pub name: String,
}

/// A ticket a session is on. `project` is known once the task was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FleetTicket {
    pub key: String,
    pub title: String,
    pub project: Option<ProjectRef>,
}

/// One agent session, as the client's mirror knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FleetSession {
    /// The client's project id (`remote:<connection>:<uuid>` for a remote one).
    pub id: String,
    pub name: String,
    /// The machine it runs on, by connection id.
    pub machine: String,
    /// The repository it works in, folded across machines by name.
    pub repo: Option<String>,
    /// Its tickets, the one it is named after first.
    pub tickets: Vec<FleetTicket>,
    /// The OpenSpec change it is on.
    pub change: Option<String>,
    /// The session that started it, as the daemon recorded it (may lack the
    /// connection prefix, see [`same_session`]).
    pub started_by: Option<String>,
    /// The session on its ticket's parent ticket.
    pub parent: Option<String>,
    pub activity: Activity,
    /// What it is doing in words: its report, or what it asks.
    pub doing: Option<String>,
    /// How long it has been idle, pre-formatted.
    pub idle: String,
    /// Unix millis of its last activity; orders rows and topics.
    pub last_active_ms: u64,
}

/// A project run, which names the sessions it started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FleetRun {
    pub project: ProjectRef,
    pub lead: Option<String>,
    pub sessions: Vec<String>,
    /// Tickets done of all its tickets.
    pub progress: (u32, u32),
}

/// Everything [`assemble`] reads.
#[derive(Clone, Debug, Default)]
pub struct FleetInput {
    pub sessions: Vec<FleetSession>,
    pub runs: Vec<FleetRun>,
    /// Ticked of all tasks, per spec change id, where known.
    pub changes: HashMap<String, (u32, u32)>,
}

/// One session's line on its topic card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FleetRow {
    pub session_id: String,
    pub name: String,
    /// Its first ticket's key.
    pub key: Option<String>,
    pub machine: String,
    pub heat: Heat,
    pub doing: Option<String>,
    pub idle: String,
    /// 0 for a session of its own, 1 for one it started, and so on.
    pub depth: usize,
}

/// One topic card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Topic {
    pub key: TopicKey,
    pub title: String,
    /// The machines its sessions run on, in the order first seen.
    pub machines: Vec<String>,
    /// The hottest of its rows.
    pub heat: Heat,
    /// Its sessions, each followed by the ones it started.
    pub rows: Vec<FleetRow>,
    /// How many rows need you.
    pub needs: usize,
    /// Done of all, from the run or the change.
    pub progress: Option<(u32, u32)>,
    pub last_active_ms: u64,
    /// The area it is in, by id, when the graph has areas.
    pub area: Option<String>,
    /// What the curator says of it, for a topic of its map.
    pub curated: Option<Curated>,
}

/// What the fleet curator says of a topic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Curated {
    pub summary: String,
    pub next: Option<String>,
    pub state: TopicState,
    pub links: Vec<TopicLink>,
}

/// One entry of the needs-you rail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeedItem {
    pub session_id: String,
    pub name: String,
    pub topic: TopicKey,
    pub urgency: Urgency,
    pub doing: Option<String>,
}

/// What the fleet view draws.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FleetGraph {
    /// Hottest lane first; inside one, by needs, then most recent.
    pub topics: Vec<Topic>,
    /// Most urgent first, then most recent.
    pub needs: Vec<NeedItem>,
    /// The areas, `(id, title)`, in the order to show them. Empty without a
    /// map.
    pub areas: Vec<(String, String)>,
    /// The curator's line on the whole fleet.
    pub headline: Option<String>,
}

/// Whether `a` and `b` name the same session, however each is prefixed: a
/// remote session's id carries its connection in the client's mirror, and
/// the daemon's records (`started_by`) do not.
pub fn same_session(a: &str, b: &str) -> bool {
    let under = |long: &str, short: &str| {
        long.strip_suffix(short)
            .is_some_and(|prefix| prefix.ends_with(':'))
    };
    a == b || under(a, b) || under(b, a)
}

/// The topic `session` belongs to on its own, ignoring who started it. The
/// first rule that applies wins:
///
/// 1. a project run started it (its lead or one of its workers);
/// 2. one of its tickets is in a project;
/// 3. it is on a spec change;
/// 4. it is on a ticket;
/// 5. it works in a repository;
/// 6. otherwise, loose.
pub fn topic_of(session: &FleetSession, runs: &[FleetRun]) -> TopicKey {
    let in_run = runs.iter().find(|run| {
        run.lead
            .iter()
            .chain(&run.sessions)
            .any(|s| same_session(s, &session.id))
    });
    if let Some(run) = in_run {
        return project_key(&run.project);
    }
    topic_by_work(
        &session.tickets,
        session.change.as_deref(),
        session.repo.as_deref(),
    )
}

/// The rules of [`topic_of`] after the first: the topic of a session no run
/// started, by what it is on.
pub fn topic_by_work(
    tickets: &[FleetTicket],
    change: Option<&str>,
    repo: Option<&str>,
) -> TopicKey {
    if let Some(project) = tickets.iter().find_map(|t| t.project.as_ref()) {
        return project_key(project);
    }
    if let Some(change) = change {
        return TopicKey::Change { id: change.into() };
    }
    if let Some(ticket) = tickets.first() {
        return TopicKey::Ticket {
            key: ticket.key.clone(),
        };
    }
    match repo {
        Some(name) => TopicKey::Repo { name: name.into() },
        None => TopicKey::Loose,
    }
}

fn project_key(project: &ProjectRef) -> TopicKey {
    TopicKey::Project {
        provider: project.provider.clone(),
        group: project.group.clone(),
    }
}

fn urgency_rank(urgency: Urgency) -> u8 {
    match urgency {
        Urgency::Blocking => 0,
        Urgency::Failing => 1,
        Urgency::Review => 2,
    }
}

/// Each session's starter among `sessions`, by index: who started it, else
/// the session on its parent ticket. Never itself.
pub(crate) fn starters(sessions: &[FleetSession]) -> Vec<Option<usize>> {
    let find = |id: &str| sessions.iter().position(|s| same_session(&s.id, id));
    sessions
        .iter()
        .enumerate()
        .map(|(i, s)| {
            s.started_by
                .as_deref()
                .and_then(find)
                .or_else(|| s.parent.as_deref().and_then(find))
                .filter(|&p| p != i)
        })
        .collect()
}

/// The session at the top of `i`'s chain of starters. A cycle has no top, so
/// its lowest index stands for it — the same one from wherever the chain is
/// entered, so every member lands in one topic.
fn root(i: usize, starters: &[Option<usize>]) -> usize {
    let mut path = vec![i];
    let mut at = i;
    while let Some(next) = starters[at] {
        if let Some(k) = path.iter().position(|&p| p == next) {
            // `path[k..]` holds `next` at least, so the min is never missing.
            return path[k..].iter().copied().min().unwrap_or(next);
        }
        path.push(next);
        at = next;
    }
    at
}

/// Group the sessions into topics and rank what needs you.
pub fn assemble(input: &FleetInput) -> FleetGraph {
    let sessions = &input.sessions;
    let starters = starters(sessions);
    let roots: Vec<usize> = (0..sessions.len()).map(|i| root(i, &starters)).collect();

    // Topic of every session: its root's own topic.
    let mut order: Vec<TopicKey> = Vec::new();
    let mut members: HashMap<TopicKey, Vec<usize>> = HashMap::new();
    for (i, &r) in roots.iter().enumerate() {
        let key = topic_of(&sessions[r], &input.runs);
        if !members.contains_key(&key) {
            order.push(key.clone());
        }
        members.entry(key).or_default().push(i);
    }

    // Recency first, then name, so the same input always draws the same.
    let rank = |&a: &usize, &b: &usize| {
        let (x, y) = (&sessions[a], &sessions[b]);
        heat_of(&x.activity)
            .cmp(&heat_of(&y.activity))
            .then(y.last_active_ms.cmp(&x.last_active_ms))
            .then(x.name.cmp(&y.name))
            .then(x.id.cmp(&y.id))
    };

    let mut topics: Vec<Topic> = order
        .into_iter()
        .map(|key| {
            let ids = &members[&key];
            // Children by starter, inside this topic. A cycle's root keeps no
            // starter, which breaks the cycle there.
            let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
            let mut tops: Vec<usize> = Vec::new();
            for &i in ids {
                match starters[i].filter(|_| roots[i] != i) {
                    Some(p) => children.entry(p).or_default().push(i),
                    None => tops.push(i),
                }
            }
            tops.sort_by(rank);
            for list in children.values_mut() {
                list.sort_by(rank);
            }
            let mut rows = Vec::new();
            let mut seen = HashSet::new();
            let mut stack: Vec<(usize, usize)> = tops.iter().rev().map(|&i| (i, 0)).collect();
            while let Some((i, depth)) = stack.pop() {
                if !seen.insert(i) {
                    continue;
                }
                let s = &sessions[i];
                rows.push(FleetRow {
                    session_id: s.id.clone(),
                    name: s.name.clone(),
                    key: s.tickets.first().map(|t| t.key.clone()),
                    machine: s.machine.clone(),
                    heat: heat_of(&s.activity),
                    doing: s.doing.clone(),
                    idle: s.idle.clone(),
                    depth,
                });
                if let Some(kids) = children.get(&i) {
                    stack.extend(kids.iter().rev().map(|&k| (k, depth + 1)));
                }
            }

            let mut machines: Vec<String> = Vec::new();
            for &i in ids {
                if !machines.contains(&sessions[i].machine) {
                    machines.push(sessions[i].machine.clone());
                }
            }
            let top = &sessions[*tops.first().unwrap_or(&ids[0])];
            let (title, progress) = match &key {
                TopicKey::Project { provider, group } => {
                    let run = input
                        .runs
                        .iter()
                        .find(|r| &r.project.provider == provider && &r.project.group == group);
                    let name = run.map(|r| r.project.name.clone()).or_else(|| {
                        ids.iter().find_map(|&i| {
                            sessions[i].tickets.iter().find_map(|t| {
                                t.project
                                    .as_ref()
                                    .filter(|p| &p.group == group)
                                    .map(|p| p.name.clone())
                            })
                        })
                    });
                    (
                        name.unwrap_or_else(|| group.clone()),
                        run.map(|r| r.progress),
                    )
                }
                TopicKey::Change { id } => (id.clone(), input.changes.get(id).copied()),
                TopicKey::Ticket { key } => {
                    let title = top.tickets.first().map(|t| t.title.as_str()).unwrap_or("");
                    let title = if title.is_empty() {
                        key.clone()
                    } else {
                        format!("{key} {title}")
                    };
                    (title, None)
                }
                TopicKey::Repo { name } => (name.clone(), None),
                TopicKey::Loose => ("Loose sessions".to_string(), None),
                // `topic_of` never gives one: only `with_map` makes them.
                TopicKey::Curated { id } => (id.clone(), None),
            };
            let heat = rows.iter().map(|r| r.heat).min().unwrap_or(Heat::Quiet);
            Topic {
                needs: rows.iter().filter(|r| r.heat == Heat::NeedsYou).count(),
                last_active_ms: ids
                    .iter()
                    .map(|&i| sessions[i].last_active_ms)
                    .max()
                    .unwrap_or(0),
                key,
                title,
                machines,
                heat,
                rows,
                progress,
                area: None,
                curated: None,
            }
        })
        .collect();
    topics.sort_by(|a, b| {
        a.heat
            .cmp(&b.heat)
            .then(b.needs.cmp(&a.needs))
            .then(b.last_active_ms.cmp(&a.last_active_ms))
            .then(a.key.cmp(&b.key))
    });

    FleetGraph {
        needs: rank_needs(&topics, sessions),
        topics,
        areas: Vec::new(),
        headline: None,
    }
}

/// What needs you, across `topics`: most urgent first, then most recent.
fn rank_needs(topics: &[Topic], sessions: &[FleetSession]) -> Vec<NeedItem> {
    let mut needs: Vec<(NeedItem, u64)> = Vec::new();
    for topic in topics {
        for row in &topic.rows {
            let Some(s) = sessions.iter().find(|s| s.id == row.session_id) else {
                continue;
            };
            if let Activity::NeedsYou(urgency) = s.activity {
                needs.push((
                    NeedItem {
                        session_id: s.id.clone(),
                        name: s.name.clone(),
                        topic: topic.key.clone(),
                        urgency,
                        doing: s.doing.clone(),
                    },
                    s.last_active_ms,
                ));
            }
        }
    }
    needs.sort_by(|(a, at), (b, bt)| {
        urgency_rank(a.urgency)
            .cmp(&urgency_rank(b.urgency))
            .then(bt.cmp(at))
            .then(a.session_id.cmp(&b.session_id))
    });
    needs.into_iter().map(|(n, _)| n).collect()
}

/// The area of sessions the curator has not sorted yet.
pub const UNSORTED_AREA: &str = "_unsorted";

/// The heat a curated topic has from what the curator says, when no live
/// session says otherwise.
fn state_heat(state: TopicState) -> Heat {
    match state {
        TopicState::NeedsYou => Heat::NeedsYou,
        TopicState::InProgress => Heat::Working,
        TopicState::Blocked | TopicState::Waiting | TopicState::ToFinish => Heat::Waiting,
        TopicState::Done => Heat::Quiet,
    }
}

/// The graph of the curator's `map`, with the live sessions of `input` on
/// its topics. A topic's heat is its sessions' (the map is minutes old, they
/// are now), raised to Needs you when the curator says so; with none on it,
/// the curator's state. Sessions the map does not place go, sorted by the
/// rules of [`assemble`], into an area of their own first. Done topics are
/// left out unless `show_done`.
pub fn with_map(input: &FleetInput, map: &FleetMap, show_done: bool) -> FleetGraph {
    let sessions = &input.sessions;
    let mut placed: HashSet<usize> = HashSet::new();
    let mut topics: Vec<(Topic, usize)> = Vec::new();
    for (order, t) in map.topics.iter().enumerate() {
        if t.state == TopicState::Done && !show_done {
            // Its sessions are still the map's: not unsorted.
            for id in &t.sessions {
                if let Some(i) = sessions.iter().position(|s| same_session(&s.id, id)) {
                    placed.insert(i);
                }
            }
            continue;
        }
        let mine: Vec<usize> = t
            .sessions
            .iter()
            .filter_map(|id| sessions.iter().position(|s| same_session(&s.id, id)))
            .filter(|i| placed.insert(*i))
            .collect();
        // The rows as `assemble` orders them: starters before the sessions
        // they started, within this topic only.
        let sub = FleetInput {
            sessions: mine.iter().map(|&i| sessions[i].clone()).collect(),
            runs: input.runs.clone(),
            changes: input.changes.clone(),
        };
        let rows: Vec<FleetRow> = assemble(&sub)
            .topics
            .into_iter()
            .flat_map(|t| t.rows)
            .collect();
        let live = rows.iter().map(|r| r.heat).min();
        let heat = match live {
            Some(live) if t.state == TopicState::NeedsYou => live.min(Heat::NeedsYou),
            Some(live) => live,
            None => state_heat(t.state),
        };
        let mut machines: Vec<String> = Vec::new();
        for r in &rows {
            if !machines.contains(&r.machine) {
                machines.push(r.machine.clone());
            }
        }
        let progress = t.links.iter().find_map(|l| match l {
            TopicLink::Project { id, .. } => input
                .runs
                .iter()
                .find(|r| &r.project.group == id)
                .map(|r| r.progress),
            TopicLink::Change { id } => input.changes.get(id).copied(),
            _ => None,
        });
        topics.push((
            Topic {
                key: TopicKey::Curated { id: t.id.clone() },
                title: t.title.clone(),
                machines,
                heat,
                needs: rows.iter().filter(|r| r.heat == Heat::NeedsYou).count(),
                progress,
                last_active_ms: mine
                    .iter()
                    .map(|&i| sessions[i].last_active_ms)
                    .max()
                    .unwrap_or(0),
                rows,
                area: Some(t.area.clone()),
                curated: Some(Curated {
                    summary: t.summary.clone(),
                    next: t.next.clone(),
                    state: t.state,
                    links: t.links.clone(),
                }),
            },
            order,
        ));
    }

    let rest = FleetInput {
        sessions: (0..sessions.len())
            .filter(|i| !placed.contains(i))
            .map(|i| sessions[i].clone())
            .collect(),
        runs: input.runs.clone(),
        changes: input.changes.clone(),
    };
    let unsorted = assemble(&rest).topics;
    let mut areas: Vec<(String, String)> = Vec::new();
    if !unsorted.is_empty() {
        areas.push((
            UNSORTED_AREA.to_string(),
            "New since the last sort".to_string(),
        ));
    }
    areas.extend(map.areas.iter().map(|a| (a.id.clone(), a.title.clone())));

    // Hottest first, then the curator's order.
    topics.sort_by(|(a, ai), (b, bi)| {
        a.heat
            .cmp(&b.heat)
            .then(b.needs.cmp(&a.needs))
            .then(ai.cmp(bi))
    });
    let mut all: Vec<Topic> = unsorted
        .into_iter()
        .map(|t| Topic {
            area: Some(UNSORTED_AREA.to_string()),
            ..t
        })
        .collect();
    all.extend(topics.into_iter().map(|(t, _)| t));
    FleetGraph {
        needs: rank_needs(&all, sessions),
        topics: all,
        areas,
        headline: map.headline.clone(),
    }
}

/// What the lanes stand for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LaneBy {
    /// [`Heat`], hottest on the left.
    #[default]
    Heat,
    /// The machine a topic's first session runs on, in the order first seen.
    Machine,
    /// The curator's areas, in its order.
    Area,
}

/// A topic card's width, in canvas units.
pub const CARD_W: f32 = 320.0;
/// A card's header: kind, title, machines, progress.
pub const CARD_HEADER_H: f32 = 76.0;
/// A curated card's header: also the summary, the next step and the links.
pub const CURATED_HEADER_H: f32 = 168.0;
/// One agent row.
pub const ROW_H: f32 = 40.0;
/// Between lanes, and between cards in one.
pub const GAP: f32 = 24.0;
/// The lane header above the first card.
pub const LANE_HEADER_H: f32 = 28.0;

/// A topic card's size. A quiet one the curator did not write up is folded
/// to its header.
pub fn topic_size(topic: &Topic) -> (f32, f32) {
    let rows = if topic.heat == Heat::Quiet && topic.curated.is_none() {
        0
    } else {
        topic.rows.len()
    };
    (CARD_W, header_h(topic) + rows as f32 * ROW_H)
}

/// The height of a card's header.
pub fn header_h(topic: &Topic) -> f32 {
    if topic.curated.is_some() {
        CURATED_HEADER_H
    } else {
        CARD_HEADER_H
    }
}

/// One lane: what it stands for and its topics, by index into
/// [`FleetGraph::topics`], top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lane {
    pub label: String,
    pub heat: Option<Heat>,
    pub topics: Vec<usize>,
}

/// The lanes `by` makes of the graph. Every heat lane is there, empty or
/// not, so lanes keep their place as topics move.
pub fn lanes(graph: &FleetGraph, by: LaneBy) -> Vec<Lane> {
    match by {
        LaneBy::Heat => Heat::ALL
            .iter()
            .map(|&heat| Lane {
                label: heat.label().to_string(),
                heat: Some(heat),
                topics: (0..graph.topics.len())
                    .filter(|&i| graph.topics[i].heat == heat)
                    .collect(),
            })
            .collect(),
        LaneBy::Machine => {
            let mut lanes: Vec<Lane> = Vec::new();
            for (i, topic) in graph.topics.iter().enumerate() {
                let machine = topic.machines.first().cloned().unwrap_or_default();
                match lanes.iter_mut().find(|l| l.label == machine) {
                    Some(lane) => lane.topics.push(i),
                    None => lanes.push(Lane {
                        label: machine,
                        heat: None,
                        topics: vec![i],
                    }),
                }
            }
            lanes
        }
        LaneBy::Area => graph
            .areas
            .iter()
            .map(|(id, title)| Lane {
                label: title.clone(),
                heat: None,
                topics: (0..graph.topics.len())
                    .filter(|&i| graph.topics[i].area.as_deref() == Some(id))
                    .collect(),
            })
            .collect(),
    }
}

/// Where each topic card goes, in canvas units: lane by lane, left to right,
/// cards stacked under the lane's header.
pub fn layout(graph: &FleetGraph, by: LaneBy) -> HashMap<TopicKey, (f32, f32)> {
    let mut at = HashMap::new();
    for (column, lane) in lanes(graph, by).iter().enumerate() {
        let x = column as f32 * (CARD_W + GAP);
        let mut y = LANE_HEADER_H;
        for &i in &lane.topics {
            let topic = &graph.topics[i];
            at.insert(topic.key.clone(), (x, y));
            y += topic_size(topic).1 + GAP;
        }
    }
    at
}

/// A direction the keyboard moves the selection in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
    Left,
    Right,
}

/// The topic the selection moves to from `from` (`None`: nothing selected
/// yet, so the first topic). Up and down stay in a lane and stop at its
/// ends; left and right go to the nearest non-empty lane that way, at the
/// same position or its last card.
pub fn step(
    graph: &FleetGraph,
    by: LaneBy,
    from: Option<&TopicKey>,
    step: Step,
) -> Option<TopicKey> {
    let lanes: Vec<Lane> = lanes(graph, by)
        .into_iter()
        .filter(|l| !l.topics.is_empty())
        .collect();
    let key = |i: usize| graph.topics[i].key.clone();
    let first = || {
        lanes
            .first()
            .and_then(|l| l.topics.first())
            .map(|&i| key(i))
    };
    let Some(from) = from else {
        return first();
    };
    let Some((column, row)) = lanes.iter().enumerate().find_map(|(c, lane)| {
        lane.topics
            .iter()
            .position(|&i| &graph.topics[i].key == from)
            .map(|r| (c, r))
    }) else {
        // The selected topic is gone: start again.
        return first();
    };
    let lane = &lanes[column].topics;
    let at = |c: usize, r: usize| {
        let topics = &lanes[c].topics;
        key(topics[r.min(topics.len() - 1)])
    };
    Some(match step {
        Step::Up => key(lane[row.saturating_sub(1)]),
        Step::Down => key(lane[(row + 1).min(lane.len() - 1)]),
        Step::Left if column > 0 => at(column - 1, row),
        Step::Right if column + 1 < lanes.len() => at(column + 1, row),
        Step::Left | Step::Right => from.clone(),
    })
}

/// The graph narrowed to `query`, case ignored: a topic whose title matches
/// keeps every row; any other keeps the rows whose name, ticket key or what
/// they are doing matches, and is left out with none. What needs you follows
/// the rows that are left. An empty query changes nothing.
pub fn filter(graph: &FleetGraph, query: &str) -> FleetGraph {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return graph.clone();
    }
    let hit = |text: &str| text.to_lowercase().contains(&query);
    let topics: Vec<Topic> = graph
        .topics
        .iter()
        .filter_map(|topic| {
            let curated = topic
                .curated
                .as_ref()
                .is_some_and(|c| hit(&c.summary) || c.next.as_deref().is_some_and(hit));
            if hit(&topic.title) || curated {
                return Some(topic.clone());
            }
            let rows: Vec<FleetRow> = topic
                .rows
                .iter()
                .filter(|r| {
                    hit(&r.name)
                        || r.key.as_deref().is_some_and(hit)
                        || r.doing.as_deref().is_some_and(hit)
                })
                .cloned()
                .collect();
            (!rows.is_empty()).then(|| Topic {
                needs: rows.iter().filter(|r| r.heat == Heat::NeedsYou).count(),
                heat: rows.iter().map(|r| r.heat).min().unwrap_or(Heat::Quiet),
                rows,
                ..topic.clone()
            })
        })
        .collect();
    let needs = graph
        .needs
        .iter()
        .filter(|n| {
            topics
                .iter()
                .any(|t| t.rows.iter().any(|r| r.session_id == n.session_id))
        })
        .cloned()
        .collect();
    FleetGraph {
        topics,
        needs,
        ..graph.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str) -> FleetSession {
        FleetSession {
            id: id.to_string(),
            name: id.to_string(),
            machine: "local".to_string(),
            repo: Some("okena".to_string()),
            tickets: Vec::new(),
            change: None,
            started_by: None,
            parent: None,
            activity: Activity::Working,
            doing: None,
            idle: String::new(),
            last_active_ms: 0,
        }
    }

    fn project(group: &str) -> ProjectRef {
        ProjectRef {
            provider: "linear".to_string(),
            group: group.to_string(),
            name: format!("Project {group}"),
        }
    }

    fn ticket(key: &str, project: Option<ProjectRef>) -> FleetTicket {
        FleetTicket {
            key: key.to_string(),
            title: format!("Title of {key}"),
            project,
        }
    }

    fn run(group: &str, lead: Option<&str>, sessions: &[&str]) -> FleetRun {
        FleetRun {
            project: project(group),
            lead: lead.map(str::to_string),
            sessions: sessions.iter().map(|s| s.to_string()).collect(),
            progress: (2, 5),
        }
    }

    fn graph(sessions: Vec<FleetSession>, runs: Vec<FleetRun>) -> FleetGraph {
        assemble(&FleetInput {
            sessions,
            runs,
            changes: HashMap::new(),
        })
    }

    fn topic<'a>(g: &'a FleetGraph, key: &TopicKey) -> &'a Topic {
        g.topics
            .iter()
            .find(|t| &t.key == key)
            .expect("topic present")
    }

    #[test]
    fn each_rule_names_its_topic() {
        let runs = vec![run("p1", Some("lead"), &["w1"])];
        let mut s = session("w1");
        assert_eq!(
            topic_of(&s, &runs),
            TopicKey::Project {
                provider: "linear".into(),
                group: "p1".into()
            }
        );
        assert_eq!(topic_of(&session("lead"), &runs), topic_of(&s, &runs));

        s = session("a");
        s.tickets = vec![ticket("NAN-1", Some(project("p2")))];
        assert_eq!(
            topic_of(&s, &[]),
            TopicKey::Project {
                provider: "linear".into(),
                group: "p2".into()
            }
        );

        s = session("a");
        s.change = Some("chat-view".into());
        assert_eq!(
            topic_of(&s, &[]),
            TopicKey::Change {
                id: "chat-view".into()
            }
        );

        s = session("a");
        s.tickets = vec![ticket("NAN-3", None)];
        assert_eq!(
            topic_of(&s, &[]),
            TopicKey::Ticket {
                key: "NAN-3".into()
            }
        );

        assert_eq!(
            topic_of(&session("a"), &[]),
            TopicKey::Repo {
                name: "okena".into()
            }
        );

        s = session("a");
        s.repo = None;
        assert_eq!(topic_of(&s, &[]), TopicKey::Loose);
    }

    #[test]
    fn earlier_rules_win() {
        // A run worker on a ticket of another project goes by its run.
        let mut s = session("w1");
        s.tickets = vec![ticket("NAN-1", Some(project("other")))];
        s.change = Some("c".into());
        let runs = vec![run("p1", None, &["w1"])];
        assert_eq!(
            topic_of(&s, &runs),
            TopicKey::Project {
                provider: "linear".into(),
                group: "p1".into()
            }
        );
        // A ticket in a project beats the change.
        assert_eq!(
            topic_of(&s, &[]),
            TopicKey::Project {
                provider: "linear".into(),
                group: "other".into()
            }
        );
        // A change beats a bare ticket.
        s.tickets[0].project = None;
        assert_eq!(topic_of(&s, &[]), TopicKey::Change { id: "c".into() });
    }

    #[test]
    fn a_run_matches_sessions_with_or_without_their_connection_prefix() {
        let runs = vec![run("p1", None, &["uuid-1"])];
        let s = session("remote:devbox:uuid-1");
        assert!(matches!(topic_of(&s, &runs), TopicKey::Project { .. }));
    }

    #[test]
    fn a_started_session_joins_its_starters_topic_as_a_child() {
        let mut parent = session("p");
        parent.tickets = vec![ticket("NAN-318", None)];
        let mut child = session("c");
        child.change = Some("unrelated".into());
        child.started_by = Some("p".into());
        let mut grandchild = session("g");
        grandchild.started_by = Some("c".into());
        let g = graph(vec![grandchild, child, parent], vec![]);
        assert_eq!(g.topics.len(), 1);
        let t = &g.topics[0];
        assert_eq!(
            t.key,
            TopicKey::Ticket {
                key: "NAN-318".into()
            }
        );
        let rows: Vec<_> = t
            .rows
            .iter()
            .map(|r| (r.session_id.as_str(), r.depth))
            .collect();
        assert_eq!(rows, [("p", 0), ("c", 1), ("g", 2)]);
    }

    #[test]
    fn a_parent_ticket_session_counts_as_a_starter() {
        let mut epic = session("epic");
        epic.tickets = vec![ticket("NAN-10", None)];
        let mut story = session("story");
        story.tickets = vec![ticket("NAN-11", None)];
        story.parent = Some("epic".into());
        let g = graph(vec![story, epic], vec![]);
        assert_eq!(g.topics.len(), 1);
        assert_eq!(g.topics[0].rows[1].depth, 1);
    }

    #[test]
    fn a_starter_cycle_ends_in_one_topic_without_looping() {
        let mut a = session("a");
        a.started_by = Some("b".into());
        a.tickets = vec![ticket("NAN-1", None)];
        let mut b = session("b");
        b.started_by = Some("a".into());
        b.tickets = vec![ticket("NAN-2", None)];
        let g = graph(vec![a, b], vec![]);
        assert_eq!(g.topics.len(), 1);
        assert_eq!(g.topics[0].rows.len(), 2);
        // The lowest index stands for the cycle: `a`, on NAN-1.
        assert_eq!(
            g.topics[0].key,
            TopicKey::Ticket {
                key: "NAN-1".into()
            }
        );
    }

    #[test]
    fn heat_follows_the_activity() {
        use Urgency::*;
        assert_eq!(heat_of(&Activity::NeedsYou(Blocking)), Heat::NeedsYou);
        assert_eq!(heat_of(&Activity::NeedsYou(Review)), Heat::NeedsYou);
        assert_eq!(heat_of(&Activity::Working), Heat::Working);
        assert_eq!(heat_of(&Activity::InReview), Heat::Waiting);
        assert_eq!(
            heat_of(&Activity::Idle {
                idle_ms: QUIET_AFTER_MS - 1
            }),
            Heat::Waiting
        );
        assert_eq!(
            heat_of(&Activity::Idle {
                idle_ms: QUIET_AFTER_MS
            }),
            Heat::Quiet
        );
    }

    #[test]
    fn a_topic_is_as_hot_as_its_hottest_session() {
        let mut a = session("a");
        a.activity = Activity::Idle {
            idle_ms: QUIET_AFTER_MS * 3,
        };
        let mut b = session("b");
        b.activity = Activity::NeedsYou(Urgency::Blocking);
        let g = graph(vec![a, b], vec![]);
        assert_eq!(g.topics[0].heat, Heat::NeedsYou);
        assert_eq!(g.topics[0].needs, 1);
        assert_eq!(g.topics[0].rows[0].session_id, "b", "the hot row leads");
    }

    #[test]
    fn one_project_on_two_machines_is_one_topic() {
        let mut here = session("here");
        here.tickets = vec![ticket("NAN-1", Some(project("p1")))];
        let mut there = session("remote:devbox:x");
        there.machine = "devbox".into();
        there.tickets = vec![ticket("NAN-2", Some(project("p1")))];
        let g = graph(vec![here, there], vec![]);
        assert_eq!(g.topics.len(), 1);
        assert_eq!(g.topics[0].machines, ["local", "devbox"]);
        assert_eq!(g.topics[0].title, "Project p1");
    }

    #[test]
    fn a_run_gives_its_topic_a_title_and_progress() {
        let g = graph(vec![session("w1")], vec![run("p1", None, &["w1"])]);
        let t = topic(
            &g,
            &TopicKey::Project {
                provider: "linear".into(),
                group: "p1".into(),
            },
        );
        assert_eq!(t.title, "Project p1");
        assert_eq!(t.progress, Some((2, 5)));
    }

    #[test]
    fn needs_are_ranked_by_urgency_then_recency() {
        let mut review = session("review");
        review.activity = Activity::NeedsYou(Urgency::Review);
        review.last_active_ms = 50;
        let mut old = session("old");
        old.activity = Activity::NeedsYou(Urgency::Blocking);
        old.last_active_ms = 10;
        old.repo = Some("other".into());
        let mut new = session("new");
        new.activity = Activity::NeedsYou(Urgency::Blocking);
        new.last_active_ms = 20;
        let g = graph(vec![review, old, new], vec![]);
        let ids: Vec<_> = g.needs.iter().map(|n| n.session_id.as_str()).collect();
        assert_eq!(ids, ["new", "old", "review"]);
    }

    #[test]
    fn topics_sort_hottest_first() {
        let mut quiet = session("q");
        quiet.repo = Some("a".into());
        quiet.activity = Activity::Idle {
            idle_ms: QUIET_AFTER_MS * 2,
        };
        let mut hot = session("h");
        hot.repo = Some("b".into());
        hot.activity = Activity::NeedsYou(Urgency::Failing);
        let g = graph(vec![quiet, hot], vec![]);
        let heats: Vec<_> = g.topics.iter().map(|t| t.heat).collect();
        assert_eq!(heats, [Heat::NeedsYou, Heat::Quiet]);
    }

    #[test]
    fn layout_stacks_cards_per_lane_and_folds_quiet_ones() {
        let mut a = session("a");
        a.repo = Some("a".into());
        let mut b = session("b");
        b.repo = Some("b".into());
        b.last_active_ms = 5;
        let mut q = session("q");
        q.repo = Some("q".into());
        q.activity = Activity::Idle {
            idle_ms: QUIET_AFTER_MS,
        };
        let g = graph(vec![a, b, q], vec![]);
        let at = layout(&g, LaneBy::Heat);
        let repo = |n: &str| TopicKey::Repo { name: n.into() };
        // Working lane is the second: b (more recent) above a.
        assert_eq!(at[&repo("b")], (CARD_W + GAP, LANE_HEADER_H));
        assert_eq!(
            at[&repo("a")],
            (CARD_W + GAP, LANE_HEADER_H + CARD_HEADER_H + ROW_H + GAP)
        );
        assert_eq!(at[&repo("q")].0, 3.0 * (CARD_W + GAP));
        assert_eq!(topic_size(topic(&g, &repo("q"))).1, CARD_HEADER_H);
        // The same input lays out the same.
        assert_eq!(layout(&g, LaneBy::Heat), at);
    }

    #[test]
    fn machine_lanes_follow_the_first_machine() {
        let mut a = session("a");
        a.repo = Some("a".into());
        let mut b = session("b");
        b.repo = Some("b".into());
        b.machine = "devbox".into();
        let g = graph(vec![a, b], vec![]);
        let labels: Vec<_> = lanes(&g, LaneBy::Machine)
            .into_iter()
            .map(|l| l.label)
            .collect();
        assert_eq!(labels.len(), 2);
        assert!(labels.contains(&"devbox".to_string()) && labels.contains(&"local".to_string()));
        assert_eq!(
            lanes(&g, LaneBy::Heat).len(),
            4,
            "every heat lane, empty or not"
        );
    }

    fn three_lanes() -> FleetGraph {
        // Needs you: n1. Working: w1, w2. Quiet: q1.
        let mut sessions = Vec::new();
        for (id, activity, at) in [
            ("n1", Activity::NeedsYou(Urgency::Blocking), 0),
            ("w1", Activity::Working, 9),
            ("w2", Activity::Working, 5),
            (
                "q1",
                Activity::Idle {
                    idle_ms: QUIET_AFTER_MS,
                },
                0,
            ),
        ] {
            let mut s = session(id);
            s.repo = Some(id.into());
            s.activity = activity;
            s.last_active_ms = at;
            sessions.push(s);
        }
        graph(sessions, vec![])
    }

    #[test]
    fn the_selection_moves_within_and_across_lanes() {
        let g = three_lanes();
        let repo = |n: &str| TopicKey::Repo { name: n.into() };
        let go = |from: Option<&TopicKey>, s: Step| step(&g, LaneBy::Heat, from, s);
        assert_eq!(
            go(None, Step::Down),
            Some(repo("n1")),
            "nothing selected: the first"
        );
        assert_eq!(go(Some(&repo("w1")), Step::Down), Some(repo("w2")));
        assert_eq!(
            go(Some(&repo("w2")), Step::Down),
            Some(repo("w2")),
            "stops at the end"
        );
        assert_eq!(
            go(Some(&repo("w1")), Step::Up),
            Some(repo("w1")),
            "and at the top"
        );
        assert_eq!(go(Some(&repo("n1")), Step::Right), Some(repo("w1")));
        // The Waiting lane is empty: right from Working lands in Quiet, at
        // its last card when it is shorter.
        assert_eq!(go(Some(&repo("w2")), Step::Right), Some(repo("q1")));
        assert_eq!(go(Some(&repo("n1")), Step::Left), Some(repo("n1")));
        assert_eq!(go(Some(&repo("gone")), Step::Down), Some(repo("n1")));
    }

    #[test]
    fn a_filter_keeps_matching_topics_whole_and_narrows_the_rest() {
        let mut a = session("a");
        a.repo = Some("okena".into());
        a.name = "builder".into();
        let mut b = session("b");
        b.repo = Some("okena".into());
        b.name = "reviewer".into();
        b.activity = Activity::NeedsYou(Urgency::Blocking);
        let mut c = session("c");
        c.repo = Some("mobile".into());
        c.tickets = vec![ticket("NAN-7", None)];
        let g = graph(vec![a, b, c], vec![]);

        assert_eq!(filter(&g, "  "), g);
        let by_title = filter(&g, "OKENA");
        assert_eq!(by_title.topics.len(), 1);
        assert_eq!(by_title.topics[0].rows.len(), 2);

        let by_row = filter(&g, "build");
        assert_eq!(by_row.topics[0].rows.len(), 1);
        assert_eq!(
            by_row.topics[0].heat,
            Heat::Working,
            "the reviewer that needed you is out"
        );
        assert!(by_row.needs.is_empty());

        assert_eq!(
            filter(&g, "nan-7").topics[0].key,
            TopicKey::Ticket {
                key: "NAN-7".into()
            }
        );
        assert!(filter(&g, "nothing").topics.is_empty());
    }

    fn curated_map() -> FleetMap {
        serde_json::from_value(serde_json::json!({
            "headline": "One thing needs you.",
            "areas": [
                { "id": "harness", "title": "Harness" },
                { "id": "mobile", "title": "Mobile" }
            ],
            "topics": [
                { "id": "fleet", "area": "harness", "title": "Fleet view",
                  "summary": "A canvas of all work.", "state": "in_progress",
                  "sessions": ["a", "b"],
                  "links": [{ "kind": "project", "provider": "linear", "id": "p1" }] },
                { "id": "login", "area": "mobile", "title": "Login on resume",
                  "summary": "Logs out on resume.", "state": "to_finish",
                  "next": "Merge #12.", "sessions": ["gone"] },
                { "id": "old", "area": "mobile", "title": "Old thing",
                  "summary": "Shipped.", "state": "done", "sessions": ["d"] },
                { "id": "review", "area": "harness", "title": "Review me",
                  "summary": "Waits on you.", "state": "needs_you", "sessions": ["e"] }
            ]
        }))
        .expect("map")
    }

    #[test]
    fn the_curators_map_places_live_sessions_and_keeps_unfinished_work() {
        let mut b = session("b");
        b.started_by = Some("a".into());
        let mut e = session("e");
        e.activity = Activity::Idle { idle_ms: 1000 };
        let input = FleetInput {
            sessions: vec![session("a"), b, session("c"), session("d"), e],
            runs: vec![run("p1", None, &[])],
            changes: HashMap::new(),
        };
        let g = with_map(&input, &curated_map(), false);
        assert_eq!(g.headline.as_deref(), Some("One thing needs you."));
        let ids: Vec<&str> = g.areas.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            ids,
            [UNSORTED_AREA, "harness", "mobile"],
            "new sessions first"
        );

        let fleet = topic(&g, &TopicKey::Curated { id: "fleet".into() });
        let rows: Vec<(&str, usize)> = fleet
            .rows
            .iter()
            .map(|r| (r.session_id.as_str(), r.depth))
            .collect();
        assert_eq!(rows, [("a", 0), ("b", 1)], "a session it started under it");
        assert_eq!(fleet.heat, Heat::Working);
        assert_eq!(
            fleet.progress,
            Some((2, 5)),
            "the run's, through the project link"
        );
        assert_eq!(fleet.area.as_deref(), Some("harness"));

        // Nobody on it, and still there: the curator says it is unfinished.
        let login = topic(&g, &TopicKey::Curated { id: "login".into() });
        assert!(login.rows.is_empty());
        assert_eq!(login.heat, Heat::Waiting);
        assert_eq!(
            login.curated.as_ref().and_then(|c| c.next.as_deref()),
            Some("Merge #12.")
        );

        // The curator says it needs you; the idle agent on it does not.
        let review = topic(
            &g,
            &TopicKey::Curated {
                id: "review".into(),
            },
        );
        assert_eq!(review.heat, Heat::NeedsYou);

        // `c` is on no topic: unsorted, by the static rules.
        let unsorted: Vec<&Topic> = g
            .topics
            .iter()
            .filter(|t| t.area.as_deref() == Some(UNSORTED_AREA))
            .collect();
        assert_eq!(unsorted.len(), 1);
        assert_eq!(unsorted[0].rows[0].session_id, "c");

        // Done is hidden, and its session is not unsorted for it.
        assert!(
            g.topics
                .iter()
                .all(|t| t.key != TopicKey::Curated { id: "old".into() })
        );
        assert!(
            g.topics
                .iter()
                .flat_map(|t| &t.rows)
                .all(|r| r.session_id != "d")
        );
        let shown = with_map(&input, &curated_map(), true);
        assert!(
            shown
                .topics
                .iter()
                .any(|t| t.key == TopicKey::Curated { id: "old".into() })
        );

        // Lanes by area follow the curator's areas; a written-up card does not fold.
        let lanes = lanes(&g, LaneBy::Area);
        let labels: Vec<&str> = lanes.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(labels, ["New since the last sort", "Harness", "Mobile"]);
        assert_eq!(topic_size(login).1, CURATED_HEADER_H);
    }

    #[test]
    fn a_session_needing_you_lifts_its_curated_topic_and_the_filter_reads_summaries() {
        let mut a = session("a");
        a.activity = Activity::NeedsYou(Urgency::Blocking);
        let input = FleetInput {
            sessions: vec![a, session("b")],
            runs: vec![],
            changes: HashMap::new(),
        };
        let g = with_map(&input, &curated_map(), false);
        let fleet = topic(&g, &TopicKey::Curated { id: "fleet".into() });
        assert_eq!(fleet.heat, Heat::NeedsYou, "now beats the map");
        assert_eq!(g.needs.len(), 1);
        assert_eq!(
            g.topics[0].key,
            TopicKey::Curated { id: "fleet".into() },
            "hottest first"
        );

        let found = filter(&g, "logs out");
        assert_eq!(found.topics.len(), 1);
        assert_eq!(found.areas, g.areas, "the areas stay");
    }
}
