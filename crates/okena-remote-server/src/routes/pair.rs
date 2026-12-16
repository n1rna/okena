use crate::auth::{PairError, TOKEN_TTL_SECS};
use crate::routes::{AppState, PeerInfo};
use crate::types::{LinkedMachine, PairRequest, PairResponse};
use axum::Json;
use axum::extract::{ConnectInfo, Extension, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use std::net::SocketAddr;

/// `?linked=1` on `POST /v1/pair`. A query parameter, not a body field:
/// older daemons reject unknown body fields but ignore unknown parameters.
#[derive(Debug, Default, serde::Deserialize)]
pub struct PairQuery {
    #[serde(default)]
    linked: Option<String>,
}

impl PairQuery {
    fn linked(&self) -> bool {
        matches!(self.linked.as_deref(), Some("1" | "true" | "yes"))
    }
}

/// How long the pairing waits for each linked machine's code.
const LINKED_CODE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// The host the client reached this daemon by, from its `Host` header:
/// `box:44100` → `box`, `[::1]:44100` → `::1`.
fn request_host(headers: &HeaderMap) -> Option<String> {
    let host = headers.get(axum::http::header::HOST)?.to_str().ok()?.trim();
    let host = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next()?
    } else {
        host.rsplit_once(':').map_or(host, |(h, _)| h)
    };
    (!host.is_empty()).then(|| host.to_string())
}

/// A pairing code from every machine linked to this daemon's relay: the
/// device reaches each at the host it used for this daemon, on the machine's
/// relay port. The machine's certificate is pinned on first use, end to end.
async fn relayed_machines(state: &AppState, host: Option<String>) -> Vec<LinkedMachine> {
    let Some(host) = host else {
        return Vec::new();
    };
    let linked: Vec<_> = state
        .relay
        .machines()
        .into_iter()
        .filter(|m| m.connected)
        .collect();
    let asks = linked.iter().map(|machine| {
        let host = host.clone();
        async move {
            match state.relay.pair_code(&machine.name).await {
                Ok(code) => Some(LinkedMachine {
                    name: machine.name.clone(),
                    host,
                    port: machine.port,
                    code: code.code,
                    expires_in: code.expires_in,
                    fingerprint: None,
                }),
                Err(e) => {
                    log::info!(
                        "Pairing: no code from relayed {} for the new device: {e}",
                        machine.name
                    );
                    None
                }
            }
        }
    });
    futures::future::join_all(asks)
        .await
        .into_iter()
        .flatten()
        .collect()
}

/// A pairing code from every machine a device can reach that this daemon has
/// a token for. Machines that do not answer in time are left out.
async fn linked_machines() -> Vec<LinkedMachine> {
    let connections =
        tokio::task::spawn_blocking(|| okena_workspace::settings::load_settings().remote_connections)
            .await
            .unwrap_or_default();
    let wanted: Vec<_> = connections
        .into_iter()
        .filter(|c| c.saved_token.as_deref().is_some_and(|t| !t.is_empty()))
        .filter(|c| okena_transport::pair_code::shareable_address(c).is_some())
        .collect();
    let asks = wanted.iter().map(|config| async move {
        match okena_transport::pair_code::request_code(config, LINKED_CODE_TIMEOUT).await {
            Ok(code) => Some(LinkedMachine {
                name: config.name.clone(),
                host: config.host.clone(),
                port: config.port,
                code: code.code,
                expires_in: code.expires_in,
                fingerprint: code.fingerprint,
            }),
            Err(e) => {
                log::info!("Pairing: no code from {} for the new device: {e}", config.name);
                None
            }
        }
    });
    futures::future::join_all(asks)
        .await
        .into_iter()
        .flatten()
        .collect()
}

pub async fn post_pair(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Query(query): Query<PairQuery>,
    headers: HeaderMap,
    Json(req): Json<PairRequest>,
) -> impl IntoResponse {
    match state.auth_store.try_pair(&req.code, addr.ip()) {
        Ok(token) => {
            let machines = if query.linked() {
                let (mut saved, relayed) = futures::join!(
                    linked_machines(),
                    relayed_machines(&state, request_host(&headers))
                );
                saved.extend(relayed);
                saved
            } else {
                Vec::new()
            };
            #[allow(
                clippy::unwrap_used,
                reason = "PairResponse is an internal type — serialization is infallible"
            )]
            let body = serde_json::to_value(PairResponse {
                token,
                expires_in: TOKEN_TTL_SECS,
                machines,
            })
            .unwrap();
            (StatusCode::OK, Json(body)).into_response()
        }
        Err(PairError::RateLimited) => {
            // 300ms delay after rate-limited attempt
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            (
                StatusCode::TOO_MANY_REQUESTS,
                Json(serde_json::json!({"error": "rate limited"})),
            )
                .into_response()
        }
        Err(PairError::InvalidCode) => {
            // 300ms delay after failed attempt
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            (
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({"error": "invalid or expired code"})),
            )
                .into_response()
        }
    }
}

/// A fresh pairing code. Behind the auth middleware, so the caller is this
/// machine's own user or holds a token: a paired device or a daemon that
/// joined this machine may pair another device, which gives it nothing it
/// does not have already (a token opens terminals here).
pub async fn post_pair_code(State(state): State<AppState>) -> impl IntoResponse {
    let code = state.auth_store.generate_fresh_code();
    Json(serde_json::json!({
        "code": code,
        "expires_in": state.auth_store.code_remaining_secs(),
    }))
    .into_response()
}

pub async fn delete_pair_code(
    Extension(peer): Extension<PeerInfo>,
    State(state): State<AppState>,
) -> StatusCode {
    if !peer.is_local_trusted() {
        return StatusCode::FORBIDDEN;
    }

    state.auth_store.invalidate_code();
    StatusCode::NO_CONTENT
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(value: &str) -> Option<String> {
        let mut headers = HeaderMap::new();
        headers.insert(axum::http::header::HOST, value.parse().expect("header"));
        request_host(&headers)
    }

    #[test]
    fn the_request_host_drops_its_port() {
        assert_eq!(host("box.example:44100").as_deref(), Some("box.example"));
        assert_eq!(host("box.example").as_deref(), Some("box.example"));
        assert_eq!(host("[::1]:44100").as_deref(), Some("::1"));
        assert_eq!(host("10.0.0.2:19100").as_deref(), Some("10.0.0.2"));
    }

    #[test]
    fn only_the_linked_flag_asks_for_other_machines() {
        let ask = |v: Option<&str>| PairQuery { linked: v.map(str::to_string) }.linked();
        assert!(ask(Some("1")));
        assert!(ask(Some("true")));
        assert!(!ask(None));
        assert!(!ask(Some("0")));
    }
}
