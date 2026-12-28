//! Spec revisions (`okena_core::factory::Revision`), the I/O half: proposed
//! by a spec's owner, agreed by a person, and brought by okena, not by a
//! model, to every part they affect. What happens next to a part is
//! `okena_automations::revisions::next`; this looks the ticket and its worker
//! up, carries the step out and keeps the state saved around it.
//!
//! Every send that cannot be repeated harmlessly (a message, a new ticket) is
//! saved as begun before it is made. A restart in between leaves it for the
//! person rather than sending twice. See
//! `docs/reference/automations.md#revisions`.

use okena_automations::AutomationsConfig;
use okena_automations::revisions::{self as decide, Answer, PartView, Step, Worker};
use okena_core::agent_activity::AgentActivity;
use okena_core::agent_loop::LoopPhase;
use okena_core::factory::{
    PartDelivery, PartEffect, Revision, RevisionPart, RevisionStatus, SpecDiffLine,
};
use okena_core::project_run::{ProjectRun, QaPhase, RunControl, RunTicket};
use okena_core::tasks::{TaskKind, TaskState};
use okena_knowledge::prompts::Vars;
use okena_state::{ProjectData, Toast};
use serde_json::{Value, json};

use super::project_run::{create_ticket, is_open};
use super::{Engine, loops, now_secs};

/// Seconds after an agreement in which its merges are held at once, rather
/// than by the loops' next minute.
const JUST_AGREED_SECS: i64 = 60;
/// How a part says that its merge is not held.
const CANNOT_HOLD: &str = "okena cannot hold its pull request";

/// A spec: its origin by Library key, and its change.
type Spec<'a> = (&'a str, &'a str);

fn spec_of(r: &Revision) -> Spec<'_> {
    (&r.root, &r.change)
}

/// A ticket and its agent, as they are now.
#[derive(Clone, Debug, Default)]
struct Seen {
    key: String,
    ticket: Option<RunTicket>,
    session: Option<String>,
    worker: Worker,
    merged: bool,
    pushed: bool,
}

impl Seen {
    fn view(&self) -> PartView<'_> {
        PartView {
            ticket: self.ticket.as_ref(),
            worker: self.worker,
            merged: self.merged,
            pushed: self.pushed,
        }
    }
}

fn view_of<'a>(seen: &'a [Seen], key: &str) -> PartView<'a> {
    seen.iter()
        .find(|s| s.key.eq_ignore_ascii_case(key))
        .map(Seen::view)
        .unwrap_or_default()
}

fn diff_lines(diff: &[SpecDiffLine]) -> String {
    diff.iter()
        .map(|l| format!("{} {}", if l.added { "+" } else { "-" }, l.text.trim()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What the partials about a revision are filled from.
fn revision_vars<'a>(r: &Revision) -> Vars<'a> {
    Vars::from([
        ("id", r.id.clone()),
        ("number", r.number.to_string()),
        ("change", r.change.clone()),
        ("summary", r.summary.clone()),
        ("diff", diff_lines(&r.diff)),
    ])
}

/// The same, about one part of it.
fn vars<'a>(r: &Revision, p: &RevisionPart) -> Vars<'a> {
    let mut vars = revision_vars(r);
    vars.insert("ticket", p.ticket.clone());
    vars.insert("instruction", p.instruction.clone());
    vars
}

/// The tickets `project` is the open session doing the work of, by key.
fn works_on(project: &ProjectData) -> impl Iterator<Item = &str> {
    project
        .linked_tasks()
        .filter(|t| project.is_work_on(&t.id.external_id))
        .map(|t| t.display_key.as_str())
}

/// Forget how far telling a part's worker got, to tell it from the start.
fn begin_again(p: &mut RevisionPart) {
    p.note.clear();
    p.nudges = 0;
    p.sent_at = None;
    p.told_head = None;
    p.acked_at = None;
}

fn through(p: &mut RevisionPart) {
    p.delivery = PartDelivery::Confirmed;
    p.note.clear();
    p.acked_at = None;
}

/// Not begun: taking it back costs nobody work.
fn not_started(t: &RunTicket) -> bool {
    !t.phase.is_working() && !t.phase.is_finished()
}

/// A follow-up's title. Never one that reads as a Verify ticket.
fn follow_up_title(r: &Revision, p: &RevisionPart) -> String {
    let line = p.instruction.lines().next().unwrap_or_default();
    let mut text: String = line.chars().take(80).collect();
    if text.len() < line.len() {
        text = format!("{}...", text.trim_end());
    }
    format!("Revision {}: {text}", r.number)
}

impl Engine {
    /// The spec's run: the active one, else the newest. One known to be of
    /// this origin comes before one that only has the change's name.
    pub(super) fn revision_run(&self, (root, change): Spec) -> Option<&ProjectRun> {
        self.state
            .runs
            .iter()
            .filter(|r| decide::builds(r, root, change))
            .max_by_key(|r| (r.spec_root.is_some(), r.status.is_active(), r.created_at))
    }

    fn revision(&self, id: &str) -> Result<&Revision, String> {
        self.state
            .factory
            .revisions
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| format!("no revision `{id}`"))
    }

    fn part(&self, id: &str, ticket: &str) -> Option<&RevisionPart> {
        self.revision(id)
            .ok()?
            .parts
            .iter()
            .find(|p| p.ticket.eq_ignore_ascii_case(ticket))
    }

    /// Change one part, what its run waits on with it, and save.
    fn edit_part(&mut self, id: &str, ticket: &str, edit: impl FnOnce(&mut RevisionPart)) {
        if let Some(p) = self
            .state
            .factory
            .revisions
            .iter_mut()
            .find(|r| r.id == id)
            .and_then(|r| {
                r.parts
                    .iter_mut()
                    .find(|p| p.ticket.eq_ignore_ascii_case(ticket))
            })
        {
            edit(p);
        }
        self.hold_runs();
        self.save();
    }

    /// Bring what every active run waits on in line with the revisions.
    fn hold_runs(&mut self) {
        for run in self.state.runs.iter_mut().filter(|r| r.status.is_active()) {
            decide::apply(run, &self.state.factory.revisions);
        }
    }

    fn log_run(&mut self, spec: Spec, text: String) {
        let Some(id) = self.revision_run(spec).map(|r| r.id.clone()) else {
            return;
        };
        if let Some(run) = self.state.runs.iter_mut().find(|r| r.id == id) {
            run.log(now_secs(), text);
        }
    }

    /// The ticket `key` of `spec` and the agent on it.
    fn see(&self, spec: Spec, key: &str) -> Seen {
        let ticket = self.revision_run(spec).and_then(|r| r.ticket(key));
        let ws = self.workspace.lock();
        let session = match ticket {
            Some(t) => t.session.clone(),
            // No run started it: the open session that does its work, not a
            // coordinator or a helper that is only linked to it.
            None => ws
                .projects()
                .iter()
                .find(|p| works_on(p).any(|k| k.eq_ignore_ascii_case(key)))
                .map(|p| p.id.clone()),
        };
        let project = session.as_deref().and_then(|s| ws.project(s));
        let merged = project
            .and_then(|p| p.agent.as_ref()?.looped.as_ref())
            .is_some_and(|l| matches!(l.phase, LoopPhase::Merged | LoopPhase::Done));
        let worker = match project.filter(|p| p.closed_at.is_none()) {
            None => Worker::Gone,
            Some(p) => match p.layout.as_ref().and_then(|l| l.agent_terminal_id()) {
                None => Worker::Stopped,
                Some(_) if self.is_asking(p) => Worker::Asking,
                Some(_) => match self.activity_of(p) {
                    Some(AgentActivity::Stopped) => Worker::Stopped,
                    Some(
                        AgentActivity::Waiting
                        | AgentActivity::ReadyForReview
                        | AgentActivity::Done,
                    ) => Worker::Idle,
                    _ => Worker::Busy,
                },
            },
        };
        Seen {
            key: key.to_string(),
            ticket: ticket.cloned(),
            session,
            worker,
            merged,
            pushed: false,
        }
    }

    fn see_all(&self, spec: Spec, keys: impl IntoIterator<Item = String>) -> Vec<Seen> {
        keys.into_iter().map(|k| self.see(spec, &k)).collect()
    }

    fn see_parts(&self, revision: &Revision) -> Vec<Seen> {
        self.see_all(
            spec_of(revision),
            revision.parts.iter().map(|p| p.ticket.clone()),
        )
    }

    /// The tickets `session` works on, by key.
    fn tickets_of(&self, session: &str) -> Vec<String> {
        let mut keys: Vec<String> = self
            .state
            .runs
            .iter()
            .flat_map(|r| &r.tickets)
            .filter(|t| t.session.as_deref() == Some(session))
            .map(|t| t.key.clone())
            .collect();
        if let Some(p) = self.workspace.lock().project(session) {
            keys.extend(works_on(p).map(str::to_string));
        }
        keys
    }

    /// Whether a revision `session` has not confirmed holds its pull request.
    pub(super) fn revision_holds_merge(&self, session: &str) -> bool {
        let outstanding: Vec<&Revision> = self
            .state
            .factory
            .revisions
            .iter()
            .filter(|r| r.outstanding())
            .collect();
        !outstanding.is_empty()
            && self
                .tickets_of(session)
                .iter()
                .any(|k| outstanding.iter().any(|r| r.holds_merge(k, true)))
    }

    /// What a worker about to start on `issue` is told of the revisions
    /// agreed since its ticket was written; empty when there are none.
    pub(super) fn revisions_note(&self, run: &ProjectRun, issue: &str) -> String {
        let Some(ticket) = run.ticket(issue) else {
            return String::new();
        };
        let list: Vec<String> = decide::for_ticket(&self.state.factory.revisions, run, &ticket.key)
            .map(|(r, p)| {
                format!(
                    "- Revision {} (`{}`): {} {}",
                    r.number, r.id, r.summary, p.instruction
                )
            })
            .collect();
        if list.is_empty() {
            return String::new();
        }
        let vars = Vars::from([("list", list.join("\n"))]);
        format!("\n\n{}", self.render_text("{>revision-brief}", &vars))
    }

    /// The QA agent closes the Verify ticket on a pass. When a revision made
    /// that pass void the ticket is opened again, or closing it would count
    /// as the next round's pass. `unread`: also when the run has not seen it
    /// closed.
    pub(super) async fn reopen_verify(&self, run: &mut ProjectRun, unread: bool) {
        if run.revision_hold.qa.is_none() || run.qa.phase != QaPhase::Waiting || run.qa.rounds == 0
        {
            return;
        }
        let provider = run.spec.provider.clone();
        let Some(verify) = run
            .verify()
            .filter(|v| unread || v.state == TaskState::Done)
        else {
            return;
        };
        let id = verify.issue_id.clone();
        match self
            .set_task_state(&provider, &id, TaskState::InProgress)
            .await
        {
            Ok(()) => {
                if let Some(v) = run.ticket_mut(&id) {
                    v.state = TaskState::InProgress;
                }
            }
            Err(e) => log::warn!("[automations] run {}: reopening its QA ticket: {e}", run.id),
        }
    }

    async fn set_task_state(
        &self,
        provider: &str,
        task: &str,
        state: TaskState,
    ) -> Result<(), String> {
        self.action(json!({
            "action": "task_set_state",
            "provider": provider,
            "task_external_id": task,
            "state": state,
        }))
        .await
        .map(|_| ())
    }

    /// The connection a spec's tickets are on, and `key`'s id there.
    async fn ticket_address(&self, spec: Spec<'_>, key: &str) -> (String, String) {
        if let Some(run) = self.revision_run(spec) {
            let id = run
                .ticket(key)
                .map_or_else(|| key.to_string(), |t| t.issue_id.clone());
            return (run.spec.provider.clone(), id);
        }
        let tickets = self.tickets();
        let provider = tokio::task::spawn_blocking(move || super::ticket_connection(&tickets))
            .await
            .unwrap_or_else(|_| "linear".into());
        (provider, key.to_string())
    }

    pub(super) async fn tell_session(&self, session: &str, text: String) -> Result<(), String> {
        self.action(json!({
            "action": "agent_send_instruction", "project_id": session, "text": text,
        }))
        .await
        .map(|_| ())
    }

    async fn tell_builder(&mut self, spec: Spec<'_>, text: String) {
        let lead = self
            .revision_run(spec)
            .filter(|r| r.lead_opened)
            .and_then(|r| r.lead.clone())
            .filter(|l| is_open(self, l));
        if let Some(lead) = lead
            && let Err(e) = self.say(&lead, text).await
        {
            log::info!("[automations] telling the lead of {}: {e}", spec.1);
        }
    }

    /// The change `session` proposes a revision of: the one it names now.
    fn owned_by(&self, session: &str) -> Option<&okena_core::factory::SpecOwner> {
        let named = self
            .workspace
            .lock()
            .project(session)
            .and_then(super::spec_owner::shapes);
        self.state
            .factory
            .owners
            .iter()
            .filter(|o| o.session == session)
            .find(|o| named.as_ref().is_none_or(|n| &o.change == n))
    }

    /// Whether the worker's pull request has a commit it had not when it was
    /// told. One that cannot be read now is looked at again next time.
    async fn pushed(&self, part: &RevisionPart, session: &str) -> bool {
        let Some(told) = &part.told_head else {
            return true;
        };
        match self.pr_now(session).await {
            Ok(pr) => pr.is_some_and(|pr| !pr.head_sha.is_empty() && &pr.head_sha != told),
            Err(e) => {
                log::warn!("[automations] {}: reading its PR: {e}", part.ticket);
                false
            }
        }
    }

    // ---- asked by agents ----

    pub(super) async fn revision_propose(
        &mut self,
        session: &str,
        args: Value,
    ) -> Result<Value, String> {
        // It may have renamed its change since the last minute.
        self.adopt_shaping_sessions().await;
        let owner = self
            .owned_by(session)
            .cloned()
            .ok_or("only the owner of a spec proposes a revision of it")?;
        let proposal: decide::Proposal =
            serde_json::from_value(args).map_err(|e| format!("bad revision: {e}"))?;
        let root = self.settle_origins(&owner.change, &owner.root).await;
        let spec = (root.as_str(), owner.change.as_str());
        let run = self.revision_run(spec).cloned();
        let keys: Vec<String> = match &run {
            Some(run) => run.tickets.iter().map(|t| t.key.clone()).collect(),
            None => proposal
                .parts
                .iter()
                .map(|p| p.ticket.trim().to_string())
                .collect(),
        };
        let seen = self.see_all(spec, keys);
        let (revision, corrected) = decide::propose(
            proposal,
            spec,
            decide::next_number(&self.state.factory.revisions, &owner.change),
            run.as_ref(),
            |key| view_of(&seen, key),
            now_secs(),
        )?;
        let mut reply = serde_json::to_value(&revision).map_err(|e| e.to_string())?;
        if !corrected.is_empty() {
            reply["corrected"] = corrected.into();
        }
        self.toast(
            Toast::info(format!(
                "Revision {} of {} waits for you",
                revision.number, revision.change
            ))
            .with_detail(revision.summary.clone()),
        );
        decide::add(&mut self.state.factory.revisions, revision);
        let kept = &self.state.factory.revisions;
        self.state
            .revisions_told
            .retain(|id| kept.iter().any(|r| &r.id == id));
        self.save();
        Ok(reply)
    }

    pub(super) async fn revision_ack(
        &mut self,
        _config: &AutomationsConfig,
        session: &str,
        args: Value,
    ) -> Result<Value, String> {
        let text = |key: &str| {
            args.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
        };
        let id = text("revision").ok_or("which revision? pass the id you were given")?;
        let objection = text("objection");
        let answer = match objection {
            Some(why) => Answer::Objects(why),
            None if args.get("no_change").and_then(Value::as_bool) == Some(true) => {
                Answer::NoChange
            }
            None => Answer::Follows,
        };
        let mut revision = self.revision(id)?.clone();
        // Only tickets it is on now: a worker replaced on one no longer
        // answers for it.
        let seen = self.see_parts(&revision);
        let mine: Vec<String> = seen
            .iter()
            .filter(|s| s.session.as_deref() == Some(session))
            .map(|s| s.key.clone())
            .collect();
        let answered = decide::ack(
            &mut revision,
            &mine,
            |k| view_of(&seen, k),
            answer,
            now_secs(),
        )?;
        let (root, change) = (revision.root.clone(), revision.change.clone());
        let number = revision.number;
        if let Some(slot) = self
            .state
            .factory
            .revisions
            .iter_mut()
            .find(|r| r.id == revision.id)
        {
            *slot = revision;
        }
        // Pushed before it answered, as it was asked to: let go at once.
        let mut unpushed = Vec::new();
        for ticket in &answered {
            let Some(part) = self.part(id, ticket).cloned() else {
                continue;
            };
            if part.acked_at.is_none() {
                continue;
            }
            if self.pushed(&part, session).await {
                self.edit_part(id, ticket, through);
            } else {
                unpushed.push(ticket.clone());
            }
        }
        self.hold_runs();
        let keys = answered.join(", ");
        self.log_run(
            (&root, &change),
            match objection {
                Some(why) => format!("{keys} objects to revision {number}: {why}"),
                None if !unpushed.is_empty() => {
                    format!("{keys} confirmed revision {number}, not pushed yet")
                }
                None => format!("{keys} confirmed revision {number}"),
            },
        );
        self.save();
        if let Some(why) = objection {
            self.toast(
                Toast::warning(format!("{keys} objects to revision {number} of {change}"))
                    .with_detail(why),
            );
            for ticket in &answered {
                self.tell_builder_stuck(id, ticket, &format!("its agent objects: {why}"))
                    .await;
            }
        }
        Ok(json!({
            "revision": id,
            "tickets": answered,
            "confirmed": objection.is_none() && unpushed.is_empty(),
            "note": if objection.is_some() {
                "Your pull request stays held. The person and the run's lead see why; wait for them."
            } else if unpushed.is_empty() {
                "Your pull request is no longer held for it."
            } else {
                "Your pull request has no new commit since you were told of the revision, so it \
                 stays held. Push your change and it is let go by itself; when no code change is \
                 needed, call this again with `no_change` true."
            },
        }))
    }

    async fn tell_builder_stuck(&mut self, id: &str, ticket: &str, why: &str) {
        let Ok(revision) = self.revision(id).cloned() else {
            return;
        };
        let vars = Vars::from([
            ("number", revision.number.to_string()),
            ("ticket", ticket.to_string()),
            ("why", why.trim_end_matches('.').to_string()),
        ]);
        let text = self.render_text("{>revision-builder-part}", &vars);
        self.tell_builder(spec_of(&revision), text).await;
    }

    // ---- asked by the person ----

    /// Agree or reject. Agreeing only records it: the supervisor delivers it
    /// right after the answer ([`Engine::revisions_tick`]).
    pub(super) async fn revision_decide(
        &mut self,
        _config: &AutomationsConfig,
        id: &str,
        agree: bool,
    ) -> Result<Value, String> {
        let mut revision = self.revision(id)?.clone();
        if revision.status != RevisionStatus::Proposed {
            return Err(format!("revision {id} was already decided"));
        }
        let now = now_secs();
        if agree {
            let seen = self.see_parts(&revision);
            decide::agree(&mut revision, |k| view_of(&seen, k), now);
        } else {
            revision.status = RevisionStatus::Rejected;
            revision.decided_at = Some(now);
        }
        if let Some(slot) = self.state.factory.revisions.iter_mut().find(|r| r.id == id) {
            *slot = revision.clone();
        }
        if agree {
            let run = self.revision_run(spec_of(&revision)).map(|r| r.id.clone());
            if let Some(run) = self
                .state
                .runs
                .iter_mut()
                .find(|r| Some(&r.id) == run.as_ref())
            {
                decide::reopen_qa(run, &revision, now);
                run.log(
                    now,
                    format!("Revision {} of the spec agreed", revision.number),
                );
            }
            self.hold_runs();
        }
        self.save();
        if !agree
            && let Some(owner) = self
                .state
                .factory
                .owner_in(&revision.root, &revision.change)
                .map(|o| o.session.clone())
                .filter(|s| is_open(self, s))
        {
            let vars = Vars::from([
                ("number", revision.number.to_string()),
                ("change", revision.change.clone()),
                ("summary", revision.summary.clone()),
            ]);
            let text = self.render_text("{>revision-rejected}", &vars);
            if let Err(e) = self.say(&owner, text).await {
                log::info!("[automations] revision {id}: telling its owner: {e}");
            }
        }
        serde_json::to_value(&revision).map_err(|e| e.to_string())
    }

    pub(super) async fn revision_part_answer(
        &mut self,
        config: &AutomationsConfig,
        id: &str,
        ticket: &str,
        yes: bool,
    ) -> Result<Value, String> {
        let revision = self.revision(id)?;
        if revision.status != RevisionStatus::Agreed {
            return Err(format!("revision {id} is not agreed"));
        }
        let (root, change) = (revision.root.clone(), revision.change.clone());
        let number = revision.number;
        let part = self
            .part(id, ticket)
            .cloned()
            .ok_or_else(|| format!("{ticket} is not part of revision {id}"))?;
        if !matches!(
            part.delivery,
            PartDelivery::NeedsYou | PartDelivery::Objected
        ) {
            return Err(format!("{} does not wait for you", part.ticket));
        }
        let ticket = part.ticket.clone();
        match (part.effect, yes) {
            (PartEffect::Drop, true) => {
                let spec = (root.as_str(), change.as_str());
                if let Err(e) = self.drop_ticket(config, spec, &ticket, number).await {
                    self.edit_part(id, &ticket, |p| p.note = e.clone());
                    return Err(e);
                }
                self.edit_part(id, &ticket, |p| {
                    p.delivery = PartDelivery::Confirmed;
                    p.note = "stopped and cancelled".into();
                });
            }
            (PartEffect::Drop, false) => self.edit_part(id, &ticket, |p| {
                p.delivery = PartDelivery::Confirmed;
                p.note = "kept".into();
            }),
            // Sent by the tick after this answer, by where the ticket is then.
            (_, true) => self.edit_part(id, &ticket, |p| {
                p.delivery = PartDelivery::Waiting;
                begin_again(p);
                p.resent_at = Some(now_secs());
            }),
            (_, false) => self.edit_part(id, &ticket, |p| {
                through(p);
                p.note = "taken as confirmed by you".into();
            }),
        }
        serde_json::to_value(self.revision(id)?).map_err(|e| e.to_string())
    }

    /// Stop the agent on a ticket the spec no longer needs, leave the ticket
    /// out of the run and cancel it. Each step can be done again, so a
    /// failure half way is answered yes once more.
    async fn drop_ticket(
        &mut self,
        config: &AutomationsConfig,
        spec: Spec<'_>,
        ticket: &str,
        number: u32,
    ) -> Result<(), String> {
        let seen = self.see(spec, ticket);
        if seen.view().place() == decide::Place::Finished {
            return Err(format!(
                "{ticket} is finished already: keep it, and have the owner propose a follow-up \
                 that takes it out"
            ));
        }
        if let Some(session) = seen
            .session
            .as_deref()
            .filter(|_| seen.worker != Worker::Gone)
        {
            // Its loop first, which disarms the auto-merge it armed.
            self.set_loop(config, session, None, None).await?;
            if seen.worker != Worker::Stopped {
                self.action(json!({ "action": "agent_stop", "project_id": session }))
                    .await
                    .map_err(|e| format!("could not stop its agent: {e}"))?;
            }
        }
        let (provider, issue) = self.ticket_address(spec, ticket).await;
        self.set_task_state(&provider, &issue, TaskState::Canceled)
            .await
            .map_err(|e| format!("could not cancel {ticket}: {e}"))?;
        self.skip(spec, ticket, format!("dropped by revision {number}"));
        Ok(())
    }

    /// Leave `ticket` out of the spec's run.
    fn skip(&mut self, spec: Spec, ticket: &str, reason: String) {
        let Some(id) = self.revision_run(spec).map(|r| r.id.clone()) else {
            return;
        };
        let Some(run) = self.state.runs.iter_mut().find(|r| r.id == id) else {
            return;
        };
        let skip = RunControl::Skip {
            ticket: ticket.to_string(),
        };
        match okena_automations::project_run::control(run, skip, now_secs()) {
            Ok(_) => {
                if let Some(t) = run.ticket_mut(ticket) {
                    t.reason = reason;
                }
            }
            Err(e) => log::info!("[automations] run {id}: leaving {ticket} out: {e}"),
        }
    }

    pub(super) async fn revision_withdraw(
        &mut self,
        _config: &AutomationsConfig,
        id: &str,
    ) -> Result<Value, String> {
        let revision = self.revision(id)?.clone();
        if revision.status != RevisionStatus::Agreed {
            return Err(format!("revision {id} is not agreed"));
        }
        let decided_at = revision.decided_at.unwrap_or(revision.proposed_at);
        let seen = self.see_parts(&revision);
        // Withdrawn before anyone is told, so no merge is held meanwhile.
        if let Some(r) = self.state.factory.revisions.iter_mut().find(|r| r.id == id) {
            r.status = RevisionStatus::Withdrawn;
        }
        self.hold_runs();
        self.log_run(
            spec_of(&revision),
            format!("Revision {} was withdrawn", revision.number),
        );
        self.save();

        let text = self.render_text("{>revision-withdrawn}", &revision_vars(&revision));
        let mut problems = Vec::new();
        let mut reached: Vec<String> = Vec::new();
        for (p, s) in revision.parts.iter().zip(&seen) {
            let session = if p.effect == PartEffect::FollowUp {
                let filed = self.see(spec_of(&revision), &p.note);
                filed
                    .session
                    .filter(|_| filed.ticket.is_some_and(|t| t.phase.is_working()))
            } else {
                s.session
                    .clone()
                    .filter(|_| decide::reached(p, s.view(), decided_at))
            };
            if let Some(session) = session.filter(|s| !reached.contains(s)) {
                reached.push(session);
            }
        }
        for session in reached {
            if let Err(e) = self.say(&session, text.clone()).await {
                problems.push(format!("a worker was not told: {e}"));
            }
        }
        for p in &revision.parts {
            // Rewritten though not through, or since told another way.
            let through = p.delivery == PartDelivery::Confirmed;
            if p.rewritten || (through && p.effect == PartEffect::Rebrief) {
                let heading = format!("{} withdrawn", decide::heading(&revision));
                if let Err(e) = self
                    .add_section(&revision, p, &heading, "{>revision-ticket-withdrawn}")
                    .await
                {
                    problems.push(format!("{} still asks for it: {e}", p.ticket));
                }
            }
            match p.effect {
                PartEffect::FollowUp if through => {
                    // It exists only for this revision.
                    let filed = self.see(spec_of(&revision), &p.note).ticket;
                    if filed.as_ref().is_some_and(not_started) {
                        self.skip(
                            spec_of(&revision),
                            &p.note,
                            format!("revision {} was withdrawn", revision.number),
                        );
                        self.save();
                        let (provider, issue) =
                            self.ticket_address(spec_of(&revision), &p.note).await;
                        if let Err(e) = self
                            .set_task_state(&provider, &issue, TaskState::Canceled)
                            .await
                        {
                            problems.push(format!("{} was not cancelled: {e}", p.note));
                        }
                    }
                }
                _ => {}
            }
        }
        if self.state.revisions_told.contains(&revision.id) {
            self.tell_builder(spec_of(&revision), text).await;
        }
        if !problems.is_empty() {
            self.toast(
                Toast::warning(format!(
                    "Revision {} of {} was withdrawn, but not everywhere",
                    revision.number, revision.change
                ))
                .with_detail(problems.join("\n")),
            );
        }
        serde_json::to_value(self.revision(id)?).map_err(|e| e.to_string())
    }

    // ---- delivery ----

    /// Take every agreed revision a step further: what is new is delivered,
    /// silent workers are reminded, and what is stuck goes to the person.
    /// Each minute, and right after a person's or a worker's answer.
    pub(super) async fn revisions_tick(&mut self, config: &AutomationsConfig) {
        self.deliver_held().await;
        let ids: Vec<String> = self
            .state
            .factory
            .revisions
            .iter()
            .filter(|r| r.status == RevisionStatus::Agreed)
            .filter(|r| r.outstanding() || !self.state.revisions_told.contains(&r.id))
            .map(|r| r.id.clone())
            .collect();
        for id in ids {
            self.revision_tick(config, &id).await;
        }
    }

    async fn revision_tick(&mut self, config: &AutomationsConfig, id: &str) {
        let Ok(revision) = self.revision(id).cloned() else {
            return;
        };
        // Every merge is held before the first word is sent: a message can
        // take a while, and a PR that merges meanwhile misses the revision.
        self.hold_merges(config, &revision).await;
        if revision
            .parts
            .iter()
            .any(|p| p.delivery == PartDelivery::Waiting)
            && let Some(mut run) = self.revision_run(spec_of(&revision)).cloned()
        {
            // Whatever the run last read of it: QA closes its ticket after
            // its verdict, and a run that ended then never saw it closed.
            self.reopen_verify(&mut run, true).await;
            if let Some(slot) = self.state.runs.iter_mut().find(|r| r.id == run.id) {
                *slot = run;
            }
        }
        for ticket in revision.parts.iter().map(|p| &p.ticket) {
            // A part may turn from one effect to another before it is
            // through; more turns than this would be a mistake here.
            for _ in 0..3 {
                if !self.part_step(id, ticket).await {
                    break;
                }
            }
        }
        self.tell_builder_once(id).await;
    }

    /// Keep the pull requests of a revision's parts from merging. A running
    /// loop does it each minute, and is only asked to do it at once when the
    /// part is new. Without one it is done here, each time.
    async fn hold_merges(&mut self, config: &AutomationsConfig, revision: &Revision) {
        let decided_at = revision.decided_at.unwrap_or(revision.proposed_at);
        let just_agreed = now_secs() - decided_at < JUST_AGREED_SECS;
        for (part, seen) in revision.parts.iter().zip(self.see_parts(revision)) {
            let Some(session) = seen
                .session
                .as_deref()
                .filter(|_| seen.view().place() == decide::Place::Working)
            else {
                continue;
            };
            if part.delivery == PartDelivery::Confirmed {
                continue;
            }
            let fresh = match part.delivery {
                PartDelivery::Waiting => part.note != decide::ASKING,
                _ => just_agreed && part.effect == PartEffect::Drop,
            };
            if self.is_looped(config, session) {
                if fresh {
                    loops::tick_one(self, config, session).await;
                }
                continue;
            }
            match self.hold_pr(session).await {
                Ok(()) => {}
                // Once a minute: only the first look says that it failed.
                Err(loops::NotHeld::Unread(e)) if !fresh => {
                    log::warn!("[automations] {}: reading its PR: {e}", part.ticket);
                }
                Err(loops::NotHeld::Unread(e) | loops::NotHeld::Armed(e)) => {
                    self.cannot_hold(&revision.id, &part.ticket, &e).await;
                }
            }
        }
        // The archive a close-out opened is of the spec as it was.
        let archive = self
            .revision_run(spec_of(revision))
            .filter(|r| just_agreed && r.close.before.is_some())
            .map(|r| r.repo_path.clone());
        if let Some(repo) = archive {
            let branch = format!("spec/{}-archive", revision.change);
            if let Err(e) = loops::disarm_branch(&repo, &branch).await {
                log::warn!("[automations] {}: holding its archive PR: {e}", revision.id);
                self.toast(
                    Toast::warning(format!(
                        "The archive pull request of {} may merge on the old spec",
                        revision.change
                    ))
                    .with_detail(e),
                );
            }
        }
    }

    /// Say that a part's pull request may merge without the revision. A part
    /// a person already had sent again goes out all the same: the worker
    /// would never hear of it otherwise.
    async fn cannot_hold(&mut self, id: &str, ticket: &str, error: &str) {
        let Some(part) = self.part(id, ticket).cloned() else {
            return;
        };
        let why = format!("{CANNOT_HOLD} ({error}): turn its auto-merge off yourself");
        match part.delivery {
            PartDelivery::Waiting if part.resent_at.is_some() => {
                log::warn!("[automations] revision {id}, {ticket}: {why}");
            }
            PartDelivery::Waiting | PartDelivery::Sent => self.needs_you(id, ticket, &why).await,
            PartDelivery::NeedsYou | PartDelivery::Objected if !part.note.contains(CANNOT_HOLD) => {
                self.edit_part(id, ticket, |p| {
                    p.note = format!("{}; {why}", p.note).trim_start_matches("; ").into();
                });
                self.toast(Toast::warning(format!("{ticket} may merge")).with_detail(why));
            }
            _ => {}
        }
    }

    /// One step of one part. Whether to look at it again now.
    async fn part_step(&mut self, id: &str, ticket: &str) -> bool {
        let Ok(revision) = self.revision(id).cloned() else {
            return false;
        };
        let Some(part) = self.part(id, ticket).cloned() else {
            return false;
        };
        let now = now_secs();
        let mut seen = self.see(spec_of(&revision), ticket);
        if part.acked_at.is_some()
            && let Some(session) = &seen.session
        {
            seen.pushed = self.pushed(&part, session).await;
        }
        let decided_at = revision.decided_at.unwrap_or(revision.proposed_at);
        match decide::next(&part, seen.view(), decided_at, now) {
            Step::Nothing => {}
            Step::Become(effect) => {
                self.edit_part(id, ticket, |p| {
                    p.effect = effect;
                    p.delivery = PartDelivery::Waiting;
                    begin_again(p);
                });
                return true;
            }
            Step::Wait(why) if part.note == why => {}
            Step::Wait(why) => self.edit_part(id, ticket, |p| p.note = why.into()),
            Step::Confirm(note) => self.edit_part(id, ticket, |p| {
                through(p);
                p.note = note.into();
            }),
            Step::NeedsYou(why) => self.needs_you(id, ticket, why).await,
            Step::Steer => {
                let Some(session) = seen.session else {
                    self.needs_you(id, ticket, "no agent is on it").await;
                    return false;
                };
                // What it has pushed until now is not the revision.
                let head = match self.pr_now(&session).await {
                    Ok(pr) => pr.filter(loops::is_open_pr).map(|pr| pr.head_sha),
                    Err(e) => {
                        log::warn!("[automations] {ticket}: reading its PR: {e}");
                        None
                    }
                };
                self.edit_part(id, ticket, |p| {
                    begin_again(p);
                    p.delivery = PartDelivery::Sending;
                    p.sent_at = Some(now);
                    p.told_head = head.filter(|h| !h.is_empty());
                });
                let text = self.render_text("{>revision-steer}", &vars(&revision, &part));
                match self.tell_session(&session, text).await {
                    Ok(()) => {
                        self.edit_part(id, ticket, |p| p.delivery = PartDelivery::Sent);
                        self.log_run(
                            spec_of(&revision),
                            format!("Told {ticket} of revision {}", revision.number),
                        );
                        self.save();
                    }
                    Err(e) => {
                        self.edit_part(id, ticket, |p| p.sent_at = None);
                        self.needs_you(id, ticket, &format!("could not tell its agent: {e}"))
                            .await;
                    }
                }
            }
            Step::Nudge => {
                let Some(session) = seen.session else {
                    return false;
                };
                // Counted before it is sent: a restart costs a reminder, not
                // the limit.
                self.edit_part(id, ticket, |p| {
                    p.nudges += 1;
                    p.sent_at = Some(now);
                });
                let template = if part.acked_at.is_some() {
                    "{>revision-nudge-push}"
                } else {
                    "{>revision-nudge}"
                };
                let text = self.render_text(template, &vars(&revision, &part));
                if let Err(e) = self.tell_session(&session, text).await {
                    log::info!("[automations] revision {id}: reminding {ticket}: {e}");
                }
            }
            Step::Rebrief => {
                let heading = decide::heading(&revision);
                let elsewhere = seen.view().place() == decide::Place::Elsewhere;
                match self
                    .add_section(&revision, &part, &heading, "{>revision-ticket}")
                    .await
                {
                    Ok(()) if elsewhere => {
                        self.edit_part(id, ticket, |p| p.rewritten = true);
                        let why = "its ticket is rewritten, but someone outside this run works \
                                   on it: tell them";
                        self.needs_you(id, ticket, why).await;
                    }
                    Ok(()) => {
                        self.edit_part(id, ticket, |p| {
                            p.delivery = PartDelivery::Confirmed;
                            p.note = "its ticket is rewritten".into();
                            p.rewritten = true;
                        });
                        self.log_run(
                            spec_of(&revision),
                            format!("Rewrote {ticket} for revision {}", revision.number),
                        );
                        self.save();
                    }
                    Err(e) => {
                        self.needs_you(id, ticket, &format!("could not rewrite its ticket: {e}"))
                            .await;
                    }
                }
            }
            Step::FollowUp => {
                self.edit_part(id, ticket, |p| {
                    p.delivery = PartDelivery::Sending;
                    p.sent_at = Some(now);
                });
                if let Err(e) = self.file_follow_up(&revision, &part, now).await {
                    self.edit_part(id, ticket, |p| p.sent_at = None);
                    self.needs_you(id, ticket, &format!("could not file a follow-up: {e}"))
                        .await;
                }
            }
        }
        false
    }

    /// File the new part a revision makes of finished work, and join it to
    /// the run, in one save with the part's end.
    async fn file_follow_up(
        &mut self,
        revision: &Revision,
        part: &RevisionPart,
        now: i64,
    ) -> Result<(), String> {
        let run = self
            .revision_run(spec_of(revision))
            .cloned()
            .ok_or("the spec has no run to file it in")?;
        let draft = okena_tasks::provider::TaskDraft {
            title: follow_up_title(revision, part),
            description: Some(
                self.render_text("{>revision-follow-up}", &vars(revision, part))
                    .trim()
                    .to_string(),
            ),
            kind: TaskKind::Task,
            // Under the ticket it changes, which also gives it its team.
            parent_external_id: run.ticket(&part.ticket).map(|t| t.issue_id.clone()),
            container_id: None,
            group_id: Some(run.spec.group_id.clone()),
        };
        let task = create_ticket(&run.spec.provider, draft).await?;
        let key = task.display_key.clone();
        if let Some(r) = self.state.runs.iter_mut().find(|r| r.id == run.id) {
            okena_automations::project_run::merge_tickets(r, &[task], &[], now);
            r.log(
                now,
                format!(
                    "Filed {key}: revision {} changes {}",
                    revision.number, part.ticket
                ),
            );
        }
        self.edit_part(&revision.id, &part.ticket, |p| {
            p.delivery = PartDelivery::Confirmed;
            p.note = key;
        });
        Ok(())
    }

    /// Add a section to a part's ticket, once.
    async fn add_section(
        &self,
        revision: &Revision,
        part: &RevisionPart,
        heading: &str,
        template: &str,
    ) -> Result<(), String> {
        let (provider, issue) = self.ticket_address(spec_of(revision), &part.ticket).await;
        let task = self
            .action(json!({
                "action": "task_get", "provider": provider, "task_external_id": issue,
            }))
            .await?
            .ok_or("the tracker did not return it")?;
        // Without this an answer that is not the task would read as an empty
        // ticket, and the rewrite would wipe it.
        if !task["display_key"].is_string() {
            return Err("the tracker did not return it".into());
        }
        let old = task["description"].as_str().unwrap_or_default();
        let body = self.render_text(template, &vars(revision, part));
        let Some(description) = decide::with_section(old, heading, &body) else {
            return Ok(());
        };
        self.action(json!({
            "action": "task_update",
            "provider": provider,
            "task_external_id": issue,
            "description": description,
        }))
        .await
        .map(|_| ())
    }

    /// Hand a part to the person, and say so to the builder when it is a
    /// worker's silence the builder can do something about.
    async fn needs_you(&mut self, id: &str, ticket: &str, why: &str) {
        let Ok(revision) = self.revision(id).cloned() else {
            return;
        };
        self.edit_part(id, ticket, |p| {
            p.delivery = PartDelivery::NeedsYou;
            p.note = why.to_string();
        });
        self.toast(
            Toast::warning(format!(
                "{ticket} needs you for revision {} of {}",
                revision.number, revision.change
            ))
            .with_detail(why),
        );
        if self
            .part(id, ticket)
            .is_some_and(|p| p.effect == PartEffect::Steer)
        {
            self.tell_builder_stuck(id, ticket, why).await;
        }
    }

    /// Tell the run's lead of an agreed revision, once, when it is open.
    async fn tell_builder_once(&mut self, id: &str) {
        if self.state.revisions_told.iter().any(|t| t == id) {
            return;
        }
        let Ok(revision) = self.revision(id).cloned() else {
            return;
        };
        let open = self
            .revision_run(spec_of(&revision))
            .filter(|r| r.lead_opened)
            .and_then(|r| r.lead.as_deref())
            .is_some_and(|l| is_open(self, l));
        if !open {
            return;
        }
        self.state.revisions_told.push(id.to_string());
        self.save();
        let parts: Vec<String> = revision
            .parts
            .iter()
            .map(|p| {
                let how = match p.effect {
                    PartEffect::Steer if p.delivery == PartDelivery::Waiting => p.note.clone(),
                    PartEffect::Steer if p.delivery == PartDelivery::Confirmed => {
                        match p.note.as_str() {
                            "" => "its agent confirmed it".to_string(),
                            note => note.to_string(),
                        }
                    }
                    PartEffect::Steer => "its agent was told".to_string(),
                    PartEffect::Rebrief => "its ticket is rewritten".to_string(),
                    PartEffect::FollowUp if p.delivery == PartDelivery::Confirmed => {
                        format!("finished, so {} was filed", p.note)
                    }
                    PartEffect::FollowUp => "finished, so a new ticket is filed".to_string(),
                    PartEffect::Drop => "to be dropped, if the person says so".to_string(),
                };
                let stuck = match p.delivery {
                    PartDelivery::NeedsYou if p.effect != PartEffect::Drop => {
                        format!(" (not yet: {})", p.note)
                    }
                    _ => String::new(),
                };
                format!("- {}: {how}{stuck}. {}", p.ticket, p.instruction)
            })
            .collect();
        let parts = if parts.is_empty() {
            "- Nothing: no ticket is affected.".to_string()
        } else {
            parts.join("\n")
        };
        let vars = Vars::from([
            ("number", revision.number.to_string()),
            ("summary", revision.summary.clone()),
            ("parts", parts),
        ]);
        let text = self.render_text("{>revision-builder}", &vars);
        self.tell_builder(spec_of(&revision), text).await;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::automations::loops::tests::{PR, github, open_pr};
    use crate::automations::orchestrator::tests::engine;
    use okena_automations::state::AutomationsState;
    use okena_core::api::{ActionRequest, CommandResult};
    use okena_core::factory::{FactoryCall, SpecOwner};
    use okena_core::project_run::{ProjectRunSpec, RunStatus, TicketPhase, TicketRole};
    use okena_core::tasks::{Task, TaskId};
    use okena_remote_server::bridge::{BridgeReceiver, RemoteCommand};
    use parking_lot::Mutex;
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::sync::Arc;

    thread_local! {
        /// Tickets filed while a test stands in for the tracker.
        static FILED: RefCell<Option<Vec<okena_tasks::provider::TaskDraft>>> =
            const { RefCell::new(None) };
    }

    /// The ticket a test's tracker answers a new draft with; `None` outside
    /// such a test.
    pub(in crate::automations) fn created(
        draft: &okena_tasks::provider::TaskDraft,
    ) -> Option<Task> {
        FILED.with_borrow_mut(|filed| {
            let filed = filed.as_mut()?;
            filed.push(draft.clone());
            let key = format!("NEW-{}", filed.len());
            Some(task(&key, draft.description.as_deref()))
        })
    }

    fn task(key: &str, description: Option<&str>) -> Task {
        Task {
            id: TaskId::new("linear", key.to_lowercase()),
            display_key: key.into(),
            title: format!("Title {key}"),
            description: description.map(str::to_string),
            state: TaskState::Todo,
            state_name: String::new(),
            url: String::new(),
            branch_name: String::new(),
            updated_at: String::new(),
            kind: Default::default(),
            parent_id: None,
            parent_key: None,
            labels: Vec::new(),
            groups: Vec::new(),
        }
    }

    type Sent = Arc<Mutex<Vec<ActionRequest>>>;

    /// A tracker and a command loop that say yes: a ticket reads as "Build
    /// it.", a start opens the session `started`. The state file as it was
    /// when a worker was first messaged is kept in the second value.
    fn answer(rx: BridgeReceiver, state: PathBuf) -> (Sent, Arc<Mutex<Option<String>>>) {
        let sent: Sent = Default::default();
        let mid_send: Arc<Mutex<Option<String>>> = Default::default();
        let (seen, saved) = (sent.clone(), mid_send.clone());
        tokio::spawn(async move {
            while let Ok(msg) = rx.recv().await {
                let mut out = None;
                if let RemoteCommand::Action(action) = msg.command {
                    match &action {
                        ActionRequest::TaskGet {
                            task_external_id, ..
                        } => {
                            let t = task(&task_external_id.to_uppercase(), Some("Build it."));
                            out = serde_json::to_value(t).ok();
                        }
                        ActionRequest::TaskStartWork { .. } => {
                            out = Some(json!({
                                "branch": "b", "agent_session": { "project_id": "started" },
                            }));
                        }
                        ActionRequest::AgentSendInstruction { project_id, .. }
                            if project_id == "worker" =>
                        {
                            let text = std::fs::read_to_string(&state).ok();
                            saved.lock().get_or_insert(text.unwrap_or_default());
                        }
                        _ => {}
                    }
                    seen.lock().push(action);
                }
                if let Some(reply) = msg.reply {
                    let _ = reply.send(CommandResult::Ok(out));
                }
            }
        });
        (sent, mid_send)
    }

    fn ticket(key: &str, phase: TicketPhase, session: Option<&str>) -> RunTicket {
        let mut t = RunTicket::new(key.to_lowercase(), key);
        t.phase = phase;
        t.session = session.map(str::to_string);
        t.started_at = session.map(|_| 1);
        t
    }

    struct World {
        engine: Engine,
        sent: Sent,
        mid_send: Arc<Mutex<Option<String>>>,
        config: AutomationsConfig,
        _dir: tempfile::TempDir,
    }

    /// The change `c`, owned by `repo`'s neighbour `owner`, with a run led by
    /// `orch`: W-1 built by `worker`, Q-1 queued behind nothing, D-1 merged,
    /// X-1 queued and in no revision, V-1 its QA.
    fn world() -> World {
        FILED.with_borrow_mut(|f| *f = Some(Vec::new()));
        let dir = tempfile::tempdir().unwrap();
        let (mut engine, rx) = engine();
        {
            let mut ws = engine.workspace.lock();
            let mut owner = ws.project("worker").unwrap().clone();
            owner.id = "owner".into();
            owner.name = "owner".into();
            if let Some(okena_state::LayoutNode::Terminal { terminal_id, .. }) = &mut owner.layout {
                *terminal_id = Some("t-owner".into());
            }
            ws.data.projects.push(owner);
        }
        let path = dir.path().join("state.json");
        engine.state_path = Some(path.clone());
        engine.state.factory.owners = vec![SpecOwner {
            root: "spec:store:plans".into(),
            change: "c".into(),
            session: "owner".into(),
        }];
        // A connection of no known kind: nothing here reaches a tracker.
        let mut spec = ProjectRunSpec::new("none", "p1");
        spec.change = Some("c".into());
        spec.agent_command = Some("claude".into());
        let mut run = ProjectRun::new("run", spec, 1);
        run.repo_id = "repo".into();
        run.repo_path = "/work/repo".into();
        run.lead = Some("orch".into());
        run.lead_opened = true;
        let mut verify = ticket("V-1", TicketPhase::Waiting, None);
        verify.role = TicketRole::Verify;
        run.tickets = vec![
            ticket("W-1", TicketPhase::Building, Some("worker")),
            ticket("Q-1", TicketPhase::Queued, None),
            ticket("D-1", TicketPhase::Done, None),
            ticket("X-1", TicketPhase::Queued, None),
            verify,
        ];
        engine.state.runs = vec![run];
        let (sent, mid_send) = answer(rx, path);
        World {
            engine,
            sent,
            mid_send,
            config: AutomationsConfig::default(),
            _dir: dir,
        }
    }

    impl World {
        async fn propose(&mut self, parts: Value) -> Value {
            self.engine
                .revision_propose(
                    "owner",
                    json!({
                        "summary": "Names, not ids.",
                        "diff": [{ "added": true, "text": "Shows the name" }],
                        "parts": parts,
                    }),
                )
                .await
                .unwrap()
        }

        /// Propose, agree and deliver.
        async fn agreed(&mut self, parts: Value) -> String {
            let id = self.propose(parts).await["id"]
                .as_str()
                .unwrap()
                .to_string();
            self.call(FactoryCall::RevisionDecide {
                id: id.clone(),
                agree: true,
            })
            .await
            .unwrap();
            id
        }

        /// A person's call and the delivery that follows it, as the
        /// supervisor loop does them.
        async fn call(&mut self, call: FactoryCall) -> Result<Value, String> {
            let out = self.engine.factory(&self.config, call).await;
            self.tick().await;
            out
        }

        async fn tick(&mut self) {
            let config = self.config.clone();
            self.engine.revisions_tick(&config).await;
        }

        async fn ack(&mut self, terminal: &str, args: Value) -> Result<Value, String> {
            let config = self.config.clone();
            self.engine
                .factory_tool(&config, terminal, "okena_ack_revision", args)
                .await
        }

        fn delivery(&self, id: &str, ticket: &str) -> PartDelivery {
            self.engine.part(id, ticket).unwrap().delivery
        }

        /// What `session` was sent.
        fn told(&self, session: &str) -> Vec<String> {
            self.sent
                .lock()
                .iter()
                .filter_map(|a| match a {
                    ActionRequest::AgentSendInstruction { project_id, text }
                        if project_id == session =>
                    {
                        Some(text.clone())
                    }
                    _ => None,
                })
                .collect()
        }

        /// The tickets whose text was rewritten, with their new text.
        fn rewritten(&self) -> Vec<(String, String)> {
            self.sent
                .lock()
                .iter()
                .filter_map(|a| match a {
                    ActionRequest::TaskUpdate {
                        task_external_id,
                        description,
                        ..
                    } => Some((task_external_id.clone(), description.clone()?)),
                    _ => None,
                })
                .collect()
        }

        fn asks(&self, terminal: &str, asks: bool) {
            let activity = if asks {
                AgentActivity::NeedsInput
            } else {
                AgentActivity::Waiting
            };
            self.engine.activity.publish(terminal, activity);
        }

        /// Give `worker` a loop that knows its pull request, stopped or not.
        fn looped(&mut self, phase: LoopPhase) {
            let mut l = okena_automations::loops::LoopState::new("worker", Default::default(), 1);
            l.phase = phase;
            l.pr = Some(okena_automations::loops::PrRef {
                repo_path: "/work/repo".into(),
                number: 7,
                url: PR.into(),
            });
            self.engine.state.loops = vec![l];
        }

        fn run(&mut self) -> &mut ProjectRun {
            &mut self.engine.state.runs[0]
        }

        /// Make the last send or reminder of `ticket` ten minutes old.
        fn ten_minutes_pass(&mut self, id: &str, ticket: &str) {
            self.engine.edit_part(id, ticket, |p| {
                p.sent_at = p.sent_at.map(|at| at - decide::ANSWER_SECS);
            });
        }
    }

    fn steer() -> Value {
        json!([{ "ticket": "W-1", "effect": "steer", "instruction": "Use the name." }])
    }

    #[tokio::test]
    async fn nothing_is_sent_before_the_person_agrees() {
        let mut w = world();
        let r = w
            .propose(json!([
                { "ticket": "W-1", "effect": "rebrief", "instruction": "Use the name." },
                { "ticket": "Q-1", "effect": "rebrief", "instruction": "Names." },
            ]))
            .await;
        assert_eq!(r["parts"][0]["effect"], "steer");
        assert!(r["corrected"][0].as_str().unwrap().contains("W-1"), "{r}");
        w.tick().await;
        assert!(w.sent.lock().is_empty());
        assert!(!w.engine.revision_holds_merge("worker"));

        // Rejected: only the owner hears of it.
        let id = r["id"].as_str().unwrap().to_string();
        w.call(FactoryCall::RevisionDecide { id, agree: false })
            .await
            .unwrap();
        assert_eq!(w.told("owner").len(), 1);
        assert_eq!(w.sent.lock().len(), 1);
    }

    #[tokio::test]
    async fn only_the_owner_proposes_and_only_a_reached_worker_answers() {
        let mut w = world();
        let e = w
            .engine
            .revision_propose("worker", json!({}))
            .await
            .unwrap_err();
        assert!(e.contains("owner"), "{e}");
        let id = w.agreed(steer()).await;
        let args = json!({ "revision": id });
        assert!(w.ack("t-orch", args.clone()).await.is_err());
        assert_eq!(w.delivery(&id, "W-1"), PartDelivery::Sent);
        w.ack("t-worker", args).await.unwrap();
        assert_eq!(w.delivery(&id, "W-1"), PartDelivery::Confirmed);
    }

    #[tokio::test]
    async fn a_merge_is_held_until_the_worker_confirms() {
        let mut w = world();
        let id = w.agreed(steer()).await;
        assert!(w.engine.revision_holds_merge("worker"));
        let told = w.told("worker");
        assert!(
            told[0].contains(&id) && told[0].contains("Use the name."),
            "{told:?}"
        );

        w.ack(
            "t-worker",
            json!({ "revision": id, "objection": "no name there" }),
        )
        .await
        .unwrap();
        assert!(
            w.engine.revision_holds_merge("worker"),
            "an objection holds it"
        );
        assert!(w.told("orch").last().unwrap().contains("no name there"));

        w.ack("t-worker", json!({ "revision": id })).await.unwrap();
        assert!(!w.engine.revision_holds_merge("worker"));
        assert!(w.run().revision_hold.is_empty());
    }

    #[tokio::test]
    async fn the_builder_is_told_once() {
        let mut w = world();
        w.agreed(steer()).await;
        w.tick().await;
        w.tick().await;
        assert_eq!(w.told("orch").len(), 1);
        assert_eq!(w.told("worker").len(), 1);
    }

    #[tokio::test]
    async fn a_queued_ticket_starts_with_the_revision_and_not_before_its_rewrite() {
        let mut w = world();
        w.run().spec.max_parallel = 12;
        for t in &mut w.run().tickets {
            t.start_now = ["Q-1", "X-1"].contains(&t.key.as_str());
        }
        let r = w
            .propose(json!([
                { "ticket": "Q-1", "effect": "rebrief", "instruction": "Show names." },
            ]))
            .await;
        let id = r["id"].as_str().unwrap().to_string();
        // Agreed, not delivered yet: the run may not start it.
        let config = w.config.clone();
        w.engine.revision_decide(&config, &id, true).await.unwrap();
        w.engine.project_run_tick(&config, "run").await;
        let starts = |w: &World| -> Vec<(String, String)> {
            w.sent
                .lock()
                .iter()
                .filter_map(|a| match a {
                    ActionRequest::TaskStartWork {
                        task_external_id,
                        note,
                        ..
                    } => Some((task_external_id.clone(), format!("{note:?}"))),
                    _ => None,
                })
                .collect()
        };
        let first = starts(&w);
        assert_eq!(first.len(), 1, "{first:?}");
        assert_eq!(first[0].0, "x-1");
        assert!(!first[0].1.contains("Revision 2"), "X-1 is not in it");

        w.tick().await;
        let rewritten = w.rewritten();
        assert_eq!(rewritten.len(), 1);
        assert_eq!(rewritten[0].0, "q-1");
        assert!(rewritten[0].1.starts_with("Build it.\n\n## Revision 2 (c)"));
        assert!(rewritten[0].1.contains("Show names."));
        w.engine.project_run_tick(&config, "run").await;
        let all = starts(&w);
        assert_eq!(all.len(), 2, "{all:?}");
        assert_eq!(all[1].0, "q-1");
        assert!(all[1].1.contains("Show names."), "{}", all[1].1);
        assert!(w.told("worker").is_empty(), "W-1 is not in it");
    }

    #[tokio::test]
    async fn a_restart_mid_delivery_neither_loses_nor_repeats() {
        let mut w = world();
        let id = w
            .agreed(json!([
                { "ticket": "W-1", "effect": "steer", "instruction": "Use the name." },
                { "ticket": "Q-1", "effect": "rebrief", "instruction": "Show names." },
            ]))
            .await;
        // The daemon as it would come back from the moment W-1 was messaged.
        let saved = w.mid_send.lock().clone().unwrap();
        let state: AutomationsState = serde_json::from_str(&saved).unwrap();
        let mut back = world();
        back.engine.state = state;
        assert_eq!(back.delivery(&id, "W-1"), PartDelivery::Sending);
        assert_eq!(back.delivery(&id, "Q-1"), PartDelivery::Waiting);
        back.tick().await;
        back.tick().await;
        assert!(back.told("worker").is_empty(), "never sent twice by itself");
        assert_eq!(back.delivery(&id, "W-1"), PartDelivery::NeedsYou);
        assert_eq!(back.rewritten().len(), 1, "the rest is delivered");
        assert_eq!(back.delivery(&id, "Q-1"), PartDelivery::Confirmed);
        assert!(back.engine.revision_holds_merge("worker"));

        // The person has it sent again.
        back.call(FactoryCall::RevisionPartAnswer {
            id: id.clone(),
            ticket: "W-1".into(),
            yes: true,
        })
        .await
        .unwrap();
        assert_eq!(back.told("worker").len(), 1);
        assert_eq!(back.delivery(&id, "W-1"), PartDelivery::Sent);
    }

    #[tokio::test]
    async fn a_silent_worker_is_reminded_twice_then_goes_to_the_person() {
        let mut w = world();
        w.engine
            .activity
            .publish("t-worker", AgentActivity::Waiting);
        let id = w.agreed(steer()).await;
        w.tick().await;
        assert_eq!(w.told("worker").len(), 1, "too early to remind");
        for reminders in 1..=2 {
            w.ten_minutes_pass(&id, "W-1");
            w.tick().await;
            w.tick().await;
            assert_eq!(w.told("worker").len(), 1 + reminders);
        }
        w.ten_minutes_pass(&id, "W-1");
        w.tick().await;
        assert_eq!(w.told("worker").len(), 3);
        assert_eq!(w.delivery(&id, "W-1"), PartDelivery::NeedsYou);
        // One from before the tool cannot answer: what to do then is said.
        let note = &w.engine.part(&id, "W-1").unwrap().note;
        assert!(note.contains("restart its agent"), "{note}");
        assert_eq!(w.told("orch").len(), 2, "agreed, then stuck");

        w.call(FactoryCall::RevisionPartAnswer {
            id: id.clone(),
            ticket: "W-1".into(),
            yes: false,
        })
        .await
        .unwrap();
        assert!(!w.engine.revision_holds_merge("worker"));
    }

    #[tokio::test]
    async fn finished_work_gets_a_follow_up_the_run_builds_before_qa() {
        let mut w = world();
        w.run().status = RunStatus::Done;
        w.run().qa.phase = QaPhase::Passed;
        w.run().qa.rounds = 1;
        for t in &mut w.run().tickets {
            t.phase = TicketPhase::Done;
        }
        let id = w
            .agreed(json!([
                { "ticket": "D-1", "effect": "follow_up", "instruction": "Verify names." },
            ]))
            .await;
        w.tick().await;
        let filed = FILED.with_borrow(|f| f.clone().unwrap());
        assert_eq!(filed.len(), 1);
        assert_eq!(filed[0].group_id.as_deref(), Some("p1"));
        assert_eq!(filed[0].parent_external_id.as_deref(), Some("d-1"));
        assert_eq!(w.engine.part(&id, "D-1").unwrap().note, "NEW-1");
        let run = w.run();
        assert_eq!(run.status, RunStatus::Running);
        assert_eq!(run.ticket("NEW-1").unwrap().role, TicketRole::Fix);
        assert_eq!(run.qa.phase, QaPhase::Waiting);
        assert!(run.revision_hold.qa.is_some());
    }

    #[tokio::test]
    async fn a_dropped_part_waits_for_the_persons_yes() {
        let mut w = world();
        let drop = json!([{ "ticket": "W-1", "effect": "drop", "instruction": "Not needed." }]);
        let id = w.agreed(drop.clone()).await;
        let stopped = |w: &World| {
            let sent = w.sent.lock();
            let stop = sent.iter().any(
                |a| matches!(a, ActionRequest::AgentStop { project_id } if project_id == "worker"),
            );
            let cancel = sent.iter().any(|a| {
                matches!(a, ActionRequest::TaskSetState { task_external_id, state, .. }
                    if task_external_id == "w-1" && *state == TaskState::Canceled)
            });
            (stop, cancel)
        };
        assert_eq!(w.delivery(&id, "W-1"), PartDelivery::NeedsYou);
        assert_eq!(stopped(&w), (false, false));
        let answer = |id: &str, yes| FactoryCall::RevisionPartAnswer {
            id: id.into(),
            ticket: "W-1".into(),
            yes,
        };
        w.call(answer(&id, false)).await.unwrap();
        assert_eq!(w.delivery(&id, "W-1"), PartDelivery::Confirmed);
        assert_eq!(stopped(&w), (false, false));

        let id = w.agreed(drop).await;
        w.call(answer(&id, true)).await.unwrap();
        assert_eq!(stopped(&w), (true, true));
        assert_eq!(w.delivery(&id, "W-1"), PartDelivery::Confirmed);
        assert_eq!(w.run().ticket("W-1").unwrap().phase, TicketPhase::Skipped);
    }

    #[tokio::test]
    async fn taking_a_revision_back_tells_who_it_reached_and_lets_the_merge_go() {
        let mut w = world();
        let id = w
            .agreed(json!([
                { "ticket": "W-1", "effect": "steer", "instruction": "Use the name." },
                { "ticket": "D-1", "effect": "follow_up", "instruction": "Names." },
            ]))
            .await;
        w.call(FactoryCall::RevisionWithdraw { id: id.clone() })
            .await
            .unwrap();
        assert!(!w.engine.revision_holds_merge("worker"));
        assert_eq!(w.told("worker").len(), 2);
        assert_eq!(w.told("orch").len(), 2);
        assert_eq!(w.run().ticket("NEW-1").unwrap().phase, TicketPhase::Skipped);
        assert!(w.run().revision_hold.is_empty());
        let e = w
            .ack("t-worker", json!({ "revision": id }))
            .await
            .unwrap_err();
        assert!(e.contains("withdrawn"), "{e}");
    }

    fn disarmed() -> bool {
        let ran = github(|g| std::mem::take(&mut g.ran)).unwrap();
        ran.contains(&format!("pr merge {PR} --disable-auto"))
    }

    #[tokio::test]
    async fn a_briefed_workers_objection_holds_and_is_not_wiped() {
        let mut w = world();
        let id = w
            .agreed(json!([
                { "ticket": "Q-1", "effect": "rebrief", "instruction": "Show names." },
            ]))
            .await;
        // Started with it in its brief.
        w.run().ticket_mut("W-1").unwrap().session = None;
        let later = now_secs() + 5;
        let t = w.run().ticket_mut("Q-1").unwrap();
        t.phase = TicketPhase::Building;
        t.session = Some("worker".into());
        t.started_at = Some(later);
        assert!(!w.engine.revision_holds_merge("worker"));
        let args = json!({ "revision": id, "objection": "there are no names" });
        w.ack("t-worker", args).await.unwrap();
        w.tick().await;
        assert_eq!(w.delivery(&id, "Q-1"), PartDelivery::Objected);
        assert!(w.engine.revision_holds_merge("worker"));

        // Sent again: it is really told, not taken as briefed.
        w.run().ticket_mut("Q-1").unwrap().started_at = Some(now_secs());
        w.engine.edit_part(&id, "Q-1", |p| p.sent_at = None);
        w.call(FactoryCall::RevisionPartAnswer {
            id: id.clone(),
            ticket: "Q-1".into(),
            yes: true,
        })
        .await
        .unwrap();
        assert_eq!(w.told("worker").len(), 1);
        assert_eq!(w.delivery(&id, "Q-1"), PartDelivery::Sent);
    }

    #[tokio::test]
    async fn a_confirmed_merge_stays_held_until_the_push() {
        let mut w = world();
        w.looped(LoopPhase::Cancelled);
        open_pr("before", false);
        let id = w.agreed(steer()).await;
        let args = json!({ "revision": id });
        let reply = w.ack("t-worker", args.clone()).await.unwrap();
        assert_eq!(reply["confirmed"], false);
        assert!(reply["note"].as_str().unwrap().contains("no_change"));
        w.tick().await;
        assert!(w.engine.revision_holds_merge("worker"), "nothing is pushed");
        w.asks("t-worker", false);
        w.engine.edit_part(&id, "W-1", |p| {
            p.sent_at = Some(0);
            p.acked_at = Some(0);
        });
        w.tick().await;
        assert!(w.told("worker")[1].contains("no new commit"));
        open_pr("after", false);
        w.tick().await;
        assert_eq!(w.delivery(&id, "W-1"), PartDelivery::Confirmed);
        assert!(!w.engine.revision_holds_merge("worker"));

        // Pushed before it answers, or nothing to push: let go at once.
        for no_change in [false, true] {
            open_pr("before", false);
            let id = w.agreed(steer()).await;
            if !no_change {
                open_pr("after", false);
            }
            let args = json!({ "revision": id, "no_change": no_change });
            assert_eq!(w.ack("t-worker", args).await.unwrap()["confirmed"], true);
            assert!(!w.engine.revision_holds_merge("worker"));
        }
    }

    #[tokio::test]
    async fn nothing_is_typed_at_an_agent_that_asks() {
        let mut w = world();
        w.asks("t-worker", true);
        let id = w.agreed(steer()).await;
        assert!(w.told("worker").is_empty());
        assert_eq!(w.delivery(&id, "W-1"), PartDelivery::Waiting);
        assert_eq!(w.engine.part(&id, "W-1").unwrap().note, decide::ASKING);
        assert!(w.engine.revision_holds_merge("worker"));
        w.asks("t-worker", false);
        w.tick().await;
        assert_eq!(w.told("worker").len(), 1);
        assert_eq!(w.delivery(&id, "W-1"), PartDelivery::Sent);

        // Taken back while it asks: told later, also after a restart.
        w.asks("t-worker", true);
        w.call(FactoryCall::RevisionWithdraw { id }).await.unwrap();
        assert_eq!(w.told("worker").len(), 1);
        let saved = serde_json::to_string(&w.engine.state).unwrap();
        w.engine.state = serde_json::from_str(&saved).unwrap();
        w.asks("t-worker", false);
        w.tick().await;
        w.tick().await;
        let told = w.told("worker");
        assert_eq!(told.len(), 2);
        assert!(told[1].contains("taken back"), "{told:?}");
    }

    #[tokio::test]
    async fn a_rejection_waits_for_an_owner_that_asks() {
        let mut w = world();
        w.asks("t-owner", true);
        let id = w.propose(steer()).await["id"].as_str().unwrap().to_string();
        w.call(FactoryCall::RevisionDecide { id, agree: false })
            .await
            .unwrap();
        assert!(w.told("owner").is_empty());
        w.asks("t-owner", false);
        w.tick().await;
        assert!(w.told("owner")[0].contains("rejected"));
        // One for a session that was closed is dropped.
        w.engine.keep_message("gone", "x".into(), None);
        w.tick().await;
        assert!(w.engine.state.held_messages.is_empty());
    }

    #[tokio::test]
    async fn a_ticket_skipped_under_way_files_nothing() {
        let mut w = world();
        let id = w.agreed(steer()).await;
        w.run().ticket_mut("W-1").unwrap().phase = TicketPhase::Skipped;
        w.tick().await;
        assert_eq!(w.delivery(&id, "W-1"), PartDelivery::Confirmed);
        assert!(FILED.with_borrow(|f| f.as_ref().unwrap().is_empty()));
    }

    #[tokio::test]
    async fn a_merge_is_held_without_a_running_loop_and_while_a_drop_waits() {
        let drop = json!([{ "ticket": "W-1", "effect": "drop", "instruction": "Not needed." }]);
        for parts in [steer(), drop] {
            let mut w = world();
            w.looped(LoopPhase::Cancelled);
            open_pr("head", true);
            w.agreed(parts).await;
            assert!(w.engine.revision_holds_merge("worker"));
            assert!(disarmed());
        }
        // Loops turned off: the one that is there does nothing.
        let mut w = world();
        w.looped(LoopPhase::PrOpen);
        w.config.loops.enabled = false;
        open_pr("head", true);
        w.agreed(steer()).await;
        assert!(disarmed());
        // A running loop does it itself.
        let mut w = world();
        w.looped(LoopPhase::PrOpen);
        open_pr("head", true);
        w.agreed(steer()).await;
        assert!(disarmed());
    }

    #[tokio::test]
    async fn a_merge_that_cannot_be_held_is_the_persons() {
        let mut w = world();
        w.looped(LoopPhase::Cancelled);
        open_pr("head", true);
        github(|g| g.gh = Err("no permission".into()));
        let id = w.agreed(steer()).await;
        assert_eq!(w.delivery(&id, "W-1"), PartDelivery::NeedsYou);
        let note = w.engine.part(&id, "W-1").unwrap().note.clone();
        assert!(
            note.contains(CANNOT_HOLD) && note.contains("no permission"),
            "{note}"
        );
        assert!(w.told("worker").is_empty());
        // Sent again all the same: the worker hears of it.
        w.call(FactoryCall::RevisionPartAnswer {
            id: id.clone(),
            ticket: "W-1".into(),
            yes: true,
        })
        .await
        .unwrap();
        assert_eq!(w.told("worker").len(), 1);
    }

    #[tokio::test]
    async fn a_session_only_linked_to_a_ticket_is_not_its_worker() {
        let mut w = world();
        w.engine.state.runs.clear();
        {
            let mut ws = w.engine.workspace.lock();
            for p in &mut ws.data.projects {
                if p.id != "orch" && p.id != "worker" {
                    continue;
                }
                p.custom_session = None;
                p.task_ref = serde_json::from_value(json!({
                    "id": { "provider": "linear", "external_id": "w-1" },
                    "display_key": "W-1", "title": "t", "url": "",
                }))
                .unwrap();
                // A coordinator over picked tasks.
                if p.id == "orch" {
                    p.repo_ids = vec!["repo".into()];
                }
            }
        }
        let id = w.agreed(steer()).await;
        assert_eq!((w.told("orch").len(), w.told("worker").len()), (0, 1));
        assert!(!w.engine.revision_holds_merge("orch"));
        assert!(w.engine.revision_holds_merge("worker"));
        assert!(w.ack("t-orch", json!({ "revision": id })).await.is_err());
    }

    #[tokio::test]
    async fn a_revision_leaves_the_run_of_another_origin_alone() {
        let mut w = world();
        let root = "spec:store:plans";
        let mut theirs = w.run().clone();
        w.run().spec_root = Some(root.into());
        theirs.id = "theirs".into();
        theirs.created_at = 99;
        theirs.spec_root = Some("spec:path:/other".into());
        w.engine.state.runs.push(theirs);
        let id = w
            .agreed(json!([
                { "ticket": "D-1", "effect": "follow_up", "instruction": "Names." },
            ]))
            .await;
        assert_eq!(w.delivery(&id, "D-1"), PartDelivery::Confirmed);
        assert!(w.engine.state.runs[0].ticket("NEW-1").is_some());
        assert!(w.engine.state.runs[1].ticket("NEW-1").is_none());
        assert!(w.engine.state.runs[1].revision_hold.is_empty());

        // And the rejection goes to this origin's owner.
        let mut other = w.engine.state.factory.owners[0].clone();
        other.root = "spec:path:/other".into();
        other.session = "orch".into();
        w.engine.state.factory.owners.insert(0, other);
        let id = w.propose(steer()).await["id"].as_str().unwrap().to_string();
        let before = w.told("orch").len();
        w.call(FactoryCall::RevisionDecide { id, agree: false })
            .await
            .unwrap();
        assert_eq!((w.told("owner").len(), w.told("orch").len()), (1, before));
    }

    #[tokio::test]
    async fn an_accepted_archive_is_held_when_a_revision_reopens_the_run() {
        let mut w = world();
        w.run().status = RunStatus::Done;
        w.run().qa.phase = QaPhase::Passed;
        w.run().qa.rounds = 1;
        w.run().close.session = Some("owner".into());
        open_pr("head", true);
        w.agreed(json!([
            { "ticket": "D-1", "effect": "follow_up", "instruction": "Names." },
        ]))
        .await;
        assert!(disarmed());
        assert_eq!(w.run().close.before.as_deref(), Some("owner"));
    }

    #[tokio::test]
    async fn a_ticket_rewritten_but_not_through_is_told_of_the_withdrawal() {
        let mut w = world();
        w.run().ticket_mut("X-1").unwrap().phase = TicketPhase::External;
        let id = w
            .agreed(json!([
                { "ticket": "X-1", "effect": "rebrief", "instruction": "Names." },
            ]))
            .await;
        assert_eq!(w.delivery(&id, "X-1"), PartDelivery::NeedsYou);
        w.call(FactoryCall::RevisionWithdraw { id }).await.unwrap();
        let rewritten = w.rewritten();
        assert_eq!(rewritten.len(), 2);
        assert!(rewritten[1].1.contains("withdrawn"), "{}", rewritten[1].1);
    }
}
