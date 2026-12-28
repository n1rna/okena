//! The fleet's input, built from the window's mirror: every live agent
//! session in the active space, what each project run on each machine says,
//! and the projects the sessions' tickets are in.

use crate::views::agent_session::AgentSessionInfo;
use crate::workspace::state::agent_links::session_repos;
use crate::workspace::state::{ProjectData, Workspace};
use okena_core::agent_activity::AgentActivity;
use okena_core::agent_studio::{Urgency, pr_state};
use okena_core::api::PrState;
use okena_core::factory::FactoryState;
use okena_core::fleet::{
    Activity, FleetInput, FleetRun, FleetSession, FleetTicket, Heat, ProjectRef, heat_of,
};
use okena_core::fleet_map::{
    FleetSnapshot, SnapshotPr, SnapshotProject, SnapshotRun, SnapshotSession, SnapshotTicket,
};
use okena_core::harness::AgentPurpose;
use okena_core::lines::Line;
use okena_core::project_run::ProjectRun;
use okena_core::spec_work::SpecLink;
use okena_core::tasks::{GroupAxis, Task};
use okena_terminal::TerminalsRegistry;
use okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
use std::collections::HashMap;

/// What the fleet read beside the mirror.
#[derive(Default)]
pub(super) struct Fetched {
    /// Each machine's project runs, by connection id.
    pub runs: Vec<(String, ProjectRun)>,
    /// Tickets as their provider has them, by the provider's id.
    pub tasks: HashMap<String, Task>,
    /// The fleet curator's map and how it is doing, from the local daemon.
    pub curator: Option<CuratorStatus>,
}

/// `FleetMapGet`'s reply.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
pub(super) struct CuratorStatus {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub min_minutes: u32,
    #[serde(default)]
    pub map: Option<okena_core::fleet_map::FleetMap>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub asked_at: Option<i64>,
    #[serde(default)]
    pub sorting: bool,
    #[serde(default)]
    pub curator: Option<CuratorSession>,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
pub(super) struct CuratorSession {
    /// Its id on the local daemon.
    pub id: String,
}

/// What [`collect`] makes: the model's input, and what the view needs to act
/// on a topic that the model does not carry.
pub(super) struct Collected {
    pub input: FleetInput,
    /// A repository topic's main checkout, by repository name.
    pub repos: HashMap<String, String>,
    /// The machine each project's run is on, by project group id.
    pub run_machines: HashMap<String, String>,
    /// What the curator is told of each session beside the model's input:
    /// its pull requests and its tickets' links, by session id.
    pub extras: HashMap<String, Extras>,
    /// What each session says of the change it is on, by session id.
    pub links: HashMap<String, SpecLink>,
}

/// What a session's snapshot carries that the model does not.
#[derive(Default)]
pub(super) struct Extras {
    pub prs: Vec<SnapshotPr>,
    pub ticket_urls: HashMap<String, String>,
}

/// Whether `p` is the fleet curator's own session, which sorts the fleet and
/// is not on it.
fn is_curator(p: &ProjectData) -> bool {
    matches!(p.agent_purpose, Some(AgentPurpose::FleetCurator))
}

/// The machine a client project id lives on.
pub(super) fn machine_of(connection_id: Option<&str>) -> String {
    connection_id
        .unwrap_or(LOCAL_DAEMON_CONNECTION_ID)
        .to_string()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// What a session is doing, as the fleet places it.
///
/// A question, a permission prompt or a blocker needs you now; work ready
/// for review needs you too, but it is your turn rather than an emergency.
/// An agent at its prompt with a PR open or a loop carrying it is waiting on
/// the world, not idle.
pub(super) fn activity(info: &AgentSessionInfo, idle_ms: u64) -> Activity {
    let live = info
        .running
        .then(|| info.live.unwrap_or(AgentActivity::Working))
        .map(|a| {
            let question = info.looped.as_ref().is_some_and(|l| l.question.is_some());
            a.with_loop_question(question)
        });
    match live {
        Some(AgentActivity::NeedsInput | AgentActivity::Blocked | AgentActivity::Unknown) => {
            Activity::NeedsYou(Urgency::Blocking)
        }
        Some(AgentActivity::ReadyForReview) => Activity::NeedsYou(Urgency::Review),
        Some(AgentActivity::Working) => Activity::Working,
        _ if info.looped.is_some()
            || info
                .assets
                .iter()
                .any(|a| matches!(pr_state(a), Some(PrState::Open | PrState::Draft))) =>
        {
            Activity::InReview
        }
        _ => Activity::Idle { idle_ms },
    }
}

/// The fleet's input for the active space.
pub(super) fn collect(
    ws: &Workspace,
    terminals: &TerminalsRegistry,
    fetched: &Fetched,
) -> Collected {
    let space = ws.active_space().to_string();
    let projects = ws.projects();
    let index = okena_state::spec_index::SpecIndex::new(projects);
    let now = now_ms();
    let mut repos: HashMap<String, String> = HashMap::new();
    let mut extras: HashMap<String, Extras> = HashMap::new();
    let mut links: HashMap<String, SpecLink> = HashMap::new();

    let sessions: Vec<FleetSession> = projects
        .iter()
        .filter(|p| {
            p.agent_role().is_some() && !p.is_closed() && p.space_id == space && !is_curator(p)
        })
        .filter_map(|p| {
            let info = AgentSessionInfo::collect(ws, terminals, &p.id)?;
            extras.insert(
                p.id.clone(),
                Extras {
                    prs: info
                        .assets
                        .iter()
                        .filter_map(|a| {
                            let state = pr_state(a)?;
                            Some(SnapshotPr {
                                url: a.url.clone()?,
                                state: match state {
                                    PrState::Open => "open",
                                    PrState::Draft => "draft",
                                    PrState::Merged => "merged",
                                    PrState::Closed => "closed",
                                }
                                .to_string(),
                            })
                        })
                        .collect(),
                    ticket_urls: p
                        .linked_tasks()
                        .filter(|t| !t.url.is_empty())
                        .map(|t| (t.display_key.clone(), t.url.clone()))
                        .collect(),
                },
            );
            let repo = session_repos(p, projects)
                .first()
                .and_then(|id| ws.project(id))
                .map(|r| {
                    repos.entry(r.name.clone()).or_insert_with(|| r.id.clone());
                    r.name.clone()
                });
            let tickets = p
                .linked_tasks()
                .map(|t| FleetTicket {
                    key: t.display_key.clone(),
                    title: t.title.clone(),
                    project: fetched.tasks.get(&t.id.external_id).and_then(|task| {
                        task.group(&GroupAxis::Project).map(|g| ProjectRef {
                            provider: task.id.provider.clone(),
                            group: g.id.clone(),
                            name: g.name.clone(),
                        })
                    }),
                })
                .collect();
            let last_active_ms = p.last_activity_at.unwrap_or(0);
            let mut tickets: Vec<FleetTicket> = tickets;
            // One started by hand and named after its ticket is on it.
            for key in index.named_tickets(p) {
                if !tickets.iter().any(|t| t.key == key) {
                    let title = p.name.replacen(&key, "", 1);
                    tickets.push(FleetTicket {
                        title: title.trim_matches([' ', ':', '-']).to_string(),
                        key,
                        project: None,
                    });
                }
            }
            let link = index.link(&p.id).map(|(link, _)| link);
            let change = link.as_ref().and_then(|l| l.change.clone());
            if let Some(link) = link {
                links.insert(p.id.clone(), link);
            }
            Some(FleetSession {
                id: p.id.clone(),
                name: p.name.clone(),
                machine: machine_of(p.connection_id.as_deref()),
                repo,
                tickets,
                change,
                started_by: p.started_by.clone(),
                parent: info.parent.as_ref().map(|r| r.project_id.clone()),
                activity: activity(&info, now.saturating_sub(last_active_ms)),
                doing: info
                    .question
                    .clone()
                    .or_else(|| info.status.clone())
                    .filter(|s| !s.trim().is_empty()),
                idle: info.idle.clone(),
                last_active_ms,
            })
        })
        .collect();

    let mut run_machines = HashMap::new();
    let runs = fetched
        .runs
        .iter()
        .map(|(machine, run)| {
            run_machines.insert(run.spec.group_id.clone(), machine.clone());
            let (done, total) = run.progress();
            FleetRun {
                project: ProjectRef {
                    provider: run.spec.provider.clone(),
                    group: run.spec.group_id.clone(),
                    name: if run.spec.group_name.is_empty() {
                        run.spec.group_id.clone()
                    } else {
                        run.spec.group_name.clone()
                    },
                },
                lead: run.lead.clone(),
                sessions: run
                    .tickets
                    .iter()
                    .filter_map(|t| t.session.clone())
                    .chain(run.qa.session.clone())
                    .chain(run.close.session.clone())
                    .collect(),
                progress: (done as u32, total as u32),
            }
        })
        .collect();

    Collected {
        input: FleetInput {
            sessions,
            runs,
            changes: HashMap::new(),
        },
        repos,
        run_machines,
        extras,
        links,
    }
}

/// Whether `p` is a resident, or one of okena's own agents: listed on their
/// own in the sidebar, not with the person's agents.
pub(super) fn is_standing(ws: &Workspace, p: &ProjectData) -> bool {
    okena_views_sidebar::is_resident(p) || okena_views_sidebar::is_system_agent(ws, p)
}

/// The repository the rules of `line` name, when they name exactly one, as
/// the New agent dialog is given it: its machine and its id. The copy in the
/// active space comes first, then the one on this machine.
pub(super) fn repo_of(ws: &Workspace, line: &Line) -> Option<(String, String)> {
    let [name] = &line.rules.repos[..] else {
        return None;
    };
    let named = |p: &&ProjectData| {
        p.agent_role().is_none()
            && p.worktree_info.is_none()
            && p.name.eq_ignore_ascii_case(name.trim())
    };
    let repo = ws.projects().iter().filter(named).min_by_key(|p| {
        let machine = machine_of(p.connection_id.as_deref());
        (
            p.space_id != ws.active_space(),
            machine != LOCAL_DAEMON_CONNECTION_ID,
        )
    })?;
    let machine = machine_of(repo.connection_id.as_deref());
    // The dialog puts the prefix back on another machine's ids only.
    let id = match machine.as_str() {
        LOCAL_DAEMON_CONNECTION_ID => repo.id.clone(),
        other => okena_transport::client::strip_prefix(&repo.id, other),
    };
    Some((machine, id))
}

/// `input` with nobody started by a resident or one of okena's own agents:
/// those start work on every line, so what they start is not on theirs.
pub(super) fn without_standing_starters(ws: &Workspace, input: &FleetInput) -> FleetInput {
    let mut input = input.clone();
    for s in &mut input.sessions {
        s.started_by
            .take_if(|by| ws.project(by).is_some_and(|p| is_standing(ws, p)));
    }
    input
}

/// Whether the active space holds one of these sessions or projects of
/// `machine`, by the daemon's ids. `None` when the mirror knows none of them.
fn in_space<'a>(ws: &Workspace, machine: &str, ids: impl Iterator<Item = &'a str>) -> Option<bool> {
    let mut known = None;
    for id in ids {
        let prefixed = okena_transport::client::make_prefixed_id(machine, id);
        if let Some(p) = ws.project(&prefixed).or_else(|| ws.project(id)) {
            if p.space_id == ws.active_space() {
                return Some(true);
            }
            known = Some(false);
        }
    }
    known
}

/// The project runs of the active space: those with a session in it, else
/// whose repository is in it. One the mirror knows nothing of is kept.
pub(super) fn space_runs(
    ws: &Workspace,
    runs: &[(String, ProjectRun)],
) -> Vec<(String, ProjectRun)> {
    runs.iter()
        .filter(|(machine, run)| {
            let sessions = run
                .lead
                .iter()
                .chain(run.tickets.iter().filter_map(|t| t.session.as_ref()))
                .chain(&run.qa.session)
                .chain(&run.close.session)
                .map(String::as_str);
            in_space(ws, machine, sessions)
                .or_else(|| in_space(ws, machine, std::iter::once(run.repo_id.as_str())))
                .unwrap_or(true)
        })
        .cloned()
        .collect()
}

/// Each machine's factory state without the spec owners of other spaces.
pub(super) fn space_factories(
    ws: &Workspace,
    all: &okena_views_sidebar::GlobalFactory,
) -> Vec<(String, FactoryState)> {
    let mut out: Vec<(String, FactoryState)> = all
        .0
        .iter()
        .map(|(machine, state)| {
            let mut state = FactoryState::clone(state);
            state.owners.retain(|o| {
                in_space(ws, machine, std::iter::once(o.session.as_str())).unwrap_or(true)
            });
            (machine.clone(), state)
        })
        .collect();
    // The map has no order of its own, and the floor must not change by it.
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// What the curator is handed: every session of `collected`, by the ids the
/// map is to name them by, with machines by name (`machine_name`).
pub(super) fn snapshot(
    collected: &Collected,
    space: &str,
    labels: &HashMap<String, Vec<String>>,
    machine_name: impl Fn(&str) -> String,
) -> FleetSnapshot {
    let input = &collected.input;
    let sessions = input
        .sessions
        .iter()
        .map(|s| {
            let extras = collected.extras.get(&s.id);
            SnapshotSession {
                id: s.id.clone(),
                name: s.name.clone(),
                machine: machine_name(&s.machine),
                repo: s.repo.clone(),
                tickets: s
                    .tickets
                    .iter()
                    .map(|t| SnapshotTicket {
                        key: t.key.clone(),
                        title: t.title.clone(),
                        url: extras.and_then(|e| e.ticket_urls.get(&t.key).cloned()),
                        project: t.project.as_ref().map(|p| SnapshotProject {
                            provider: p.provider.clone(),
                            id: p.group.clone(),
                            name: p.name.clone(),
                        }),
                        labels: labels.get(&t.key).cloned().unwrap_or_default(),
                    })
                    .collect(),
                change: s.change.clone(),
                prs: extras.map(|e| e.prs.clone()).unwrap_or_default(),
                state: match heat_of(&s.activity) {
                    Heat::NeedsYou => "needs you",
                    Heat::Working => "working",
                    Heat::Waiting => "waiting",
                    Heat::Quiet => "quiet",
                }
                .to_string(),
                doing: s.doing.clone(),
                // By snapshot id when the starter is in it.
                started_by: s.started_by.as_ref().map(|by| {
                    input
                        .sessions
                        .iter()
                        .find(|o| okena_core::fleet::same_session(&o.id, by))
                        .map_or_else(|| by.clone(), |o| o.id.clone())
                }),
                idle: s.idle.clone(),
                last_active_ms: s.last_active_ms,
            }
        })
        .collect();
    let runs = input
        .runs
        .iter()
        .map(|r| SnapshotRun {
            project: SnapshotProject {
                provider: r.project.provider.clone(),
                id: r.project.group.clone(),
                name: r.project.name.clone(),
            },
            machine: collected
                .run_machines
                .get(&r.project.group)
                .map(|m| machine_name(m))
                .unwrap_or_default(),
            sessions: r.sessions.clone(),
            done: r.progress.0,
            total: r.progress.1,
        })
        .collect();
    FleetSnapshot {
        space: space.to_string(),
        sessions,
        runs,
        taken_at: now_ms(),
    }
}

/// The tickets worth asking their provider about, by the machine whose
/// daemon to ask and the provider: those of every live session in the
/// space. Their project is what places them.
pub(super) fn ticket_asks(ws: &Workspace) -> HashMap<(String, String), Vec<String>> {
    let space = ws.active_space();
    let mut asks: HashMap<(String, String), Vec<String>> = HashMap::new();
    for p in ws.projects() {
        if p.agent_role().is_none() || p.is_closed() || p.space_id != space {
            continue;
        }
        for t in p.linked_tasks() {
            let ids = asks
                .entry((
                    machine_of(p.connection_id.as_deref()),
                    t.id.provider.clone(),
                ))
                .or_default();
            if !ids.contains(&t.id.external_id) {
                ids.push(t.id.external_id.clone());
            }
        }
    }
    asks
}

/// The machines with a live session in the space, local first: the ones whose
/// project runs are worth reading.
pub(super) fn machines(ws: &Workspace) -> Vec<String> {
    let space = ws.active_space();
    let mut machines = vec![LOCAL_DAEMON_CONNECTION_ID.to_string()];
    for p in ws.projects() {
        if p.agent_role().is_some() && !p.is_closed() && p.space_id == space {
            let m = machine_of(p.connection_id.as_deref());
            if !machines.contains(&m) {
                machines.push(m);
            }
        }
    }
    machines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::agent_session::AgentSessionKind;
    use crate::workspace::state::WorkspaceData;
    use okena_core::fleet::{Heat, TopicKey, assemble};

    fn project(json: serde_json::Value) -> ProjectData {
        serde_json::from_value(json).unwrap()
    }

    fn repo(id: &str, name: &str) -> ProjectData {
        project(serde_json::json!({ "id": id, "name": name, "path": format!("/src/{name}") }))
    }

    /// A task session on `key`, working the repo `repo_id`.
    fn session(id: &str, repo_id: &str, key: &str) -> ProjectData {
        project(serde_json::json!({
            "id": id, "name": format!("agent {id}"), "path": "/agents",
            "task_ref": {
                "id": { "provider": "linear", "external_id": format!("ext-{id}") },
                "display_key": key, "title": "Fix the widget", "url": "http://x",
            },
            "repo_ids": [repo_id],
        }))
    }

    fn workspace(projects: Vec<ProjectData>) -> Workspace {
        let mut data = WorkspaceData::empty();
        data.project_order = projects.iter().map(|p| p.id.clone()).collect();
        data.projects = projects;
        Workspace::new(data)
    }

    /// The provider's copy of a session's ticket, in the Linear project `group`.
    fn task_in(id: &str, key: &str, group: &str) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": { "provider": "linear", "external_id": format!("ext-{id}") },
            "display_key": key, "title": "Fix the widget", "state": "in_progress",
            "state_name": "In Progress", "url": "http://x", "branch_name": "b",
            "updated_at": "2026-12-18T00:00:00Z",
            "groups": [{ "axis": "project", "id": group, "name": "Team automations" }],
        }))
        .unwrap()
    }

    fn info(running: bool, live: Option<AgentActivity>) -> AgentSessionInfo {
        AgentSessionInfo {
            project_id: "s1".into(),
            name: "s".into(),
            kind: AgentSessionKind::Plain,
            origin: None,
            tasks: Vec::new(),
            root: "/p".into(),
            agent: None,
            mcp: false,
            running,
            resumable: false,
            live,
            idle: String::new(),
            status: None,
            reported: None,
            question: None,
            suggestions: Vec::new(),
            assets: Vec::new(),
            workspaces: Vec::new(),
            parent: None,
            children: Vec::new(),
            usage: None,
            closed_at: None,
            cwd_missing: false,
            looped: None,
        }
    }

    #[test]
    fn what_an_agent_does_decides_how_much_it_wants_you() {
        use AgentActivity::*;
        let blocking = Activity::NeedsYou(Urgency::Blocking);
        assert_eq!(activity(&info(true, Some(NeedsInput)), 0), blocking);
        assert_eq!(activity(&info(true, Some(Blocked)), 0), blocking);
        assert_eq!(activity(&info(true, Some(Unknown)), 0), blocking);
        assert_eq!(
            activity(&info(true, Some(ReadyForReview)), 0),
            Activity::NeedsYou(Urgency::Review)
        );
        assert_eq!(activity(&info(true, Some(Working)), 0), Activity::Working);
        // A running agent from a daemon that does not describe it is working.
        assert_eq!(activity(&info(true, None), 0), Activity::Working);
        assert_eq!(
            activity(&info(true, Some(Waiting)), 7),
            Activity::Idle { idle_ms: 7 }
        );
        // Nothing running in it: idle, whatever the daemon last said.
        assert_eq!(
            activity(&info(false, Some(NeedsInput)), 7),
            Activity::Idle { idle_ms: 7 }
        );
    }

    #[test]
    fn a_loop_carrying_its_pr_is_waiting_not_idle() {
        let mut waiting = info(true, Some(AgentActivity::Waiting));
        // Any loop at all: it carries the PR on, whatever its phase.
        waiting.looped = Some(Default::default());
        assert_eq!(activity(&waiting, 0), Activity::InReview);
    }

    #[test]
    fn a_loop_with_a_question_needs_you() {
        let mut asking = info(true, Some(AgentActivity::Waiting));
        asking.looped = Some(okena_core::agent_loop::AgentLoop {
            question: Some("PR #7 is ready for review, but nobody is asked".into()),
            ..Default::default()
        });
        assert_eq!(activity(&asking, 0), Activity::NeedsYou(Urgency::Blocking));
    }

    #[test]
    fn work_the_orchestrator_started_is_not_placed_by_it() {
        let mut orchestrator = session("orch", "r1", "NAN-1");
        orchestrator.agent_purpose = Some(AgentPurpose::Orchestrator);
        let mut its = session("s1", "r1", "NAN-2");
        its.started_by = Some("orch".into());
        let mut child = session("s2", "r1", "NAN-3");
        child.started_by = Some("agent".into());
        let agent = session("agent", "r1", "NAN-4");
        let ws = workspace(vec![repo("r1", "okena"), orchestrator, its, child, agent]);
        let terminals = okena_terminal::TerminalsRegistry::default();
        let input = collect(&ws, &terminals, &Fetched::default()).input;
        let input = without_standing_starters(&ws, &input);
        let by = |id: &str| {
            let s = input.sessions.iter().find(|s| s.id == id).unwrap();
            s.started_by.clone()
        };
        assert_eq!((by("s1"), by("s2")), (None, Some("agent".into())));
    }

    #[test]
    fn the_space_sessions_and_their_relations_make_the_topics() {
        let mut child = session("s2", "r1", "NAN-2");
        child.started_by = Some("s1".into());
        let mut elsewhere = session("s3", "r1", "NAN-3");
        elsewhere.space_id = "client-a".into();
        let ws = workspace(vec![
            repo("r1", "okena"),
            session("s1", "r1", "NAN-1"),
            child,
            elsewhere,
        ]);
        let terminals = okena_terminal::TerminalsRegistry::default();

        // Before the tickets are read, a ticket places its session.
        let collected = collect(&ws, &terminals, &Fetched::default());
        let ids: Vec<_> = collected
            .input
            .sessions
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(ids, ["s1", "s2"], "only the active space's sessions");
        assert_eq!(collected.input.sessions[0].repo.as_deref(), Some("okena"));
        assert_eq!(collected.repos.get("okena").map(String::as_str), Some("r1"));
        let graph = assemble(&collected.input);
        assert_eq!(graph.topics.len(), 1);
        assert_eq!(
            graph.topics[0].key,
            TopicKey::Ticket {
                key: "NAN-1".into()
            }
        );
        assert_eq!(
            graph.topics[0].rows[1].depth, 1,
            "the session s1 started is its child"
        );
        // Nothing runs in them in this client: idle, never active, so quiet.
        assert_eq!(graph.topics[0].heat, Heat::Quiet);

        // Once read, the ticket's project places it.
        let fetched = Fetched {
            runs: Vec::new(),
            tasks: HashMap::from([("ext-s1".to_string(), task_in("s1", "NAN-1", "p1"))]),
            curator: None,
        };
        let graph = assemble(&collect(&ws, &terminals, &fetched).input);
        assert_eq!(
            graph.topics[0].key,
            TopicKey::Project {
                provider: "linear".into(),
                group: "p1".into()
            }
        );
        assert_eq!(graph.topics[0].title, "Team automations");
    }

    #[test]
    fn a_run_names_its_sessions_and_its_machine() {
        let ws = workspace(vec![repo("r1", "okena"), session("s1", "r1", "NAN-1")]);
        let run: ProjectRun = serde_json::from_value(serde_json::json!({
            "id": "run1", "created_at": 0,
            "spec": { "provider": "linear", "group_id": "p9", "group_name": "Fleet" },
            "tickets": [
                { "issue_id": "i1", "key": "NAN-1", "session": "s1", "phase": "done" },
                { "issue_id": "i2", "key": "NAN-2" },
            ],
        }))
        .unwrap();
        let fetched = Fetched {
            runs: vec![("devbox".into(), run)],
            tasks: HashMap::new(),
            curator: None,
        };
        let collected = collect(&ws, &okena_terminal::TerminalsRegistry::default(), &fetched);
        assert_eq!(
            collected.run_machines.get("p9").map(String::as_str),
            Some("devbox")
        );
        let graph = assemble(&collected.input);
        let topic = &graph.topics[0];
        assert_eq!(
            topic.key,
            TopicKey::Project {
                provider: "linear".into(),
                group: "p9".into()
            }
        );
        assert_eq!(topic.title, "Fleet");
        assert_eq!(topic.progress, Some((1, 2)));
    }

    #[test]
    fn a_run_of_another_space_is_not_on_this_ones_floor() {
        let mut elsewhere = session("s2", "r1", "NAN-2");
        elsewhere.space_id = "client-a".into();
        let ws = workspace(vec![
            repo("r1", "okena"),
            session("s1", "r1", "NAN-1"),
            elsewhere,
        ]);
        let run = |id: &str, session: &str| -> (String, ProjectRun) {
            let run = serde_json::from_value(serde_json::json!({
                "id": id, "created_at": 0, "repo_id": "r1",
                "spec": { "provider": "linear", "group_id": id },
                "tickets": [{ "issue_id": "i", "key": "NAN-1", "session": session }],
            }))
            .unwrap();
            (LOCAL_DAEMON_CONNECTION_ID.to_string(), run)
        };
        // `gone`'s session is unknown: its repository says.
        let runs = [run("here", "s1"), run("there", "s2"), run("gone", "s9")];
        let kept: Vec<String> = space_runs(&ws, &runs)
            .into_iter()
            .map(|(_, r)| r.id)
            .collect();
        assert_eq!(kept, ["here", "gone"]);
    }

    #[test]
    fn tickets_are_asked_of_the_machine_their_session_runs_on() {
        let mut remote = session("remote:dev:s2", "r1", "NAN-2");
        remote.connection_id = Some("dev".into());
        let ws = workspace(vec![
            repo("r1", "okena"),
            session("s1", "r1", "NAN-1"),
            remote,
        ]);
        let asks = ticket_asks(&ws);
        assert_eq!(
            asks.get(&(LOCAL_DAEMON_CONNECTION_ID.to_string(), "linear".to_string())),
            Some(&vec!["ext-s1".to_string()])
        );
        assert_eq!(
            asks.get(&("dev".to_string(), "linear".to_string())),
            Some(&vec!["ext-remote:dev:s2".to_string()])
        );
        assert_eq!(machines(&ws), [LOCAL_DAEMON_CONNECTION_ID, "dev"]);
    }

    #[test]
    fn the_curator_is_not_on_the_fleet_and_the_snapshot_carries_links() {
        let mut curator = session("cur", "r1", "NAN-9");
        curator.agent_purpose = Some(AgentPurpose::FleetCurator);
        let ws = workspace(vec![
            repo("r1", "okena"),
            session("s1", "r1", "NAN-1"),
            curator,
        ]);
        let fetched = Fetched {
            tasks: HashMap::from([("ext-s1".to_string(), task_in("s1", "NAN-1", "p1"))]),
            ..Fetched::default()
        };
        let collected = collect(&ws, &okena_terminal::TerminalsRegistry::default(), &fetched);
        let ids: Vec<&str> = collected
            .input
            .sessions
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(ids, ["s1"], "the curator sorts the fleet, it is not on it");

        let snap = snapshot(&collected, "Work", &HashMap::new(), |m| format!("host {m}"));
        assert_eq!(snap.space, "Work");
        let s1 = &snap.sessions[0];
        assert_eq!(s1.machine, format!("host {LOCAL_DAEMON_CONNECTION_ID}"));
        assert_eq!(s1.repo.as_deref(), Some("okena"));
        assert_eq!(s1.tickets[0].url.as_deref(), Some("http://x"));
        assert_eq!(
            s1.tickets[0].project.as_ref().map(|p| p.id.as_str()),
            Some("p1")
        );
    }
}
