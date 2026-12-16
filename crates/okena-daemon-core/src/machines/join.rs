//! One join, step by step: probe, install, run, reach, pair. Each step runs
//! on the blocking pool with its own timeout and writes its progress into the
//! job `MachineJoinStatus` reads.

use std::sync::Arc;
use std::time::Duration;

use okena_core::machines::{
    JoinState, JoinStep, JoinStepId, JoinStepState, MachineJob, MachineReach, SshMachine,
    TunnelState,
};
use okena_transport::RemoteConnectionConfig;
use parking_lot::Mutex;

use super::install::{self, Plan};
use super::probe::{self, Probe, short};
use super::{CONTEXT, LOCAL_COMMIT, run, ssh};

const PROBE_TIMEOUT: Duration = Duration::from_secs(60);
const PACKAGES_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const BUILD_TIMEOUT: Duration = Duration::from_secs(90 * 60);
const RUN_TIMEOUT: Duration = Duration::from_secs(2 * 60);
const REACH_TIMEOUT: Duration = Duration::from_secs(30);
const PAIR_TIMEOUT: Duration = Duration::from_secs(60);

/// Lines kept per step; the oldest go first.
const LOG_LINES: usize = 400;

pub struct Request {
    pub destination: String,
    pub name: Option<String>,
    pub repo_url: String,
    /// How the desktop reaches the box's daemon once joined.
    pub reach: MachineReach,
}

pub type Job = Arc<Mutex<MachineJob>>;

/// A job for `destination`, every step pending.
pub fn new_job(destination: &str, name: Option<String>) -> Job {
    Arc::new(Mutex::new(MachineJob {
        id: uuid::Uuid::new_v4().to_string(),
        destination: destination.to_string(),
        name: name.unwrap_or_default(),
        state: JoinState::Running,
        steps: JoinStepId::ALL
            .iter()
            .map(|id| JoinStep {
                id: *id,
                state: JoinStepState::Pending,
                summary: None,
                log: Vec::new(),
            })
            .collect(),
        error: None,
        connection_id: None,
        setup_brief: None,
    }))
}

fn step_mut(job: &mut MachineJob, id: JoinStepId) -> Option<&mut JoinStep> {
    job.steps.iter_mut().find(|s| s.id == id)
}

fn set(job: &Job, id: JoinStepId, state: JoinStepState, summary: Option<String>) {
    let mut job = job.lock();
    if let Some(step) = step_mut(&mut job, id) {
        step.state = state;
        if summary.is_some() {
            step.summary = summary;
        }
    }
}

fn log(job: &Job, id: JoinStepId, line: &str) {
    let mut job = job.lock();
    if let Some(step) = step_mut(&mut job, id) {
        step.log.push(line.to_string());
        if step.log.len() > LOG_LINES {
            let extra = step.log.len() - LOG_LINES;
            step.log.drain(..extra);
        }
    }
}

/// A sink that writes lines into `id`'s log.
fn sink(job: &Job, id: JoinStepId) -> Arc<dyn Fn(&str) + Send + Sync> {
    let job = job.clone();
    Arc::new(move |line| log(&job, id, line))
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("the step stopped: {e}"))?
}

/// Run the join and record how it ended.
pub async fn run(request: Request, job: Job) {
    let result = steps(&request, &job).await;
    let mut j = job.lock();
    match result {
        Ok(()) => j.state = JoinState::Done,
        Err((step, error)) => {
            if let Some(s) = step_mut(&mut j, step) {
                s.state = JoinStepState::Failed;
                s.log.push(error.clone());
            }
            log::warn!(
                "[machines] joining {} failed at {step:?}: {error}",
                j.destination
            );
            j.error = Some(error);
            j.state = JoinState::Failed;
        }
    }
}

type StepResult<T> = Result<T, (JoinStepId, String)>;

fn at(id: JoinStepId) -> impl FnOnce(String) -> (JoinStepId, String) {
    move |e| (id, e)
}

async fn steps(request: &Request, job: &Job) -> StepResult<()> {
    let destination = request.destination.clone();

    // 1. Probe.
    let id = JoinStepId::Probe;
    set(job, id, JoinStepState::Running, None);
    log(job, id, &format!("ssh {destination}"));
    let probe = blocking({
        let destination = destination.clone();
        move || {
            let out = ssh::run_quiet(&destination, probe::SCRIPT, PROBE_TIMEOUT)?;
            if !out.success() {
                return Err(match out.last_line() {
                    l if l.is_empty() => "ssh failed".to_string(),
                    l => format!("ssh failed: {l}"),
                });
            }
            Ok(probe::parse(&out.stdout))
        }
    })
    .await
    .map_err(at(id))?;
    for line in probe.describe().lines() {
        log(job, id, line);
    }
    probe.check().map_err(at(id))?;
    set(
        job,
        id,
        JoinStepState::Done,
        Some(format!("{} {}", probe.distro_name_or_os(), probe.arch)),
    );

    // 2. Install.
    let id = JoinStepId::Install;
    set(job, id, JoinStepState::Running, None);
    let plan = install::plan(&probe, LOCAL_COMMIT);
    let built = match &plan {
        Plan::Attach { bin, version, .. } | Plan::System { bin, version } => {
            let version = version.as_deref().unwrap_or("of an unknown version");
            set(
                job,
                id,
                JoinStepState::Done,
                Some(format!("kept the system's okena {version} in {bin}")),
            );
            false
        }
        Plan::Reuse { commit } => {
            set(
                job,
                id,
                JoinStepState::Done,
                Some(format!("kept the install of {}", short(commit))),
            );
            false
        }
        Plan::Build { reason } => {
            log(job, id, &format!("building: {reason}"));
            if let Some(packages) = install::preflight(&probe).map_err(at(id))? {
                log(job, id, &format!("installing packages: {packages}"));
                let script = format!("set -e\n{packages}\n");
                stream(&destination, script, PACKAGES_TIMEOUT, sink(job, id))
                    .await
                    .map_err(at(id))?;
            }
            stream(
                &destination,
                install::build_script(&request.repo_url, LOCAL_COMMIT),
                BUILD_TIMEOUT,
                sink(job, id),
            )
            .await
            .map_err(at(id))?;
            let commit = if LOCAL_COMMIT.is_empty() {
                "the default branch".to_string()
            } else {
                short(LOCAL_COMMIT).to_string()
            };
            set(
                job,
                id,
                JoinStepState::Done,
                Some(format!("built {commit} from {}", request.repo_url)),
            );
            true
        }
    };

    // 3. Run: a daemon the system already runs is left as it is.
    let id = JoinStepId::Run;
    set(job, id, JoinStepState::Running, None);
    let remote_port = if let Plan::Attach { port, .. } = plan {
        set(
            job,
            id,
            JoinStepState::Done,
            Some(format!("the daemon already runs on port {port} there")),
        );
        port
    } else {
        let out = stream(
            &destination,
            run::start_script(built, probe.systemd_user, plan.bin()),
            RUN_TIMEOUT,
            sink(job, id),
        )
        .await
        .map_err(at(id))?;
        let port = run::parse_port(&out).ok_or_else(|| {
            (
                id,
                "the daemon started but did not say its port".to_string(),
            )
        })?;
        set(
            job,
            id,
            JoinStepState::Done,
            Some(format!("daemon on 127.0.0.1:{port} there")),
        );
        port
    };

    // 4. Reach: save the connection (no token yet) so the tunnel is kept,
    // and wait for it.
    let id = JoinStepId::Reach;
    set(job, id, JoinStepState::Running, None);
    let config = blocking({
        let destination = destination.clone();
        let name = request.name.clone();
        let reach = request.reach;
        move || save_connection(&destination, name.as_deref(), remote_port, reach)
    })
    .await
    .map_err(at(id))?;
    {
        let mut j = job.lock();
        j.name = config.name.clone();
        j.connection_id = Some(config.id.clone());
    }
    let reach = config
        .ssh
        .as_ref()
        .map(|s| s.reach)
        .unwrap_or(MachineReach::Tunnel);
    if reach == MachineReach::Tunnel {
        log(
            job,
            id,
            &format!(
                "ssh -N -L 127.0.0.1:{}:127.0.0.1:{remote_port} {destination}",
                config.port
            ),
        );
        super::reconcile().await;
        let ctx = CONTEXT
            .get()
            .ok_or_else(|| (id, "not set up".to_string()))?;
        match ctx.tunnels.wait_up(&config.id, REACH_TIMEOUT).await {
            Some(TunnelState::Up) => {}
            Some(TunnelState::Down { error, .. }) => {
                return Err((
                    id,
                    format!(
                        "the tunnel did not come up: {}",
                        error.unwrap_or_else(|| "ssh exited".into())
                    ),
                ));
            }
            _ => return Err((id, "the tunnel did not come up in time".into())),
        }
    }
    let health = blocking({
        let config = config.clone();
        move || health(&config)
    })
    .await
    .map_err(at(id))?;
    log(job, id, &format!("okena {health} answers"));
    set(
        job,
        id,
        JoinStepState::Done,
        Some(match reach {
            MachineReach::Tunnel => format!("tunnel on 127.0.0.1:{}", config.port),
            MachineReach::Direct => format!("directly at {}:{}", config.host, config.port),
        }),
    );

    // 5. Pair.
    let id = JoinStepId::Pair;
    set(job, id, JoinStepState::Running, None);
    blocking({
        let destination = destination.clone();
        let config = config.clone();
        let bin = plan.bin().to_string();
        move || pair(&destination, &bin, &config)
    })
    .await
    .map_err(at(id))?;
    set(
        job,
        id,
        JoinStepState::Done,
        Some(format!("saved as the connection {}", config.name)),
    );

    let brief = setup_brief(&config.name, &destination, &probe);
    job.lock().setup_brief = Some(brief);
    Ok(())
}

/// Run a script on the box, streaming into a log; its stdout on success.
async fn stream(
    destination: &str,
    script: String,
    timeout: Duration,
    sink: Arc<dyn Fn(&str) + Send + Sync>,
) -> Result<String, String> {
    let destination = destination.to_string();
    blocking(move || {
        let out = ssh::run(&destination, &script, timeout, sink)?;
        if out.success() {
            Ok(out.stdout)
        } else {
            Err(match out.last_line() {
                l if l.is_empty() => format!("failed (exit {:?})", out.status),
                l => l,
            })
        }
    })
    .await
}

/// Save (or update) the connection for `destination`: a machine joined
/// before keeps its id, name and local port.
fn save_connection(
    destination: &str,
    name: Option<&str>,
    remote_port: u16,
    reach: MachineReach,
) -> Result<RemoteConnectionConfig, String> {
    let mut saved = None;
    // Direct: the box itself, by the host `ssh` was given. A tunnel: its
    // near end on this machine.
    let (host, port) = match reach {
        MachineReach::Direct => (
            super::destination_host(destination).to_string(),
            remote_port,
        ),
        MachineReach::Tunnel => ("127.0.0.1".to_string(), super::tunnel::free_local_port()?),
    };
    okena_workspace::settings::update_remote_connections(|conns| {
        saved = Some(upsert(
            conns,
            destination,
            name,
            SshMachine {
                destination: destination.to_string(),
                remote_port,
                reach,
            },
            &host,
            port,
        ));
    })
    .map_err(|e| format!("could not save the connection: {e}"))?;
    saved.ok_or_else(|| "could not save the connection".into())
}

/// The connection for the machine `ssh` describes, updated in `conns` or
/// added to it. `host:port` is where it is reached.
///
/// The connection joined from `ssh.destination` before is kept, with its id
/// and name; so is, when reached directly, one added by hand for the same
/// `host:port` (a devbox paired before it was joined), which becomes the
/// machine. A tunnel kept keeps its local port.
fn upsert(
    conns: &mut Vec<RemoteConnectionConfig>,
    destination: &str,
    name: Option<&str>,
    ssh: SshMachine,
    host: &str,
    port: u16,
) -> RemoteConnectionConfig {
    let direct = ssh.reach == MachineReach::Direct;
    let existing = conns
        .iter()
        .position(|c| c.ssh.as_ref().is_some_and(|s| s.destination == destination))
        .or_else(|| {
            conns.iter().position(|c| {
                direct && c.ssh.is_none() && c.host.eq_ignore_ascii_case(host) && c.port == port
            })
        });
    match existing {
        Some(i) => {
            let c = &mut conns[i];
            if let Some(name) = name {
                c.name = name.to_string();
            }
            let tunnel_kept = c
                .ssh
                .as_ref()
                .is_some_and(|s| s.reach == MachineReach::Tunnel && !direct);
            if !tunnel_kept {
                c.host = host.to_string();
                c.port = port;
            }
            c.ssh = Some(ssh);
            c.clone()
        }
        None => {
            let taken: Vec<&str> = conns.iter().map(|c| c.name.as_str()).collect();
            let config = RemoteConnectionConfig {
                id: uuid::Uuid::new_v4().to_string(),
                name: super::connection_name(name, destination, &taken),
                host: host.to_string(),
                port,
                saved_token: None,
                token_obtained_at: None,
                tls: false,
                pinned_cert_sha256: None,
                local_endpoint: None,
                ssh: Some(ssh),
                share_through: false,
            };
            conns.push(config.clone());
            config
        }
    }
}

/// The version the daemon behind `config` reports.
fn health(config: &RemoteConnectionConfig) -> Result<String, String> {
    let (client, url) = okena_transport::remote_http::blocking_client_and_url(
        config,
        "/health",
        Duration::from_secs(10),
    )?;
    let body: serde_json::Value = client
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("the daemon there does not answer: {e}"))?;
    Ok(body
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("?")
        .to_string())
}

/// Get a pairing code from the box's `okena` CLI (in `bin`), exchange it
/// for a token the way the pair dialog does, and save the token on the
/// connection.
fn pair(destination: &str, bin: &str, config: &RemoteConnectionConfig) -> Result<(), String> {
    let out = ssh::run_quiet(
        destination,
        &format!("\"{bin}/okena\" pair 2>/dev/null\n"),
        PAIR_TIMEOUT,
    )?;
    let code = out
        .stdout
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .filter(|_| out.success())
        .ok_or_else(|| format!("`okena pair` on the box failed: {}", out.last_line()))?
        .to_string();
    let (client, url) = okena_transport::remote_http::blocking_client_and_url(
        config,
        "/v1/pair",
        Duration::from_secs(15),
    )?;
    #[derive(serde::Deserialize)]
    struct Paired {
        token: String,
    }
    let response = client
        .post(url)
        .json(&serde_json::json!({ "code": code }))
        .send()
        .map_err(|e| format!("pairing request failed: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "pairing failed: HTTP {status} {}",
            response.text().unwrap_or_default()
        ));
    }
    let paired: Paired = response
        .json()
        .map_err(|e| format!("invalid pairing answer: {e}"))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let id = config.id.clone();
    okena_workspace::settings::update_remote_connections(|conns| {
        if let Some(c) = conns.iter_mut().find(|c| c.id == id) {
            c.saved_token = Some(paired.token.clone());
            c.token_obtained_at = Some(now);
        }
    })
    .map_err(|e| format!("could not save the token: {e}"))
}

/// The `machine-setup` brief for the agent that finishes the box.
fn setup_brief(machine: &str, destination: &str, probe: &Probe) -> String {
    let Some(ctx) = CONTEXT.get() else {
        return String::new();
    };
    let projects = ctx.workspace.lock().data.projects.clone();
    let settings = ctx.settings.lock().clone();
    let vars = okena_knowledge::prompts::Vars::from([
        ("machine", machine.to_string()),
        ("destination", destination.to_string()),
        ("probe", probe.describe()),
        ("repos", String::new()),
    ]);
    okena_app_core::workspace::actions::execute::automation_prompts::brief(
        &projects,
        &settings,
        okena_knowledge::prompts::Flow::MachineSetup,
        &vars,
    )
    .rendered
    .text
}

impl Probe {
    fn distro_name_or_os(&self) -> &str {
        if self.distro_name.is_empty() {
            &self.os
        } else {
            &self.distro_name
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(destination: &str, reach: MachineReach) -> SshMachine {
        SshMachine {
            destination: destination.into(),
            remote_port: 44100,
            reach,
        }
    }

    fn by_hand(name: &str, host: &str, port: u16) -> RemoteConnectionConfig {
        RemoteConnectionConfig {
            id: format!("{name}-id"),
            name: name.into(),
            host: host.into(),
            port,
            saved_token: Some("t".into()),
            token_obtained_at: Some(1),
            tls: false,
            pinned_cert_sha256: None,
            local_endpoint: None,
            ssh: None,
            share_through: false,
        }
    }

    #[test]
    fn a_direct_join_adopts_the_devbox_paired_by_hand() {
        let mut conns = vec![by_hand("devbox-ada", "devbox-ada-code", 44100)];
        let c = upsert(
            &mut conns,
            "root@devbox-ada-code",
            None,
            machine("root@devbox-ada-code", MachineReach::Direct),
            "devbox-ada-code",
            44100,
        );
        assert_eq!(conns.len(), 1);
        assert_eq!(
            (c.id.as_str(), c.name.as_str()),
            ("devbox-ada-id", "devbox-ada")
        );
        assert_eq!(c.ssh.unwrap().destination, "root@devbox-ada-code");
    }

    #[test]
    fn a_tunnel_join_leaves_connections_added_by_hand_alone() {
        let mut conns = vec![by_hand("devbox-ada", "devbox-ada-code", 44100)];
        let c = upsert(
            &mut conns,
            "root@devbox-ada-code",
            None,
            machine("root@devbox-ada-code", MachineReach::Tunnel),
            "127.0.0.1",
            50001,
        );
        assert_eq!(conns.len(), 2);
        assert_eq!(c.name, "devbox-ada-code");
        assert_eq!((c.host.as_str(), c.port), ("127.0.0.1", 50001));
    }

    #[test]
    fn joining_again_keeps_a_tunnel_port_and_moves_to_direct() {
        let mut conns = Vec::new();
        upsert(
            &mut conns,
            "dev@box",
            None,
            machine("dev@box", MachineReach::Tunnel),
            "127.0.0.1",
            50001,
        );
        let again = upsert(
            &mut conns,
            "dev@box",
            None,
            machine("dev@box", MachineReach::Tunnel),
            "127.0.0.1",
            50002,
        );
        assert_eq!(again.port, 50001);
        let direct = upsert(
            &mut conns,
            "dev@box",
            Some("lab"),
            machine("dev@box", MachineReach::Direct),
            "box",
            44100,
        );
        assert_eq!(conns.len(), 1);
        assert_eq!(
            (direct.host.as_str(), direct.port, direct.name.as_str()),
            ("box", 44100, "lab")
        );
        assert_eq!(direct.ssh.unwrap().reach, MachineReach::Direct);
    }
}
