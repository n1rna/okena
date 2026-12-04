//! The open pull requests with your name on them, for the Home page: the
//! ones waiting on your review and your own. Across every repository `gh`
//! can see, as whoever it is logged in as. One GraphQL call.
//!
//! Blocking: call from the blocking pool.

use serde_json::{Value, json};

use super::gh;

const QUERY: &str = "query { viewer { login } \
review: search(query: \"is:pr is:open review-requested:@me archived:false sort:updated-desc\", type: ISSUE, first: 30) { nodes { ...pr } } \
mine: search(query: \"is:pr is:open author:@me archived:false sort:updated-desc\", type: ISSUE, first: 30) { nodes { ...pr } } } \
fragment pr on PullRequest { number title url isDraft updatedAt reviewDecision \
repository { nameWithOwner } author { login } \
commits(last: 1) { nodes { commit { statusCheckRollup { state } } } } }";

/// `{login, review_requested: [pr], authored: [pr]}`.
pub fn fetch() -> Result<Value, String> {
    let out = gh::run(&["api", "graphql", "-f", &format!("query={QUERY}")], None)?;
    let v: Value =
        serde_json::from_str(&out).map_err(|e| format!("could not read GitHub's answer: {e}"))?;
    Ok(summarize(&v))
}

fn summarize(v: &Value) -> Value {
    let data = &v["data"];
    let list = |key: &str| -> Vec<Value> {
        data[key]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            // A search node that is not a PR comes back empty.
            .filter(|n| n["number"].is_u64())
            .map(pr)
            .collect()
    };
    json!({
        "login": data["viewer"]["login"],
        "review_requested": list("review"),
        "authored": list("mine"),
    })
}

fn pr(n: &Value) -> Value {
    json!({
        "repo": n["repository"]["nameWithOwner"],
        "number": n["number"],
        "title": n["title"],
        "url": n["url"],
        "author": n["author"]["login"],
        "draft": n["isDraft"].as_bool().unwrap_or(false),
        "updated_at": n["updatedAt"],
        // APPROVED, CHANGES_REQUESTED, REVIEW_REQUIRED, or null.
        "review_decision": n["reviewDecision"],
        // SUCCESS, FAILURE, ERROR, PENDING, EXPECTED, or null: no checks.
        "checks": n["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"],
    })
}

#[cfg(test)]
mod tests {
    use super::summarize;
    use serde_json::json;

    #[test]
    fn both_lists_come_back_flat_and_non_prs_are_dropped() {
        let answer = json!({ "data": {
            "viewer": { "login": "me" },
            "review": { "nodes": [
                { "number": 7, "title": "Fix it", "url": "https://github.com/o/r/pull/7",
                  "isDraft": false, "updatedAt": "2026-12-04T10:00:00Z",
                  "reviewDecision": "REVIEW_REQUIRED",
                  "repository": { "nameWithOwner": "o/r" }, "author": { "login": "alice" },
                  "commits": { "nodes": [ { "commit": { "statusCheckRollup": { "state": "SUCCESS" } } } ] } },
                {}
            ] },
            "mine": { "nodes": [
                { "number": 9, "title": "Mine", "url": "u", "isDraft": true,
                  "repository": { "nameWithOwner": "o/r" }, "author": { "login": "me" },
                  "commits": { "nodes": [ { "commit": { "statusCheckRollup": null } } ] } }
            ] }
        } });
        let s = summarize(&answer);
        assert_eq!(s["login"], "me");
        let review = s["review_requested"].as_array().unwrap();
        assert_eq!(review.len(), 1);
        assert_eq!(review[0]["repo"], "o/r");
        assert_eq!(review[0]["checks"], "SUCCESS");
        assert_eq!(review[0]["author"], "alice");
        let mine = s["authored"].as_array().unwrap();
        assert_eq!(mine[0]["draft"], true);
        assert!(mine[0]["checks"].is_null());
    }
}
