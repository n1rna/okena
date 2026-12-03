//! PR auto-approve: review requests from trusted authors are approved once
//! their checks pass. Across every repository `gh` can see, as whoever it is
//! logged in as. A PR drops out once approved (or once the request is gone).

use okena_automations::AutomationsConfig;
use okena_state::Toast;

use super::{Engine, gh};

/// What one pass did with one PR.
#[derive(serde::Serialize)]
struct Item {
    pr: String,
    author: String,
    outcome: String,
}

pub async fn pass(engine: &Engine, config: &AutomationsConfig, dry_run: bool) -> serde_json::Value {
    let authors: Vec<String> = config
        .auto_approve
        .authors
        .iter()
        .map(|a| a.trim().to_ascii_lowercase())
        .filter(|a| !a.is_empty())
        .collect();
    if authors.is_empty() {
        return serde_json::json!({ "error": "no authors to approve" });
    }
    let result = tokio::task::spawn_blocking(move || approve_all(&authors, dry_run))
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
    match result {
        Ok(items) => {
            for item in items.iter().filter(|i| i.outcome == "approved") {
                log::info!("[automations] approved {} by {}", item.pr, item.author);
                engine.toast(Toast::success(format!(
                    "Approved {} by {}",
                    item.pr, item.author
                )));
                if config.slack.events.approved {
                    engine.slack(
                        &config.slack,
                        format!(":white_check_mark: Approved {} by {}", item.pr, item.author),
                    );
                }
            }
            serde_json::json!({ "dry_run": dry_run, "items": items })
        }
        Err(e) => {
            log::warn!("[automations] auto-approve: {e}");
            serde_json::json!({ "error": e })
        }
    }
}

fn approve_all(authors: &[String], dry_run: bool) -> Result<Vec<Item>, String> {
    let me = gh::run(&["api", "user", "-q", ".login"], None)?
        .trim()
        .to_string();
    let search = gh::run(
        &[
            "api",
            "-X",
            "GET",
            "search/issues",
            "-f",
            "q=is:pr is:open review-requested:@me archived:false",
            "-f",
            "per_page=50",
        ],
        None,
    )?;
    let found: serde_json::Value =
        serde_json::from_str(&search).map_err(|e| format!("could not read the search: {e}"))?;
    let mut items = Vec::new();
    for pr in found["items"].as_array().cloned().unwrap_or_default() {
        let author = pr["user"]["login"].as_str().unwrap_or_default().to_string();
        let number = pr["number"].as_u64().unwrap_or_default();
        let repo = pr["repository_url"]
            .as_str()
            .and_then(|u| u.split("/repos/").nth(1))
            .unwrap_or_default()
            .to_string();
        let name = format!("{repo}#{number}");
        let outcome = if !authors.contains(&author.to_ascii_lowercase()) {
            "author_not_allowed".to_string()
        } else {
            match decide(&repo, number, &me) {
                Ok(Verdict::Approve) if dry_run => "would_approve".to_string(),
                Ok(Verdict::Approve) => {
                    match gh::run(
                        &[
                            "pr",
                            "review",
                            &number.to_string(),
                            "--approve",
                            "-b",
                            "",
                            "-R",
                            &repo,
                        ],
                        None,
                    ) {
                        Ok(_) => "approved".to_string(),
                        Err(e) => format!("error: {e}"),
                    }
                }
                Ok(Verdict::Skip(why)) => why.to_string(),
                Err(e) => format!("error: {e}"),
            }
        };
        items.push(Item {
            pr: name,
            author,
            outcome,
        });
    }
    Ok(items)
}

enum Verdict {
    Approve,
    Skip(&'static str),
}

/// Whether PR `number` of `repo` is ready: not a draft, not already
/// approved by `me`, checks green.
fn decide(repo: &str, number: u64, me: &str) -> Result<Verdict, String> {
    let (owner, name) = repo.split_once('/').ok_or("not an owner/name repo")?;
    let query = "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){pullRequest(number:$number){isDraft reviews(last:50){nodes{author{login} state}} commits(last:1){nodes{commit{statusCheckRollup{state}}}}}}}";
    let out = gh::run(
        &[
            "api",
            "graphql",
            "-f",
            &format!("query={query}"),
            "-F",
            &format!("owner={owner}"),
            "-F",
            &format!("name={name}"),
            "-F",
            &format!("number={number}"),
        ],
        None,
    )?;
    let v: serde_json::Value = serde_json::from_str(&out).map_err(|e| e.to_string())?;
    let pr = &v["data"]["repository"]["pullRequest"];
    Ok(verdict(pr, me))
}

fn verdict(pr: &serde_json::Value, me: &str) -> Verdict {
    if pr["isDraft"].as_bool() == Some(true) {
        return Verdict::Skip("draft");
    }
    let mine = pr["reviews"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| {
            r["author"]["login"]
                .as_str()
                .is_some_and(|l| l.eq_ignore_ascii_case(me))
        })
        .rfind(|r| r["state"].as_str() != Some("PENDING"))
        .and_then(|r| r["state"].as_str());
    if mine == Some("APPROVED") {
        return Verdict::Skip("already_approved");
    }
    match pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"].as_str() {
        Some("SUCCESS") => Verdict::Approve,
        Some("FAILURE") | Some("ERROR") => Verdict::Skip("checks_failing"),
        Some("PENDING") | Some("EXPECTED") => Verdict::Skip("checks_pending"),
        _ => Verdict::Skip("no_checks"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(draft: bool, reviews: serde_json::Value, checks: &str) -> serde_json::Value {
        serde_json::json!({
            "isDraft": draft,
            "reviews": { "nodes": reviews },
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": checks } } }] },
        })
    }

    #[test]
    fn only_green_undrafted_unapproved_prs_are_approved() {
        assert!(matches!(
            verdict(&pr(false, serde_json::json!([]), "SUCCESS"), "me"),
            Verdict::Approve
        ));
        assert!(matches!(
            verdict(&pr(true, serde_json::json!([]), "SUCCESS"), "me"),
            Verdict::Skip("draft")
        ));
        assert!(matches!(
            verdict(&pr(false, serde_json::json!([]), "PENDING"), "me"),
            Verdict::Skip("checks_pending")
        ));
        let approved = serde_json::json!([
            { "author": { "login": "Me" }, "state": "APPROVED" },
            { "author": { "login": "me" }, "state": "PENDING" },
        ]);
        assert!(matches!(
            verdict(&pr(false, approved, "SUCCESS"), "me"),
            Verdict::Skip("already_approved")
        ));
        let dismissed = serde_json::json!([
            { "author": { "login": "me" }, "state": "APPROVED" },
            { "author": { "login": "me" }, "state": "DISMISSED" },
        ]);
        assert!(matches!(
            verdict(&pr(false, dismissed, "SUCCESS"), "me"),
            Verdict::Approve
        ));
    }
}
