use serde::{Deserialize, Serialize};

/// Connection id of the implicit, trusted loopback connection the desktop
/// registers to its own local daemon in `--daemon-client` mode. It is not a
/// user-managed remote: it is auto-registered, never persisted to settings, and
/// hidden from the sidebar's REMOTE management section. Shared so the
/// registration site (`Okena::new`) and the sidebar filter agree on the marker.
pub const LOCAL_DAEMON_CONNECTION_ID: &str = "local-daemon";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LocalEndpoint {
    UnixSocket { path: String },
    NamedPipe { name: String },
}

/// Configuration for a single remote server connection.
/// Persisted in settings.json as part of `remote_connections`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteConnectionConfig {
    /// Stable UUID, unique across sessions
    pub id: String,
    /// User-friendly label (e.g. "Work Laptop")
    pub name: String,
    /// Hostname or IP address of the remote server
    pub host: String,
    /// Server port (typically 19100-19200)
    pub port: u16,
    /// Persisted bearer token (24h TTL on server side)
    #[serde(default)]
    pub saved_token: Option<String>,
    /// Unix timestamp when the token was obtained (for refresh scheduling)
    #[serde(default)]
    pub token_obtained_at: Option<i64>,
    /// Connect over TLS (https/wss). Default false for backward compatibility
    /// with existing plain-http connections.
    #[serde(default)]
    pub tls: bool,
    /// SHA-256 fingerprint (lowercase hex) of the server's TLS certificate,
    /// pinned on first connect (TOFU). When set, the client refuses any cert
    /// whose fingerprint differs — defeating an active MITM. `None` until the
    /// first successful TLS handshake captures it.
    #[serde(default)]
    pub pinned_cert_sha256: Option<String>,
    /// Same-host transport endpoint for the implicit local daemon connection.
    /// Remote user-managed connections leave this empty and use TCP host/port.
    #[serde(default)]
    pub local_endpoint: Option<LocalEndpoint>,
    /// Set on a machine okena joined over SSH: its destination, the box's
    /// daemon port, and whether it is reached through a tunnel the local
    /// daemon keeps (`host:port` is then the tunnel's near end) or directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<okena_core::machines::SshMachine>,
    /// Share this machine through that connection's daemon: keep a relay
    /// link to it, so clients that reach that daemon reach this one through
    /// it (`docs/reference/remote.md` § Reaching a machine through another).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub share_through: bool,
}

/// Id prefix of a connection a hub saved to call back a machine that shares
/// itself through it (`docs/reference/remote.md` § Calling back). The rest of
/// the id is the name the machine linked with.
pub const CALL_BACK_ID_PREFIX: &str = "relay-";

impl RemoteConnectionConfig {
    /// The connection a hub keeps to call back the linked machine `name`, at
    /// `host:port` (its relay port on the hub itself).
    pub fn call_back(
        name: &str,
        host: String,
        port: u16,
        token: String,
        obtained_at: i64,
        tls: bool,
        pinned_cert_sha256: Option<String>,
    ) -> Self {
        Self {
            id: format!("{CALL_BACK_ID_PREFIX}{name}"),
            name: name.to_string(),
            host,
            port,
            saved_token: Some(token),
            token_obtained_at: Some(obtained_at),
            tls,
            pinned_cert_sha256,
            local_endpoint: None,
            ssh: None,
            share_through: false,
        }
    }

    /// The name of the linked machine this connection calls back, if it is
    /// one a hub saved for that ([`Self::call_back`]).
    pub fn call_back_of(&self) -> Option<&str> {
        self.id
            .strip_prefix(CALL_BACK_ID_PREFIX)
            .filter(|name| !name.is_empty())
    }

    /// `http://host:port` or `https://host:port` depending on `tls`.
    pub fn base_url(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{}://{}:{}", scheme, self.host, self.port)
    }

    /// `ws://host:port/v1/stream` or `wss://…` depending on `tls`.
    pub fn ws_url(&self) -> String {
        let scheme = if self.tls { "wss" } else { "ws" };
        format!("{}://{}:{}/v1/stream", scheme, self.host, self.port)
    }

    pub fn http_origin(&self) -> String {
        match &self.local_endpoint {
            Some(LocalEndpoint::UnixSocket { .. }) => "http://okena.local".to_string(),
            _ => self.base_url(),
        }
    }

    pub fn http_url(&self, path: &str) -> String {
        format!("{}{}", self.http_origin(), path)
    }

    pub fn display_endpoint(&self) -> String {
        match &self.local_endpoint {
            Some(LocalEndpoint::UnixSocket { path }) => format!("unix:{path}"),
            Some(LocalEndpoint::NamedPipe { name }) => format!("pipe:{name}"),
            None => format!("{}:{}", self.host, self.port),
        }
    }

    pub fn is_trusted_local_transport(&self) -> bool {
        matches!(self.local_endpoint, Some(LocalEndpoint::UnixSocket { .. }))
    }

    /// Bearer token to send on requests. Same-user Unix socket connections are
    /// trusted by transport and use an empty token only to satisfy client flows
    /// that carry a token string alongside remote actions.
    pub fn effective_auth_token(&self) -> Option<String> {
        self.saved_token
            .clone()
            .or_else(|| self.is_trusted_local_transport().then(String::new))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_back_connection_names_the_machine_it_calls() {
        let c = RemoteConnectionConfig::call_back(
            "laptop",
            "127.0.0.1".into(),
            44101,
            "tok".into(),
            1_700_000_000,
            true,
            Some("ab".into()),
        );
        assert_eq!(c.id, "relay-laptop");
        assert_eq!(c.call_back_of(), Some("laptop"));
        assert_eq!(c.base_url(), "https://127.0.0.1:44101");
        // Round-trips through settings.json as an ordinary connection.
        let back: RemoteConnectionConfig =
            serde_json::from_value(serde_json::to_value(&c).unwrap()).unwrap();
        assert_eq!(back.call_back_of(), Some("laptop"));

        let saved: RemoteConnectionConfig = serde_json::from_value(serde_json::json!({
            "id": "6f1c0d2e-uuid", "name": "devbox", "host": "devbox", "port": 44100,
        }))
        .unwrap();
        assert_eq!(saved.call_back_of(), None);
        let bare: RemoteConnectionConfig = serde_json::from_value(serde_json::json!({
            "id": "relay-", "name": "x", "host": "x", "port": 1,
        }))
        .unwrap();
        assert_eq!(bare.call_back_of(), None);
    }
}
