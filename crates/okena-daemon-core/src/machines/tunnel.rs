//! Step 5 and after: the SSH tunnels the local daemon keeps to joined boxes.
//!
//! One `ssh -N -L` per machine reached through a tunnel, started with the
//! daemon and restarted with backoff whenever it exits. The connection points
//! at the tunnel's near end, `127.0.0.1:<local port>`; the port is saved on
//! the connection so it stays the same across restarts. The pid of every
//! tunnel is written to `<profile>/machines/tunnels.json`, so a tunnel a
//! killed daemon left behind (and which would hold the port) is ended when
//! the next one starts.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use okena_core::machines::{MachineReach, TunnelState};
use okena_transport::RemoteConnectionConfig;
use parking_lot::Mutex;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::watch;

/// The arguments of the tunnel to `remote_port` on the box, from
/// `127.0.0.1:local_port` here.
pub fn tunnel_args(destination: &str, local_port: u16, remote_port: u16) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-N".into(),
        "-L".into(),
        format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}"),
        "-o".into(),
        "ServerAliveInterval=15".into(),
        "-o".into(),
        "ServerAliveCountMax=3".into(),
        "-o".into(),
        "ExitOnForwardFailure=yes".into(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        format!("ConnectTimeout={}", super::ssh::CONNECT_TIMEOUT_SECS),
        "-o".into(),
        "StrictHostKeyChecking=accept-new".into(),
    ];
    args.extend(["--".into(), destination.into()]);
    args
}

/// How long to wait before the `attempt`th restart in a row (0-based):
/// 1 s, doubling, at most a minute.
pub fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(1u64.checked_shl(attempt.min(6)).unwrap_or(64).min(60))
}

/// A tunnel that stayed up this long starts its backoff over.
pub const STABLE_AFTER: Duration = Duration::from_secs(60);

/// A free loopback port here, for a new tunnel's near end.
pub fn free_local_port() -> Result<u16, String> {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| format!("no free local port: {e}"))
}

/// What a tunnel is for: enough to tell when the connection changed under it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Spec {
    destination: String,
    local_port: u16,
    remote_port: u16,
}

impl Spec {
    fn of(config: &RemoteConnectionConfig) -> Option<Self> {
        let ssh = config.ssh.as_ref()?;
        (ssh.reach == MachineReach::Tunnel).then(|| Spec {
            destination: ssh.destination.clone(),
            local_port: config.port,
            remote_port: ssh.remote_port,
        })
    }
}

struct Running {
    spec: Spec,
    state: Arc<Mutex<TunnelState>>,
    stop: watch::Sender<bool>,
}

/// Every tunnel this daemon keeps, by connection id.
#[derive(Default)]
pub struct Tunnels {
    running: Mutex<HashMap<String, Running>>,
    pids: Arc<Mutex<HashMap<String, u32>>>,
}

impl Tunnels {
    /// Start a tunnel for every connection in `connections` that needs one,
    /// restart those whose connection changed, and stop the rest.
    pub fn reconcile(&self, connections: &[RemoteConnectionConfig]) {
        let wanted: HashMap<String, Spec> = connections
            .iter()
            .filter_map(|c| Spec::of(c).map(|s| (c.id.clone(), s)))
            .collect();
        let mut running = self.running.lock();
        running.retain(|id, r| {
            let keep = wanted.get(id) == Some(&r.spec);
            if !keep {
                let _ = r.stop.send(true);
            }
            keep
        });
        for (id, spec) in wanted {
            if running.contains_key(&id) {
                continue;
            }
            let state = Arc::new(Mutex::new(TunnelState::Starting));
            let (stop, stopped) = watch::channel(false);
            tokio::spawn(keep_up(
                id.clone(),
                spec.clone(),
                state.clone(),
                stopped,
                self.pids.clone(),
            ));
            running.insert(id, Running { spec, state, stop });
        }
    }

    /// The tunnel state of connection `id`; `None` when there is no tunnel.
    pub fn state(&self, id: &str) -> Option<TunnelState> {
        self.running.lock().get(id).map(|r| r.state.lock().clone())
    }

    /// Wait up to `timeout` for connection `id`'s tunnel to be up. Returns
    /// the last state.
    pub async fn wait_up(&self, id: &str, timeout: Duration) -> Option<TunnelState> {
        let deadline = Instant::now() + timeout;
        loop {
            let state = self.state(id);
            if matches!(state, Some(TunnelState::Up) | None) || Instant::now() >= deadline {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

/// Keep one tunnel up until told to stop.
async fn keep_up(
    id: String,
    spec: Spec,
    state: Arc<Mutex<TunnelState>>,
    mut stopped: watch::Receiver<bool>,
    pids: Arc<Mutex<HashMap<String, u32>>>,
) {
    let mut attempt = 0u32;
    loop {
        if *stopped.borrow() {
            break;
        }
        *state.lock() = TunnelState::Starting;
        let started = Instant::now();
        let error = match run_once(&id, &spec, &state, &mut stopped, &pids).await {
            Ok(()) => break,
            Err(error) => error,
        };
        if started.elapsed() >= STABLE_AFTER {
            attempt = 0;
        }
        let wait = backoff(attempt);
        attempt = attempt.saturating_add(1);
        log::warn!(
            "[machines] tunnel to {} ended: {}; again in {} s",
            spec.destination,
            error.as_deref().unwrap_or("no reason given"),
            wait.as_secs()
        );
        *state.lock() = TunnelState::Down {
            error,
            retry_in_secs: wait.as_secs(),
        };
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = stopped.changed() => break,
        }
    }
    pids.lock().remove(&id);
    save_pids(&pids.lock());
}

/// Run `ssh` once. `Ok` when told to stop; `Err` with its last words when it
/// exited.
async fn run_once(
    id: &str,
    spec: &Spec,
    state: &Arc<Mutex<TunnelState>>,
    stopped: &mut watch::Receiver<bool>,
    pids: &Arc<Mutex<HashMap<String, u32>>>,
) -> Result<(), Option<String>> {
    let mut child = tokio::process::Command::new("ssh")
        .args(tunnel_args(
            &spec.destination,
            spec.local_port,
            spec.remote_port,
        ))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| Some(format!("could not run ssh: {e}")))?;
    if let Some(pid) = child.id() {
        pids.lock().insert(id.to_string(), pid);
        save_pids(&pids.lock());
    }
    let last = Arc::new(Mutex::new(None::<String>));
    if let Some(stderr) = child.stderr.take() {
        let last = last.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let line = line.trim().to_string();
                if !line.is_empty() {
                    *last.lock() = Some(line);
                }
            }
        });
    }
    // Up once the near end answers.
    let port = spec.local_port;
    let up = {
        let state = state.clone();
        async move {
            for _ in 0..100 {
                if tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .is_ok()
                {
                    *state.lock() = TunnelState::Up;
                    return;
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        }
    };
    tokio::pin!(up);
    let mut up_done = false;
    loop {
        tokio::select! {
            status = child.wait() => {
                let mut error = last.lock().clone();
                if error.is_none() {
                    error = status.ok().map(|s| format!("ssh exited ({s})"));
                }
                return Err(error);
            }
            _ = &mut up, if !up_done => { up_done = true; }
            _ = stopped.changed() => {
                let _ = child.kill().await;
                return Ok(());
            }
        }
    }
}

fn pids_path() -> Option<std::path::PathBuf> {
    okena_core::profiles::try_current().map(|p| p.root.join("machines").join("tunnels.json"))
}

fn save_pids(pids: &HashMap<String, u32>) {
    let Some(path) = pids_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(pids) {
        let _ = std::fs::write(path, text);
    }
}

/// End the tunnels a previous daemon left running: each pid from
/// `tunnels.json` that is still an `ssh -N -L 127.0.0.1:…` process.
pub fn end_leftovers() {
    let Some(path) = pids_path() else { return };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let pids: HashMap<String, u32> = serde_json::from_str(&text).unwrap_or_default();
    if pids.is_empty() {
        return;
    }
    let mut system = sysinfo::System::new();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    for pid in pids.values() {
        let Some(process) = system.process(sysinfo::Pid::from_u32(*pid)) else {
            continue;
        };
        let cmd: Vec<String> = process
            .cmd()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        if is_our_tunnel(&cmd) {
            log::info!("[machines] ending a tunnel left from before (pid {pid})");
            process.kill();
        }
    }
    let _ = std::fs::remove_file(path);
}

/// Whether `cmd` is a tunnel [`tunnel_args`] made.
fn is_our_tunnel(cmd: &[String]) -> bool {
    let program = cmd
        .first()
        .and_then(|p| std::path::Path::new(p).file_name())
        .map(|n| n.to_string_lossy().into_owned());
    program.as_deref() == Some("ssh")
        && cmd.iter().any(|a| a == "-N")
        && cmd.iter().any(|a| a == "ExitOnForwardFailure=yes")
        && cmd
            .windows(2)
            .any(|w| w[0] == "-L" && w[1].starts_with("127.0.0.1:"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tunnel_forwards_loopback_to_loopback() {
        let args = tunnel_args("me@box", 51234, 44100);
        assert_eq!(
            args.join(" "),
            "-N -L 127.0.0.1:51234:127.0.0.1:44100 -o ServerAliveInterval=15 \
             -o ServerAliveCountMax=3 -o ExitOnForwardFailure=yes -o BatchMode=yes \
             -o ConnectTimeout=15 -o StrictHostKeyChecking=accept-new -- me@box"
        );
        let mut cmd = vec!["/usr/bin/ssh".to_string()];
        cmd.extend(args);
        assert!(is_our_tunnel(&cmd));
        assert!(!is_our_tunnel(&["ssh".into(), "me@box".into()]));
    }

    #[test]
    fn backoff_doubles_to_a_minute() {
        let secs: Vec<u64> = (0..9).map(|n| backoff(n).as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        assert_eq!(backoff(u32::MAX).as_secs(), 60);
    }

    fn config(id: &str, reach: MachineReach) -> RemoteConnectionConfig {
        RemoteConnectionConfig {
            id: id.into(),
            name: id.into(),
            host: "127.0.0.1".into(),
            port: 51234,
            saved_token: None,
            token_obtained_at: None,
            tls: false,
            pinned_cert_sha256: None,
            local_endpoint: None,
            ssh: Some(okena_core::machines::SshMachine {
                destination: "box".into(),
                remote_port: 44100,
                reach,
            }),
            share_through: false,
        }
    }

    #[test]
    fn only_tunnel_machines_get_a_tunnel() {
        assert!(Spec::of(&config("a", MachineReach::Tunnel)).is_some());
        assert!(Spec::of(&config("a", MachineReach::Direct)).is_none());
        let mut plain = config("a", MachineReach::Tunnel);
        plain.ssh = None;
        assert!(Spec::of(&plain).is_none());
    }
}
