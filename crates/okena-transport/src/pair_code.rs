//! Pairing a new device with a machine a daemon is connected to.
//!
//! A daemon holds a token for every saved connection, so it can ask that
//! machine for a pairing code (`POST /v1/pair-code`) — no shell on the box
//! needed. The device then pairs with the machine itself and gets its own
//! token and certificate pin; the daemon never hands out its own token.

use std::time::Duration;

use okena_core::machines::{MachinePairCode, MachineReach, PairTarget};
use crate::RemoteConnectionConfig;
use serde::Deserialize;

/// How long one request for a code may take, by default.
pub const PAIR_CODE_TIMEOUT: Duration = Duration::from_secs(15);

/// The address another device reaches `c` at: none for a tunnel's near end
/// or anything else on this machine's loopback.
pub fn shareable_address(c: &RemoteConnectionConfig) -> Option<String> {
    if c.local_endpoint.is_some() {
        return None;
    }
    if c
        .ssh
        .as_ref()
        .is_some_and(|s| s.reach == MachineReach::Tunnel)
    {
        return None;
    }
    let host = c.host.trim();
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified());
    if host.is_empty() || loopback {
        return None;
    }
    Some(format!("{host}:{}", c.port))
}

/// The connections a device can be paired with: those with a saved token.
pub fn targets(connections: &[RemoteConnectionConfig]) -> Vec<PairTarget> {
    connections
        .iter()
        .filter(|c| c.local_endpoint.is_none())
        .filter(|c| c.saved_token.as_deref().is_some_and(|t| !t.is_empty()))
        .map(|c| PairTarget {
            id: c.id.clone(),
            name: c.name.clone(),
            address: shareable_address(c),
            shared: c.share_through,
        })
        .collect()
}

/// The connection called `wanted` (its id, or its name in any case).
pub fn find<'a>(
    connections: &'a [RemoteConnectionConfig],
    wanted: &str,
) -> Option<&'a RemoteConnectionConfig> {
    let wanted = wanted.trim();
    connections
        .iter()
        .filter(|c| c.local_endpoint.is_none())
        .find(|c| c.id == wanted)
        .or_else(|| {
            connections
                .iter()
                .filter(|c| c.local_endpoint.is_none())
                .find(|c| c.name.eq_ignore_ascii_case(wanted))
        })
}

#[derive(Deserialize)]
struct CodeReply {
    code: String,
    expires_in: u64,
}

/// Ask `config`'s machine for a pairing code, waiting at most `timeout` per
/// try.
///
/// A connection saved without TLS is tried over HTTPS first, as the client
/// connects, so a machine that turned TLS on since is still reached.
pub async fn request_code(
    config: &RemoteConnectionConfig,
    timeout: Duration,
) -> Result<MachinePairCode, String> {
    let token = config
        .saved_token
        .clone()
        .filter(|t| !t.is_empty())
        .ok_or_else(|| format!("{} is not paired: connect to it first", config.name))?;
    let attempts: &[bool] = if config.tls { &[true] } else { &[true, false] };
    let mut last = String::new();
    for &tls in attempts {
        let mut try_config = config.clone();
        try_config.tls = tls;
        match request_once(&try_config, &token, timeout).await {
            Ok(reply) => {
                return Ok(MachinePairCode {
                    machine: config.name.clone(),
                    code: reply.code,
                    expires_in: reply.expires_in,
                    address: shareable_address(config),
                    fingerprint: config.pinned_cert_sha256.clone(),
                });
            }
            Err(Failure::Refused(message)) => return Err(message),
            Err(Failure::Unreachable(message)) => last = message,
        }
    }
    Err(format!("could not reach {}: {last}", config.name))
}

enum Failure {
    /// The machine answered and said no: trying another scheme won't help.
    Refused(String),
    /// Nothing usable came back.
    Unreachable(String),
}

async fn request_once(
    config: &RemoteConnectionConfig,
    token: &str,
    timeout: Duration,
) -> Result<CodeReply, Failure> {
    let client = crate::tls::build_reqwest_client(
        config.tls,
        config.pinned_cert_sha256.clone(),
        crate::tls::new_observed(),
    )
    .map_err(Failure::Unreachable)?;
    let response = client
        .post(config.http_url("/v1/pair-code"))
        .bearer_auth(token)
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| Failure::Unreachable(e.to_string()))?;
    let status = response.status();
    if status.as_u16() == 403 {
        return Err(Failure::Refused(format!(
            "{} hands out pairing codes only to its own machine: update okena there to 0.15 or newer",
            config.name
        )));
    }
    if status.as_u16() == 401 {
        return Err(Failure::Refused(format!(
            "{} no longer accepts this machine's token: pair with it again",
            config.name
        )));
    }
    if !status.is_success() {
        return Err(Failure::Refused(format!(
            "{} answered HTTP {status}: {}",
            config.name,
            response.text().await.unwrap_or_default()
        )));
    }
    response
        .json::<CodeReply>()
        .await
        .map_err(|e| Failure::Refused(format!("{} sent an unexpected answer: {e}", config.name)))
}

/// Why refreshing a saved token failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefreshFailure {
    /// The machine answered 401: it no longer takes this token.
    Rejected,
    /// Nothing usable came back.
    Failed(String),
}

/// Exchange `config`'s saved token for a new one (`POST /v1/refresh`). The
/// old token stays valid until its own expiry. A connection saved without
/// TLS is tried over HTTPS first, as [`request_code`] does.
pub async fn refresh_token(
    config: &RemoteConnectionConfig,
    timeout: Duration,
) -> Result<String, RefreshFailure> {
    let token = config
        .saved_token
        .clone()
        .filter(|t| !t.is_empty())
        .ok_or_else(|| RefreshFailure::Failed(format!("{} is not paired", config.name)))?;
    #[derive(Deserialize)]
    struct Refreshed {
        token: String,
    }
    let attempts: &[bool] = if config.tls { &[true] } else { &[true, false] };
    let mut last = String::new();
    for &tls in attempts {
        let mut try_config = config.clone();
        try_config.tls = tls;
        let client = crate::tls::build_reqwest_client(
            tls,
            config.pinned_cert_sha256.clone(),
            crate::tls::new_observed(),
        )
        .map_err(RefreshFailure::Failed)?;
        let response = match client
            .post(try_config.http_url("/v1/refresh"))
            .bearer_auth(&token)
            .timeout(timeout)
            .send()
            .await
        {
            Ok(response) => response,
            Err(e) => {
                last = e.to_string();
                continue;
            }
        };
        let status = response.status();
        if status.as_u16() == 401 {
            return Err(RefreshFailure::Rejected);
        }
        if !status.is_success() {
            return Err(RefreshFailure::Failed(format!(
                "{} answered HTTP {status}",
                config.name
            )));
        }
        return response
            .json::<Refreshed>()
            .await
            .map(|r| r.token)
            .map_err(|e| {
                RefreshFailure::Failed(format!("{} sent an unexpected answer: {e}", config.name))
            });
    }
    Err(RefreshFailure::Failed(format!(
        "could not reach {}: {last}",
        config.name
    )))
}

/// What pairing with a machine directly gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairedMachine {
    pub token: String,
    /// The certificate it presented; none when it was paired over plain HTTP.
    pub fingerprint: Option<String>,
    pub tls: bool,
}

/// Pair with the machine at `host:port` using `code`, as a device does with
/// the codes a linked pairing listed (`LinkedMachine`).
///
/// HTTPS first. With `fingerprint` (the pin the listing daemon saved) the
/// certificate must match it and there is no fallback; without one the
/// first certificate is accepted and recorded, and plain HTTP is tried when
/// HTTPS cannot be reached at all.
pub async fn pair_with_code(
    host: &str,
    port: u16,
    code: &str,
    fingerprint: Option<String>,
) -> Result<PairedMachine, String> {
    let attempts: &[bool] = if fingerprint.is_some() {
        &[true]
    } else {
        &[true, false]
    };
    let mut last = String::new();
    for &tls in attempts {
        let observed = crate::tls::new_observed();
        let client = crate::tls::build_reqwest_client(tls, fingerprint.clone(), observed.clone())?;
        let scheme = if tls { "https" } else { "http" };
        let sent = client
            .post(format!("{scheme}://{host}:{port}/v1/pair"))
            .json(&serde_json::json!({ "code": code }))
            .timeout(Duration::from_secs(15))
            .send()
            .await;
        let response = match sent {
            Ok(response) => response,
            Err(e) => {
                last = e.to_string();
                continue;
            }
        };
        let status = response.status();
        if !status.is_success() {
            return Err(format!(
                "{host} refused the code: HTTP {status} {}",
                response.text().await.unwrap_or_default()
            ));
        }
        #[derive(Deserialize)]
        struct Paired {
            token: String,
        }
        let paired: Paired = response
            .json()
            .await
            .map_err(|e| format!("{host} sent an unexpected answer: {e}"))?;
        let presented = observed.lock().ok().and_then(|slot| slot.clone());
        return Ok(PairedMachine {
            token: paired.token,
            fingerprint: if tls { presented } else { None },
            tls,
        });
    }
    Err(format!("could not reach {host}:{port}: {last}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use okena_core::machines::SshMachine;

    fn conn(name: &str, host: &str, token: Option<&str>) -> RemoteConnectionConfig {
        RemoteConnectionConfig {
            id: format!("id-{name}"),
            name: name.into(),
            host: host.into(),
            port: 44100,
            saved_token: token.map(str::to_string),
            token_obtained_at: None,
            tls: false,
            pinned_cert_sha256: None,
            local_endpoint: None,
            ssh: None,
            share_through: false,
        }
    }

    #[test]
    fn a_target_needs_a_token_and_shares_only_a_reachable_address() {
        let mut tunnel = conn("tunnelled", "127.0.0.1", Some("t"));
        tunnel.ssh = Some(SshMachine {
            destination: "me@box".into(),
            remote_port: 19100,
            reach: MachineReach::Tunnel,
        });
        let list = targets(&[
            conn("box", "box.example", Some("t")),
            conn("unpaired", "other.example", None),
            tunnel,
        ]);
        assert_eq!(
            list,
            vec![
                PairTarget {
                    id: "id-box".into(),
                    name: "box".into(),
                    address: Some("box.example:44100".into()),
                    shared: false,
                },
                PairTarget {
                    id: "id-tunnelled".into(),
                    name: "tunnelled".into(),
                    address: None,
                    shared: false,
                },
            ]
        );
    }

    #[test]
    fn a_machine_is_found_by_id_or_by_name_in_any_case() {
        let list = [conn("Box", "box.example", Some("t"))];
        assert_eq!(find(&list, "id-Box").map(|c| c.name.as_str()), Some("Box"));
        assert_eq!(find(&list, " box ").map(|c| c.name.as_str()), Some("Box"));
        assert!(find(&list, "other").is_none());
    }

    #[tokio::test]
    async fn an_unpaired_machine_is_refused_before_any_request() {
        let err = request_code(&conn("box", "box.example", None), PAIR_CODE_TIMEOUT)
            .await
            .unwrap_err();
        assert!(err.contains("not paired"), "{err}");
    }
}
