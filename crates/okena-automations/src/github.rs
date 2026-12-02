//! Completed GitHub Actions runs: which ones fire a job, and how the agent is
//! told about them.
//!
//! Polling, not webhooks: a devbox is reachable only over the tailnet. Each
//! watch keeps the ids of every run it has looked at, a set rather than a
//! high-water mark because runs finish out of order and a slow older one must
//! still fire. The first poll of a watch only records what is there, so
//! adding a job never fires on history.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::GithubWatch;

/// How many run ids a watch remembers.
pub const SEEN_CAP: usize = 200;

/// A completed run, as `GET repos/{repo}/actions/workflows/{wf}/runs` lists it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Run {
    pub id: u64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub run_number: u64,
    #[serde(default)]
    pub head_sha: String,
    #[serde(default)]
    pub head_branch: Option<String>,
    #[serde(default)]
    pub display_title: Option<String>,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub html_url: String,
}

/// A job of a run, as `GET repos/{repo}/actions/runs/{id}/jobs` lists it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RunJob {
    pub name: String,
    #[serde(default)]
    pub conclusion: Option<String>,
}

#[derive(Deserialize)]
struct RunsPage {
    workflow_runs: Vec<Run>,
}

#[derive(Deserialize)]
struct JobsPage {
    jobs: Vec<RunJob>,
}

pub fn parse_runs(body: &str) -> Result<Vec<Run>, String> {
    serde_json::from_str::<RunsPage>(body)
        .map(|p| p.workflow_runs)
        .map_err(|e| format!("could not read the workflow runs: {e}"))
}

pub fn parse_jobs(body: &str) -> Result<Vec<RunJob>, String> {
    serde_json::from_str::<JobsPage>(body)
        .map(|p| p.jobs)
        .map_err(|e| format!("could not read the run's jobs: {e}"))
}

/// The REST path listing a watch's newest completed runs.
pub fn runs_path(repo: &str, watch: &GithubWatch) -> String {
    let mut path = format!(
        "repos/{repo}/actions/workflows/{}/runs?status=completed&per_page=20",
        watch.workflow
    );
    if !watch.branch.is_empty() {
        path.push_str(&format!("&branch={}", watch.branch));
    }
    path
}

pub fn jobs_path(repo: &str, run_id: u64) -> String {
    format!("repos/{repo}/actions/runs/{run_id}/jobs?per_page=100&filter=latest")
}

/// A run that fired a job.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunEvent {
    pub workflow: String,
    pub workflow_name: String,
    pub label: String,
    pub run_id: u64,
    pub run_number: u64,
    pub head_sha: String,
    pub head_branch: String,
    pub title: String,
    pub conclusion: String,
    pub finished_at: String,
    pub url: String,
    /// Required and reported jobs: name → conclusion, `""` when it did not run.
    pub jobs: BTreeMap<String, String>,
}

/// What one poll of a watch decided.
#[derive(Debug, Default, PartialEq)]
pub struct WatchOutcome {
    pub events: Vec<RunEvent>,
    /// The watch's seen set after this poll.
    pub seen: Vec<u64>,
}

/// Decide which of `runs` fire, given the ids already `seen` (`None` on the
/// watch's first poll). `jobs_of` is asked for a run's jobs only when the
/// watch names some, and only for runs that passed the conclusion filter.
pub fn poll_watch(
    watch: &GithubWatch,
    runs: &[Run],
    seen: Option<&[u64]>,
    mut jobs_of: impl FnMut(u64) -> Result<Vec<RunJob>, String>,
) -> Result<WatchOutcome, String> {
    let page: Vec<u64> = runs.iter().map(|r| r.id).collect();
    let Some(seen) = seen else {
        return Ok(WatchOutcome {
            events: Vec::new(),
            seen: page.into_iter().take(SEEN_CAP).collect(),
        });
    };
    let mut fresh: Vec<&Run> = runs.iter().filter(|r| !seen.contains(&r.id)).collect();
    fresh.sort_by_key(|r| r.id);
    let mut events = Vec::new();
    for run in fresh {
        let conclusion = run.conclusion.clone().unwrap_or_default();
        if !watch.conclusions.is_empty()
            && !watch
                .conclusions
                .iter()
                .any(|c| c.eq_ignore_ascii_case(&conclusion))
        {
            continue;
        }
        let mut jobs = BTreeMap::new();
        if !watch.require_jobs.is_empty() || !watch.report_jobs.is_empty() {
            let run_jobs = jobs_of(run.id)?;
            if !watch
                .require_jobs
                .iter()
                .all(|name| required_passed(name, &run_jobs))
            {
                continue;
            }
            for name in watch.require_jobs.iter().chain(&watch.report_jobs) {
                jobs.insert(name.clone(), job_conclusion(name, &run_jobs));
            }
        }
        events.push(RunEvent {
            workflow: watch.workflow.clone(),
            workflow_name: run.name.clone().unwrap_or_default(),
            label: watch.label.clone(),
            run_id: run.id,
            run_number: run.run_number,
            head_sha: run.head_sha.clone(),
            head_branch: run.head_branch.clone().unwrap_or_default(),
            title: run.display_title.clone().unwrap_or_default(),
            conclusion,
            finished_at: run.updated_at.clone().unwrap_or_default(),
            url: run.html_url.clone(),
            jobs,
        });
    }
    let mut next = page.clone();
    next.extend(seen.iter().filter(|id| !page.contains(id)));
    next.truncate(SEEN_CAP);
    Ok(WatchOutcome { events, seen: next })
}

/// Whether `name`, a job or the parent of matrix children `name / …`, ran
/// and every match succeeded.
fn required_passed(name: &str, jobs: &[RunJob]) -> bool {
    let matches: Vec<&RunJob> = jobs.iter().filter(|j| job_is(name, &j.name)).collect();
    !matches.is_empty()
        && matches
            .iter()
            .all(|j| j.conclusion.as_deref() == Some("success"))
}

/// The conclusion to report for `name`: the worst of its matches.
fn job_conclusion(name: &str, jobs: &[RunJob]) -> String {
    let conclusions: Vec<&str> = jobs
        .iter()
        .filter(|j| job_is(name, &j.name))
        .map(|j| j.conclusion.as_deref().unwrap_or(""))
        .collect();
    for worst in ["failure", "cancelled", "timed_out", "skipped", "success"] {
        if conclusions.contains(&worst) {
            return worst.to_string();
        }
    }
    conclusions
        .first()
        .map(|c| c.to_string())
        .unwrap_or_default()
}

fn job_is(name: &str, job: &str) -> bool {
    job == name
        || job
            .strip_prefix(name)
            .is_some_and(|rest| rest.starts_with(" / "))
}

/// The `[github]` block an agent is given: one paragraph per run, oldest
/// first.
pub fn event_block(events: &[RunEvent]) -> String {
    let mut out = String::new();
    if events.len() > 1 {
        out.push_str(&format!(
            "{} matching runs since the last message:\n\n",
            events.len()
        ));
    }
    let paragraphs: Vec<String> = events.iter().map(event_paragraph).collect();
    out.push_str(&paragraphs.join("\n\n"));
    out
}

fn event_paragraph(e: &RunEvent) -> String {
    let label = if e.label.is_empty() {
        String::new()
    } else {
        format!("{} · ", e.label)
    };
    let name = if e.workflow_name.is_empty() {
        &e.workflow
    } else {
        &e.workflow_name
    };
    let conclusion = if e.conclusion.is_empty() {
        "completed"
    } else {
        &e.conclusion
    };
    let sha: String = e.head_sha.chars().take(12).collect();
    let mut lines = vec![
        format!("[github] {label}{name} #{} — {conclusion}", e.run_number),
        format!(
            "sha {sha} · \"{}\" · branch {} · finished {}",
            e.title, e.head_branch, e.finished_at
        ),
    ];
    if !e.jobs.is_empty() {
        let jobs: Vec<String> = e
            .jobs
            .iter()
            .map(|(name, c)| {
                let icon = match c.as_str() {
                    "success" => "✅",
                    "failure" => "❌",
                    "cancelled" => "⊘",
                    "skipped" => "↷",
                    _ => "",
                };
                let c = if c.is_empty() { "not run" } else { c };
                format!("{name} {icon} ({c})").replace("  ", " ")
            })
            .collect();
        lines.push(format!("jobs: {}", jobs.join(" · ")));
    }
    lines.push(e.url.clone());
    lines.join("\n")
}

/// `owner/name` from a remote URL: `git@github.com:o/n.git`,
/// `https://github.com/o/n`.
pub fn repo_from_remote(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/').trim_end_matches(".git");
    let rest = url
        .split_once("github.com:")
        .or_else(|| url.split_once("github.com/"))?
        .1;
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !name.is_empty() && parts.next().is_none())
        .then(|| format!("{owner}/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: u64, conclusion: &str) -> Run {
        Run {
            id,
            name: Some("CI".into()),
            run_number: id,
            head_sha: "0123456789abcdef".into(),
            head_branch: Some("main".into()),
            display_title: Some("Merge PR".into()),
            conclusion: Some(conclusion.into()),
            updated_at: Some("2026-12-02T10:00:00Z".into()),
            html_url: format!("https://github.com/o/r/actions/runs/{id}"),
        }
    }

    fn watch() -> GithubWatch {
        GithubWatch {
            workflow: "main.yml".into(),
            ..GithubWatch::default()
        }
    }

    fn no_jobs(_: u64) -> Result<Vec<RunJob>, String> {
        panic!("jobs were not asked for")
    }

    #[test]
    fn the_first_poll_only_remembers() {
        let out = poll_watch(
            &watch(),
            &[run(2, "success"), run(1, "success")],
            None,
            no_jobs,
        )
        .unwrap();
        assert!(out.events.is_empty());
        assert_eq!(out.seen, [2, 1]);
    }

    #[test]
    fn new_matching_runs_fire_oldest_first() {
        let runs = [
            run(5, "success"),
            run(4, "failure"),
            run(3, "success"),
            run(1, "success"),
        ];
        let out = poll_watch(&watch(), &runs, Some(&[1, 0]), no_jobs).unwrap();
        let ids: Vec<u64> = out.events.iter().map(|e| e.run_id).collect();
        assert_eq!(ids, [3, 5]);
        // Every run looked at is seen, matched or not; older ids stay.
        assert_eq!(out.seen, [5, 4, 3, 1, 0]);
    }

    #[test]
    fn required_jobs_must_all_succeed_matrix_children_included() {
        let w = GithubWatch {
            require_jobs: vec!["build".into()],
            report_jobs: vec!["e2e".into()],
            ..watch()
        };
        let jobs = |id: u64| {
            Ok(if id == 2 {
                vec![
                    RunJob {
                        name: "build / linux".into(),
                        conclusion: Some("success".into()),
                    },
                    RunJob {
                        name: "build / mac".into(),
                        conclusion: Some("failure".into()),
                    },
                ]
            } else {
                vec![
                    RunJob {
                        name: "build".into(),
                        conclusion: Some("success".into()),
                    },
                    RunJob {
                        name: "e2e".into(),
                        conclusion: Some("failure".into()),
                    },
                ]
            })
        };
        let out = poll_watch(&w, &[run(3, "success"), run(2, "success")], Some(&[]), jobs).unwrap();
        assert_eq!(out.events.len(), 1);
        assert_eq!(out.events[0].run_id, 3);
        assert_eq!(out.events[0].jobs["e2e"], "failure");
    }

    #[test]
    fn the_event_block_reads_like_cmd_twr() {
        let mut e = poll_watch(&watch(), &[run(7, "success")], Some(&[]), no_jobs)
            .unwrap()
            .events;
        e[0].label = "staging release".into();
        e[0].jobs.insert("e2e".into(), "failure".into());
        e[0].jobs.insert("lint".into(), String::new());
        assert_eq!(
            event_block(&e),
            "[github] staging release · CI #7 — success\n\
             sha 0123456789ab · \"Merge PR\" · branch main · finished 2026-12-02T10:00:00Z\n\
             jobs: e2e ❌ (failure) · lint (not run)\n\
             https://github.com/o/r/actions/runs/7"
        );
        let two = vec![e[0].clone(), e[0].clone()];
        assert!(event_block(&two).starts_with("2 matching runs since the last message:\n\n"));
    }

    #[test]
    fn a_repo_comes_from_its_remote() {
        assert_eq!(
            repo_from_remote("git@github.com:nance-ai/nance.git").as_deref(),
            Some("nance-ai/nance")
        );
        assert_eq!(
            repo_from_remote("https://github.com/o/r/").as_deref(),
            Some("o/r")
        );
        assert_eq!(repo_from_remote("https://gitlab.com/o/r"), None);
    }

    #[test]
    fn runs_parse_from_the_api() {
        let body = r#"{"total_count":1,"workflow_runs":[{"id":9,"name":"CI","run_number":3,
            "head_sha":"abc","head_branch":"main","display_title":"t","conclusion":"success",
            "updated_at":"x","html_url":"u","extra":1}]}"#;
        assert_eq!(parse_runs(body).unwrap()[0].id, 9);
        assert!(runs_path("o/r", &watch()).ends_with("&branch=main"));
    }
}
