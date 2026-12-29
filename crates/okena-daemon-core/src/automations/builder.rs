//! Orchestrators that run part of the work, and the builder among them: the
//! one orchestrator of a spec or a Linear project, parent of the agents on it
//! (ADR-0018, `docs/reference/automations.md#builds`).
//!
//! That a session is an orchestrator, and what it builds, is on the session
//! (`okena_core::harness::OrchestratorRole`). What okena follows for a builder
//! (tickets, their agents, QA) is a build in `project_run`, which needs the
//! work's Linear project: a builder without one is opened all the same and
//! gets its build once the project is known.

use okena_app_core::workspace::actions::execute as actions;
use okena_automations::AutomationsConfig;
use okena_automations::project_run as decide;
use okena_core::factory::{BuildProject, BuilderAsk};
use okena_core::harness::{
    AgentPurpose, NOT_AN_ORCHESTRATOR, OrchestratorRole, RoleGiver, builds_change, builds_project,
};
use okena_core::project_run::{ProjectRun, ProjectRunSpec, RunControl};
use okena_core::spec_work::SpecLink;
use okena_knowledge::prompts::Vars;
use okena_state::ProjectData;
use serde_json::{Value, json};

use super::spec_owner::shapes_among;
use super::{Engine, now_secs};
use crate::workspace_cx::DaemonWorkspaceCx;

/// Whether `p` may be the builder of anything: open, and no person said it is
/// a plain agent.
fn may_build(p: &ProjectData) -> bool {
    !p.is_closed() && !p.agent.as_ref().is_some_and(|a| a.may_not_orchestrate())
}

fn is_repo(p: &ProjectData) -> bool {
    !p.is_any_agent_session() && p.worktree_info.is_none() && !p.path.is_empty()
}

fn trimmed(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// The project whose page or name a session's link gives.
async fn find_project(provider: String, named: String) -> Option<BuildProject> {
    tokio::task::spawn_blocking(move || {
        let groups = okena_tasks::provider_for(&provider)?
            .list_member_groups()
            .map_err(|e| log::info!("[builder] listing projects: {e}"))
            .ok()?;
        let g = groups
            .into_iter()
            .map(|m| m.group)
            .find(|g| g.name == named || g.url.as_deref() == Some(named.as_str()))?;
        Some(BuildProject {
            provider,
            id: g.id,
            name: g.name,
            url: g.url,
        })
    })
    .await
    .ok()
    .flatten()
}

impl Engine {
    // ─── The role ───────────────────────────────────────────────────────────

    /// Change `session`'s place as an orchestrator; clients are told when it
    /// changed.
    fn edit_role(&self, session: &str, edit: impl FnOnce(&mut Option<OrchestratorRole>)) {
        let mut ws = self.workspace.lock();
        let Some(p) = ws.data.projects.iter_mut().find(|p| p.id == session) else {
            return;
        };
        let role = &mut p.agent.get_or_insert_with(Default::default).orchestrator;
        let before = role.clone();
        edit(role);
        if *role == before {
            return;
        }
        let mut cx =
            DaemonWorkspaceCx::new(&self.workspace_tick, &self.hook_runner, &self.hook_monitor);
        ws.notify_data(&mut cx);
    }

    /// `okena_become_orchestrator`, and what starting an agent does: the
    /// session takes the role itself, unless a person or the settings say no.
    pub(super) fn promote_itself(
        &self,
        config: &AutomationsConfig,
        session: &str,
    ) -> Result<bool, String> {
        if !self.factory_on() {
            return Err(super::factory::OFF.into());
        }
        let agent = {
            let ws = self.workspace.lock();
            let p = ws.project(session).ok_or("this session is gone")?;
            p.agent.clone().unwrap_or_default()
        };
        if agent.is_orchestrator() {
            return Ok(false);
        }
        if agent.may_not_orchestrate() {
            return Err(NOT_AN_ORCHESTRATOR.into());
        }
        if !config.orchestrator.self_promote {
            return Err(
                "on this machine only the person makes an agent an orchestrator: ask them to \
                 (the agent's menu in the sidebar)"
                    .into(),
            );
        }
        self.edit_role(session, |role| {
            *role = Some(OrchestratorRole {
                on: true,
                by: RoleGiver::Agent,
                builds: None,
            });
        });
        Ok(true)
    }

    /// Make `session` the builder of `key`, and nobody else.
    fn make_builder(&self, session: &str, key: &str) {
        let others: Vec<String> = {
            let ws = self.workspace.lock();
            ws.projects()
                .iter()
                .filter(|p| p.id != session)
                .filter(|p| p.agent.as_ref().and_then(|a| a.builds()) == Some(key))
                .map(|p| p.id.clone())
                .collect()
        };
        for other in others {
            self.edit_role(&other, |role| {
                if let Some(role) = role {
                    role.builds = None;
                }
            });
        }
        self.edit_role(session, |role| {
            let by = role.as_ref().filter(|r| r.on).map(|r| r.by);
            *role = Some(OrchestratorRole {
                on: true,
                by: by.unwrap_or(RoleGiver::Person),
                builds: Some(key.to_string()),
            });
        });
    }

    /// Whether `session` is open and still an orchestrator, or never said not
    /// to be one.
    pub(super) fn can_build(&self, session: &str) -> bool {
        self.workspace
            .lock()
            .project(session)
            .is_some_and(may_build)
    }

    fn builder_of(&self, key: &str) -> Option<String> {
        let ws = self.workspace.lock();
        ws.projects()
            .iter()
            .filter(|p| may_build(p))
            .find(|p| p.agent.as_ref().and_then(|a| a.builds()) == Some(key))
            .map(|p| p.id.clone())
    }

    // ─── Opening the builder ────────────────────────────────────────────────

    /// Open the builder `ask` names, or start one.
    pub(super) async fn builder_open(
        &mut self,
        config: &AutomationsConfig,
        ask: BuilderAsk,
    ) -> Result<Value, String> {
        let change = trimmed(ask.change.as_deref());
        if let Some(change) = &change
            && !okena_core::specs::is_kebab_id(change)
        {
            return Err(format!("not a change id: `{change}`"));
        }
        let mut project = ask.project.clone().filter(|p| !p.id.trim().is_empty());
        if project.is_none()
            && let Some(change) = &change
        {
            project = self.project_of_change(change).await;
        }
        let key = match (&change, &project) {
            (Some(change), _) => builds_change(change),
            (None, Some(project)) => builds_project(&project.id),
            (None, None) => return Err("which spec or project is it for?".into()),
        };

        let asked = match trimmed(ask.session.as_deref()) {
            Some(session) => {
                let ws = self.workspace.lock();
                let p = ws
                    .project(&session)
                    .filter(|p| p.is_any_agent_session() && !p.is_closed())
                    .ok_or("that agent is not open")?;
                if p.agent
                    .as_ref()
                    .and_then(|a| a.builds())
                    .is_some_and(|b| b != key)
                {
                    return Err(format!("{} already builds something else", p.name));
                }
                Some(session)
            }
            None => None,
        };
        let build = self.active_build(change.as_deref(), project.as_ref());
        let led = build
            .as_ref()
            .and_then(|r| r.lead.clone())
            .filter(|l| self.can_build(l));
        let there = led.or_else(|| self.builder_of(&key));
        // Told what a builder does only when it was not one already.
        let new_to_it = asked.is_some() && asked != there;
        let session = asked.or(there);

        let mut note = None;
        let id = match (build, &project) {
            (Some(run), _) => Some(run.id),
            (None, Some(project)) => {
                let mut spec = ProjectRunSpec::new(&project.provider, &project.id);
                spec.group_name.clone_from(&project.name);
                spec.group_url.clone_from(&project.url);
                spec.change.clone_from(&change);
                spec.agent_command = Some(self.agent_command(None));
                spec.repo = self
                    .builder_repo(&ask, change.as_deref(), Some(project))
                    .map(|(id, _)| id)
                    .unwrap_or_default();
                match self.project_run_start(config, spec, true).await {
                    Ok(id) => Some(id),
                    // It can still be talked to, and tries again itself.
                    Err(e) => {
                        note = Some(e);
                        None
                    }
                }
            }
            (None, None) => None,
        };
        let mut run = match id.as_deref().and_then(|id| self.project_run(id)) {
            Some(run) => run,
            None => {
                let mut spec = ProjectRunSpec::new("", "");
                spec.agent_command = Some(self.agent_command(None));
                spec.change.clone_from(&change);
                spec.group_name = project
                    .as_ref()
                    .map(|p| p.name.clone())
                    .or(change.clone())
                    .unwrap_or_default();
                spec.group_url = project.as_ref().and_then(|p| p.url.clone());
                let mut run = ProjectRun::new(key.clone(), spec, now_secs());
                run.led = true;
                let repo = self.builder_repo(&ask, change.as_deref(), project.as_ref());
                (run.repo_id, run.repo_path) = match repo {
                    Some(repo) => repo,
                    // One that is there needs no repository to be opened.
                    None if session.is_some() => Default::default(),
                    None => {
                        return Err(note.unwrap_or_else(|| {
                            "okena does not know which repository to build in. Start an agent \
                             on this work in that repository and make it the builder"
                                .into()
                        }));
                    }
                };
                run
            }
        };

        // A project run that gets a builder is that builder's from now on.
        run.led = true;
        let started = session.is_none();
        if started || new_to_it {
            // Its brief says what can start, so it is not told again.
            let now = now_secs();
            self.adopt_sessions(&mut run, now);
            decide::plan(&mut run, &[]);
        }
        match session {
            Some(session) => {
                run.lead = Some(session.clone());
                run.lead_opened = true;
                self.make_builder(&session, &key);
                self.nest_workers(&run, &session).await;
                if new_to_it {
                    let brief = self.lead_brief(config, &run, "");
                    self.tell_when_free(&session, brief).await;
                } else {
                    self.reopen_standing(&session).await?;
                }
            }
            None => {
                self.open_lead(config, &mut run, now_secs()).await?;
                if let Some(session) = run.lead.clone() {
                    self.make_builder(&session, &key);
                }
            }
        }
        self.link_lead(&run).await;
        self.gather(&mut run).await;
        if id.is_some() {
            self.store(&run);
        }
        Ok(json!({ "project_id": run.lead, "started": started, "note": note }))
    }

    /// Send `text` to a session, kept until it is free when it asks the
    /// person something.
    async fn tell_when_free(&mut self, session: &str, text: String) {
        if self.on_a_prompt(session) {
            self.keep_message(session, text, None);
            return;
        }
        if let Err(e) = self.reopen_standing(session).await {
            log::info!("[builder] resuming {session}: {e}");
        }
        let send = json!({
            "action": "agent_send_instruction", "project_id": session, "text": text,
        });
        if let Err(e) = self.action(send).await {
            log::info!("[builder] telling {session}: {e}");
        }
    }

    fn active_build(
        &self,
        change: Option<&str>,
        project: Option<&BuildProject>,
    ) -> Option<ProjectRun> {
        self.state
            .runs
            .iter()
            .filter(|r| r.status.is_active())
            .find(|r| match project {
                Some(p) => r.spec.group_id == p.id,
                None => change.is_some() && r.change() == change,
            })
            .cloned()
    }

    /// The Linear project the agents on `change` say it is in.
    async fn project_of_change(&self, change: &str) -> Option<BuildProject> {
        let named = {
            let ws = self.workspace.lock();
            ws.projects()
                .iter()
                .filter_map(|p| p.agent.as_ref()?.spec.as_ref())
                .filter(|l| l.change.as_deref() == Some(change))
                .find_map(|l| trimmed(l.linear_project.as_deref()))
        }?;
        let tickets = self.tickets();
        let provider = tokio::task::spawn_blocking(move || super::ticket_connection(&tickets))
            .await
            .ok()?;
        find_project(provider, named).await
    }

    /// The repository the work is built in: the one asked for, else the one
    /// most agents on it have, else the one its spec is in.
    fn builder_repo(
        &self,
        ask: &BuilderAsk,
        change: Option<&str>,
        project: Option<&BuildProject>,
    ) -> Option<(String, String)> {
        if let Some(repo) = trimmed(ask.repo.as_deref()) {
            return self.resolve_project(&repo);
        }
        let (projects, settings) = (
            self.workspace.lock().data.projects.clone(),
            self.settings.lock().clone(),
        );
        let on = actions::project_sessions(
            &projects,
            project.map(|p| p.name.as_str()).unwrap_or_default(),
            project.and_then(|p| p.url.as_deref()),
            &[],
            change,
        );
        let mut counts: Vec<(String, usize)> = Vec::new();
        let sessions = on
            .iter()
            .filter_map(|s| projects.iter().find(|p| p.id == s.project_id));
        for repo in sessions.flat_map(|p| p.repo_ids.iter().chain(&p.context_projects)) {
            match counts.iter_mut().find(|(id, _)| id == repo) {
                Some((_, n)) => *n += 1,
                None => counts.push((repo.clone(), 1)),
            }
        }
        // The first of the ones named most.
        counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        counts
            .iter()
            .find_map(|(id, _)| self.resolve_project(id))
            .or_else(|| on.iter().find_map(|s| self.repo_around(&s.project_id)))
            .or_else(|| {
                let (_, path) =
                    actions::spec_origin(&projects, &settings, ask.root.as_deref()?).ok()?;
                self.resolve_project(&path)
            })
            .or_else(|| self.resolve_project(self.tickets().projects.get("*")?))
            .or_else(|| self.only_repo())
    }

    /// The repository whose folder `session` works in.
    fn repo_around(&self, session: &str) -> Option<(String, String)> {
        let ws = self.workspace.lock();
        let at = std::path::PathBuf::from(&ws.project(session)?.path);
        ws.projects()
            .iter()
            .filter(|p| is_repo(p) && at.starts_with(&p.path))
            .max_by_key(|p| p.path.len())
            .map(|p| (p.id.clone(), p.path.clone()))
    }

    /// The machine's repository, when it has one.
    fn only_repo(&self) -> Option<(String, String)> {
        let ws = self.workspace.lock();
        let mut repos = ws.projects().iter().filter(|p| is_repo(p));
        let repo = repos.next().map(|p| (p.id.clone(), p.path.clone()));
        repo.filter(|_| repos.next().is_none())
    }

    /// Nest the agents on the work under its builder, each one once: a person
    /// may move one out again. The spec's own agent is nobody's.
    pub(super) async fn gather(&mut self, run: &mut ProjectRun) {
        let Some(lead) = run.lead.clone().filter(|l| self.can_build(l)) else {
            return;
        };
        let new: Vec<String> = {
            let ws = self.workspace.lock();
            actions::project_sessions(
                ws.projects(),
                &run.spec.group_name,
                run.spec.group_url.as_deref(),
                &[],
                run.change(),
            )
            .into_iter()
            .filter_map(|s| ws.project(&s.project_id))
            .filter(|p| p.id != lead && p.started_by.is_none())
            .filter(|p| !run.gathered.contains(&p.id) && run.close.session.as_ref() != Some(&p.id))
            .filter(|p| !self.is_spec_owner(&p.id) && shapes_among(p, ws.projects()).is_none())
            .filter(|p| {
                !matches!(
                    p.agent_purpose,
                    Some(
                        AgentPurpose::Orchestrator
                            | AgentPurpose::Resident { .. }
                            | AgentPurpose::FleetCurator
                    )
                )
            })
            .map(|p| p.id.clone())
            .collect()
        };
        for session in new {
            self.set_started_by(run, &session, &lead).await;
            run.gathered.push(session);
        }
    }

    // ─── The builder's tools ────────────────────────────────────────────────

    /// The build of the caller, made now when its project has become known.
    async fn build_of(
        &mut self,
        config: &AutomationsConfig,
        session: &str,
    ) -> Result<ProjectRun, String> {
        let led = |r: &&ProjectRun| r.lead.as_deref() == Some(session);
        if let Some(run) = self
            .state
            .runs
            .iter()
            .filter(|r| r.status.is_active())
            .find(led)
        {
            return Ok(run.clone());
        }
        let (builds, link) = {
            let ws = self.workspace.lock();
            let agent = ws.project(session).and_then(|p| p.agent.clone());
            let agent = agent.unwrap_or_default();
            (agent.builds().map(str::to_string), agent.spec)
        };
        let builds = builds.ok_or(
            "only the builder of a spec or project has a build. The person opens it on the \
             spec's page, or makes an agent the builder there",
        )?;
        if let Some(run) = self.state.runs.iter().rev().find(led) {
            return Err(format!(
                "the build is {}. The person opens it again from the spec's page",
                run.status.label()
            ));
        }
        let change = builds.strip_prefix("change:").map(str::to_string);
        let named = link.and_then(|l: SpecLink| l.linear_project).is_some();
        let ask = BuilderAsk {
            change,
            session: Some(session.to_string()),
            ..Default::default()
        };
        let reply = match ask.change {
            Some(_) => self.builder_open(config, ask).await?,
            None => json!({}),
        };
        let found = self
            .state
            .runs
            .iter()
            .find(|r| r.lead.as_deref() == Some(session));
        found
            .cloned()
            .ok_or_else(|| match (reply["note"].as_str(), named) {
                (Some(why), _) => format!("the tickets could not be read: {why}"),
                (None, true) => "okena cannot find the Linear project this work names; check \
                                 `linear_project` with okena_report_spec"
                    .to_string(),
                (None, false) => "the work has no Linear project yet, so okena has no tickets to \
                                  show. File them in one and say which with okena_report_spec \
                                  (`linear_project`), then ask again"
                    .to_string(),
            })
    }

    /// `okena_build_status`.
    pub(super) async fn build_status(
        &mut self,
        config: &AutomationsConfig,
        session: &str,
    ) -> Result<Value, String> {
        let run = self.build_of(config, session).await?;
        // Read again: what it is about to decide on is what is true now.
        self.project_run_tick(config, &run.id).await;
        let run = self.project_run(&run.id).unwrap_or(run);
        let busy = run.tickets.iter().filter(|t| t.phase.is_working()).count();
        Ok(json!({
            "project": run.spec.group_name,
            "change": run.change(),
            "status": run.status.label(),
            "tickets": decide::ticket_lines(&run),
            "agents": run.tickets.iter().filter_map(|t| {
                let session = t.session.as_ref()?;
                Some(json!({ "ticket": t.key, "session": session, "pr": t.pr_url }))
            }).collect::<Vec<_>>(),
            "at_work": busy,
            "limit": run.spec.max_parallel,
            "qa": run.qa.phase.label(),
            "waits_for": run.wireframe_gate,
            "needs_the_person": run.attention(),
            "last_error": run.last_error,
        }))
    }

    /// `okena_build_start`: the agent on a ticket, or QA on the Verify one.
    /// It starts after the answer ([`Engine::build_due`]).
    pub(super) async fn build_start(
        &mut self,
        config: &AutomationsConfig,
        session: &str,
        args: &Value,
    ) -> Result<Value, String> {
        let ticket = trimmed(args["ticket"].as_str()).ok_or("`ticket` is required")?;
        let mut run = self.build_of(config, session).await?;
        decide::builder_start(&mut run, &ticket, now_secs())?;
        self.store(&run);
        self.build_due = Some(run.id.clone());
        Ok(json!({
            "starting": ticket,
            "note": "Its agent comes up nested under you; okena tells you when it has, or why not.",
        }))
    }

    /// `okena_build_close`: have the spec closed.
    pub(super) async fn build_close(
        &mut self,
        config: &AutomationsConfig,
        session: &str,
    ) -> Result<Value, String> {
        let mut run = self.build_of(config, session).await?;
        decide::control(&mut run, RunControl::Close, now_secs())?;
        self.store(&run);
        self.build_due = Some(run.id.clone());
        Ok(json!({ "closing": run.change() }))
    }

    /// The write-up a builder with no build is told of.
    pub(super) fn no_project_yet(&self) -> String {
        self.render_text("{>builder-no-project}", &Vars::new())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::automations::orchestrator::tests::{answer_starts, engine, project};
    use okena_core::api::ActionRequest;
    use okena_core::project_run::{QaPhase, RunTicket, TicketPhase, TicketRole};
    use okena_workspace::state::Workspace;
    use parking_lot::Mutex;
    use std::sync::Arc;

    fn put(engine: &Engine, id: &str, agent: Value) {
        let mut p = project(id, "/work/repo", Some(&format!("t-{id}")), true);
        p.agent = Some(serde_json::from_value(agent).unwrap());
        let mut ws = engine.workspace.lock();
        let mut data = ws.data().clone();
        data.projects.retain(|q| q.id != id);
        data.project_order.retain(|q| q != id);
        data.project_order.push(id.into());
        data.projects.push(p);
        *ws = Workspace::new(data);
    }

    fn role(engine: &Engine, id: &str) -> Option<OrchestratorRole> {
        let ws = engine.workspace.lock();
        ws.project(id)?.agent.clone()?.orchestrator
    }

    fn nested(sent: &Arc<Mutex<Vec<ActionRequest>>>) -> Vec<(String, Option<String>)> {
        let of = |a: &ActionRequest| match a {
            ActionRequest::AgentSetStartedBy {
                project_id,
                started_by,
                ..
            } => Some((project_id.clone(), started_by.clone())),
            _ => None,
        };
        sent.lock().iter().filter_map(of).collect()
    }

    fn on_change(repo: &str) -> BuilderAsk {
        BuilderAsk {
            change: Some("add-search".into()),
            repo: Some(repo.into()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn a_spec_without_a_project_gets_a_builder_and_it_adopts_who_is_there() {
        let (mut engine, rx) = engine();
        let sent = answer_starts(rx);
        let spec = json!({ "spec": { "change": "add-search" } });
        put(&engine, "peer", spec);
        put(&engine, "new", json!({}));
        let c = AutomationsConfig::default();
        let out = engine.builder_open(&c, on_change("repo")).await.unwrap();
        assert_eq!(out["project_id"], "new");
        assert_eq!(out["started"], true);
        let role = role(&engine, "new").unwrap();
        assert_eq!(role.builds.as_deref(), Some("change:add-search"));
        assert!(role.on);
        assert!(nested(&sent).contains(&("peer".into(), Some("new".into()))));
        let goal = sent.lock().iter().find_map(|a| match a {
            ActionRequest::AgentStartSession { goal, .. } => Some(goal.clone()),
            _ => None,
        });
        let goal = goal.unwrap();
        assert!(goal.starts_with("You are the builder of"), "{goal}");
        assert!(goal.contains("no Linear project"), "{goal}");
        // It does not pass the change's name off as a Linear project.
        for a in sent.lock().iter() {
            if let ActionRequest::AgentReportSpec { spec, .. } = a {
                assert_eq!(spec.linear_project, None);
            }
        }

        // Asked again, it is the same one.
        let starts = |sent: &Arc<Mutex<Vec<ActionRequest>>>| {
            let is = |a: &&ActionRequest| matches!(a, ActionRequest::AgentStartSession { .. });
            sent.lock().iter().filter(is).count()
        };
        let out = engine.builder_open(&c, on_change("repo")).await.unwrap();
        assert_eq!(out["started"], false);
        assert_eq!(starts(&sent), 1);
    }

    #[test]
    fn it_is_built_where_the_agents_on_it_work() {
        let (engine, _rx) = engine();
        put(
            &engine,
            "peer",
            json!({ "spec": { "change": "add-search" } }),
        );
        let ask = BuilderAsk {
            change: Some("add-search".into()),
            ..Default::default()
        };
        let repo = engine.builder_repo(&ask, Some("add-search"), None);
        assert_eq!(repo.map(|(id, _)| id).as_deref(), Some("repo"));
    }

    #[tokio::test]
    async fn an_agent_that_is_there_is_made_the_builder_in_place_of_the_other() {
        let (mut engine, rx) = engine();
        let sent = answer_starts(rx);
        let builds = json!({ "orchestrator": { "on": true, "builds": "change:add-search" } });
        put(&engine, "old", builds);
        put(
            &engine,
            "peer",
            json!({ "spec": { "change": "add-search" } }),
        );
        let ask = BuilderAsk {
            session: Some("peer".into()),
            ..on_change("repo")
        };
        let c = AutomationsConfig::default();
        let out = engine.builder_open(&c, ask).await.unwrap();
        assert_eq!(
            (out["project_id"].as_str(), &out["started"]),
            (Some("peer"), &json!(false))
        );
        assert_eq!(
            role(&engine, "peer").unwrap().builds.as_deref(),
            Some("change:add-search")
        );
        let old = role(&engine, "old").unwrap();
        assert!(old.on && old.builds.is_none(), "{old:?}");
        let told = sent.lock().iter().any(|a| {
            matches!(a, ActionRequest::AgentSendInstruction { project_id, text }
                if project_id == "peer" && text.starts_with("You are the builder of"))
        });
        assert!(told);
    }

    #[test]
    fn an_agent_promotes_itself_unless_the_person_or_the_settings_say_no() {
        let (engine, _rx) = engine();
        let mut c = AutomationsConfig::default();
        put(&engine, "a", json!({}));
        assert_eq!(engine.promote_itself(&c, "a"), Ok(true));
        assert_eq!(engine.promote_itself(&c, "a"), Ok(false));
        assert_eq!(role(&engine, "a").unwrap().by, RoleGiver::Agent);
        put(
            &engine,
            "b",
            json!({ "orchestrator": { "on": false, "by": "person" } }),
        );
        assert!(engine.promote_itself(&c, "b").is_err());
        c.orchestrator.self_promote = false;
        put(&engine, "c", json!({}));
        assert!(engine.promote_itself(&c, "c").is_err());
        assert!(role(&engine, "c").is_none());
    }

    #[tokio::test]
    async fn only_the_builder_starts_tickets_and_only_ones_that_can_start() {
        let (mut engine, _rx) = engine();
        put(&engine, "lead", json!({}));
        put(&engine, "other", json!({}));
        let mut spec = ProjectRunSpec::new("linear", "p1");
        spec.max_parallel = 3;
        let mut run = ProjectRun::new("r1", spec, 1);
        run.lead = Some("lead".into());
        run.lead_opened = true;
        let mut first = RunTicket::new("a", "ENG-1");
        first.phase = TicketPhase::Queued;
        let mut second = RunTicket::new("b", "ENG-2");
        second.blocked_by = vec![okena_core::project_run::Blocker {
            issue_id: "a".into(),
            key: "ENG-1".into(),
            state: okena_core::tasks::TaskState::Todo,
        }];
        let mut verify = RunTicket::new("v", "ENG-9");
        verify.role = TicketRole::Verify;
        run.tickets = vec![first, second, verify];
        engine.state.runs.push(run);
        let c = AutomationsConfig::default();
        let start = |key: &str| json!({ "ticket": key });
        let e = engine.build_start(&c, "other", &start("ENG-1")).await;
        assert!(e.unwrap_err().contains("only the builder"));
        for blocked in ["ENG-2", "ENG-9"] {
            assert!(
                engine
                    .build_start(&c, "lead", &start(blocked))
                    .await
                    .is_err()
            );
        }
        assert_eq!(engine.build_due, None);
        engine
            .build_start(&c, "lead", &start("ENG-1"))
            .await
            .unwrap();
        assert_eq!(engine.build_due.as_deref(), Some("r1"));
        let run = engine.project_run("r1").unwrap();
        assert!(run.ticket("ENG-1").unwrap().start_now);
        assert_eq!(run.qa.phase, QaPhase::Waiting);
        // Closing waits for QA.
        assert!(engine.build_close(&c, "lead").await.is_err());
    }
}
