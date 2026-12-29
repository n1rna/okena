//! The loop supervisor's I/O: each minute, every running loop's PR is read
//! (one `gh api graphql` call), its agent looked at, and what
//! `okena_automations::loops::decide` returns is carried out: a nudge typed
//! into the agent, auto-merge armed or disarmed, a reviewer asked or
//! reminded, a person told.
//!
//! The PR is read here rather than taken from the git poller, which asks
//! GitHub only for projects a client shows: a devbox nobody watches would
//! never see its loops move. What the session's card shows of the loop is
//! mirrored onto `AgentSessionState::looped`.

use std::path::Path;

use okena_automations::AutomationsConfig;
use okena_automations::loops::{
    self, AgentFacts, BranchRef, LoopAction, LoopState, NudgeKind, Observed, PrFacts, PrRef,
};
use okena_automations::review_request::{self, ReviewFacts};
use okena_core::agent_activity::AgentActivity;
use okena_core::agent_loop::{LoopGoal, LoopPhase};
use okena_core::api::PrState;
use okena_core::harness::{AgentAssetKind, AgentState};
use okena_knowledge::prompts::{Flow, Vars};
use okena_state::Toast;

use super::{Engine, now_secs};
use crate::gh;

/// Lines of a failing run's log given to the agent.
const LOG_LINES: usize = 60;

/// Run every looped session once.
pub async fn tick(engine: &mut Engine, config: &AutomationsConfig) {
    if !config.loops.enabled {
        return;
    }
    let sessions: Vec<String> = engine
        .state
        .loops
        .iter()
        .filter(|l| !l.phase.is_finished())
        .map(|l| l.session.clone())
        .collect();
    for session in sessions {
        tick_one(engine, config, &session).await;
    }
    settle_ended(engine).await;
    loops::prune(&mut engine.state.loops);
}

/// Minutes between looks at an ended loop whose question is still open.
const ENDED_EVERY_MINUTES: i64 = 5;

/// Take the question off ended loops whose PR has since been settled: merged,
/// closed or reopened by hand, or its session closed.
async fn settle_ended(engine: &mut Engine) {
    if now_secs() / 60 % ENDED_EVERY_MINUTES != 0 {
        return;
    }
    let open: Vec<(String, Option<PrRef>)> = engine
        .state
        .loops
        .iter()
        .filter(|l| l.phase.is_finished() && l.question.is_some())
        .map(|l| (l.session.clone(), l.pr.clone()))
        .collect();
    for (session, pr) in open {
        let gone = agent_facts(engine, &session).gone;
        let state = match pr {
            Some(pr) if !gone => match read_pr(&pr).await {
                Ok(facts) => facts.map(|f| f.state),
                // Unreachable: look again later.
                Err(_) => continue,
            },
            // It gave up before there was a PR: only its session says more.
            None if !gone => continue,
            _ => None,
        };
        with_ended(engine, &session, |l| loops::settle_ended(l, gone, state));
    }
}

/// Change `session`'s ended loop with a question, and show it.
fn with_ended(engine: &mut Engine, session: &str, change: impl FnOnce(&mut LoopState)) {
    let config = engine.config();
    let Some(l) = engine
        .state
        .loops
        .iter_mut()
        .rfind(|l| l.session == session && l.phase.is_finished() && l.question.is_some())
    else {
        return;
    };
    change(l);
    let summary = l.summary(&config.loops);
    engine.set_session_loop(session, Some(summary));
    engine.save();
}

/// One loop: read, decide, act, mirror.
pub(super) async fn tick_one(engine: &mut Engine, config: &AutomationsConfig, session: &str) {
    let Some(mut state) = take_running(engine, session) else {
        return;
    };
    let agent = agent_facts(engine, session);

    if state.pr.is_none() && !agent.gone {
        state.pr = find_pr(engine, &state).await;
    }
    let pr = match (&state.pr, agent.gone) {
        (Some(pr), false) => match read_pr(pr).await {
            Ok(Some(facts)) => Some(facts),
            // Deleted, or no longer visible: look for one again next time.
            Ok(None) => {
                state.pr = None;
                None
            }
            Err(e) => {
                // A flaky read is not "no PR": wait for the next minute.
                log::warn!("[automations] loop {session}: reading {}: {e}", pr.url);
                put_back(engine, state);
                return;
            }
        },
        _ => None,
    };
    if let (Some(facts), Some(pr)) = (&pr, &mut state.pr) {
        pr.url.clone_from(&facts.url);
    }

    let observed = Observed {
        now: now_secs(),
        agent,
        pr,
        held: engine.revision_holds_merge(session),
    };
    let mut rotation = engine.state.reviewer_rotation;
    let actions = loops::decide(&mut state, &config.loops, &observed, &mut rotation);
    engine.state.reviewer_rotation = rotation;
    perform(engine, config, &mut state, actions, observed.pr.as_ref()).await;
    put_back(engine, state);
}

/// Remove `session`'s running loop from the state, to work on it.
fn take_running(engine: &mut Engine, session: &str) -> Option<LoopState> {
    let at = engine
        .state
        .loops
        .iter()
        .position(|l| l.session == session && !l.phase.is_finished())?;
    Some(engine.state.loops.remove(at))
}

/// Store `state` and show it on its session.
fn put_back(engine: &mut Engine, state: LoopState) {
    let summary = state.summary(&engine.config().loops);
    engine.set_session_loop(&state.session, Some(summary));
    engine.state.loops.push(state);
    engine.save();
}

fn agent_facts(engine: &Engine, session: &str) -> AgentFacts {
    let activities = engine.activity.activities();
    let ws = engine.workspace.lock();
    let Some(p) = ws.project(session).filter(|p| p.closed_at.is_none()) else {
        return AgentFacts {
            gone: true,
            ..AgentFacts::default()
        };
    };
    let idle = p
        .layout
        .as_ref()
        .and_then(|l| l.agent_terminal_id())
        .and_then(|t| activities.get(&t).copied())
        .is_some_and(|a| {
            matches!(
                a,
                AgentActivity::Waiting | AgentActivity::ReadyForReview | AgentActivity::Done
            )
        });
    let claimed_done = p.agent.as_ref().and_then(|a| {
        matches!(a.state, Some(AgentState::Done | AgentState::ReadyForReview))
            .then(|| a.reported_at.unwrap_or(0))
    });
    let asking = p
        .agent
        .as_ref()
        .is_some_and(|a| a.state == Some(AgentState::NeedsInput));
    AgentFacts {
        gone: false,
        idle,
        claimed_done,
        asking,
    }
}

/// Where the session's PR might be: a PR it registered or tracks, else the
/// branches it works on.
fn pr_candidates(engine: &Engine, state: &LoopState) -> (Vec<PrRef>, Vec<BranchRef>) {
    let ws = engine.workspace.lock();
    let mut prs = Vec::new();
    let mut branches: Vec<BranchRef> = state.hint.iter().cloned().collect();
    let Some(session) = ws.project(&state.session) else {
        return (prs, branches);
    };
    if let Some(agent) = &session.agent {
        for t in agent.tracked_prs.iter().filter(|t| !t.is_finished()) {
            prs.push(PrRef {
                repo_path: t.repo_path.clone(),
                number: t.number,
                url: t.url.clone(),
            });
        }
        for a in &agent.assets {
            if a.kind == AgentAssetKind::PullRequest
                && let Some(url) = &a.url
                && let Some((_, _, number)) = loops::parse_pr_url(url)
            {
                prs.push(PrRef {
                    repo_path: session.path.clone(),
                    number,
                    url: url.clone(),
                });
            }
        }
        for b in &agent.pushed_branches {
            branches.push(BranchRef {
                repo_path: b.repo_path.clone(),
                branch: b.branch.clone(),
            });
        }
    }
    // Worktrees started for the tasks the session works on.
    for p in ws.projects() {
        let Some(info) = &p.worktree_info else {
            continue;
        };
        let linked = p.id == session.id
            || p.linked_tasks()
                .any(|t| session.works_on(&t.id.external_id));
        if linked && !info.branch_name.is_empty() {
            let repo_path = ws
                .project(&info.parent_project_id)
                .map(|parent| parent.path.clone())
                .unwrap_or_else(|| p.path.clone());
            branches.push(BranchRef {
                repo_path,
                branch: info.branch_name.clone(),
            });
        }
    }
    // The session's own checkout, whatever branch it is on.
    branches.push(BranchRef {
        repo_path: session.path.clone(),
        branch: String::new(),
    });
    branches.dedup();
    (prs, branches)
}

/// The session's PR: the first open one among the candidates, else the
/// first merged.
async fn find_pr(engine: &Engine, state: &LoopState) -> Option<PrRef> {
    let (prs, branches) = pr_candidates(engine, state);
    if let Some(pr) = prs.into_iter().next() {
        return Some(pr);
    }
    tokio::task::spawn_blocking(move || {
        let mut merged = None;
        for b in branches {
            let repo = Path::new(&b.repo_path);
            let branch = if b.branch.is_empty() {
                match okena_git::repository::checked_out_branch(repo) {
                    Some(branch) => branch,
                    None => continue,
                }
            } else {
                b.branch.clone()
            };
            // The default branch is everyone's base, never this work's head.
            if okena_git::repository::get_default_branch(repo).as_deref() == Some(branch.as_str()) {
                continue;
            }
            match gh::pr_for_branch(repo, &branch) {
                Ok(Some((state, url))) => {
                    let Some((_, _, number)) = loops::parse_pr_url(&url) else {
                        continue;
                    };
                    let pr = PrRef {
                        repo_path: b.repo_path.clone(),
                        number,
                        url,
                    };
                    match state.as_str() {
                        "OPEN" => return Some(pr),
                        "MERGED" if merged.is_none() => merged = Some(pr),
                        _ => {}
                    }
                }
                Ok(None) => {}
                Err(e) => log::debug!("[automations] loop: PR of {branch}: {e}"),
            }
        }
        merged
    })
    .await
    .ok()
    .flatten()
}

/// Everything the tick needs of a PR, in one request.
async fn read_pr(pr: &PrRef) -> Result<Option<PrFacts>, String> {
    #[cfg(test)]
    if let Some(answer) = tests::github(|g| g.pr.clone()) {
        return answer;
    }
    let (owner, name, number) =
        loops::parse_pr_url(&pr.url).ok_or_else(|| format!("not a PR link: {}", pr.url))?;
    tokio::task::spawn_blocking(move || {
        let query = format!("query={}", loops::PR_FACTS_QUERY);
        let owner = format!("owner={owner}");
        let name = format!("name={name}");
        let number = format!("number={number}");
        let out = gh::run(
            &[
                "api", "graphql", "-f", &query, "-f", &owner, "-f", &name, "-F", &number,
            ],
            None,
        )?;
        let answer: serde_json::Value =
            serde_json::from_str(&out).map_err(|e| format!("could not read gh's answer: {e}"))?;
        Ok(loops::parse_pr_facts(&answer))
    })
    .await
    .map_err(|e| format!("the read panicked: {e}"))?
}

pub(super) fn is_open_pr(pr: &PrFacts) -> bool {
    matches!(pr.state, PrState::Open | PrState::Draft)
}

/// The picker's read of a PR ([`review_request::REVIEW_QUERY`]).
async fn read_review_facts(url: &str) -> Result<Option<ReviewFacts>, String> {
    let (owner, name, number) =
        loops::parse_pr_url(url).ok_or_else(|| format!("not a PR link: {url}"))?;
    tokio::task::spawn_blocking(move || {
        let query = format!("query={}", review_request::REVIEW_QUERY);
        let owner = format!("owner={owner}");
        let name = format!("name={name}");
        let number = format!("number={number}");
        let out = gh::run(
            &[
                "api", "graphql", "-f", &query, "-f", &owner, "-f", &name, "-F", &number,
            ],
            None,
        )?;
        let answer: serde_json::Value =
            serde_json::from_str(&out).map_err(|e| format!("could not read gh's answer: {e}"))?;
        Ok(review_request::parse_review_facts(&answer))
    })
    .await
    .map_err(|e| format!("the read panicked: {e}"))?
}

/// Carry out what the decision said.
async fn perform(
    engine: &mut Engine,
    config: &AutomationsConfig,
    state: &mut LoopState,
    actions: Vec<LoopAction>,
    facts: Option<&PrFacts>,
) {
    let url = state.pr.as_ref().map(|p| p.url.clone()).unwrap_or_default();
    let label = facts
        .map(|f| format!("PR #{}", f.number))
        .unwrap_or_else(|| "its PR".into());
    for action in actions {
        match action {
            LoopAction::Nudge {
                kind,
                mut vars,
                runs,
            } => {
                if matches!(kind, NudgeKind::CiFailed | NudgeKind::Queue) {
                    vars.insert("log", log_tail(&url, &runs).await);
                }
                let text = engine.render_flow(flow(kind), &vars);
                let sent = engine
                    .action(serde_json::json!({
                        "action": "agent_send_instruction",
                        "project_id": state.session,
                        "text": text,
                    }))
                    .await;
                match sent {
                    Ok(_) => log::info!(
                        "[automations] loop {}: nudged ({}), {}/{}",
                        state.session,
                        loops::kind_label(kind),
                        state.nudges,
                        config.loops.max_nudges
                    ),
                    Err(e) => log::warn!("[automations] loop {}: nudge: {e}", state.session),
                }
            }
            LoopAction::ArmAutoMerge => {
                let method = config.loops.merge.method.flag();
                match run_gh(&["pr", "merge", &url, "--auto", method]).await {
                    Ok(_) => state.detail = format!("auto-merge armed ({})", &method[2..]),
                    Err(e) => {
                        // Not allowed on this repo, or not yet mergeable:
                        // the PR still merges by hand once reviewed.
                        log::warn!(
                            "[automations] loop {}: arming auto-merge: {e}",
                            state.session
                        );
                        for action in loops::arming_failed(state, &e, now_secs()) {
                            if let LoopAction::Escalate(text) = action {
                                engine.toast(Toast::warning(text));
                            }
                        }
                    }
                }
            }
            LoopAction::DisarmAutoMerge => {
                if let Err(e) = run_gh(&["pr", "merge", &url, "--disable-auto"]).await {
                    log::warn!(
                        "[automations] loop {}: disarming auto-merge: {e}",
                        state.session
                    );
                }
            }
            LoopAction::RequestReviewer(login) => {
                match run_gh(&["pr", "edit", &url, "--add-reviewer", &login]).await {
                    Ok(_) => state.detail = format!("review requested from @{login}"),
                    Err(e) => {
                        log::warn!("[automations] loop {}: asking @{login}: {e}", state.session);
                        state.detail = format!("could not ask @{login} to review: {e}");
                    }
                }
            }
            LoopAction::RemindReviewer(login) => {
                let vars = Vars::from([
                    ("reviewer", login.clone()),
                    ("pr", label.clone()),
                    ("url", url.clone()),
                ]);
                let body = engine.render_text("{>loop-remind-reviewer}", &vars);
                match run_gh(&["pr", "comment", &url, "--body", &body]).await {
                    Ok(_) => state.detail = format!("reminded @{login}"),
                    Err(e) => log::warn!("[automations] loop {}: reminding: {e}", state.session),
                }
            }
            LoopAction::Escalate(text) => {
                log::info!("[automations] loop {}: {text}", state.session);
                engine.toast(Toast::warning(text.clone()));
            }
            LoopAction::Finished(phase) => {
                log::info!(
                    "[automations] loop {} ended {}: {}",
                    state.session,
                    phase.label(),
                    state.detail
                );
                match phase {
                    LoopPhase::Done => engine.toast(Toast::success(format!(
                        "{label} is reviewed: approved, green, no open threads"
                    ))),
                    LoopPhase::Merged => engine.toast(Toast::success(format!("{label} merged"))),
                    _ => {}
                }
            }
        }
    }
}

fn flow(kind: NudgeKind) -> Flow {
    match kind {
        NudgeKind::CiFailed => Flow::LoopCiFailed,
        NudgeKind::Review => Flow::LoopReview,
        NudgeKind::Conflict => Flow::LoopConflict,
        NudgeKind::Behind => Flow::LoopBehind,
        NudgeKind::Queue => Flow::LoopQueue,
        NudgeKind::NotDone => Flow::LoopNotDone,
        NudgeKind::Stalled => Flow::LoopStalled,
    }
}

async fn run_gh(args: &[&str]) -> Result<String, String> {
    #[cfg(test)]
    if let Some(answer) = tests::github(|g| {
        g.ran.push(args.join(" "));
        g.gh.clone()
    }) {
        return answer;
    }
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    tokio::task::spawn_blocking(move || {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        gh::run(&args, None)
    })
    .await
    .map_err(|e| format!("gh panicked: {e}"))?
}

/// The end of the first failing run's log, as a fenced block after the
/// check list; empty when there is none to read.
async fn log_tail(url: &str, runs: &[u64]) -> String {
    let (Some((owner, name, _)), Some(run)) = (loops::parse_pr_url(url), runs.first()) else {
        return String::new();
    };
    let repo = format!("{owner}/{name}");
    let id = run.to_string();
    match run_gh(&["run", "view", &id, "-R", &repo, "--log-failed"]).await {
        Ok(log) if !log.trim().is_empty() => format!(
            "\n\nThe end of `gh run view {id} -R {repo} --log-failed`:\n```\n{}\n```",
            tail(&log, LOG_LINES)
        ),
        Ok(_) => String::new(),
        Err(e) => {
            log::debug!("[automations] loop: log of run {id}: {e}");
            String::new()
        }
    }
}

/// The last `n` lines.
fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Why a pull request okena should keep from merging may still merge.
#[derive(Debug)]
pub(super) enum NotHeld {
    /// It could not be read.
    Unread(String),
    /// Its auto-merge is on and could not be turned off.
    Armed(String),
}

/// Turn off auto-merge on the open pull request of `branch`, whoever armed
/// it.
pub(super) async fn disarm_branch(repo_path: &str, branch: &str) -> Result<(), String> {
    #[cfg(test)]
    let faked = tests::github(|g| g.branch.clone());
    #[cfg(not(test))]
    let faked: Option<Option<String>> = None;
    let url = match faked {
        Some(url) => url,
        None => {
            let (repo, branch) = (repo_path.to_string(), branch.to_string());
            tokio::task::spawn_blocking(move || gh::pr_for_branch(Path::new(&repo), &branch))
                .await
                .map_err(|e| format!("the read panicked: {e}"))??
                .filter(|(state, _)| state == "OPEN")
                .map(|(_, url)| url)
        }
    };
    let Some(url) = url else {
        return Ok(());
    };
    let pr = PrRef {
        repo_path: repo_path.to_string(),
        number: 0,
        url,
    };
    match read_pr(&pr).await? {
        Some(facts) if facts.auto_merge => run_gh(&["pr", "merge", &pr.url, "--disable-auto"])
            .await
            .map(|_| ()),
        _ => Ok(()),
    }
}

impl Engine {
    /// Whether a loop looks at `session`'s pull request each minute.
    pub(super) fn is_looped(&self, config: &AutomationsConfig, session: &str) -> bool {
        config.loops.enabled
            && self
                .state
                .loops
                .iter()
                .any(|l| l.session == session && !l.phase.is_finished())
    }

    /// `session`'s pull request, read now, whether or not a loop follows it:
    /// the open one, else the last one it had. `None`: it has none.
    pub(super) async fn pr_now(&self, session: &str) -> Result<Option<PrFacts>, String> {
        let mut state = self
            .state
            .loops
            .iter()
            .rfind(|l| l.session == session)
            .cloned()
            .unwrap_or_else(|| LoopState::new(session, LoopGoal::default(), now_secs()));
        // A run knows its tickets' pull requests when the loop is forgotten.
        let ticket = self
            .state
            .runs
            .iter()
            .flat_map(|r| r.tickets.iter().map(move |t| (r, t)))
            .find(|(_, t)| t.session.as_deref() == Some(session))
            .and_then(|(r, t)| {
                let url = t.pr_url.clone()?;
                let (_, _, number) = loops::parse_pr_url(&url)?;
                Some(PrRef {
                    repo_path: r.repo_path.clone(),
                    number,
                    url,
                })
            });
        let mut last = None;
        for pr in [state.pr.take(), ticket].into_iter().flatten() {
            let facts = read_pr(&pr).await?;
            if facts.as_ref().is_some_and(is_open_pr) {
                return Ok(facts);
            }
            last = last.or(facts);
        }
        match find_pr(self, &state).await {
            Some(pr) => Ok(read_pr(&pr).await?.or(last)),
            None => Ok(last),
        }
    }

    /// Keep `session`'s pull request from merging by itself when no loop
    /// does: its auto-merge is turned off, whoever armed it.
    pub(super) async fn hold_pr(&self, session: &str) -> Result<(), NotHeld> {
        match self.pr_now(session).await.map_err(NotHeld::Unread)? {
            Some(pr) if is_open_pr(&pr) && pr.auto_merge => {
                run_gh(&["pr", "merge", &pr.url, "--disable-auto"])
                    .await
                    .map(|_| ())
                    .map_err(NotHeld::Armed)
            }
            _ => Ok(()),
        }
    }

    /// Start, change or stop the loop on `session`. `goal` `None` stops it;
    /// an empty goal is `loops.default_goal`.
    pub async fn set_loop(
        &mut self,
        config: &AutomationsConfig,
        session: &str,
        goal: Option<&str>,
        hint: Option<BranchRef>,
    ) -> Result<serde_json::Value, String> {
        let (session, name) = self.loop_session(session)?;
        let now = now_secs();
        let Some(goal) = goal else {
            let Some(mut state) = take_running(self, &session) else {
                // Nothing to stop: it says the ended loop's question was seen.
                with_ended(self, &session, |l| l.question = None);
                return Ok(serde_json::json!({ "session": session, "looped": false }));
            };
            let actions = loops::cancel(&mut state, now);
            perform(self, config, &mut state, actions, None).await;
            let phase = state.phase;
            put_back(self, state);
            return Ok(serde_json::json!({ "session": session, "looped": false, "phase": phase }));
        };
        if !config.loops.enabled {
            return Err("loops are turned off (automations.loops.enabled)".into());
        }
        let goal = match goal.trim() {
            "" | "on" | "default" => config.loops.default_goal,
            other => LoopGoal::parse(other)
                .ok_or_else(|| format!("unknown goal `{other}`: reviewed or merged"))?,
        };
        let state = self
            .start_or_change(config, &session, goal, hint, now)
            .await;
        log::info!("[automations] loop on {name}: goal {}", goal.label());
        put_back(self, state);
        // Act at once: "Loop until merged" arms auto-merge now, not in a minute.
        tick_one(self, config, &session).await;
        let state = self.state.loops.iter().rfind(|l| l.session == session);
        Ok(serde_json::json!({
            "session": session,
            "looped": true,
            "goal": goal,
            "phase": state.map(|s| s.phase),
            "pr": state.and_then(|s| s.pr.as_ref()).map(|p| p.url.clone()),
        }))
    }

    /// The agent session `session` names (id or name): its id and name.
    fn loop_session(&self, session: &str) -> Result<(String, String), String> {
        let ws = self.workspace.lock();
        let p = ws
            .project(session)
            .or_else(|| {
                ws.projects()
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(session))
            })
            .ok_or_else(|| format!("no project `{session}`"))?;
        if !p.is_any_agent_session() {
            return Err(format!("`{}` is not an agent session", p.name));
        }
        Ok((p.id.clone(), p.name.clone()))
    }

    /// `session`'s running loop with its goal changed to `goal`, or a new
    /// one, taken out of the state for the caller to [`put_back`].
    async fn start_or_change(
        &mut self,
        config: &AutomationsConfig,
        session: &str,
        goal: LoopGoal,
        hint: Option<BranchRef>,
        now: i64,
    ) -> LoopState {
        match take_running(self, session) {
            Some(mut state) => {
                let actions = loops::set_goal(&mut state, goal);
                perform(self, config, &mut state, actions, None).await;
                state
            }
            None => {
                // A loop that ended (a reviewed one now to be merged) starts
                // over, but knows its PR already.
                let previous = self
                    .state
                    .loops
                    .iter()
                    .rposition(|l| l.session == session)
                    .map(|at| self.state.loops.remove(at));
                let mut state = LoopState::new(session, goal, now);
                state.hint = hint.or_else(|| previous.as_ref().and_then(|p| p.hint.clone()));
                state.pr = previous.and_then(|p| p.pr);
                state
            }
        }
    }

    /// Who could review the PR at `pr_url`, best first, for the picker on
    /// session `session`'s card. One `gh api graphql` read.
    pub async fn review_candidates(
        &self,
        config: &AutomationsConfig,
        session: &str,
        pr_url: &str,
    ) -> Result<serde_json::Value, String> {
        self.loop_session(session)?;
        let facts = read_review_facts(pr_url)
            .await?
            .ok_or_else(|| format!("no pull request at {pr_url}"))?;
        let picker = review_request::picker(&facts, &config.loops, self.state.reviewer_rotation);
        serde_json::to_value(picker).map_err(|e| e.to_string())
    }

    /// Get the PR at `pr_url` reviewed and carried to merge: mark a draft
    /// ready, ask `reviewer` (or the default, [`review_request::choose`]),
    /// raise `session`'s loop to `merged` following that reviewer, and tell
    /// its agent with the `loop-review-requested` partial.
    pub async fn request_review(
        &mut self,
        config: &AutomationsConfig,
        session: &str,
        pr_url: &str,
        reviewer: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        if let Some(why) = review_request::unavailable(&config.loops) {
            return Err(why);
        }
        let (session, name) = self.loop_session(session)?;
        let facts = read_review_facts(pr_url)
            .await?
            .ok_or_else(|| format!("no pull request at {pr_url}"))?;
        let choice = review_request::choose(
            &facts,
            &config.loops.merge.reviewers,
            self.state.reviewer_rotation,
            reviewer,
        )?;
        let url = if facts.url.is_empty() {
            pr_url.to_string()
        } else {
            facts.url.clone()
        };
        let login = choice.login.clone();

        // A draft asks nobody: the click says it is ready for review.
        if choice.mark_ready {
            run_gh(&["pr", "ready", &url]).await.map_err(|e| {
                format!("could not mark PR #{} ready for review: {e}", facts.number)
            })?;
        }
        if choice.request {
            run_gh(&["pr", "edit", &url, "--add-reviewer", &login])
                .await
                .map_err(|e| format!("could not ask @{login} to review: {e}"))?;
            if choice.advance_rotation {
                self.state.reviewer_rotation = self.state.reviewer_rotation.wrapping_add(1);
            }
        }

        let now = now_secs();
        let mut state = self
            .start_or_change(config, &session, LoopGoal::Merged, None, now)
            .await;
        if state.pr.as_ref().is_none_or(|p| p.url != url) {
            let repo_path = self
                .workspace
                .lock()
                .project(&session)
                .map(|p| p.path.clone())
                .unwrap_or_default();
            state.pr = Some(PrRef {
                repo_path,
                number: facts.number,
                url: url.clone(),
            });
        }
        let actions = loops::adopt_reviewer(&mut state, &login, now);
        perform(self, config, &mut state, actions, None).await;
        log::info!(
            "[automations] loop on {name}: review of PR #{} requested from @{login}, goal merged",
            facts.number
        );
        put_back(self, state);

        // Tell the agent before the loop's first look, so a nudge about the
        // same PR comes after it.
        let vars = Vars::from([
            ("reviewer", login.clone()),
            ("pr", format!("PR #{}", facts.number)),
            ("url", url.clone()),
        ]);
        let text = self.render_text("{>loop-review-requested}", &vars);
        let told = self
            .action(serde_json::json!({
                "action": "agent_send_instruction",
                "project_id": session,
                "text": text,
            }))
            .await;
        if let Err(e) = &told {
            // A stopped agent: the loop still runs, and nudges it once it is
            // back at its prompt.
            log::info!("[automations] loop on {name}: agent not told of the review: {e}");
        }

        // Act at once: auto-merge armed now, not in a minute.
        tick_one(self, config, &session).await;
        let state = self.state.loops.iter().rfind(|l| l.session == session);
        Ok(serde_json::json!({
            "session": session,
            "reviewer": login,
            "requested": choice.request,
            "ready": choice.mark_ready,
            "told_agent": told.is_ok(),
            "loop": state.map(|s| s.summary(&config.loops)),
        }))
    }

    /// Every loop, running ones first.
    pub fn loop_status(&self, config: &AutomationsConfig) -> serde_json::Value {
        let ws = self.workspace.lock();
        let mut loops: Vec<&LoopState> = self.state.loops.iter().collect();
        loops.sort_by_key(|l| (l.phase.is_finished(), -l.started_at));
        let rows: Vec<serde_json::Value> = loops
            .into_iter()
            .map(|l| {
                serde_json::json!({
                    "session": l.session,
                    "name": ws.project(&l.session).map(|p| p.name.clone()),
                    "summary": l.summary(&config.loops),
                    "started_at": l.started_at,
                    "finished_at": l.finished_at,
                    "reviewer": l.reviewer,
                })
            })
            .collect();
        serde_json::json!({ "enabled": config.loops.enabled, "loops": rows })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use okena_core::api::MergeState;
    use std::cell::RefCell;

    /// What stands in for GitHub in a test, and the `gh` commands it got.
    pub(in crate::automations) struct GitHub {
        /// Every pull request reads as this one.
        pub pr: Result<Option<PrFacts>, String>,
        /// The open pull request of whichever branch is asked for.
        pub branch: Option<String>,
        /// The answer to a command.
        pub gh: Result<String, String>,
        pub ran: Vec<String>,
    }

    thread_local! {
        static GITHUB: RefCell<Option<GitHub>> = const { RefCell::new(None) };
    }

    /// Ask, or change, the stand-in; `None` in a test without one.
    pub(in crate::automations) fn github<T>(with: impl FnOnce(&mut GitHub) -> T) -> Option<T> {
        GITHUB.with_borrow_mut(|g| g.as_mut().map(with))
    }

    pub(in crate::automations) const PR: &str = "https://github.com/o/r/pull/7";

    /// An open pull request at `head`, its auto-merge on or off.
    pub(in crate::automations) fn open_pr(head: &str, auto_merge: bool) {
        let pr = PrFacts {
            number: 7,
            url: PR.into(),
            state: PrState::Open,
            head_sha: head.into(),
            base: "main".into(),
            author: "me".into(),
            merge_state: MergeState::Clean,
            review_decision: None,
            approved: true,
            unresolved_threads: 0,
            ci: None,
            pending: 0,
            failing: vec![],
            failing_runs: vec![],
            auto_merge,
            requested_reviewers: vec![],
            team_requested: false,
            committed_at: "2026-12-01T10:00:00Z".into(),
            in_queue: false,
            eviction: None,
        };
        GITHUB.set(Some(GitHub {
            pr: Ok(Some(pr)),
            branch: Some(PR.into()),
            gh: Ok(String::new()),
            ran: vec![],
        }));
    }
}
