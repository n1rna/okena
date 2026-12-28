//! What is known of a piece of work before [`crate::lines::place`] puts it on
//! a line.
//!
//! One place for it: the factory floor and the spec page each know the work
//! through types of their own, and must still put it on the same line. They hand what they have to [`facts`].

use crate::fleet::{FleetTicket, TopicKey, same_session};
use crate::fleet_map::{FleetMap, MapTopic, TopicLink};
use crate::lines::WorkFacts;
use crate::project_run::ProjectRun;
use crate::spec_work::SpecLink;
use std::cmp::Reverse;
use std::collections::HashMap;

/// A project run of the work.
#[derive(Clone, Debug, Default)]
pub struct RunSource<'a> {
    pub provider: &'a str,
    pub group: &'a str,
    /// The project's name; empty when the run was started without one.
    pub name: &'a str,
    /// The repository it builds in, by name, path or id; empty when unsaid.
    pub repo: &'a str,
    /// Its tickets, by key.
    pub tickets: Vec<&'a str>,
    pub active: bool,
    pub updated_at: i64,
}

impl<'a> From<&'a ProjectRun> for RunSource<'a> {
    fn from(run: &'a ProjectRun) -> Self {
        Self {
            provider: &run.spec.provider,
            group: &run.spec.group_id,
            name: &run.spec.group_name,
            repo: &run.spec.repo,
            tickets: run.tickets.iter().map(|t| t.key.as_str()).collect(),
            active: run.status.is_active(),
            updated_at: run.updated_at,
        }
    }
}

/// An open session on the work.
#[derive(Clone, Debug, Default)]
pub struct SessionSource<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub started_by: Option<&'a str>,
    /// It owns the spec.
    pub owner: bool,
    /// A project run names it.
    pub on_run: bool,
    pub tickets: &'a [FleetTicket],
    pub link: Option<&'a SpecLink>,
    /// The repository it works in, by name.
    pub repo: Option<&'a str>,
}

/// Everything known of one piece of work.
#[derive(Clone, Debug, Default)]
pub struct WorkSource<'a> {
    /// The topic it is, for work without a spec.
    pub key: Option<&'a TopicKey>,
    /// The change it builds, for a spec that has one.
    pub change: Option<&'a str>,
    pub runs: Vec<RunSource<'a>>,
    /// The curator's topics about it.
    pub topics: Vec<&'a MapTopic>,
    pub sessions: Vec<SessionSource<'a>>,
}

/// The one change a curated topic links, when it links just one: a topic
/// about several is not a spec's.
pub fn topic_change(t: &MapTopic) -> Option<&str> {
    only(t.links.iter().filter_map(|l| match l {
        TopicLink::Change { id } => Some(id.as_str()),
        _ => None,
    }))
}

/// The one project a curated topic links, as provider, id and name.
pub fn topic_project(t: &MapTopic) -> Option<(&str, &str, &str)> {
    only(t.links.iter().filter_map(|l| match l {
        TopicLink::Project { provider, id, name } => {
            Some((provider.as_str(), id.as_str(), name.as_str()))
        }
        _ => None,
    }))
}

fn only<T: PartialEq>(mut it: impl Iterator<Item = T>) -> Option<T> {
    let first = it.next()?;
    it.all(|x| x == first).then_some(first)
}

/// The curator's topic the session `id` is on.
pub fn topic_of_session<'a>(map: &'a FleetMap, id: &str) -> Option<&'a MapTopic> {
    map.topics
        .iter()
        .find(|t| t.sessions.iter().any(|s| same_session(s, id)))
}

/// The change of the project `(provider, group)` whose run names none: the
/// one a curated topic about the project links, else the one of a session
/// linked to it. `links` are the sessions' links with the change each is on.
pub fn project_change<'a>(
    (provider, group): (&str, &str),
    name: &str,
    url: Option<&str>,
    map: Option<&'a FleetMap>,
    links: impl IntoIterator<Item = (&'a SpecLink, &'a str)>,
) -> Option<&'a str> {
    map.iter()
        .flat_map(|m| &m.topics)
        .filter(|t| topic_project(t).is_some_and(|p| (p.0, p.1) == (provider, group)))
        .find_map(topic_change)
        .or_else(|| {
            links.into_iter().find_map(|(link, change)| {
                let to = link.linear_project.as_deref()?;
                (Some(to) == url || to == group || (!name.is_empty() && to == name))
                    .then_some(change)
            })
        })
}

/// The order `sessions` speak for where the work is done: a run's agents,
/// then who builds a ticket of it, then who writes it, its owner last. Where
/// it is built says more than where it is written. The same for everyone who
/// asks, whatever order they list the sessions in.
pub fn in_order(sessions: &[SessionSource]) -> Vec<usize> {
    let rank = |s: &SessionSource| {
        let role = match s {
            s if s.owner => 3,
            s if s.on_run => 0,
            s if s
                .link
                .is_some_and(|l| l.group.is_some() || l.ticket.is_some()) =>
            {
                1
            }
            _ => 2,
        };
        let started = s
            .started_by
            .is_some_and(|by| sessions.iter().any(|o| same_session(o.id, by)));
        (role, started, s.id.to_string())
    };
    let mut order: Vec<usize> = (0..sessions.len()).collect();
    order.sort_by_cached_key(|&i| rank(&sessions[i]));
    order
}

fn push(into: &mut Vec<String>, value: impl Into<String>) {
    let value = value.into();
    if !value.is_empty() && !into.contains(&value) {
        into.push(value);
    }
}

fn push_project(facts: &mut WorkFacts, provider: &str, group: &str, name: &str) {
    let key = TopicKey::Project {
        provider: provider.into(),
        group: group.into(),
    };
    push(&mut facts.ids, key.id());
    push(&mut facts.projects, group);
    push(&mut facts.projects, name);
}

/// Put together what is known of `work`; `labels` are the tickets', by key.
/// Its strongest id is first. The starter's line is left to the caller.
pub fn facts(work: &WorkSource, labels: &HashMap<String, Vec<String>>) -> WorkFacts {
    let mut facts = work.key.map(WorkFacts::of).unwrap_or_default();
    if let Some(c) = work.change {
        push(&mut facts.ids, TopicKey::Change { id: c.into() }.id());
        facts.change = Some(c.to_string());
    }
    let mut runs: Vec<&RunSource> = work.runs.iter().collect();
    runs.sort_by_key(|r| Reverse((r.active, r.updated_at)));
    for run in runs {
        push_project(&mut facts, run.provider, run.group, run.name);
        for key in &run.tickets {
            push(
                &mut facts.ids,
                TopicKey::Ticket {
                    key: key.to_string(),
                }
                .id(),
            );
        }
        if facts.repo.is_none() {
            // By name or path; a daemon's project id matches no rule.
            facts.repo = run
                .repo
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|r| !r.is_empty())
                .map(str::to_string);
        }
    }
    let mut tickets: Vec<&str> = Vec::new();
    for t in &work.topics {
        push(&mut facts.ids, TopicKey::Curated { id: t.id.clone() }.id());
        for l in &t.links {
            match l {
                TopicLink::Project { provider, id, name } => {
                    push_project(&mut facts, provider, id, name);
                }
                TopicLink::Ticket { key, .. } => tickets.push(key),
                TopicLink::Repo { name } if facts.repo.is_none() => {
                    facts.repo = Some(name.clone());
                }
                _ => {}
            }
        }
        if facts.change.is_none() {
            facts.change = topic_change(t).map(str::to_string);
        }
        push(&mut facts.texts, t.title.clone());
    }
    let sessions: Vec<&SessionSource> = in_order(&work.sessions)
        .into_iter()
        .map(|i| &work.sessions[i])
        .collect();
    for s in &sessions {
        push(&mut facts.texts, s.name);
        for t in s.tickets {
            tickets.push(&t.key);
            push(&mut facts.texts, t.title.clone());
            if let Some(p) = &t.project {
                push_project(&mut facts, &p.provider, &p.group, &p.name);
            }
        }
        if let Some(to) = s.link.and_then(|l| l.linear_project.as_deref()) {
            push(&mut facts.projects, to);
        }
    }
    // Where its agents work says more than a repository the curator links.
    if let Some(repo) = sessions.iter().find_map(|s| s.repo) {
        facts.repo = Some(repo.to_string());
    }
    if let Some(TopicKey::Repo { name }) = work.key {
        facts.repo = Some(name.clone());
    }
    for key in tickets {
        push(&mut facts.ids, TopicKey::Ticket { key: key.into() }.id());
        push(&mut facts.tickets, key);
        for label in labels.get(key).into_iter().flatten() {
            push(&mut facts.labels, label.clone());
        }
    }
    // A spec is known by its change and project: one agent on it that is
    // named after a bug does not move it.
    if facts.change.is_some() || !work.runs.is_empty() {
        facts.texts.clear();
    }
    facts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_facts_do_not_depend_on_the_order_sessions_are_listed_in() {
        let mut builds = SpecLink::to_change("c");
        builds.ticket = Some("T-1".into());
        let session = |id, repo| SessionSource {
            id,
            repo: Some(repo),
            ..Default::default()
        };
        let mut sessions = vec![
            SessionSource {
                owner: true,
                ..session("a", "plans")
            },
            session("b", "docs"),
            SessionSource {
                link: Some(&builds),
                ..session("c", "app")
            },
            SessionSource {
                on_run: true,
                ..session("d", "api")
            },
        ];
        for want in ["api", "app", "docs", "plans"] {
            let mut work = WorkSource {
                change: Some("c"),
                sessions: sessions.clone(),
                ..Default::default()
            };
            let one = facts(&work, &HashMap::new());
            work.sessions.reverse();
            assert_eq!(one, facts(&work, &HashMap::new()));
            assert_eq!(one.repo.as_deref(), Some(want));
            sessions.pop();
        }
    }
}
