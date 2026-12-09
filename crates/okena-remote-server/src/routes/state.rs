use crate::bridge::{BridgeMessage, CommandResult, RemoteCommand};
use crate::routes::AppState;
use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use okena_core::api::ApiWindow;
use std::collections::HashMap;

/// The windows desktops declared, in connection order. Empty when none did;
/// the daemon's synthetic main window then stands in.
fn declared_windows(by_connection: &HashMap<u64, Vec<ApiWindow>>) -> Vec<ApiWindow> {
    let mut connections: Vec<_> = by_connection.iter().collect();
    connections.sort_by_key(|(connection_id, _)| **connection_id);
    connections
        .into_iter()
        .flat_map(|(_, windows)| windows.iter().cloned())
        .collect()
}

/// `GET /v1/state` options. Unknown ones are ignored, as a daemon that
/// predates one ignores it.
#[derive(Debug, Default, serde::Deserialize)]
pub struct StateQuery {
    /// `on_demand`: leave each check out of the repository pull request
    /// lists' CI rollups, for a client that reads them with `git_pr_checks`.
    #[serde(default)]
    pr_checks: Option<String>,
}

/// Empty the `checks` of every repository pull request's CI rollup in a
/// state body, keeping counts and status.
fn strip_repo_pr_check_details(state: &mut serde_json::Value) {
    let Some(projects) = state.get_mut("projects").and_then(|p| p.as_array_mut()) else {
        return;
    };
    for project in projects {
        let Some(prs) = project
            .pointer_mut("/git_status/repo_pull_requests")
            .and_then(|prs| prs.as_array_mut())
        else {
            continue;
        };
        for pr in prs {
            if let Some(checks) = pr.pointer_mut("/ci/checks") {
                *checks = serde_json::json!([]);
            }
        }
    }
}

pub async fn get_state(
    State(state): State<AppState>,
    Query(query): Query<StateQuery>,
) -> impl IntoResponse {
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();

    let msg = BridgeMessage {
        command: RemoteCommand::GetState,
        reply: Some(reply_tx),
    };

    if state.bridge_tx.send(msg).await.is_err() {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": "bridge unavailable"})),
        )
            .into_response();
    }

    match reply_rx.await {
        Ok(CommandResult::Ok(Some(mut value))) => {
            let windows = state
                .remote_windows
                .read()
                .map(|map| declared_windows(&map))
                .unwrap_or_default();
            if !windows.is_empty() {
                value["windows"] = serde_json::json!(windows);
            }
            if query.pr_checks.as_deref() == Some("on_demand") {
                strip_repo_pr_check_details(&mut value);
            }
            (StatusCode::OK, Json(value)).into_response()
        }
        Ok(CommandResult::Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": "unexpected response"})),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: &str) -> ApiWindow {
        ApiWindow {
            id: id.into(),
            kind: if id == "main" { "main" } else { "extra" }.into(),
            active: false,
            focused_project_id: None,
            focused_terminal_id: None,
            fullscreen: None,
            visible_project_ids: Vec::new(),
            folder_filter: None,
            bounds: None,
            sidebar_open: None,
        }
    }

    #[test]
    fn check_details_are_left_out_of_listed_prs_only() {
        let mut state = serde_json::json!({
            "projects": [
                {
                    "id": "p1",
                    "git_status": {
                        "ci_checks": { "status": "Success", "total": 1, "checks": [{ "name": "own" }] },
                        "repo_pull_requests": [
                            { "title": "one", "ci": { "status": "Success", "total": 2,
                                "checks": [{ "name": "a" }, { "name": "b" }] } },
                            { "title": "no checks" },
                        ],
                    },
                },
                { "id": "p2", "git_status": { "repo_pull_requests_from": "p1" } },
                { "id": "p3" },
            ],
        });
        strip_repo_pr_check_details(&mut state);
        let p1 = &state["projects"][0]["git_status"];
        assert_eq!(p1["repo_pull_requests"][0]["ci"]["checks"], serde_json::json!([]));
        assert_eq!(p1["repo_pull_requests"][0]["ci"]["total"], 2, "counts stay");
        assert!(p1["repo_pull_requests"][1].get("ci").is_none());
        assert_eq!(
            p1["ci_checks"]["checks"][0]["name"], "own",
            "a project's own checks keep their details"
        );
    }

    #[test]
    fn declared_windows_are_listed_in_connection_order() {
        let by_connection = HashMap::from([
            (7, vec![window("main"), window("abc")]),
            (3, vec![window("def")]),
        ]);
        let ids: Vec<String> = declared_windows(&by_connection)
            .into_iter()
            .map(|w| w.id)
            .collect();
        assert_eq!(ids, ["def", "main", "abc"]);
        assert!(declared_windows(&HashMap::new()).is_empty());
    }
}
