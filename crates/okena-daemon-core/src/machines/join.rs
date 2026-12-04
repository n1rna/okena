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
    let built = match install::plan(&probe, LOCAL_COMMIT) {
        Plan::Reuse { commit } => {
            set(
                job,
                id,
                JoinStepState::Done,
                Some(format!("kept the install of {}", short(&commit))),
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

    // 3. Run.
    let id = JoinStepId::Run;
    set(job, id, JoinStepState::Running, None);
    let out = stream(
        &destination,
        run::start_script(built, probe.systemd_user),
        RUN_TIMEOUT,
        sink(job, id),
    )
    .await
    .map_err(at(id))?;
    let remote_port = run::parse_port(&out).ok_or_else(|| {
        (
            id,
            "the daemon started but did not say its port".to_string(),
        )
    })?;
    set(
        job,
        id,
        JoinStepState::Done,
        Some(format!("daemon on 127.0.0.1:{remote_port} there")),
    );

    // 4. Reach: save the connection (no token yet) so the tunnel is kept,
    // and wait for it.
    let id = JoinStepId::Reach;
    set(job, id, JoinStepState::Running, None);
    let config = blocking({
        let destination = destination.clone();
        let name = request.name.clone();
        move || save_connection(&destination, name.as_deref(), remote_port)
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
        move || pair(&destination, &config)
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
) -> Result<RemoteConnectionConfig, String> {
    let mut saved = None;
    let local_port = super::tunnel::free_local_port()?;
    okena_workspace::settings::update_remote_connections(|conns| {
        let existing = conns
            .iter()
            .position(|c| c.ssh.as_ref().is_some_and(|s| s.destination == destination));
        let config = match existing {
            Some(i) => {
                let c = &mut conns[i];
                if let Some(name) = name {
                    c.name = name.to_string();
                }
                if let Some(ssh) = c.ssh.as_mut() {
                    ssh.remote_port = remote_port;
                }
                c.clone()
            }
            None => {
                let taken: Vec<&str> = conns.iter().map(|c| c.name.as_str()).collect();
                let config = RemoteConnectionConfig {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: super::connection_name(name, destination, &taken),
                    host: "127.0.0.1".into(),
                    port: local_port,
                    saved_token: None,
                    token_obtained_at: None,
                    tls: false,
                    pinned_cert_sha256: None,
                    local_endpoint: None,
                    ssh: Some(SshMachine {
                        destination: destination.to_string(),
                        remote_port,
                        reach: MachineReach::Tunnel,
                    }),
                };
                conns.push(config.clone());
                config
            }
        };
        saved = Some(config);
    })
    .map_err(|e| format!("could not save the connection: {e}"))?;
    saved.ok_or_else(|| "could not save the connection".into())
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

/// Get a pairing code from the box's `okena` CLI, exchange it for a token
/// the way the pair dialog does, and save the token on the connection.
fn pair(destination: &str, config: &RemoteConnectionConfig) -> Result<(), String> {
    let out = ssh::run_quiet(
        destination,
        "\"$HOME/.okena/bin/okena\" pair 2>/dev/null\n",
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
