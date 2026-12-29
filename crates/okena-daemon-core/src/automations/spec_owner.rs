//! Spec owners (`okena_core::factory::SpecOwner`): opening and starting them
//! (`docs/reference/specs.md#the-spec-owner`).
//!
//! A change has one owner: the session recorded for it while that is open,
//! else the agent that shaped the change, else one started here on the
//! `spec-owner` brief. The record is in `automations_state.json`; a session
//! started as an owner also says so itself (`AgentPurpose::SpecOwner`), which
//! is how one started just before a restart is found again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use okena_app_core::workspace::actions::execute as actions;
use okena_automations::AutomationsConfig;
use okena_core::agent_activity::AgentActivity;
use okena_core::factory::{Revision, RevisionStatus, SpecOwner};
use okena_core::harness::{AgentPurpose, AgentState};
use okena_core::spec_work::{SpecChangeStatus, SpecLink, SpecPhase};
use okena_knowledge::prompts::{Flow, Vars};
use okena_state::ProjectData;
use okena_workspace::persistence::AppSettings;
use serde_json::{Value, json};

use super::Engine;

/// Files of a change named in a brief, at most.
const FILES_MAX: usize = 40;
/// How long a resumed agent is given to come up before it is written to: at
/// least, and at most in all.
const RESUME_MIN: Duration = Duration::from_secs(2);
const RESUME_MAX: Duration = Duration::from_secs(10);

/// A change in its spec origin, and which session answers for it.
struct Place {
    /// The origin's Library key, and its directory.
    root: String,
    path: String,
    /// The origin holds the change. Else `root` only names a repository that
    /// builds it.
    here: bool,
    /// What `automations_state.json` has for the change, its session open or
    /// not.
    record: Option<SpecOwner>,
    /// The open session that is the owner: the recorded one, else one that
    /// was started as the owner.
    owner: Option<String>,
    /// The open session that shaped the change.
    shaping: Option<String>,
}

impl Place {
    /// Blocking: reads the origins and the change from disk.
    fn find(
        projects: &[ProjectData],
        settings: &AppSettings,
        owners: &[SpecOwner],
        root: &str,
        change: &str,
    ) -> Result<Place, String> {
        let (key, path) = actions::spec_origin(projects, settings, root)?;
        let holds = |path: &str| read_change(&[PathBuf::from(path)], change).is_some();
        let here = holds(&path);
        // Two origins may each hold a change of this name, and then each has
        // its owner. A root that does not hold it is a caller that knows the
        // change by its repository, not by where the spec is.
        let same = |other: &str| {
            other == key
                || !here
                || match actions::spec_origin(projects, settings, other) {
                    Ok((k, p)) => k == key || !holds(&p),
                    Err(_) => true,
                }
        };
        let open = |id: &str| projects.iter().any(|p| p.id == id && !p.is_closed());
        let mut records: Vec<&SpecOwner> = owners
            .iter()
            .filter(|o| o.change == change && same(&o.root))
            .collect();
        records.sort_by_key(|o| (!open(&o.session), o.root != key));
        let record = records.first().map(|o| (*o).clone());
        let owner = record
            .as_ref()
            .map(|o| o.session.clone())
            .filter(|s| open(s))
            .or_else(|| {
                projects
                    .iter()
                    .find(|p| {
                        !p.is_closed()
                            && matches!(&p.agent_purpose,
                                Some(AgentPurpose::SpecOwner { change: c, root: r })
                                    if c == change && same(r))
                    })
                    .map(|p| p.id.clone())
            });
        let shaping = projects
            .iter()
            .filter(|p| shapes_among(p, projects).as_deref() == Some(change))
            .find(|p| shaping_root(p).is_none_or(|r| same(&r)))
            .map(|p| p.id.clone());
        Ok(Place {
            root: key,
            path,
            here,
            record,
            owner,
            shaping,
        })
    }
}

/// The change an open session shapes, or shaped: a Library draft of it, or
/// the agent that took the idea through the repository's process. Not a
/// worker on one of its tickets, nor an agent started beside the shaping one,
/// which carries its change without a phase.
pub(super) fn shapes(p: &ProjectData) -> Option<String> {
    if p.is_closed() || !p.is_any_agent_session() {
        return None;
    }
    let link = p.agent.as_ref().and_then(|a| a.spec.as_ref());
    if let Some(AgentPurpose::SpecDraft { change, .. }) = p.purpose() {
        return Some(change);
    }
    if p.agent_purpose.is_some() || p.linked_tasks().next().is_some() {
        return None;
    }
    let link = link.filter(|l| l.ticket.is_none() && l.group.is_none())?;
    let started_as_spec = p
        .custom_session
        .as_deref()
        .is_some_and(|s| s.starts_with("Spec: "));
    let shaping = match link.phase? {
        SpecPhase::Shaping => true,
        SpecPhase::Building | SpecPhase::Testing => started_as_spec,
        SpecPhase::Done => false,
    };
    link.change
        .clone()
        .filter(|c| shaping && !c.trim().is_empty())
}

/// The change `p` shapes, or took over: an agent started from the session that
/// shaped a change goes on with the spec once that one is closed, unless it is
/// on a ticket.
pub(super) fn shapes_among(p: &ProjectData, projects: &[ProjectData]) -> Option<String> {
    shapes(p).or_else(|| succeeds(p, projects))
}

fn succeeds(p: &ProjectData, projects: &[ProjectData]) -> Option<String> {
    let link = |p: &ProjectData| p.agent.as_ref().and_then(|a| a.spec.clone());
    if p.is_closed()
        || !p.is_any_agent_session()
        || p.is_orchestrator()
        || p.agent_purpose.is_some()
        || p.linked_tasks().next().is_some()
    {
        return None;
    }
    let mine = link(p).filter(|l| l.ticket.is_none() && l.group.is_none() && l.phase.is_none())?;
    let change = mine.change.filter(|c| !c.trim().is_empty())?;
    let by = p.started_by.as_deref()?;
    let before = projects.iter().find(|q| q.id == by && q.is_closed())?;
    let theirs = link(before)?;
    let shaped = match before.purpose() {
        Some(AgentPurpose::SpecDraft { .. } | AgentPurpose::SpecOwner { .. }) => true,
        Some(_) => false,
        None => theirs.phase.is_some_and(|phase| phase != SpecPhase::Done),
    };
    let on_ticket = theirs.ticket.is_some() || before.linked_tasks().next().is_some();
    (shaped && !on_ticket && theirs.change.as_deref() == Some(change.as_str())).then_some(change)
}

/// Whether a shaping session is still at it: nothing was handed out yet.
fn still_shaping(p: &ProjectData) -> bool {
    p.agent
        .as_ref()
        .and_then(|a| a.spec.as_ref())
        .and_then(|l| l.phase)
        .is_none_or(|phase| phase == SpecPhase::Shaping)
}

/// Where a shaping session's change is, as [`actions::spec_origin`] reads it;
/// `None` for a draft from before origins were recorded.
fn shaping_root(p: &ProjectData) -> Option<String> {
    if let Some(purpose @ AgentPurpose::SpecDraft { .. }) = p.purpose() {
        return purpose.origin();
    }
    p.agent
        .as_ref()
        .and_then(|a| a.spec.as_ref())
        .and_then(|l| l.root.clone())
        .or_else(|| Some(p.path.clone()))
}

/// Where `change` is read from in `roots`.
fn read_change(roots: &[PathBuf], change: &str) -> Option<String> {
    use okena_openspec::progress::{change_status, git_show};
    change_status(SpecLink::to_change(change), roots, &git_show).source
}

/// A change's files as list lines, under the place they were found in: a
/// directory, or its spec branch on the remote. Blocking.
fn change_files(
    projects: &[ProjectData],
    settings: &AppSettings,
    root: &str,
    change: &str,
) -> Option<(String, String)> {
    let source = read_change(&[PathBuf::from(root)], change).or_else(|| {
        // Not in its origin: a worktree or another checkout a session named.
        match actions::spec_change_locate(projects, settings, change) {
            actions::ActionResult::Ok(Some(v)) => {
                serde_json::from_value::<SpecChangeStatus>(v).ok()?.source
            }
            _ => None,
        }
    })?;
    let mut files = Vec::new();
    if Path::new(&source).is_dir() {
        list_files(Path::new(&source), "", &mut files);
        files.sort();
    } else {
        let tree = format!("{source}:openspec/changes/{change}");
        // `git show` of a directory: a title, a blank line, then its entries.
        let text = okena_openspec::progress::git_show(Path::new(root), &tree).unwrap_or_default();
        files.extend(
            text.lines()
                .skip(1)
                .filter(|l| !l.is_empty())
                .map(str::to_string),
        );
    }
    files.truncate(FILES_MAX);
    let list = files
        .iter()
        .map(|f| format!("- `{f}`"))
        .collect::<Vec<_>>()
        .join("\n");
    Some((source, list))
}

fn list_files(dir: &Path, under: &str, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Not followed through a link: a loop would never end.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            list_files(&entry.path(), &format!("{under}{name}/"), out);
        } else if out.len() < FILES_MAX {
            out.push(format!("{under}{name}"));
        }
    }
}

/// One revision as a line for its spec's owner.
fn revision_line(r: &Revision) -> String {
    let status = match r.status {
        RevisionStatus::Proposed => "proposed, not agreed yet",
        RevisionStatus::Agreed => "agreed",
        RevisionStatus::Rejected => "rejected",
        RevisionStatus::Withdrawn => "withdrawn",
        RevisionStatus::Unknown => "unknown",
    };
    let mut line = format!("- {} ({status}", r.number);
    if r.status == RevisionStatus::Agreed && !r.parts.is_empty() {
        let (done, all) = r.progress();
        line.push_str(&format!(", {done} of {all} parts through"));
    }
    line.push_str(&format!("): {}", r.summary));
    line
}

impl Engine {
    /// Open the spec owner of `change`, or start one, and send it `message`.
    pub(super) async fn spec_owner_open(
        &mut self,
        _config: &AutomationsConfig,
        root: &str,
        change: &str,
        message: Option<&str>,
    ) -> Result<Value, String> {
        let change = change.trim();
        if !okena_core::specs::is_kebab_id(change) {
            return Err(format!("not a change id: `{change}`"));
        }
        let message = message.map(str::trim).filter(|m| !m.is_empty());
        let place = self.spec_place(root, change).await?;
        let (session, adopted) = match (&place.owner, &place.shaping) {
            (Some(owner), _) => (owner.clone(), false),
            (None, Some(shaping)) => (shaping.clone(), true),
            (None, None) => {
                // The message goes in its brief: an agent still coming up
                // loses what is typed at it.
                let session = self.start_owner(&place, change, message).await?;
                return Ok(json!({ "project_id": session, "started": true }));
            }
        };
        self.record_owner(&place, change, &session, adopted);
        if let Some(message) = message
            && self.on_a_prompt(&session)
        {
            self.keep_message(&session, message.to_string(), Some(change));
            self.toast(okena_state::Toast::info(format!(
                "The spec owner of {change} is on a prompt: it gets your message once that is \
                 answered"
            )));
            return Ok(json!({ "project_id": session, "started": false, "queued": true }));
        }
        // A slow start does not keep the session from being opened; a message
        // is only typed at an agent that is there.
        let up = self.wake_owner(&session).await?;
        if !up && message.is_some() {
            return Err("the spec owner's agent did not come up: send it again once it has".into());
        }
        if message.is_some() || (up && self.is_untold(&session) && !self.asks(&session)) {
            self.tell_owner(&session, change, message.unwrap_or_default())
                .await
                .map_err(|e| format!("the spec owner is open, but was not told: {e}"))?;
        }
        Ok(json!({ "project_id": session, "started": false }))
    }

    /// Record the agent that shapes a change as its spec owner: as soon as it
    /// names the change, and when a project run builds a change whose shaping
    /// session is still open. No agent is started and none is interrupted:
    /// what an owner does is told with the next message to it.
    pub(super) async fn adopt_shaping_sessions(&mut self) {
        let candidates: Vec<(String, String)> = {
            let ws = self.workspace.lock();
            ws.projects()
                .iter()
                .filter_map(|p| {
                    let change = shapes_among(p, ws.projects())?;
                    let built = || {
                        self.state
                            .runs
                            .iter()
                            .any(|r| r.status.is_active() && r.change() == Some(change.as_str()))
                    };
                    // One owned by another session goes on: that may be the
                    // change of the same name in another origin.
                    let owned = self
                        .state
                        .factory
                        .owners
                        .iter()
                        .any(|o| o.change == change && o.session == p.id);
                    // An owner that renamed its change owns the new name,
                    // whatever phase it is in.
                    if owned || !(still_shaping(p) || built() || self.is_spec_owner(&p.id)) {
                        return None;
                    }
                    let root = shaping_root(p).unwrap_or_else(|| p.path.clone());
                    Some((root, change))
                })
                .collect()
        };
        for (root, change) in candidates {
            match self.spec_place(&root, &change).await {
                Ok(place) => match (&place.owner, &place.shaping) {
                    (Some(owner), _) => {
                        let owner = owner.clone();
                        self.record_owner(&place, &change, &owner, false);
                    }
                    (None, Some(shaping)) => {
                        let shaping = shaping.clone();
                        self.record_owner(&place, &change, &shaping, true);
                    }
                    (None, None) => {}
                },
                Err(e) => log::info!("[specs] no owner recorded for {change}: {e}"),
            }
        }
        self.forget_former_changes();
    }

    /// A shaping session owns the change it names now: its record for one it
    /// named before goes, once it has one for the new name.
    fn forget_former_changes(&mut self) {
        let owners = &self.state.factory.owners;
        let named: Vec<(String, String)> = {
            let ws = self.workspace.lock();
            owners
                .iter()
                .filter_map(|o| Some((o, shapes(ws.project(&o.session)?)?)))
                .filter(|(o, change)| &o.change == change)
                .map(|(o, change)| (o.session.clone(), change))
                .collect()
        };
        let before = owners.len();
        self.state
            .factory
            .owners
            .retain(|o| !named.iter().any(|(s, c)| s == &o.session && c != &o.change));
        if self.state.factory.owners.len() != before {
            self.save();
        }
    }

    /// Write the origin of `change`'s owners, revisions and runs the way the
    /// Library names it now, so they are matched by it: a folder may have
    /// become a store since, and a run only knows its repository. Returns
    /// `root` written so.
    pub(super) async fn settle_origins(&mut self, change: &str, root: &str) -> String {
        let factory = &self.state.factory;
        let mut roots = vec![root.to_string()];
        let owners = factory.owners.iter().filter(|o| o.change == change);
        roots.extend(owners.map(|o| o.root.clone()));
        roots.extend(factory.revisions_of(change).map(|r| r.root.clone()));
        roots.sort();
        roots.dedup();
        let of_change = |r: &&okena_core::project_run::ProjectRun| r.change() == Some(change);
        let runs: Vec<(String, String)> = self
            .state
            .runs
            .iter()
            .filter(of_change)
            .map(|r| (r.id.clone(), r.repo_path.clone()))
            .collect();
        let projects = self.workspace.lock().data.projects.clone();
        let settings = self.settings.lock().clone();
        let name = change.to_string();
        let (keys, places) = tokio::task::spawn_blocking(move || {
            let origin = |root: &str| actions::spec_origin(&projects, &settings, root).ok();
            let keys: HashMap<String, String> = roots
                .into_iter()
                .filter_map(|r| origin(&r).map(|(key, _)| (r, key)))
                .collect();
            // A repository without the change builds a spec kept elsewhere.
            let places: HashMap<String, String> = runs
                .into_iter()
                .filter_map(|(id, repo)| {
                    let (key, path) = origin(&repo)?;
                    read_change(&[PathBuf::from(path)], &name)?;
                    Some((id, key))
                })
                .collect();
            (keys, places)
        })
        .await
        .unwrap_or_default();
        for o in &mut self.state.factory.owners {
            if o.change == change
                && let Some(key) = keys.get(&o.root)
            {
                o.root.clone_from(key);
            }
        }
        for r in &mut self.state.factory.revisions {
            if r.change == change
                && let Some(key) = keys.get(&r.root)
            {
                r.root.clone_from(key);
            }
        }
        for run in &mut self.state.runs {
            if let Some(key) = places.get(&run.id) {
                run.spec_root = Some(key.clone());
            }
        }
        self.save();
        keys.get(root).cloned().unwrap_or_else(|| root.to_string())
    }

    /// The open owner of `change`, whose repository or spec origin is `root`.
    pub(super) async fn open_owner(&self, root: &str, change: &str) -> Option<String> {
        self.spec_place(root, change).await.ok()?.owner
    }

    /// Send `text` to a spec's owner, resuming its agent when it stopped. An
    /// adopted one is first told what an owner does, in the same message.
    pub(super) async fn tell_owner(
        &mut self,
        session: &str,
        change: &str,
        text: &str,
    ) -> Result<(), String> {
        if !self.wake_owner(session).await? {
            return Err("its agent did not come up".into());
        }
        let untold = self.is_untold(session);
        let mut parts = Vec::new();
        if untold {
            let root = self
                .state
                .factory
                .owners
                .iter()
                .find(|o| o.session == session && o.change == change)
                .map(|o| o.root.clone())
                .unwrap_or_default();
            let vars = self.owner_vars(&root, change, None).await;
            parts.push(self.render_text("{>spec-owner-adopt}", &vars));
            // Saved before it is sent: a restart never says it twice.
            self.state.owners_untold.retain(|s| s != session);
            self.save();
        }
        if !text.trim().is_empty() {
            parts.push(text.trim().to_string());
        }
        let sent = self
            .action(json!({
                "action": "agent_send_instruction",
                "project_id": session,
                "text": parts.join("\n\n"),
            }))
            .await;
        if let Err(e) = sent {
            if untold {
                self.state.owners_untold.push(session.to_string());
                self.save();
            }
            return Err(e);
        }
        Ok(())
    }

    /// Whether `session` is the recorded owner of a change.
    pub(super) fn is_spec_owner(&self, session: &str) -> bool {
        self.state
            .factory
            .owners
            .iter()
            .any(|o| o.session == session)
    }

    /// Whether `owner` owns the change of a run `lead` leads.
    pub(super) fn owns_led_change(&self, owner: &str, lead: &str) -> bool {
        self.state
            .runs
            .iter()
            .filter(|r| r.status.is_active() && r.lead_opened && r.lead.as_deref() == Some(lead))
            .any(|r| {
                self.state.factory.owners.iter().any(|o| {
                    o.session == owner
                        && okena_automations::revisions::builds(r, &o.root, &o.change)
                })
            })
    }

    /// Start `change`'s owner. The record is saved without a session before
    /// the start is sent. Whatever a restart cuts short, the next open looks
    /// for the session by its purpose first, so there is never a second one.
    async fn start_owner(
        &mut self,
        place: &Place,
        change: &str,
        message: Option<&str>,
    ) -> Result<String, String> {
        self.settle_origins(change, &place.root).await;
        // What a caller that only names its repository asks for is the spec
        // its last owner was recorded with.
        let root = match &place.record {
            Some(record) if !place.here => record.root.clone(),
            _ => place.root.clone(),
        };
        let vars = self.owner_vars(&root, change, message).await;
        let brief = self.render_flow(Flow::SpecOwner, &vars);
        let run = self.revision_run((&root, change)).cloned();
        let mut projects: Vec<String> = Vec::new();
        {
            let ws = self.workspace.lock();
            let home = ws.projects().iter().find(|p| {
                p.path.trim_end_matches('/') == place.path.trim_end_matches('/')
                    && p.worktree_info.is_none()
                    && !p.is_any_agent_session()
            });
            projects.extend(home.map(|p| p.id.clone()));
            // A spec kept in a store is built elsewhere: there is the code.
            if let Some(repo) = run.as_ref().map(|r| &r.repo_id)
                && ws.project(repo).is_some()
                && !projects.contains(repo)
            {
                projects.push(repo.clone());
            }
        }
        let agent = run.and_then(|r| r.spec.agent_command);
        let start = json!({
            "action": "agent_start_session",
            "goal": brief,
            "name": format!("Spec owner: {change}"),
            "root": place.path,
            "project_ids": projects,
            "purpose": { "kind": "spec_owner", "root": place.root, "change": change },
            "agent_command": self.agent_command(agent.as_deref()),
        });
        let before = self.state.factory.owners.clone();
        self.record_owner(place, change, "", false);
        let started = self.action(start).await.and_then(|reply| {
            reply
                .and_then(|v| v["project_id"].as_str().map(str::to_string))
                .ok_or_else(|| "the spec owner's session started without an id".to_string())
        });
        match started {
            Ok(session) => {
                for o in &mut self.state.factory.owners {
                    if o.change == change && o.root == place.root {
                        o.session = session.clone();
                    }
                }
                self.save();
                Ok(session)
            }
            Err(e) => {
                self.state.factory.owners = before;
                self.save();
                Err(e)
            }
        }
    }

    /// Make `session` the owner of `change`, in place of the one recorded;
    /// `untold` when it was not started as one. Saved when that is news.
    fn record_owner(&mut self, place: &Place, change: &str, session: &str, untold: bool) {
        let owner = SpecOwner {
            root: place.root.clone(),
            change: change.to_string(),
            session: session.to_string(),
        };
        let owners = &mut self.state.factory.owners;
        match owners.iter().position(|o| Some(o) == place.record.as_ref()) {
            // Still its owner: the root it was recorded under stays.
            Some(i) if owners[i].session == session => return,
            Some(i) => owners[i] = owner,
            None => owners.push(owner),
        }
        let owners = &self.state.factory.owners;
        self.state
            .owners_untold
            .retain(|s| owners.iter().any(|o| &o.session == s));
        if untold && !self.is_untold(session) {
            self.state.owners_untold.push(session.to_string());
        }
        self.save();
    }

    fn is_untold(&self, session: &str) -> bool {
        self.state.owners_untold.iter().any(|s| s == session)
    }

    /// Whether `session` waits on a person: a message would answer for them.
    fn asks(&self, session: &str) -> bool {
        let Some(p) = self.workspace.lock().project(session).cloned() else {
            return false;
        };
        let reported = p.agent.as_ref().and_then(|a| a.state);
        self.activity_of(&p) == Some(AgentActivity::NeedsInput)
            || matches!(
                reported,
                Some(AgentState::NeedsInput | AgentState::Blocked | AgentState::ReadyForReview)
            )
    }

    /// Resume the owner's agent when it stopped, and give it time to come up.
    /// Whether it did.
    async fn wake_owner(&mut self, session: &str) -> Result<bool, String> {
        let running = {
            let p = self.workspace.lock().project(session).cloned();
            p.is_some_and(|p| self.agent_running(&p))
        };
        if self.reopen_standing(session).await?.is_none() {
            return Err("the spec owner was closed".into());
        }
        if running {
            return Ok(true);
        }
        let started = tokio::time::Instant::now();
        tokio::time::sleep(RESUME_MIN).await;
        while started.elapsed() < RESUME_MAX {
            let p = self.workspace.lock().project(session).cloned();
            let activity = p.and_then(|p| self.activity_of(&p));
            if activity.is_some_and(|a| a != AgentActivity::Stopped) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let p = self.workspace.lock().project(session).cloned();
        Ok(p.is_some_and(|p| self.agent_running(&p)))
    }

    async fn spec_place(&self, root: &str, change: &str) -> Result<Place, String> {
        let projects = self.workspace.lock().data.projects.clone();
        let settings = self.settings.lock().clone();
        let owners = self.state.factory.owners.clone();
        let (root, change) = (root.to_string(), change.to_string());
        tokio::task::spawn_blocking(move || {
            Place::find(&projects, &settings, &owners, &root, &change)
        })
        .await
        .map_err(|e| format!("reading the spec failed: {e}"))?
    }

    /// What an owner is told of its change: its files, the revisions it had
    /// and the parts of its run.
    async fn owner_vars(&self, root: &str, change: &str, message: Option<&str>) -> Vars<'static> {
        let projects = self.workspace.lock().data.projects.clone();
        let settings = self.settings.lock().clone();
        let (key, id) = (root.to_string(), change.to_string());
        let (path, files) = tokio::task::spawn_blocking(move || {
            let path = actions::spec_origin(&projects, &settings, &key)
                .map(|(_, path)| path)
                .unwrap_or_default();
            let files = change_files(&projects, &settings, &path, &id);
            (path, files)
        })
        .await
        .unwrap_or_default();
        let files = match files {
            Some((source, list)) => self.render_text(
                "{>spec-owner-files}",
                &Vars::from([("source", source), ("list", list)]),
            ),
            None => self.render_text(
                "{>spec-owner-no-files}",
                &Vars::from([("change", change.to_string())]),
            ),
        };
        let revisions: Vec<String> = self
            .state
            .factory
            .revisions_of(change)
            .filter(|r| r.root == root)
            .map(revision_line)
            .collect();
        let revisions = if revisions.is_empty() {
            self.render_text("{>spec-owner-no-revisions}", &Vars::new())
        } else {
            self.render_text(
                "{>spec-owner-revisions}",
                &Vars::from([("list", revisions.join("\n"))]),
            )
        };
        let run = match self.revision_run((root, change)) {
            Some(run) => self.render_text(
                "{>spec-owner-run}",
                &Vars::from([
                    ("project", run.spec.group_name.clone()),
                    ("status", run.status.label().to_string()),
                    ("tickets", okena_automations::project_run::ticket_lines(run)),
                ]),
            ),
            None => self.render_text("{>spec-owner-no-run}", &Vars::new()),
        };
        let message = message.map_or_else(String::new, |m| {
            let text = self.render_text(
                "{>spec-owner-message}",
                &Vars::from([("message", m.to_string())]),
            );
            format!("\n\n{text}")
        });
        Vars::from([
            ("change", change.to_string()),
            ("root_path", path),
            ("files", files),
            ("revisions", revisions),
            ("run", run),
            ("message", message),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automations::orchestrator::tests::{answer_all, answer_starts, engine, project};
    use okena_core::api::ActionRequest;
    use okena_core::project_run::{ClosePhase, ProjectRun, ProjectRunSpec};
    use okena_state::LayoutNode;
    use okena_workspace::state::Workspace;
    use parking_lot::Mutex;
    use std::sync::Arc;

    const CHANGE: &str = "add-search";

    /// A repository holding the change, on disk and in the engine's workspace.
    struct Repo {
        dir: tempfile::TempDir,
    }

    impl Repo {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let change = dir.path().join("openspec/changes").join(CHANGE);
            std::fs::create_dir_all(change.join("specs/search")).unwrap();
            std::fs::write(change.join("proposal.md"), "# Add search\n").unwrap();
            std::fs::write(change.join("specs/search/spec.md"), "# Search\n").unwrap();
            Self { dir }
        }

        fn path(&self) -> String {
            let path = std::fs::canonicalize(self.dir.path()).unwrap();
            path.to_string_lossy().into_owned()
        }

        /// The session the spec form started, on the change since its agent
        /// picked it.
        fn shaping(&self, id: &str, phase: &str) -> ProjectData {
            let mut p = project(id, &self.path(), Some("t-shape"), true);
            p.custom_session = Some("Spec: Add search".into());
            let agent = json!({ "spec": {
                "root": self.path(), "change": CHANGE, "title": "Add search", "phase": phase,
            }});
            p.agent = Some(serde_json::from_value(agent).unwrap());
            p
        }

        /// What the daemon makes of an owner's start.
        fn owner(&self, id: &str) -> ProjectData {
            let mut p = project(id, &self.path(), Some("t-owner"), true);
            p.agent_purpose = Some(AgentPurpose::SpecOwner {
                root: format!("spec:path:{}", self.path()),
                change: CHANGE.into(),
            });
            p
        }
    }

    fn put(engine: &Engine, projects: Vec<ProjectData>) {
        let mut ws = engine.workspace.lock();
        let mut data = ws.data().clone();
        for p in projects {
            data.projects.retain(|q| q.id != p.id);
            data.project_order.retain(|id| id != &p.id);
            data.project_order.push(p.id.clone());
            data.projects.push(p);
        }
        *ws = Workspace::new(data);
    }

    async fn open(engine: &mut Engine, root: &str, message: Option<&str>) -> Result<Value, String> {
        engine
            .spec_owner_open(&AutomationsConfig::default(), root, CHANGE, message)
            .await
    }

    /// The goals of the sessions started, and what was sent to which session.
    fn starts(sent: &Arc<Mutex<Vec<ActionRequest>>>) -> Vec<String> {
        let goal = |a: &ActionRequest| match a {
            ActionRequest::AgentStartSession { goal, .. } => Some(goal.clone()),
            _ => None,
        };
        sent.lock().iter().filter_map(goal).collect()
    }

    fn told(sent: &Arc<Mutex<Vec<ActionRequest>>>) -> Vec<(String, String)> {
        let message = |a: &ActionRequest| match a {
            ActionRequest::AgentSendInstruction { project_id, text } => {
                Some((project_id.clone(), text.clone()))
            }
            _ => None,
        };
        sent.lock().iter().filter_map(message).collect()
    }

    fn run(repo: &Repo) -> ProjectRun {
        let mut spec = ProjectRunSpec::new("linear", "p1");
        spec.group_name = "Search".into();
        spec.change = Some(CHANGE.into());
        spec.agent_command = Some("codex".into());
        let mut run = ProjectRun::new("r1", spec, 1);
        run.led = true;
        run.repo_id = "repo".into();
        run.repo_path = repo.path();
        run
    }

    #[tokio::test]
    async fn two_opens_give_one_session_and_the_second_message_reaches_it() {
        let repo = Repo::new();
        let (mut engine, rx) = engine();
        let sent = answer_starts(rx);
        engine.state.runs.push(run(&repo));
        // Asked for by directory, then by the key the Library knows it by.
        let first = open(&mut engine, &repo.path(), Some("Can we drop filters?")).await;
        assert_eq!(first, Ok(json!({ "project_id": "new", "started": true })));
        put(&engine, vec![repo.owner("new")]);
        let key = format!("spec:path:{}", repo.path());
        let second = open(&mut engine, &key, Some("And paging?")).await;
        assert_eq!(second, Ok(json!({ "project_id": "new", "started": false })));

        let started = starts(&sent);
        assert_eq!(started.len(), 1);
        for needle in [
            "Can we drop filters?",
            "- `proposal.md`",
            "- `specs/search/spec.md`",
            "It is being built in Search",
        ] {
            assert!(
                started[0].contains(needle),
                "missing {needle}: {}",
                started[0]
            );
        }
        assert_eq!(
            told(&sent),
            [("new".to_string(), "And paging?".to_string())]
        );
        let sent = sent.lock();
        let Some(ActionRequest::AgentStartSession {
            purpose,
            name,
            root,
            agent_command,
            ..
        }) = sent.first()
        else {
            panic!("{sent:?}");
        };
        assert_eq!(purpose, &repo.owner("new").agent_purpose);
        assert_eq!(name, "Spec owner: add-search");
        assert_eq!(root, &repo.path());
        assert_eq!(agent_command.as_deref(), Some("codex"));
        assert_eq!(engine.state.factory.owners.len(), 1);
    }

    #[tokio::test]
    async fn a_closed_owner_is_replaced_and_told_the_revisions_so_far() {
        let repo = Repo::new();
        let (mut engine, rx) = engine();
        let sent = answer_starts(rx);
        let mut closed = repo.owner("old");
        closed.closed_at = Some(1);
        put(&engine, vec![closed]);
        engine.state.factory.owners.push(SpecOwner {
            root: format!("spec:path:{}", repo.path()),
            change: CHANGE.into(),
            session: "old".into(),
        });
        let revision = json!({
            "id": "add-search/2", "root": format!("spec:path:{}", repo.path()),
            "change": CHANGE, "number": 2,
            "summary": "Search archived rows too", "status": "agreed", "proposed_at": 1,
        });
        engine
            .state
            .factory
            .revisions
            .push(serde_json::from_value(revision).unwrap());
        let out = open(&mut engine, &repo.path(), None).await.unwrap();
        assert_eq!(out, json!({ "project_id": "new", "started": true }));
        assert!(starts(&sent)[0].contains("- 2 (agreed): Search archived rows too"));
        let owners: Vec<&str> = engine
            .state
            .factory
            .owners
            .iter()
            .map(|o| o.session.as_str())
            .collect();
        assert_eq!(owners, ["new"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stopped_owner_is_resumed_before_it_is_told() {
        let repo = Repo::new();
        let (mut engine, rx) = engine();
        let sent = answer_starts(rx);
        let mut stopped = repo.owner("own");
        if let Some(LayoutNode::Terminal { terminal_id, .. }) = stopped.layout.as_mut() {
            *terminal_id = None;
        }
        put(&engine, vec![stopped]);
        // One that does not come up is not written to.
        let e = open(&mut engine, &repo.path(), Some("Still there?"))
            .await
            .unwrap_err();
        assert!(e.contains("did not come up"), "{e}");
        assert!(told(&sent).is_empty());
        sent.lock().clear();

        let ws = engine.workspace.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let mut ws = ws.lock();
            let own = ws.data.projects.iter_mut().find(|p| p.id == "own").unwrap();
            if let Some(LayoutNode::Terminal { terminal_id, .. }) = own.layout.as_mut() {
                *terminal_id = Some("t-owner".into());
            }
        });
        let out = open(&mut engine, &repo.path(), Some("Still there?"))
            .await
            .unwrap();
        assert_eq!(out, json!({ "project_id": "own", "started": false }));
        let sent = sent.lock();
        let at = |f: &dyn Fn(&ActionRequest) -> bool| sent.iter().position(f);
        let restart =
            at(&|a| matches!(a, ActionRequest::AgentRestart { project_id } if project_id == "own"));
        let message = at(&|a| matches!(a, ActionRequest::AgentSendInstruction { .. }));
        assert!(restart.is_some() && restart < message, "{sent:?}");
        assert!(
            !sent
                .iter()
                .any(|a| matches!(a, ActionRequest::AgentStartSession { .. }))
        );
    }

    #[tokio::test]
    async fn an_open_shaping_session_becomes_the_owner_and_is_told_once() {
        let repo = Repo::new();
        let (mut engine, rx) = engine();
        let sent = answer_starts(rx);
        // Another agent beside it carries the change too, without a phase.
        let mut beside = repo.shaping("beside", "shaping");
        beside.agent.as_mut().unwrap().spec.as_mut().unwrap().phase = None;
        put(&engine, vec![beside, repo.shaping("shape", "building")]);
        for message in ["Why paging?", "And sorting?"] {
            let out = open(&mut engine, &repo.path(), Some(message))
                .await
                .unwrap();
            assert_eq!(out, json!({ "project_id": "shape", "started": false }));
        }
        let told = told(&sent);
        assert_eq!(told.len(), 2);
        assert!(told.iter().all(|(session, _)| session == "shape"));
        assert!(told[0].1.contains("**spec owner**") && told[0].1.ends_with("Why paging?"));
        assert_eq!(told[1].1, "And sorting?");
        assert!(starts(&sent).is_empty());
    }

    #[tokio::test]
    async fn a_library_draft_is_adopted_too() {
        let repo = Repo::new();
        let (mut engine, rx) = engine();
        let sent = answer_starts(rx);
        let mut draft = project("draft", &repo.path(), Some("t-draft"), true);
        draft.custom_session = None;
        draft.spec_change = Some(CHANGE.into());
        draft.agent_purpose = Some(AgentPurpose::SpecDraft {
            root: format!("spec:path:{}", repo.path()),
            change: CHANGE.into(),
        });
        put(&engine, vec![draft]);
        let out = open(&mut engine, &repo.path(), None).await.unwrap();
        assert_eq!(out["project_id"], "draft");
        assert!(starts(&sent).is_empty());
    }

    #[tokio::test]
    async fn a_shaping_session_owns_its_change_by_itself_without_being_interrupted() {
        let repo = Repo::new();
        let (mut engine, rx) = engine();
        let sent = answer_all(rx);
        put(&engine, vec![repo.shaping("shape", "shaping")]);
        engine.adopt_shaping_sessions().await;
        engine.adopt_shaping_sessions().await;
        let owners = &engine.state.factory.owners;
        assert_eq!(owners.len(), 1);
        assert_eq!(owners[0].session, "shape");
        assert_eq!(owners[0].root, format!("spec:path:{}", repo.path()));
        assert!(sent.lock().is_empty(), "nothing is typed at it");
    }

    #[tokio::test]
    async fn an_agent_that_took_over_from_a_closed_shaping_session_owns_the_change() {
        let repo = Repo::new();
        let (mut engine, _rx) = engine();
        let mut shaped = repo.shaping("shape", "testing");
        let mut next = repo.shaping("next", "shaping");
        next.custom_session = Some("goal".into());
        next.started_by = Some("shape".into());
        next.agent.as_mut().unwrap().spec.as_mut().unwrap().phase = None;
        put(&engine, vec![shaped.clone(), next.clone()]);
        engine.adopt_shaping_sessions().await;
        assert!(engine.state.factory.owners.is_empty(), "a helper while it is open");
        shaped.closed_at = Some(1);
        put(&engine, vec![shaped, next]);
        engine.adopt_shaping_sessions().await;
        assert_eq!(engine.state.factory.owners[0].session, "next");
    }

    #[tokio::test]
    async fn an_old_shaping_session_owns_its_change_once_a_run_builds_it() {
        let repo = Repo::new();
        let (mut engine, _rx) = engine();
        put(&engine, vec![repo.shaping("shape", "building")]);
        engine.adopt_shaping_sessions().await;
        assert!(engine.state.factory.owners.is_empty());
        engine.state.runs.push(run(&repo));
        engine.adopt_shaping_sessions().await;
        assert_eq!(engine.state.factory.owners[0].session, "shape");
    }

    #[tokio::test]
    async fn a_worker_on_a_ticket_is_never_taken_for_the_owner() {
        let repo = Repo::new();
        let (mut engine, rx) = engine();
        let _sent = answer_starts(rx);
        let mut worker = repo.shaping("w", "shaping");
        worker.agent.as_mut().unwrap().spec.as_mut().unwrap().ticket = Some("ENG-1".into());
        put(&engine, vec![worker]);
        let out = open(&mut engine, &repo.path(), None).await.unwrap();
        assert_eq!(out, json!({ "project_id": "new", "started": true }));
    }

    #[tokio::test]
    async fn a_restart_mid_start_does_not_double() {
        let repo = Repo::new();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("state.json");
        let (mut before, rx) = engine();
        before.state_path = Some(file.clone());
        // What is on disk when the start arrives is what a restart finds.
        let (saved_tx, saved_rx) = tokio::sync::oneshot::channel();
        let path = file.clone();
        tokio::spawn(async move {
            let _start = rx.recv().await;
            let _ = saved_tx.send(okena_automations::state::AutomationsState::load(&path));
            // No answer: the daemon goes away here.
        });
        assert!(open(&mut before, &repo.path(), None).await.is_err());
        let saved = saved_rx.await.unwrap();
        assert_eq!(
            saved.factory.owners.len(),
            1,
            "saved before the start was sent"
        );

        let (mut after, rx) = engine();
        let sent = answer_starts(rx);
        after.state = saved;
        put(&after, vec![repo.owner("made")]);
        let out = open(&mut after, &repo.path(), None).await.unwrap();
        assert_eq!(out, json!({ "project_id": "made", "started": false }));
        assert!(starts(&sent).is_empty());
        assert_eq!(after.state.factory.owners[0].session, "made");
    }

    #[tokio::test]
    async fn a_failed_start_leaves_no_owner_behind() {
        let repo = Repo::new();
        let (mut engine, rx) = engine();
        // Answers without an id.
        let _sent = answer_all(rx);
        assert!(open(&mut engine, &repo.path(), None).await.is_err());
        assert!(engine.state.factory.owners.is_empty());
    }

    #[tokio::test]
    async fn two_origins_with_a_change_of_one_name_have_an_owner_each() {
        let (here, there) = (Repo::new(), Repo::new());
        let (mut engine, rx) = engine();
        let _sent = answer_starts(rx);
        put(&engine, vec![there.owner("theirs")]);
        let out = open(&mut engine, &here.path(), None).await.unwrap();
        assert_eq!(out["project_id"], "new");
        let out = open(&mut engine, &there.path(), None).await.unwrap();
        assert_eq!(out["project_id"], "theirs");
        // A repository that does not hold the spec only names the change.
        let code = tempfile::tempdir().unwrap();
        let out = open(&mut engine, &code.path().to_string_lossy(), None)
            .await
            .unwrap();
        assert_eq!(out["started"], false);
    }

    #[tokio::test]
    async fn the_close_out_goes_to_the_open_owner_and_else_to_a_new_agent() {
        for (open, session) in [(true, "own"), (false, "new")] {
            let repo = Repo::new();
            let (mut engine, rx) = engine();
            let sent = answer_starts(rx);
            let mut owner = repo.owner("own");
            owner.closed_at = (!open).then_some(1);
            put(&engine, vec![owner]);
            let mut run = run(&repo);
            engine.state.runs.push(run.clone());
            engine.start_close(&mut run).await;
            assert_eq!(run.close.phase, ClosePhase::Started, "{}", run.close.reason);
            assert_eq!(run.close.session.as_deref(), Some(session));
            assert_eq!(starts(&sent).len(), usize::from(!open));
            if open {
                let told = told(&sent);
                assert_eq!(told.len(), 1);
                assert_eq!(told[0].0, "own");
                assert!(told[0].1.contains("Close the OpenSpec change `add-search`"));
            }
        }
    }

    #[test]
    fn a_runs_workers_and_lead_leave_the_spec_alone_when_it_has_one() {
        let repo = Repo::new();
        let (engine, _rx) = engine();
        let mut run = run(&repo);
        let rule = "Do not edit the change's files";
        let config = AutomationsConfig::default();
        assert!(engine.worker_note(&run).contains(rule));
        assert!(engine.lead_brief(&config, &run, "").contains(rule));
        run.spec.change = None;
        for text in [
            engine.worker_note(&run),
            engine.lead_brief(&config, &run, ""),
        ] {
            assert!(
                !text.contains(rule) && !text.contains("{spec_rule}"),
                "{text}"
            );
        }
    }

    #[test]
    fn a_runs_lead_may_write_to_the_owner_of_its_own_change_only() {
        let repo = Repo::new();
        let (mut engine, _rx) = engine();
        let mut run = run(&repo);
        run.lead = Some("lead".into());
        run.lead_opened = true;
        engine.state.runs.push(run);
        for (change, session) in [(CHANGE, "own"), ("other", "else")] {
            engine.state.factory.owners.push(SpecOwner {
                root: "r".into(),
                change: change.into(),
                session: session.into(),
            });
        }
        assert!(engine.owns_led_change("own", "lead"));
        assert!(!engine.owns_led_change("else", "lead"));
        assert!(!engine.owns_led_change("own", "worker"));
    }

    #[test]
    fn an_owner_may_look_at_every_session_and_steer_none() {
        use okena_automations::orchestrator::{Caller, Tool, permit};
        for tool in [Tool::ListSessions, Tool::ReadSession] {
            assert!(permit(Caller::Session, tool).is_ok());
        }
        assert!(permit(Caller::Session, Tool::MessageSession).is_err());
    }

    #[tokio::test]
    async fn an_owner_that_renames_its_change_owns_the_new_name_only() {
        let repo = Repo::new();
        let old = repo.dir.path().join("openspec/changes").join(CHANGE);
        let (mut engine, _rx) = engine();
        put(&engine, vec![repo.shaping("shape", "shaping")]);
        engine.adopt_shaping_sessions().await;
        std::fs::rename(&old, old.with_file_name("search-v2")).unwrap();
        let mut renamed = repo.shaping("shape", "building");
        let link = renamed.agent.as_mut().unwrap().spec.as_mut().unwrap();
        link.change = Some("search-v2".into());
        put(&engine, vec![renamed]);
        let mut run = run(&repo);
        run.spec.change = Some("search-v2".into());
        engine.state.runs.push(run);
        // Proposed before the minute that would have noticed.
        let r = engine
            .revision_propose(
                "shape",
                json!({ "summary": "Names", "diff": [{ "added": true, "text": "x" }] }),
            )
            .await
            .unwrap();
        assert_eq!(r["change"], "search-v2");
        let owners = &engine.state.factory.owners;
        assert_eq!(owners.len(), 1, "{owners:?}");
        assert_eq!(owners[0].change, "search-v2");
        // The run knows its origin from here on.
        let root = format!("spec:path:{}", repo.path());
        assert_eq!(r["root"], root.as_str());
        assert_eq!(engine.state.runs[0].spec_root, Some(root));

        // Also past shaping, with no run that builds the new name.
        engine.state.runs.clear();
        std::fs::rename(
            old.with_file_name("search-v2"),
            old.with_file_name("search-v3"),
        )
        .unwrap();
        let mut again = repo.shaping("shape", "building");
        let link = again.agent.as_mut().unwrap().spec.as_mut().unwrap();
        link.change = Some("search-v3".into());
        put(&engine, vec![again]);
        engine.adopt_shaping_sessions().await;
        let owners = &engine.state.factory.owners;
        assert_eq!(owners.len(), 1, "{owners:?}");
        assert_eq!(owners[0].change, "search-v3");
    }

    #[tokio::test]
    async fn a_change_of_the_same_name_elsewhere_is_adopted_too() {
        let (here, there) = (Repo::new(), Repo::new());
        let (mut engine, _rx) = engine();
        put(
            &engine,
            vec![
                here.shaping("ours", "shaping"),
                there.shaping("theirs", "shaping"),
            ],
        );
        engine.adopt_shaping_sessions().await;
        let owners = &engine.state.factory.owners;
        let mut sessions: Vec<&str> = owners.iter().map(|o| o.session.as_str()).collect();
        sessions.sort_unstable();
        assert_eq!(sessions, ["ours", "theirs"]);
    }

    #[tokio::test]
    async fn a_message_waits_for_a_prompt_and_answers_a_question() {
        let repo = Repo::new();
        let (mut engine, rx) = engine();
        let sent = answer_starts(rx);
        put(&engine, vec![repo.owner("own")]);
        engine
            .activity
            .publish("t-owner", AgentActivity::NeedsInput);
        let out = open(&mut engine, &repo.path(), Some("Why?")).await.unwrap();
        assert_eq!(out["queued"], true);
        engine.deliver_held().await;
        assert!(told(&sent).is_empty());
        engine.activity.publish("t-owner", AgentActivity::Waiting);
        engine.deliver_held().await;
        assert_eq!(told(&sent), [("own".to_string(), "Why?".to_string())]);

        // It asked and ended its turn: what the person writes is the answer.
        let mut asked = repo.owner("own");
        asked.agent.get_or_insert_with(Default::default).state = Some(AgentState::NeedsInput);
        put(&engine, vec![asked]);
        engine
            .activity
            .publish("t-owner", AgentActivity::NeedsInput);
        open(&mut engine, &repo.path(), Some("Yes")).await.unwrap();
        assert_eq!(told(&sent).len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_close_out_waits_for_an_owner_that_asks_and_falls_back() {
        let repo = Repo::new();
        let (mut engine, rx) = engine();
        let sent = answer_starts(rx);
        put(&engine, vec![repo.owner("own")]);
        engine
            .activity
            .publish("t-owner", AgentActivity::NeedsInput);
        let mut run = run(&repo);
        run.close.before = Some("own".into());
        engine.state.runs.push(run.clone());
        engine.start_close(&mut run).await;
        engine.start_close(&mut run).await;
        assert_eq!(run.close.phase, ClosePhase::Waiting);
        assert_eq!(run.events.len(), 1, "said once");
        assert!(sent.lock().is_empty());

        // Its agent stopped and does not come up: an agent is started, and
        // told to go on with the archive that may be open.
        engine.activity.publish("t-owner", AgentActivity::Stopped);
        engine.start_close(&mut run).await;
        assert_eq!(run.close.phase, ClosePhase::Started);
        assert_eq!(run.close.session.as_deref(), Some("new"));
        assert!(told(&sent).is_empty());
        let started = starts(&sent);
        assert_eq!(started.len(), 1);
        assert!(
            started[0].contains("update that same pull request"),
            "{}",
            started[0]
        );
    }
}
