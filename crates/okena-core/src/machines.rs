//! Machines joined over SSH: what a `remote_connections` entry records about
//! the SSH side, and the wire shapes of the `Machine*` actions.
//!
//! The local daemon does the joining and keeps the tunnels
//! (`okena-daemon-core/src/machines/`); see `docs/reference/remote.md`
//! § Machines over SSH.

use serde::{Deserialize, Serialize};

/// The repository a join builds okena from when neither the request nor
/// `settings.machines.repo_url` names one.
pub const DEFAULT_REPO_URL: &str = "https://github.com/n1rna/okena";

/// `settings.machines`: how this machine joins others over SSH.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachinesSettings {
    /// The repository a join clones and builds on the box, at this build's
    /// commit. Unset is [`DEFAULT_REPO_URL`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
}

impl MachinesSettings {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// The repository to build from: `requested`, else the setting, else the
    /// default. Blank counts as unset.
    pub fn repo_url(&self, requested: Option<&str>) -> String {
        requested
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(self
                .repo_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()))
            .unwrap_or(DEFAULT_REPO_URL)
            .to_string()
    }
}

/// The SSH side of a remote connection okena joined over SSH.
///
/// Stored on the connection (`RemoteConnectionConfig::ssh`). With the default
/// [`MachineReach::Tunnel`], the connection's `host:port` is
/// `127.0.0.1:<local port>`, the near end of a tunnel the local daemon keeps
/// to `remote_port` on the box.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshMachine {
    /// What `ssh` is given: `user@host`, or an alias from `~/.ssh/config`.
    pub destination: String,
    /// The loopback port the box's daemon listens on.
    pub remote_port: u16,
    #[serde(default)]
    pub reach: MachineReach,
}

/// How the desktop reaches a machine joined over SSH.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineReach {
    /// Through an `ssh -L` tunnel the local daemon keeps up.
    #[default]
    Tunnel,
    /// The connection's own `host:port` (a box on a tailnet). No tunnel.
    Direct,
}

/// The steps of a join, in the order they run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinStepId {
    /// OS, arch, tools, free disk, the installed okena.
    Probe,
    /// Build okena on the box, or keep an install of the same commit.
    Install,
    /// Write `~/.okena/run.sh` and start the daemon.
    Run,
    /// Open the tunnel to the box's daemon.
    Reach,
    /// Get a token from the box and save the connection.
    Pair,
}

impl JoinStepId {
    pub const ALL: [JoinStepId; 5] = [
        JoinStepId::Probe,
        JoinStepId::Install,
        JoinStepId::Run,
        JoinStepId::Reach,
        JoinStepId::Pair,
    ];

    /// What a person reads in a step list.
    pub const fn label(self) -> &'static str {
        match self {
            JoinStepId::Probe => "Probe",
            JoinStepId::Install => "Install",
            JoinStepId::Run => "Run",
            JoinStepId::Reach => "Reach",
            JoinStepId::Pair => "Pair",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinStepState {
    Pending,
    Running,
    Done,
    Failed,
}

/// One step of a join and what it printed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinStep {
    pub id: JoinStepId,
    pub state: JoinStepState,
    /// One line saying how the step ended ("reused 1a2b3c4", "port 44100").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Progress lines, oldest first; the oldest are dropped past a few hundred.
    #[serde(default)]
    pub log: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinState {
    Running,
    Done,
    Failed,
}

/// What `MachineJoinStatus` replies: a join in progress or finished.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineJob {
    pub id: String,
    pub destination: String,
    /// The connection's name.
    pub name: String,
    pub state: JoinState,
    pub steps: Vec<JoinStep>,
    /// Why it failed, in one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The saved connection, once paired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    /// The `machine-setup` brief, rendered once the join is done: the goal of
    /// the optional agent that finishes the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_brief: Option<String>,
}

/// A tunnel's state, as `MachineList` reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TunnelState {
    /// `ssh` is starting; the local port does not answer yet.
    Starting,
    Up,
    /// `ssh` exited; it is started again in `retry_in_secs`.
    Down {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        retry_in_secs: u64,
    },
    /// The connection is reached directly; there is no tunnel.
    Direct,
}

/// One machine joined over SSH, as `MachineList` replies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineInfo {
    pub name: String,
    pub connection_id: String,
    pub destination: String,
    pub reach: MachineReach,
    /// The connection's `host:port`: the tunnel's near end, or the box.
    pub host: String,
    pub port: u16,
    pub remote_port: u16,
    pub tunnel: TunnelState,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reach_defaults_to_a_tunnel_when_absent() {
        let m: SshMachine =
            serde_json::from_str(r#"{"destination":"box","remote_port":44100}"#).unwrap();
        assert_eq!(m.reach, MachineReach::Tunnel);
        let m: SshMachine =
            serde_json::from_str(r#"{"destination":"box","remote_port":44100,"reach":"direct"}"#)
                .unwrap();
        assert_eq!(m.reach, MachineReach::Direct);
    }

    #[test]
    fn repo_url_prefers_the_request_then_the_setting() {
        let unset = MachinesSettings::default();
        assert_eq!(unset.repo_url(None), DEFAULT_REPO_URL);
        assert_eq!(unset.repo_url(Some("  ")), DEFAULT_REPO_URL);
        let set = MachinesSettings {
            repo_url: Some("https://example.com/fork".into()),
        };
        assert_eq!(set.repo_url(None), "https://example.com/fork");
        assert_eq!(set.repo_url(Some("git@h:x/y")), "git@h:x/y");
    }

    #[test]
    fn tunnel_state_is_tagged() {
        let v = serde_json::to_value(TunnelState::Down {
            error: None,
            retry_in_secs: 4,
        })
        .unwrap();
        assert_eq!(v, serde_json::json!({"state": "down", "retry_in_secs": 4}));
    }
}

/// A machine a device can be paired with through a daemon.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairTarget {
    pub id: String,
    pub name: String,
    /// `host:port` another device can use, when there is one.
    pub address: Option<String>,
    /// Whether this machine is reached through it too (`share_through`).
    #[serde(default)]
    pub shared: bool,
}

/// A code from one machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachinePairCode {
    pub machine: String,
    pub code: String,
    pub expires_in: u64,
    pub address: Option<String>,
    /// The certificate pin a daemon saved for the machine, for the device
    /// to check against; none when it was reached without TLS.
    pub fingerprint: Option<String>,
}

