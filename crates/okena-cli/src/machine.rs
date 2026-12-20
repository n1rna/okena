//! `okena machine …`: join a Linux box over SSH, list the machines joined
//! that way, forget one. The local daemon does the work
//! (`okena-daemon-core/src/machines/`); `join` follows its job and prints
//! each step's progress.

use std::time::Duration;

use okena_core::api::ActionRequest;
use okena_core::machines::{JoinState, JoinStepState, MachineInfo, MachineJob, TunnelState};

use crate::{api_action, ensure_token};

fn action(request: &ActionRequest) -> Result<String, String> {
    let token = ensure_token()?;
    let body = serde_json::to_string(request).map_err(|e| e.to_string())?;
    api_action(&token, &body)
}

fn fail(e: impl std::fmt::Display) -> i32 {
    eprintln!("{e}");
    1
}

pub fn cli_join(
    destination: &str,
    name: Option<String>,
    repo_url: Option<String>,
    direct: bool,
    json: bool,
) -> i32 {
    let reply = match action(&ActionRequest::MachineJoin {
        destination: destination.to_string(),
        name,
        repo_url,
        reach: direct.then_some(okena_core::machines::MachineReach::Direct),
    }) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let Some(job) = serde_json::from_str::<serde_json::Value>(&reply)
        .ok()
        .and_then(|v| v.get("job")?.as_str().map(str::to_string))
    else {
        return fail(format!("unexpected answer: {reply}"));
    };
    let mut printed = Progress::default();
    loop {
        let job = match action(&ActionRequest::MachineJoinStatus { job: job.clone() })
            .and_then(|r| serde_json::from_str::<MachineJob>(&r).map_err(|e| e.to_string()))
        {
            Ok(job) => job,
            Err(e) => return fail(e),
        };
        if !json {
            for line in printed.advance(&job) {
                eprintln!("{line}");
            }
        }
        match job.state {
            JoinState::Running => std::thread::sleep(Duration::from_millis(700)),
            JoinState::Done => {
                if json {
                    println!("{}", serde_json::to_string(&job).unwrap_or_default());
                } else {
                    println!("{}", job.name);
                    eprintln!(
                        "Joined {} as {}. A desktop picks it up when it next starts, or at once when joined from its Add machine dialog.",
                        job.destination, job.name
                    );
                }
                return 0;
            }
            JoinState::Failed => {
                if json {
                    println!("{}", serde_json::to_string(&job).unwrap_or_default());
                }
                return fail(format!(
                    "Could not join {}: {}",
                    job.destination,
                    job.error.as_deref().unwrap_or("unknown error")
                ));
            }
        }
    }
}

/// What `join` printed so far: how many log lines and which state per step.
#[derive(Default)]
struct Progress {
    lines: Vec<usize>,
    states: Vec<Option<JoinStepState>>,
}

impl Progress {
    /// The lines to print for what changed since the last call.
    fn advance(&mut self, job: &MachineJob) -> Vec<String> {
        self.lines.resize(job.steps.len(), 0);
        self.states.resize(job.steps.len(), None);
        let mut out = Vec::new();
        for (i, step) in job.steps.iter().enumerate() {
            let label = step.id.label().to_ascii_lowercase();
            if self.states[i] != Some(step.state) && step.state == JoinStepState::Running {
                out.push(format!("[{label}] …"));
            }
            for line in step.log.iter().skip(self.lines[i]) {
                out.push(format!("[{label}] {line}"));
            }
            self.lines[i] = step.log.len();
            if self.states[i] != Some(step.state) {
                match step.state {
                    JoinStepState::Done => out.push(format!(
                        "[{label}] done{}",
                        step.summary
                            .as_deref()
                            .map(|s| format!(": {s}"))
                            .unwrap_or_default()
                    )),
                    JoinStepState::Failed => out.push(format!("[{label}] failed")),
                    _ => {}
                }
                self.states[i] = Some(step.state);
            }
        }
        out
    }
}

fn tunnel_label(state: &TunnelState) -> String {
    match state {
        TunnelState::Starting => "starting".into(),
        TunnelState::Up => "up".into(),
        TunnelState::Down {
            error,
            retry_in_secs,
        } => format!(
            "down, retry in {retry_in_secs}s{}",
            error
                .as_deref()
                .map(|e| format!(": {e}"))
                .unwrap_or_default()
        ),
        TunnelState::Direct => "direct".into(),
    }
}

pub fn cli_ls(json: bool) -> i32 {
    let reply = match action(&ActionRequest::MachineList) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    if json {
        println!("{reply}");
        return 0;
    }
    let machines: Vec<MachineInfo> = match serde_json::from_str(&reply) {
        Ok(m) => m,
        Err(e) => return fail(format!("unexpected answer: {e}")),
    };
    for m in machines {
        let reach = match m.reach {
            okena_core::machines::MachineReach::Tunnel => "tunnel",
            okena_core::machines::MachineReach::Direct => "direct",
        };
        println!(
            "{}\t{}\t{reach}\t{}:{}\t{}\t{}",
            m.name,
            m.destination,
            m.host,
            m.port,
            m.remote_port,
            tunnel_label(&m.tunnel)
        );
    }
    0
}

pub fn cli_rm(name: &str) -> i32 {
    match action(&ActionRequest::MachineRemove {
        name: name.to_string(),
    }) {
        Ok(_) => 0,
        Err(e) => fail(e),
    }
}

/// `okena pair --machine <name>`: a pairing code from a machine this one is
/// connected to, asked for by the local daemon with the token it saved.
pub fn cli_pair_code(name: &str, json: bool) -> i32 {
    let reply = match action(&ActionRequest::MachinePairCode {
        name: name.to_string(),
    }) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    if json {
        println!("{reply}");
        return 0;
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&reply) else {
        return fail(format!("unexpected answer: {reply}"));
    };
    let Some(code) = v.get("code").and_then(|c| c.as_str()) else {
        return fail(format!("unexpected answer: {reply}"));
    };
    println!("{code}");
    let machine = v.get("machine").and_then(|m| m.as_str()).unwrap_or(name);
    let expires = v.get("expires_in").and_then(|e| e.as_u64()).unwrap_or(60);
    match v.get("address").and_then(|a| a.as_str()) {
        Some(address) => eprintln!("For {machine} at {address}; expires in {expires}s."),
        None => eprintln!("For {machine}; expires in {expires}s."),
    }
    0
}

/// `okena machine share <name> [--off]`.
pub fn cli_share(name: &str, share: bool) -> i32 {
    match action(&ActionRequest::MachineShare {
        name: name.to_string(),
        share,
    }) {
        Ok(_) if share => {
            eprintln!(
                "This machine is now reached through {name} too: pair a device with {name} \
                 (one code lists this machine as well), or see `okena machine ls` there."
            );
            eprintln!(
                "{name} pairs back with this machine, so its agents can list and read sessions \
                 here; what they may do is Settings → Automations → Orchestrator → From other \
                 machines (`automations.orchestrator.remote_access`)."
            );
            0
        }
        Ok(_) => {
            eprintln!("This machine is no longer reached through {name}.");
            0
        }
        Err(e) => fail(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use okena_core::machines::{JoinStep, JoinStepId};

    fn job(steps: Vec<(JoinStepState, Vec<&str>, Option<&str>)>) -> MachineJob {
        MachineJob {
            id: "j".into(),
            destination: "box".into(),
            name: "box".into(),
            state: JoinState::Running,
            steps: JoinStepId::ALL
                .iter()
                .zip(steps)
                .map(|(id, (state, log, summary))| JoinStep {
                    id: *id,
                    state,
                    summary: summary.map(str::to_string),
                    log: log.into_iter().map(str::to_string).collect(),
                })
                .collect(),
            error: None,
            connection_id: None,
            setup_brief: None,
        }
    }

    #[test]
    fn progress_prints_each_line_and_transition_once() {
        use JoinStepState::*;
        let mut p = Progress::default();
        let first = job(vec![
            (Running, vec!["ssh box"], None),
            (Pending, vec![], None),
        ]);
        assert_eq!(p.advance(&first), ["[probe] …", "[probe] ssh box"]);
        assert!(p.advance(&first).is_empty());
        let second = job(vec![
            (
                Done,
                vec!["ssh box", "- System: Linux"],
                Some("Ubuntu x86_64"),
            ),
            (Running, vec![], None),
        ]);
        assert_eq!(
            p.advance(&second),
            [
                "[probe] - System: Linux",
                "[probe] done: Ubuntu x86_64",
                "[install] …"
            ]
        );
    }

    #[test]
    fn tunnel_states_read_in_one_column() {
        assert_eq!(tunnel_label(&TunnelState::Up), "up");
        assert_eq!(
            tunnel_label(&TunnelState::Down {
                error: Some("Connection refused".into()),
                retry_in_secs: 8
            }),
            "down, retry in 8s: Connection refused"
        );
    }
}
