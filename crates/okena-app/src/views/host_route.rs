//! Which daemon an agent start goes to.
//!
//! Starting work, an agent session or a sub-task's agent creates worktrees and
//! terminals in the daemon that receives the action, so it has to go to the
//! daemon that owns the projects picked: the local one for this machine's
//! projects, a remote one (a devbox, say) for that machine's. The harness
//! panes and the New Agent dialog hold the local daemon's client; this module
//! swaps it for the owning connection's when the projects live elsewhere.

use gpui::{App, Global, WeakEntity};
use okena_transport::remote_action::RemoteActionClient;

use crate::remote_client::manager::RemoteConnectionManager;

/// The connection manager, reachable from views that were handed only the
/// local daemon's client.
pub(crate) struct HostRoutes(pub(crate) WeakEntity<RemoteConnectionManager>);

impl Global for HostRoutes {}

/// The connection a client-side id belongs to: `remote:<connection>:<id>`.
/// `None` for an id without that prefix.
pub(crate) fn connection_of(id: &str) -> Option<&str> {
    let rest = id.strip_prefix("remote:")?;
    let (connection, inner) = rest.rsplit_once(':')?;
    (!connection.is_empty() && !inner.is_empty()).then_some(connection)
}

/// The one connection every project in `ids` lives on; an id without a
/// prefix counts as `fallback`'s. Projects on more than one machine are
/// refused: a single start makes its worktrees in one daemon.
pub(crate) fn host_of(ids: &[String], fallback: &str) -> Result<String, String> {
    let mut hosts: Vec<&str> = ids
        .iter()
        .map(|id| connection_of(id).unwrap_or(fallback))
        .collect();
    hosts.sort_unstable();
    hosts.dedup();
    match hosts.as_slice() {
        [] => Ok(fallback.to_string()),
        [one] => Ok((*one).to_string()),
        _ => Err(
            "Those projects are on different machines; start the work on one machine at a time"
                .to_string(),
        ),
    }
}

/// The client to send a start for `project_ids` to, and those ids as that
/// daemon knows them (without the client-side prefix).
pub(crate) fn route(
    local: &RemoteActionClient,
    project_ids: &[String],
    cx: &App,
) -> Result<(RemoteActionClient, Vec<String>), String> {
    let host = host_of(project_ids, local.connection_id())?;
    let client = if host == local.connection_id() {
        local.clone()
    } else {
        client_for(&host, cx)?
    };
    let ids = project_ids
        .iter()
        .map(|id| okena_transport::client::strip_prefix(id, client.connection_id()))
        .collect();
    Ok((client, ids))
}

/// What to call the machine behind `connection_id` in a launcher.
pub(crate) fn host_name(connection_id: &str, cx: &App) -> String {
    if connection_id == okena_transport::client::LOCAL_DAEMON_CONNECTION_ID {
        return "This machine".to_string();
    }
    cx.try_global::<HostRoutes>()
        .and_then(|routes| routes.0.upgrade())
        .and_then(|manager| {
            manager
                .read(cx)
                .connections()
                .into_iter()
                .find(|(config, _, _)| config.id == connection_id)
                .map(|(config, _, _)| config.name.clone())
        })
        .unwrap_or_else(|| connection_id.to_string())
}

/// A machine connected now, this one included: where an agent session can
/// run or be moved to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Machine {
    pub connection_id: String,
    pub name: String,
    /// What every machine calls it (`StateResponse::machine_id`); `None`
    /// from a daemon that predates it.
    pub machine_id: Option<String>,
}

/// Every machine connected now, this one first, then the others by name.
pub(crate) fn connected_machines(cx: &App) -> Vec<Machine> {
    let Some(manager) = cx
        .try_global::<HostRoutes>()
        .and_then(|routes| routes.0.upgrade())
    else {
        return Vec::new();
    };
    let local = okena_transport::client::LOCAL_DAEMON_CONNECTION_ID;
    let mut machines: Vec<Machine> = manager
        .read(cx)
        .connections()
        .into_iter()
        .filter(|(_, status, _)| {
            matches!(status, okena_transport::client::ConnectionStatus::Connected)
        })
        .map(|(config, _, state)| Machine {
            connection_id: config.id.clone(),
            name: if config.id == local {
                "This machine".to_string()
            } else {
                config.name.clone()
            },
            machine_id: state.and_then(|s| s.machine_id.clone()),
        })
        .collect();
    machines.sort_by(|a, b| {
        (a.connection_id != local, &a.name).cmp(&(b.connection_id != local, &b.name))
    });
    machines
}

/// The remote machines connected now, as (connection id, name): where a
/// session on this machine can be moved to.
pub(crate) fn connected_remotes(cx: &App) -> Vec<(String, String)> {
    let Some(manager) = cx
        .try_global::<HostRoutes>()
        .and_then(|routes| routes.0.upgrade())
    else {
        return Vec::new();
    };
    let mut remotes: Vec<(String, String)> = manager
        .read(cx)
        .connections()
        .into_iter()
        .filter(|(config, status, _)| {
            config.id != okena_transport::client::LOCAL_DAEMON_CONNECTION_ID
                && matches!(status, okena_transport::client::ConnectionStatus::Connected)
        })
        .map(|(config, _, _)| (config.id.clone(), config.name.clone()))
        .collect();
    remotes.sort_by(|a, b| a.1.cmp(&b.1));
    remotes
}

/// The client for `connection_id`: `local` itself when it is that
/// connection, else one built from the connection manager.
pub(crate) fn client_for_host(
    local: &RemoteActionClient,
    connection_id: &str,
    cx: &App,
) -> Result<RemoteActionClient, String> {
    if connection_id == local.connection_id() {
        Ok(local.clone())
    } else {
        client_for(connection_id, cx)
    }
}

/// Where a machine's web client is served, and the endpoint to ask it for a
/// pairing code. `None` for a machine with no connection here.
pub(crate) fn web_ui_of(
    connection_id: &str,
    cx: &App,
) -> Option<(String, okena_remote_server::local::DaemonEndpoint)> {
    let manager = cx.try_global::<HostRoutes>()?.0.upgrade()?;
    let manager = manager.read(cx);
    let config = manager
        .connections()
        .into_iter()
        .find(|(config, _, _)| config.id == connection_id)
        .map(|(config, _, _)| config.clone())?;
    let endpoint = okena_remote_server::local::DaemonEndpoint {
        host: config.host.clone(),
        port: config.port,
        token: config.effective_auth_token()?,
        local_endpoint: config.local_endpoint.clone(),
    };
    Some((config.base_url(), endpoint))
}

/// The address to open for a machine's web client: with a pairing code in
/// the fragment when the machine gave one, so the page signs itself in.
pub(crate) fn web_ui_link(base: &str, code: Option<&str>) -> String {
    match code {
        Some(code) => format!("{base}/#pair={code}"),
        None => format!("{base}/"),
    }
}

/// A client for the connection `connection_id`, with its current token.
fn client_for(connection_id: &str, cx: &App) -> Result<RemoteActionClient, String> {
    let manager = cx
        .try_global::<HostRoutes>()
        .and_then(|routes| routes.0.upgrade())
        .ok_or_else(|| "Remote connections are unavailable".to_string())?;
    let manager = manager.read(cx);
    let config = manager
        .connections()
        .into_iter()
        .find(|(config, _, _)| config.id == connection_id)
        .map(|(config, _, _)| config.clone())
        .ok_or_else(|| format!("No connection {connection_id} to start the work on"))?;
    let token = config
        .effective_auth_token()
        .ok_or_else(|| format!("{} is not paired", config.name))?;
    Ok(RemoteActionClient::new(config, token))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_web_link_carries_its_pairing_code_in_the_fragment() {
        assert_eq!(
            web_ui_link("http://127.0.0.1:19100", Some("ABCD-2345")),
            "http://127.0.0.1:19100/#pair=ABCD-2345"
        );
        assert_eq!(web_ui_link("https://box:44100", None), "https://box:44100/");
    }

    #[test]
    fn an_id_names_its_connection() {
        assert_eq!(connection_of("remote:devbox:p1"), Some("devbox"));
        assert_eq!(connection_of("p1"), None);
        assert_eq!(connection_of("remote::p1"), None);
        assert_eq!(connection_of("remote:devbox:"), None);
    }

    #[test]
    fn projects_on_one_machine_go_to_it() {
        let picked = ids(&["remote:devbox:a", "remote:devbox:b"]);
        assert_eq!(host_of(&picked, "local").unwrap(), "devbox");
    }

    #[test]
    fn no_projects_or_bare_ids_stay_local() {
        assert_eq!(host_of(&[], "local").unwrap(), "local");
        assert_eq!(host_of(&ids(&["a"]), "local").unwrap(), "local");
        assert_eq!(
            host_of(&ids(&["a", "remote:local:b"]), "local").unwrap(),
            "local"
        );
    }

    #[test]
    fn projects_on_two_machines_are_refused() {
        let picked = ids(&["remote:local:a", "remote:devbox:b"]);
        assert!(host_of(&picked, "local").is_err());
    }
}
