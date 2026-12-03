//! Jobs: a schedule or a GitHub workflow run starts an agent session in a
//! project, or tells an open one, by the job's `on_conflict`.

use okena_automations::AutomationsConfig;
use okena_automations::config::{Job, JobRun, OnConflict, Trigger};
use okena_automations::cron::Cron;
use okena_automations::github::{self, RunEvent};
use okena_automations::plan::{self, Decision};
use okena_automations::state::{RunRecord, RunStatus};
use okena_state::Toast;

use super::{Engine, gh, now_rfc3339, now_secs};

/// Everything due this minute: held firings, schedules, GitHub polls.
pub async fn tick(engine: &mut Engine, config: &AutomationsConfig) {
    let keys: Vec<String> = config.jobs.iter().map(Job::key).collect();
    engine.state.retain_jobs(&keys);
    for job in config
        .jobs
        .iter()
        .filter(|j| j.enabled && j.problem().is_none())
    {
        flush_held(engine, config, job).await;
        match &job.trigger {
            Trigger::Schedule { cron, timezone } => {
                let Ok(cron) = Cron::parse(cron) else {
                    continue;
                };
                let now = now_in(timezone.as_deref());
                let minute = now.strftime("%Y-%m-%dT%H:%M").to_string();
                let state = engine.state.jobs.entry(job.key()).or_default();
                if cron.matches(now.datetime())
                    && state.last_fired_minute.as_deref() != Some(&minute)
                {
                    state.last_fired_minute = Some(minute);
                    fire(engine, config, job, "schedule", Vec::new()).await;
                }
            }
            Trigger::GithubRuns { poll_minutes, .. } => {
                let state = engine.state.jobs.entry(job.key()).or_default();
                let due = state
                    .last_polled_at
                    .is_none_or(|at| now_secs() - at >= *poll_minutes as i64 * 60 - 5);
                if due {
                    poll_github(engine, config, job).await;
                }
            }
            Trigger::Manual => {}
        }
    }
}

/// `okena automations run <job>`: fire it now, whatever its trigger says.
pub async fn run_now(
    engine: &mut Engine,
    config: &AutomationsConfig,
    key: &str,
) -> Result<serde_json::Value, String> {
    let job = config
        .jobs
        .iter()
        .find(|j| j.key() == key || j.name.eq_ignore_ascii_case(key))
        .ok_or_else(|| format!("No automation job `{key}`"))?;
    if let Some(problem) = job.problem() {
        return Err(problem);
    }
    fire(engine, config, job, "manual", Vec::new()).await;
    let run = engine
        .state
        .jobs
        .get(&job.key())
        .and_then(|s| s.runs.first().cloned());
    Ok(serde_json::to_value(run).unwrap_or_default())
}

/// When a scheduled job fires next, RFC 3339.
pub fn next_run(job: &Job) -> Option<String> {
    let Trigger::Schedule { cron, timezone } = &job.trigger else {
        return None;
    };
    let next = Cron::parse(cron)
        .ok()?
        .next_after(&now_in(timezone.as_deref()))?;
    Some(next.strftime("%Y-%m-%dT%H:%M%:z").to_string())
}

fn now_in(timezone: Option<&str>) -> jiff::Zoned {
    let now = jiff::Zoned::now();
    match timezone
        .filter(|t| !t.is_empty())
        .and_then(|t| jiff::tz::TimeZone::get(t).ok())
    {
        Some(tz) => now.with_time_zone(tz),
        None => now,
    }
}

fn record(
    engine: &mut Engine,
    job: &Job,
    status: RunStatus,
    session: Option<String>,
    detail: String,
) {
    if status == RunStatus::Error {
        log::warn!("[automations] {}: {detail}", job.name);
    }
    engine
        .state
        .jobs
        .entry(job.key())
        .or_default()
        .record(RunRecord {
            started_at: now_rfc3339(),
            status,
            session,
            detail,
        });
}

/// One firing of `job`, by `trigger` (`schedule`, `github`, `manual`, `held`).
pub async fn fire(
    engine: &mut Engine,
    config: &AutomationsConfig,
    job: &Job,
    trigger: &str,
    events: Vec<RunEvent>,
) {
    let Some((project_id, path)) = engine.resolve_project(&job.project) else {
        let detail = format!("{trigger} · no project `{}` on this machine", job.project);
        record(engine, job, RunStatus::Error, None, detail.clone());
        error_out(engine, config, job, &detail);
        return;
    };
    let content = match content(job, &path) {
        Ok(content) => engine.render_text(&content, &job_vars(job)),
        Err(e) => {
            let detail = format!("{trigger} · {e}");
            record(engine, job, RunStatus::Error, None, detail.clone());
            error_out(engine, config, job, &detail);
            return;
        }
    };
    let key = job.key();
    let sessions = engine
        .state
        .jobs
        .entry(key.clone())
        .or_default()
        .sessions
        .clone();
    let live = engine.live(&sessions);
    // Forget sessions closed since.
    engine.state.jobs.entry(key.clone()).or_default().sessions =
        live.iter().map(|l| l.session.clone()).collect();
    let state = engine.state.jobs.get(&key).cloned().unwrap_or_default();
    let minute = jiff::Zoned::now().strftime("%Y-%m-%d %H:%M").to_string();
    // Firings held earlier go with this one.
    let mut all_events = state
        .pending
        .as_ref()
        .map(|p| p.events.clone())
        .unwrap_or_default();
    for e in events {
        if !all_events.iter().any(|p| p.run_id == e.run_id) {
            all_events.push(e);
        }
    }
    all_events.sort_by_key(|e| e.run_id);

    match plan::decide(job, &state, &live) {
        Decision::Skip => {
            record(
                engine,
                job,
                RunStatus::Skipped,
                None,
                format!("{trigger} · previous run is still open"),
            );
        }
        Decision::Hold { session } => {
            let s = engine.state.jobs.entry(key).or_default();
            s.hold(&now_rfc3339(), trigger, all_events);
            record(
                engine,
                job,
                RunStatus::Held,
                Some(session),
                format!("{trigger} · agent is busy, delivering when it is idle"),
            );
        }
        Decision::Append { session } => {
            let prompt = engine.render_text(plan::append_template(job), &job_vars(job));
            let text = plan::append_message(job, trigger, &minute, &all_events, &prompt);
            let sent = engine
                .action(serde_json::json!({
                    "action": "agent_send_instruction",
                    "project_id": session,
                    "text": text,
                }))
                .await;
            match sent {
                Ok(_) => {
                    let s = engine.state.jobs.entry(key).or_default();
                    s.append_count += 1;
                    s.pending = None;
                    record(
                        engine,
                        job,
                        RunStatus::Appended,
                        Some(session),
                        trigger.to_string(),
                    );
                }
                Err(e) => {
                    let s = engine.state.jobs.entry(key).or_default();
                    s.hold(&now_rfc3339(), trigger, all_events);
                    record(
                        engine,
                        job,
                        RunStatus::Error,
                        Some(session),
                        format!("{trigger} · could not send: {e}"),
                    );
                }
            }
        }
        Decision::Launch { close, note } => {
            for session in &close {
                if let Err(e) = engine
                    .action(serde_json::json!({ "action": "agent_close", "project_id": session }))
                    .await
                {
                    log::warn!("[automations] {}: closing {session}: {e}", job.name);
                }
            }
            let prompt = plan::launch_prompt(&content, &all_events);
            let mut start = serde_json::json!({
                "action": "agent_start_session",
                "goal": prompt,
                "name": job.name,
                "root": path,
                "project_ids": [project_id],
                "purpose": { "kind": "automation", "job": key },
            });
            if let Some(command) = &job.agent_command {
                start["agent_command"] = command.clone().into();
            }
            if let Some(model) = &job.model {
                start["model"] = model.clone().into();
            }
            let started = engine.action(start).await;
            let detail = if note.is_empty() {
                trigger.to_string()
            } else {
                format!("{trigger} · {note}")
            };
            match started.map(|v| v.and_then(|v| v["project_id"].as_str().map(str::to_string))) {
                Ok(Some(session)) => {
                    let s = engine.state.jobs.entry(key).or_default();
                    s.sessions.retain(|id| !close.contains(id));
                    s.sessions.push(session.clone());
                    s.append_count = 0;
                    s.pending = None;
                    record(
                        engine,
                        job,
                        RunStatus::Launched,
                        Some(session.clone()),
                        detail,
                    );
                    if let Some(goal) = job.loop_goal
                        && let Err(e) = engine
                            .set_loop(config, &session, Some(goal.label()), None)
                            .await
                    {
                        log::warn!("[automations] {}: looping {session}: {e}", job.name);
                    }
                    if job.notify && config.slack.events.job_started {
                        engine.slack(
                            &config.slack,
                            format!(
                                ":alarm_clock: *Automation started* — {}\n*Project:* `{}` · *Trigger:* {trigger} · on `{}`",
                                job.name,
                                job.project,
                                engine.host()
                            ),
                        );
                    }
                }
                Ok(None) => record(
                    engine,
                    job,
                    RunStatus::Error,
                    None,
                    format!("{detail} · the session started without an id"),
                ),
                Err(e) => {
                    let detail = format!("{detail} · could not start: {e}");
                    record(engine, job, RunStatus::Error, None, detail.clone());
                    error_out(engine, config, job, &detail);
                }
            }
        }
    }
}

fn error_out(engine: &Engine, config: &AutomationsConfig, job: &Job, detail: &str) {
    engine.toast(
        Toast::error(format!("Automation {} failed", job.name)).with_detail(detail.to_string()),
    );
    if config.slack.events.errors {
        engine.slack(
            &config.slack,
            format!(
                ":warning: *Automation failed* — {} on `{}`\n{detail}",
                job.name,
                engine.host()
            ),
        );
    }
}

/// A held firing goes out once the session's agent is idle, or starts a
/// session of its own when that one has closed.
async fn flush_held(engine: &mut Engine, config: &AutomationsConfig, job: &Job) {
    let key = job.key();
    let Some(state) = engine.state.jobs.get(&key) else {
        return;
    };
    let Some(pending) = state.pending.clone() else {
        return;
    };
    if job.on_conflict != OnConflict::Append {
        engine.state.jobs.entry(key).or_default().pending = None;
        return;
    }
    let live = engine.live(&state.sessions);
    match live.last() {
        None => {
            engine.state.jobs.entry(key).or_default().pending = None;
            fire(engine, config, job, "held", pending.events).await;
        }
        Some(newest) if newest.idle => {
            // `fire` merges the held events and appends.
            fire(engine, config, job, "held", Vec::new()).await;
        }
        Some(_) => {}
    }
}

/// What a job's prompt may name besides partials.
fn job_vars(job: &Job) -> okena_knowledge::prompts::Vars<'static> {
    okena_knowledge::prompts::Vars::from([
        ("job", job.name.clone()),
        ("project", job.project.clone()),
    ])
}

/// The job's text: a prompt, a skill's slash command, or a project command
/// file's body.
fn content(job: &Job, project_path: &str) -> Result<String, String> {
    match &job.run {
        JobRun::Prompt { prompt } => Ok(prompt.clone()),
        JobRun::Skill { name } => Ok(format!("/{}", name.trim().trim_start_matches('/'))),
        JobRun::Command { name } => {
            let file = std::path::Path::new(project_path)
                .join(".claude/commands")
                .join(format!("{}.md", name.trim()));
            let text = std::fs::read_to_string(&file)
                .map_err(|_| format!("no command file {}", file.display()))?;
            let body = strip_frontmatter(&text).trim().to_string();
            if body.is_empty() {
                Err(format!("{} is empty", file.display()))
            } else {
                Ok(body)
            }
        }
    }
}

fn strip_frontmatter(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("---") else {
        return text;
    };
    match rest.find("\n---") {
        Some(end) => rest[end + 4..].trim_start_matches(['\r', '\n']),
        None => text,
    }
}

/// Poll a GitHub job's watches and fire it once with every new matching run.
async fn poll_github(engine: &mut Engine, config: &AutomationsConfig, job: &Job) {
    let Trigger::GithubRuns { repo, watches, .. } = &job.trigger else {
        return;
    };
    let key = job.key();
    let path = engine.resolve_project(&job.project).map(|(_, path)| path);
    let seen = engine
        .state
        .jobs
        .entry(key.clone())
        .or_default()
        .github_seen
        .clone();
    let (repo, watches) = (repo.clone(), watches.clone());
    let polled = tokio::task::spawn_blocking(move || {
        let repo = if repo.trim().is_empty() {
            path.as_deref()
                .and_then(|p| okena_git::repository::origin_url(std::path::Path::new(p)))
                .and_then(|url| github::repo_from_remote(&url))
                .ok_or("no GitHub repo: set one on the job, or give its project a GitHub origin")?
        } else {
            repo.trim().to_string()
        };
        let mut outcomes = Vec::new();
        for watch in &watches {
            let body = gh::rest_get(&github::runs_path(&repo, watch))?;
            let runs = github::parse_runs(&body)?;
            let outcome = github::poll_watch(
                watch,
                &runs,
                seen.get(&watch.key()).map(Vec::as_slice),
                |id| github::parse_jobs(&gh::rest_get(&github::jobs_path(&repo, id))?),
            )?;
            outcomes.push((watch.key(), outcome));
        }
        Ok::<_, String>(outcomes)
    })
    .await
    .unwrap_or_else(|e| Err(format!("the poll panicked: {e}")));

    let state = engine.state.jobs.entry(key).or_default();
    state.last_polled_at = Some(now_secs());
    match polled {
        Err(e) => {
            if state.last_poll_error.as_deref() != Some(&e) {
                log::warn!("[automations] {}: GitHub poll: {e}", job.name);
            }
            state.last_poll_error = Some(e);
        }
        Ok(outcomes) => {
            state.last_poll_error = None;
            let mut events = Vec::new();
            for (watch_key, outcome) in outcomes {
                state.github_seen.insert(watch_key, outcome.seen);
                events.extend(outcome.events);
            }
            if !events.is_empty() {
                events.sort_by_key(|e| e.run_id);
                events.dedup_by_key(|e| e.run_id);
                fire(engine, config, job, "github", events).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmatter_is_stripped() {
        assert_eq!(
            strip_frontmatter("---\ncli: claude\n---\n\nDo it."),
            "Do it."
        );
        assert_eq!(strip_frontmatter("Do it."), "Do it.");
    }
}
