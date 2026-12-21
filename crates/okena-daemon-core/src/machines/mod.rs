//! Machines joined over SSH (`docs/reference/remote.md` § Machines over SSH).
//!
//! The local daemon does the joining, since it has the user's SSH keys: it
//! probes the box, installs `okena-daemon` there from source at this build's
//! commit (or keeps an install of it), runs it on a loopback port, tunnels to
//! it and pairs, then saves a `remote_connections` entry that records the SSH
//! side. It then keeps a tunnel up to every such machine, from start-up on.
//!
//! Every step runs the system `ssh` on the blocking pool with a timeout.
//! Answers the `Machine*` actions; set up by [`init`] in `daemon.rs`.
//!
//! [`setup`] is about this machine, not another: the checklist of what is
//! set up on it (`MachineSetupStatus`). So is [`setup_apply`]: it plans and
//! applies a setup file here, and writes this machine's own
//! (`MachineSetupApply`, `MachineSetupExport`). [`import_cmd_twr`] brings a
//! cmd-twr installation on this machine into okena (`MachineImport`): its
//! projects, worktrees, conversations and keys, not its automations.
//!
//! `call_back` pairs back with every machine that shares itself through
//! this daemon's relay, and keeps the tokens of all saved connections fresh.

mod call_back;
pub mod import_cmd_twr;
pub mod install;
mod join;
pub mod probe;
pub mod run;
pub mod setup;
pub mod setup_apply;
pub mod ssh;
pub mod tunnel;

use okena_transport::pair_code;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use okena_core::api::ActionRequest;
use okena_core::machines::{JoinState, MachineInfo, MachineJob, MachineReach, TunnelState};
use okena_transport::RemoteConnectionConfig;
use okena_workspace::persistence::AppSettings;
use okena_workspace::state::Workspace;
use parking_lot::Mutex;

/// The commit this daemon was built from (`build.rs`); empty when unknown.
pub const LOCAL_COMMIT: &str = env!("OKENA_SOURCE_COMMIT");

/// How often saved connections are read for tunnels to start or stop.
const RECONCILE_EVERY: Duration = Duration::from_secs(30);

/// Finished jobs kept for `MachineJoinStatus`.
const KEEP_JOBS: usize = 20;

struct Context {
    workspace: Arc<Mutex<Workspace>>,
    settings: Arc<Mutex<AppSettings>>,
    jobs: Mutex<Vec<Arc<Mutex<MachineJob>>>>,
    tunnels: tunnel::Tunnels,
    /// The daemon's own command loop, for applying a setup file.
    bridge: okena_remote_server::bridge::BridgeSender,
    /// Held while a setup file is applied: one at a time.
    applying: tokio::sync::Mutex<()>,
    /// Held while an import is applied: one at a time.
    importing: tokio::sync::Mutex<()>,
}

static CONTEXT: OnceLock<Context> = OnceLock::new();

/// Set up the module and start the tunnels of every saved machine. Needs a
/// tokio runtime.
pub fn init(
    workspace: Arc<Mutex<Workspace>>,
    settings: Arc<Mutex<AppSettings>>,
    bridge: okena_remote_server::bridge::BridgeSender,
) {
    let first = CONTEXT
        .set(Context {
            workspace,
            settings,
            jobs: Mutex::new(Vec::new()),
            tunnels: tunnel::Tunnels::default(),
            bridge,
            applying: tokio::sync::Mutex::new(()),
            importing: tokio::sync::Mutex::new(()),
        })
        .is_ok();
    if !first {
        return;
    }
    tokio::spawn(async {
        let _ = tokio::task::spawn_blocking(tunnel::end_leftovers).await;
        loop {
            reconcile().await;
            tokio::time::sleep(RECONCILE_EVERY).await;
        }
    });
    call_back::spawn();
}

/// The saved connections, read from disk: `remote_connections` are written
/// out of band, so the daemon's in-memory settings do not track them.
async fn saved_connections() -> Vec<RemoteConnectionConfig> {
    tokio::task::spawn_blocking(|| okena_workspace::settings::load_settings().remote_connections)
        .await
        .unwrap_or_default()
}

/// Bring the tunnels, and the relay links this machine shares itself over,
/// in line with the saved connections.
async fn reconcile() {
    let Some(ctx) = CONTEXT.get() else { return };
    let connections = saved_connections().await;
    ctx.tunnels.reconcile(&connections);
    if let Some(links) = okena_remote_server::relay::spoke_links() {
        links.reconcile(relay_targets(&connections));
    }
}

/// The hubs to keep relay links to: connections marked `share_through` that
/// have a token (`docs/reference/remote.md` § Reaching a machine through
/// another).
fn relay_targets(
    connections: &[RemoteConnectionConfig],
) -> Vec<okena_remote_server::relay::LinkTarget> {
    connections
        .iter()
        .filter_map(okena_remote_server::relay::LinkTarget::from_config)
        .collect()
}

/// Answer one of the `Machine*` actions.
pub async fn handle(action: ActionRequest) -> Result<serde_json::Value, String> {
    let ctx = CONTEXT
        .get()
        .ok_or("this daemon does not join machines yet")?;
    match action {
        ActionRequest::MachineJoin {
            destination,
            name,
            repo_url,
            reach,
        } => {
            let destination = destination.trim().to_string();
            ssh::valid_destination(&destination)?;
            let busy = ctx.jobs.lock().iter().any(|j| {
                let j = j.lock();
                j.state == JoinState::Running && j.destination == destination
            });
            if busy {
                return Err(format!("{destination} is being joined already"));
            }
            let repo_url = ctx.settings.lock().machines.repo_url(repo_url.as_deref());
            let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
            let job = join::new_job(&destination, name.clone());
            let id = job.lock().id.clone();
            {
                let mut jobs = ctx.jobs.lock();
                jobs.push(job.clone());
                while jobs.len() > KEEP_JOBS {
                    let Some(at) = jobs
                        .iter()
                        .position(|j| j.lock().state != JoinState::Running)
                    else {
                        break;
                    };
                    jobs.remove(at);
                }
            }
            tokio::spawn(join::run(
                join::Request {
                    destination,
                    name,
                    repo_url,
                    reach: reach.unwrap_or_default(),
                },
                job,
            ));
            Ok(serde_json::json!({ "job": id }))
        }
        ActionRequest::MachineJoinStatus { job } => {
            let found = ctx
                .jobs
                .lock()
                .iter()
                .find(|j| j.lock().id == job)
                .map(|j| j.lock().clone())
                .ok_or_else(|| format!("no join {job}"))?;
            serde_json::to_value(found).map_err(|e| e.to_string())
        }
        ActionRequest::MachineList => {
            let list: Vec<MachineInfo> = saved_connections()
                .await
                .iter()
                .filter_map(|c| info(ctx, c))
                .collect();
            serde_json::to_value(list).map_err(|e| e.to_string())
        }
        ActionRequest::MachineRemove { name } => {
            let connections = saved_connections().await;
            let wanted = name.trim();
            let found = connections
                .iter()
                .filter(|c| c.ssh.is_some())
                .find(|c| c.id == wanted || c.name.eq_ignore_ascii_case(wanted))
                .ok_or_else(|| format!("no machine joined over SSH is called {wanted:?}"))?;
            let id = found.id.clone();
            let name = found.name.clone();
            tokio::task::spawn_blocking(move || {
                okena_workspace::settings::update_remote_connections(|conns| {
                    conns.retain(|c| c.id != id)
                })
                .map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())??;
            reconcile().await;
            Ok(serde_json::json!({ "removed": name }))
        }
        ActionRequest::MachinePairTargets => {
            let list = pair_code::targets(&saved_connections().await);
            serde_json::to_value(list).map_err(|e| e.to_string())
        }
        ActionRequest::MachinePairCode { name } => {
            let connections = saved_connections().await;
            let config = pair_code::find(&connections, &name)
                .ok_or_else(|| format!("no saved connection is called {:?}", name.trim()))?;
            let code = pair_code::request_code(config, pair_code::PAIR_CODE_TIMEOUT).await?;
            serde_json::to_value(code).map_err(|e| e.to_string())
        }
        ActionRequest::MachineShare { name, share } => {
            let connections = saved_connections().await;
            let found = pair_code::find(&connections, &name)
                .ok_or_else(|| format!("no saved connection is called {:?}", name.trim()))?;
            if share && found.saved_token.as_deref().is_none_or(str::is_empty) {
                return Err(format!("{} is not paired: connect to it first", found.name));
            }
            let id = found.id.clone();
            let machine = found.name.clone();
            tokio::task::spawn_blocking(move || {
                okena_workspace::settings::update_remote_connections(|conns| {
                    if let Some(c) = conns.iter_mut().find(|c| c.id == id) {
                        c.share_through = share;
                    }
                })
                .map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())??;
            reconcile().await;
            Ok(serde_json::json!({ "machine": machine, "share": share }))
        }
        ActionRequest::MachineSetupStatus => setup::handle(&ctx.workspace, &ctx.settings).await,
        ActionRequest::MachineSetupApply { file, dry_run } => {
            setup_apply::handle_apply(file, dry_run).await
        }
        ActionRequest::MachineSetupExport => setup_apply::handle_export().await,
        ActionRequest::MachineImport {
            source,
            dry_run,
            disable_source,
        } => import_cmd_twr::handle(source, dry_run, disable_source).await,
        _ => Err("not a machine action".into()),
    }
}

fn info(ctx: &Context, c: &RemoteConnectionConfig) -> Option<MachineInfo> {
    let ssh = c.ssh.as_ref()?;
    let tunnel = match ssh.reach {
        MachineReach::Direct => TunnelState::Direct,
        MachineReach::Tunnel => ctx.tunnels.state(&c.id).unwrap_or(TunnelState::Starting),
    };
    Some(MachineInfo {
        name: c.name.clone(),
        connection_id: c.id.clone(),
        destination: ssh.destination.clone(),
        reach: ssh.reach,
        host: c.host.clone(),
        port: c.port,
        remote_port: ssh.remote_port,
        tunnel,
    })
}

/// `1 h 30 min`, `90 s`: a timeout for a person.
pub fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    match secs {
        0..120 => format!("{secs} s"),
        120..3600 => format!("{} min", secs / 60),
        _ => format!("{} h {} min", secs / 3600, secs % 3600 / 60),
    }
}

/// The host of an `ssh` destination: `dev@box:22` is `box`.
pub fn destination_host(destination: &str) -> &str {
    let host = destination.rsplit('@').next().unwrap_or(destination);
    host.split(':').next().unwrap_or(host)
}

/// The connection's name: `requested`, else the host of `destination`, made
/// unique among `taken` names.
pub fn connection_name(requested: Option<&str>, destination: &str, taken: &[&str]) -> String {
    let base = requested
        .map(str::to_string)
        .unwrap_or_else(|| destination_host(destination).to_string());
    let free = |n: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    if free(&base) {
        return base;
    }
    (2..)
        .map(|i| format!("{base}-{i}"))
        .find(|n| free(n))
        .unwrap_or(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_links_go_to_shared_connections_with_a_token() {
        let conn = |id: &str, share: bool, token: Option<&str>| {
            let mut c: RemoteConnectionConfig = serde_json::from_value(serde_json::json!({
                "id": id, "name": id, "host": "hub.example", "port": 44100,
            }))
            .unwrap();
            c.share_through = share;
            c.saved_token = token.map(str::to_string);
            c
        };
        let targets = relay_targets(&[
            conn("shared", true, Some("t")),
            conn("not-shared", false, Some("t")),
            conn("no-token", true, None),
        ]);
        let ids: Vec<&str> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["shared"]);
    }

    #[test]
    fn the_host_is_what_ssh_connects_to() {
        assert_eq!(destination_host("root@devbox-ada-code"), "devbox-ada-code");
        assert_eq!(destination_host("box:2222"), "box");
        assert_eq!(destination_host("box"), "box");
    }

    #[test]
    fn names_come_from_the_host_and_stay_unique() {
        assert_eq!(
            connection_name(None, "dev@box.example.com", &[]),
            "box.example.com"
        );
        assert_eq!(connection_name(None, "devbox", &[]), "devbox");
        assert_eq!(connection_name(Some("lab"), "x@y", &[]), "lab");
        assert_eq!(
            connection_name(None, "devbox", &["DevBox", "devbox-2"]),
            "devbox-3"
        );
    }

    /// Every script okena sends to a box parses as POSIX `sh`.
    #[cfg(unix)]
    #[test]
    fn every_script_is_valid_sh() {
        use std::io::Write;
        let scripts = [
            ("probe", probe::SCRIPT.to_string()),
            (
                "build",
                install::build_script(okena_core::machines::DEFAULT_REPO_URL, "abc1234"),
            ),
            ("build-tip", install::build_script("x", "")),
            ("start", run::start_script(false, false, install::OWN_BIN)),
            (
                "start-systemd",
                run::start_script(true, true, install::OWN_BIN),
            ),
            (
                "start-system",
                run::start_script(false, true, "/usr/local/bin"),
            ),
            ("run.sh", run::run_sh(44100, install::OWN_BIN)),
        ];
        for (name, script) in scripts {
            let mut child = std::process::Command::new("sh")
                .arg("-n")
                .stdin(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(script.as_bytes())
                .unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "{name} does not parse: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    #[test]
    fn the_build_knows_its_commit() {
        // Built from a checkout, as tests always are.
        assert_eq!(LOCAL_COMMIT.len(), 40, "{LOCAL_COMMIT:?}");
        assert!(LOCAL_COMMIT.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    #[test]
    fn durations_read_as_people_say_them() {
        assert_eq!(format_duration(Duration::from_secs(90)), "90 s");
        assert_eq!(format_duration(Duration::from_secs(600)), "10 min");
        assert_eq!(format_duration(Duration::from_secs(5400)), "1 h 30 min");
    }
}
