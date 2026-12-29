//! Which OpenSpec change each agent session is on, from what is known of all
//! of them at once.
//!
//! A session says its change itself, or its starter does. One that says
//! neither often says enough all the same: it was started on the change's
//! Linear project, or is on one of its tickets. [`SpecIndex`] reads that off
//! the sessions that do name their change, so a new agent is with the others
//! from the moment it is listed, with nobody sorting it first.
//!
//! Only what points at one change counts: a project two changes are filed in
//! says nothing.

use crate::ProjectData;
use okena_core::fleet_map::{FleetMap, MapTopic, TopicLink, TopicState};
use okena_core::harness::AgentPurpose;
use okena_core::spec_work::SpecLink;
use okena_core::work_facts::{topic_change, topic_project};
use std::collections::{HashMap, HashSet};

/// Deepest `started_by` chain followed: a loop in the records must not hang
/// the caller.
const MAX_ANCESTORS: usize = 8;

/// What one key (a project, a ticket) says: its change, or that it is in
/// several.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Says {
    One {
        change: String,
        root: Option<String>,
    },
    Several,
}

/// See the module's documentation.
pub struct SpecIndex<'a> {
    projects: &'a [ProjectData],
    by_id: HashMap<&'a str, usize>,
    keys: HashMap<String, Says>,
    /// The teams tickets are known of, by the prefix of their keys.
    teams: HashSet<String>,
}

/// The keys a Linear project goes by, surest first: the id its page's address
/// ends in, then its name as a slug. A link holds the page or the name.
fn project_keys(named: &str) -> Vec<String> {
    let named = named.trim();
    let slug = |text: &str| {
        let mut out = String::new();
        for c in text.chars() {
            if c.is_alphanumeric() {
                out.extend(c.to_lowercase());
            } else if !out.is_empty() && !out.ends_with('-') {
                out.push('-');
            }
        }
        out.trim_end_matches('-').to_string()
    };
    let mut out = Vec::new();
    match named.split_once("/project/") {
        Some((_, rest)) => {
            let page = rest.split(['/', '?', '#']).next().unwrap_or_default();
            let (name, id) = match page.rsplit_once('-') {
                Some((name, id)) if id.len() >= 8 && id.chars().all(|c| c.is_ascii_hexdigit()) => {
                    (name, Some(id))
                }
                _ => (page, None),
            };
            out.extend(id.map(|id| format!("project-id:{}", id.to_ascii_lowercase())));
            out.push(format!("project:{}", slug(name)));
        }
        None => out.push(format!("project:{}", slug(named))),
    }
    out.retain(|k| !k.ends_with(':'));
    out
}

fn ticket_key(key: &str) -> String {
    format!("ticket:{}", key.trim().to_ascii_uppercase())
}

/// Whether `p` works on whatever comes up, and not on one thing: what it is
/// on says nothing of the others on it.
fn is_standing(p: &ProjectData) -> bool {
    matches!(
        p.agent_purpose,
        Some(
            AgentPurpose::Orchestrator | AgentPurpose::Resident { .. } | AgentPurpose::FleetCurator
        )
    )
}

/// What `p` says of its change itself, else the one okena scaffolded for it.
fn own_link(p: &ProjectData) -> Option<SpecLink> {
    if let Some(link) = p.agent.as_ref().and_then(|a| a.spec.as_ref())
        && link.name().is_some()
    {
        return Some(link.clone());
    }
    if let Some(change) = &p.spec_change {
        return Some(SpecLink {
            root: Some(p.path.clone()),
            ..SpecLink::to_change(change.clone())
        });
    }
    match &p.agent_purpose {
        Some(AgentPurpose::SpecOwner { change, .. } | AgentPurpose::SpecDraft { change, .. })
            if !change.is_empty() =>
        {
            Some(SpecLink::to_change(change.clone()))
        }
        _ => None,
    }
}

fn team_of(key: &str) -> Option<String> {
    let (team, number) = key.trim().rsplit_once('-')?;
    (!number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
        .then(|| team.to_ascii_uppercase())
}

/// The ticket keys `p` is named after, of `teams` only: `UTF-8` is none.
fn named_tickets(p: &ProjectData, teams: &HashSet<String>) -> Vec<String> {
    p.name
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|word| team_of(word).is_some_and(|team| teams.contains(&team)))
        .map(str::to_ascii_uppercase)
        .collect()
}

/// Every key `p` is on, surest first: its tickets, then its project.
fn keys_of(p: &ProjectData, teams: &HashSet<String>) -> Vec<String> {
    let link = p.agent.as_ref().and_then(|a| a.spec.as_ref());
    let mut out: Vec<String> = p
        .linked_tasks()
        .map(|t| ticket_key(&t.display_key))
        .collect();
    if let Some(link) = link {
        out.extend(link.ticket.iter().map(|t| ticket_key(t)));
    }
    out.extend(named_tickets(p, teams).iter().map(|t| ticket_key(t)));
    if let Some(link) = link {
        out.extend(link.linear_project.iter().flat_map(|l| project_keys(l)));
    }
    out
}

impl<'a> SpecIndex<'a> {
    pub fn new(projects: &'a [ProjectData]) -> Self {
        let teams: HashSet<String> = projects
            .iter()
            .flat_map(|p| p.linked_tasks())
            .filter_map(|t| team_of(&t.display_key))
            .collect();
        let mut keys: HashMap<String, Says> = HashMap::new();
        for p in projects.iter().filter(|p| !is_standing(p)) {
            let Some(link) = own_link(p) else { continue };
            let Some(change) = link.change.clone() else {
                continue;
            };
            let verify = link.verify_ticket.as_deref().map(ticket_key);
            for key in keys_of(p, &teams).into_iter().chain(verify) {
                match keys.get_mut(&key) {
                    None => {
                        let root = link.root.clone();
                        let change = change.clone();
                        keys.insert(key, Says::One { change, root });
                    }
                    Some(Says::One { change: had, root }) if *had == change => {
                        if root.is_none() {
                            *root = link.root.clone();
                        }
                    }
                    Some(says) => *says = Says::Several,
                }
            }
        }
        Self {
            projects,
            by_id: projects
                .iter()
                .enumerate()
                .map(|(i, p)| (p.id.as_str(), i))
                .collect(),
            keys,
            teams,
        }
    }

    /// The tickets a session is named after, by key.
    pub fn named_tickets(&self, p: &ProjectData) -> Vec<String> {
        named_tickets(p, &self.teams)
    }

    /// Who started `p`. A client's copy of a session has its machine in its
    /// id, and names its starter as the machine does.
    fn starter(&self, p: &ProjectData) -> Option<&'a ProjectData> {
        let by = p.started_by.as_deref()?;
        self.project(by).or_else(|| {
            let machine = p.id.strip_suffix(p.id.rsplit(':').next()?)?;
            self.project(&format!("{machine}{by}"))
        })
    }

    fn project(&self, id: &str) -> Option<&'a ProjectData> {
        self.by_id.get(id).map(|&i| &self.projects[i])
    }

    /// The link of `p` completed with the change its tickets or its project
    /// are of. `None` when they point at none.
    fn pointed_at(&self, p: &ProjectData) -> Option<SpecLink> {
        if is_standing(p) {
            return None;
        }
        let (key, change, root) = keys_of(p, &self.teams)
            .into_iter()
            .find_map(|key| match self.keys.get(&key)? {
                Says::One { change, root } => Some((key, change, root)),
                Says::Several => None,
            })?;
        let mut link = p
            .agent
            .as_ref()
            .and_then(|a| a.spec.clone())
            .unwrap_or_default();
        link.change = Some(change.clone());
        link.root = link.root.or_else(|| root.clone());
        link.source = Some(match key.strip_prefix("ticket:") {
            Some(ticket) => format!("ticket {ticket}"),
            None => "its Linear project".to_string(),
        });
        Some(link)
    }

    /// The link a session is on: its own, else what its tickets and its
    /// project say, else its starter's, up the chain. With the id of the
    /// session it was read from, when that is another.
    pub fn link(&self, project_id: &str) -> Option<(SpecLink, Option<String>)> {
        let mut p = self.project(project_id)?;
        for _ in 0..MAX_ANCESTORS {
            let own = own_link(p);
            let found = match own {
                Some(link) if link.change.is_some() => Some(link),
                own => self.pointed_at(p).or(own),
            };
            if let Some(mut link) = found {
                let from = (p.id != project_id).then(|| p.id.clone());
                // A child keeps only the change: its group and ticket are its
                // own to report, not its parent's.
                if from.is_some() {
                    link.group = None;
                    link.ticket = None;
                }
                return Some((link, from));
            }
            p = self.starter(p)?;
        }
        None
    }

    /// The change a session is on.
    pub fn change(&self, project_id: &str) -> Option<String> {
        self.link(project_id)?.0.change
    }

    /// The work a session is on, by a name everyone on it shares: its change,
    /// else its Linear project, else its ticket.
    pub fn work(&self, project_id: &str) -> Option<String> {
        if let Some(change) = self.change(project_id) {
            return Some(format!("change:{change}"));
        }
        let mut p = self.project(project_id)?;
        for _ in 0..MAX_ANCESTORS {
            if is_standing(p) {
                return None;
            }
            let keys = keys_of(p, &self.teams);
            let project = keys.iter().find(|k| k.starts_with("project:"));
            if let Some(key) = project.or(keys.first()) {
                return Some(key.clone());
            }
            p = self.starter(p)?;
        }
        None
    }

    /// The other open agent sessions on the same work.
    pub fn team(&self, project_id: &str) -> Vec<&'a ProjectData> {
        let Some(work) = self.work(project_id) else {
            return Vec::new();
        };
        self.projects
            .iter()
            .filter(|p| p.id != project_id && p.is_any_agent_session())
            .filter(|p| !p.is_closed() && !is_standing(p))
            .filter(|p| self.work(&p.id).as_ref() == Some(&work))
            .collect()
    }

    /// `map` with the open sessions the curator has not placed yet put where
    /// they show: on the topic of their change, else the one a session on the
    /// same change is on, else the one of their project, a ticket or who
    /// started them. With `gather`, the sessions of a change no topic is
    /// about get one of their own, when there are two or more.
    pub fn place_new(&self, map: Option<&FleetMap>, gather: bool) -> Option<FleetMap> {
        let mut out = map.cloned().unwrap_or_default();
        let on: HashSet<String> = out
            .topics
            .iter()
            .flat_map(|t| t.sessions.iter().cloned())
            .collect();
        let new: Vec<&ProjectData> = self
            .projects
            .iter()
            .filter(|p| {
                p.is_any_agent_session() && !p.is_closed() && !is_standing(p) && !on.contains(&p.id)
            })
            .collect();
        if new.is_empty() {
            return map.cloned();
        }
        let of_change: HashMap<String, usize> = {
            let mut found = HashMap::new();
            for (i, t) in out.topics.iter().enumerate() {
                if let Some(c) = topic_change(t) {
                    found.entry(c.to_string()).or_insert(i);
                }
            }
            for (i, t) in out.topics.iter().enumerate() {
                // One about several changes is not where any of them goes.
                if t.links
                    .iter()
                    .any(|l| matches!(l, TopicLink::Change { .. }))
                {
                    continue;
                }
                for c in t.sessions.iter().filter_map(|s| self.change(s)) {
                    found.entry(c).or_insert(i);
                }
            }
            found
        };
        let mut alone: Vec<(String, Vec<&ProjectData>)> = Vec::new();
        let mut later: Vec<&ProjectData> = Vec::new();
        for p in new {
            let change = self.change(&p.id);
            if let Some(&at) = change.as_ref().and_then(|c| of_change.get(c)) {
                out.topics[at].sessions.push(p.id.clone());
                continue;
            }
            let keys: HashSet<String> = keys_of(p, &self.teams).into_iter().collect();
            let by_key = out.topics.iter().position(|t| {
                t.links.iter().any(|l| match l {
                    TopicLink::Ticket { key, .. } => keys.contains(&ticket_key(key)),
                    _ => false,
                }) || topic_project(t)
                    .is_some_and(|(_, _, name)| project_keys(name).iter().any(|k| keys.contains(k)))
            });
            if let Some(at) = by_key {
                out.topics[at].sessions.push(p.id.clone());
                continue;
            }
            match change {
                Some(c) => match alone.iter_mut().find(|(had, _)| *had == c) {
                    Some((_, on)) => on.push(p),
                    None => alone.push((c, vec![p])),
                },
                None => later.push(p),
            }
        }
        if gather {
            for (change, on) in alone.into_iter().filter(|(_, on)| on.len() > 1) {
                let title = on
                    .iter()
                    .find_map(|p| self.link(&p.id)?.0.title)
                    .unwrap_or_else(|| okena_core::factory_floor::words(&change));
                out.topics.push(MapTopic {
                    id: format!("change-{change}"),
                    area: String::new(),
                    title,
                    summary: format!("The agents on {change}"),
                    state: TopicState::InProgress,
                    next: None,
                    sessions: on.iter().map(|p| p.id.clone()).collect(),
                    links: vec![TopicLink::Change { id: change }],
                });
            }
        }
        // Who started them last: that may itself have been placed just now.
        for p in later {
            let mut by = self.starter(p);
            for _ in 0..MAX_ANCESTORS {
                let Some(starter) = by else { break };
                if let Some(t) = out
                    .topics
                    .iter_mut()
                    .find(|t| t.sessions.contains(&starter.id))
                {
                    t.sessions.push(p.id.clone());
                    break;
                }
                by = self.starter(starter);
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn session(id: &str, spec: Value) -> ProjectData {
        serde_json::from_value(json!({
            "id": id, "name": id, "path": "/repo", "custom_session": "Lab",
            "agent": { "spec": spec },
        }))
        .unwrap()
    }

    const PAGE: &str = "https://linear.app/n/project/erp-integrations-lab-82ea91a03892";

    fn lab() -> Vec<ProjectData> {
        vec![
            session(
                "writes",
                json!({ "change": "add-lab", "root": "/repo", "linear_project": PAGE, "verify_ticket": "NAN-9" }),
            ),
            session("verifies", json!({ "linear_project": PAGE })),
            session("new", json!({ "linear_project": "ERP (Integrations) Lab" })),
        ]
    }

    #[test]
    fn a_session_on_the_changes_project_is_on_the_change() {
        let projects = lab();
        let index = SpecIndex::new(&projects);
        for id in ["writes", "verifies", "new"] {
            assert_eq!(index.change(id).as_deref(), Some("add-lab"), "{id}");
        }
        let (link, from) = index.link("verifies").unwrap();
        assert_eq!((link.root.as_deref(), from), (Some("/repo"), None));
        assert_eq!(link.source.as_deref(), Some("its Linear project"));
        assert_eq!(link.linear_project.as_deref(), Some(PAGE));
    }

    #[test]
    fn a_renamed_project_is_known_by_its_pages_id() {
        let mut projects = lab();
        projects.push(session(
            "renamed",
            json!({ "linear_project": "https://linear.app/n/project/erp-lab-82ea91a03892/overview" }),
        ));
        assert_eq!(
            SpecIndex::new(&projects).change("renamed").as_deref(),
            Some("add-lab")
        );
    }

    #[test]
    fn a_specs_owner_is_on_its_change_by_what_it_was_started_for() {
        let mut projects = lab();
        let mut owner = session("owner", json!(null));
        owner.agent = None;
        owner.agent_purpose = Some(AgentPurpose::SpecOwner {
            root: "spec:store:plans".into(),
            change: "add-lab".into(),
        });
        projects.push(owner);
        let index = SpecIndex::new(&projects);
        assert_eq!(index.work("owner"), index.work("writes"));
    }

    #[test]
    fn the_agents_on_one_piece_of_work_are_a_team_with_or_without_a_spec() {
        let mut projects = lab();
        let billing = "https://linear.app/n/project/billing-0011223344";
        projects.push(session("a", json!({ "linear_project": billing })));
        projects.push(session("b", json!({ "linear_project": "Billing" })));
        projects.push(session("alone", json!(null)));
        let index = SpecIndex::new(&projects);
        let team = |id: &str| {
            index
                .team(id)
                .iter()
                .map(|p| p.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(index.work("new").as_deref(), Some("change:add-lab"));
        assert_eq!(team("new"), ["writes", "verifies"]);
        assert_eq!(index.work("a").as_deref(), Some("project:billing"));
        assert_eq!(team("a"), ["b"]);
        assert!(index.work("alone").is_none() && team("alone").is_empty());
    }

    #[test]
    fn a_session_on_a_ticket_of_the_change_is_on_it() {
        let mut projects = lab();
        projects.push(session("qa", json!({ "ticket": "nan-9" })));
        let (link, _) = SpecIndex::new(&projects).link("qa").unwrap();
        assert_eq!(link.change.as_deref(), Some("add-lab"));
        assert_eq!(
            link.ticket.as_deref(),
            Some("nan-9"),
            "its own ticket stays"
        );
        assert_eq!(link.source.as_deref(), Some("ticket NAN-9"));
    }

    #[test]
    fn a_project_with_two_changes_says_nothing_but_a_ticket_still_does() {
        let mut projects = lab();
        projects.push(session(
            "other",
            json!({ "change": "add-more", "linear_project": PAGE }),
        ));
        projects.push(session(
            "qa",
            json!({ "ticket": "NAN-9", "linear_project": PAGE }),
        ));
        let index = SpecIndex::new(&projects);
        assert_eq!(index.change("verifies"), None);
        assert_eq!(index.change("writes").as_deref(), Some("add-lab"));
        assert_eq!(index.change("qa").as_deref(), Some("add-lab"));
    }

    #[test]
    fn a_resident_neither_says_nor_is_told() {
        let mut projects = lab();
        projects[0].agent_purpose = Some(AgentPurpose::Resident {
            id: "butler".into(),
        });
        assert_eq!(SpecIndex::new(&projects).change("verifies"), None);
        let mut projects = lab();
        projects[1].agent_purpose = Some(AgentPurpose::Resident {
            id: "butler".into(),
        });
        assert_eq!(SpecIndex::new(&projects).change("verifies"), None);
    }

    fn map(topics: Value) -> FleetMap {
        serde_json::from_value(json!({ "areas": [{ "id": "a", "title": "A" }], "topics": topics }))
            .unwrap()
    }

    fn topic(id: &str, sessions: Value, links: Value) -> Value {
        json!({ "id": id, "area": "a", "title": id, "summary": "s", "state": "in_progress",
                "sessions": sessions, "links": links })
    }

    fn on(map: &Option<FleetMap>, topic: &str) -> Vec<String> {
        let topics = &map.as_ref().unwrap().topics;
        topics
            .iter()
            .find(|t| t.id == topic)
            .map(|t| t.sessions.clone())
            .unwrap_or_default()
    }

    #[test]
    fn a_new_session_is_on_the_topic_of_its_change_before_the_curator_sorts() {
        let projects = lab();
        let index = SpecIndex::new(&projects);
        let linked = map(json!([topic(
            "lab",
            json!(["writes"]),
            json!([{ "kind": "change", "id": "add-lab" }])
        )]));
        assert_eq!(
            on(&index.place_new(Some(&linked), false), "lab"),
            ["writes", "verifies", "new"]
        );
        // The topic names no change: who is on it says so.
        let bare = map(json!([topic("lab", json!(["writes"]), json!([]))]));
        assert_eq!(
            on(&index.place_new(Some(&bare), false), "lab"),
            ["writes", "verifies", "new"]
        );
    }

    #[test]
    fn what_the_curator_placed_stays_where_it_is() {
        let projects = lab();
        let sorted = map(json!([
            topic(
                "lab",
                json!(["writes"]),
                json!([{ "kind": "change", "id": "add-lab" }])
            ),
            topic("else", json!(["verifies", "new"]), json!([])),
        ]));
        assert_eq!(
            SpecIndex::new(&projects).place_new(Some(&sorted), true),
            Some(sorted)
        );
    }

    #[test]
    fn with_no_map_the_agents_of_a_change_are_together() {
        let projects = lab();
        let index = SpecIndex::new(&projects);
        assert_eq!(
            on(&index.place_new(None, true), "change-add-lab"),
            ["writes", "verifies", "new"]
        );
        assert!(index.place_new(None, false).unwrap().topics.is_empty());
    }

    #[test]
    fn a_session_is_on_the_ticket_it_is_named_after() {
        let mut projects = lab();
        projects[0].task_ref = Some(
            serde_json::from_value(json!({
                "id": { "provider": "linear", "external_id": "u" },
                "display_key": "NAN-5", "title": "t", "url": "",
            }))
            .unwrap(),
        );
        let mut named = session("named", json!(null));
        named.name = "NAN-5 screens, UTF-8".into();
        projects.push(named);
        let index = SpecIndex::new(&projects);
        assert_eq!(index.named_tickets(&projects[3]), ["NAN-5"]);
        assert_eq!(index.change("named").as_deref(), Some("add-lab"));
    }

    #[test]
    fn a_clients_copy_finds_who_started_it() {
        let mut child = session("remote:box:child", json!(null));
        child.started_by = Some("writes".into());
        let projects = vec![
            session("remote:box:writes", json!({ "change": "add-lab" })),
            child,
        ];
        assert_eq!(
            SpecIndex::new(&projects)
                .change("remote:box:child")
                .as_deref(),
            Some("add-lab")
        );
    }

    #[test]
    fn a_session_with_nothing_said_goes_with_who_started_it() {
        let mut projects = lab();
        let mut helper = session("helper", json!(null));
        helper.started_by = Some("solo".into());
        projects.push(session("solo", json!(null)));
        projects.push(helper);
        let sorted = map(json!([topic("fix", json!(["solo"]), json!([]))]));
        assert_eq!(
            on(
                &SpecIndex::new(&projects).place_new(Some(&sorted), true),
                "fix"
            ),
            ["solo", "helper"]
        );
    }
}
