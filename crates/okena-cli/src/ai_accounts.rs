//! `okena ai …`: the AI proxy's accounts, here and on connected machines.

use crate::parser::AiCmd;
use okena_core::ai_proxy::{AiAccount, Secret};
use okena_core::api::ActionRequest;
use okena_core::claude_accounts::{ClaudeAccountsCommand, ClaudeAccountsState};
use std::io::{BufRead, IsTerminal};

pub fn run(cmd: AiCmd) -> i32 {
    match execute(cmd) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn execute(cmd: AiCmd) -> Result<(), String> {
    let request = match cmd {
        // Handled by `commands::cli_ai_accounts`.
        AiCmd::Accounts { .. } => return Ok(()),
        AiCmd::Machines { json } => {
            let state = send(ClaudeAccountsCommand::Status { peers: true })?;
            if json {
                let reply = serde_json::to_string(&state).map_err(|e| e.to_string())?;
                println!("{reply}");
            } else {
                print(&state);
            }
            return Ok(());
        }
        AiCmd::Add { name, local } => ClaudeAccountsCommand::AddToken {
            id: None,
            label: name,
            token: Secret(read_token()?),
            made_ms: None,
            share: !local,
        },
        AiCmd::Use {
            account,
            machine,
            everywhere,
        } => ClaudeAccountsCommand::Use {
            account_id: account,
            machine,
            everywhere,
        },
        AiCmd::Share => ClaudeAccountsCommand::ShareAll,
        AiCmd::Rename { account, name } => ClaudeAccountsCommand::Rename {
            account_id: account,
            label: name,
        },
        AiCmd::Rm {
            account,
            machine,
            everywhere,
        } => ClaudeAccountsCommand::Remove {
            account_id: account,
            machine,
            everywhere,
        },
        AiCmd::Route { on, machine } => ClaudeAccountsCommand::Route {
            enabled: on,
            machine,
        },
    };
    print(&send(request)?);
    Ok(())
}

/// Never an argument: those end up in the shell's history.
fn read_token() -> Result<String, String> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        eprintln!("Paste the token from `claude setup-token`, then press Enter:");
    }
    let mut token = String::new();
    stdin
        .lock()
        .read_line(&mut token)
        .map_err(|e| format!("could not read the token: {e}"))?;
    Ok(token)
}

fn send(request: ClaudeAccountsCommand) -> Result<ClaudeAccountsState, String> {
    let token = super::ensure_token()?;
    let body = serde_json::to_string(&ActionRequest::ClaudeAccounts { request })
        .map_err(|e| e.to_string())?;
    let reply = super::api_action(&token, &body)?;
    serde_json::from_str(&reply).map_err(|e| format!("unexpected answer: {e}"))
}

fn line(machine: &str, account: &AiAccount, preferred: &[String], now_ms: i64) -> String {
    let field = |text: &str| text.replace(['\t', '\n', '\r'], " ");
    format!(
        "{}\t{}\t{}\t{}\t{}",
        field(machine),
        if preferred.contains(&account.id) {
            "*"
        } else {
            ""
        },
        field(&account.label),
        account.login_state(now_ms).as_str(),
        account.id
    )
}

fn print(state: &ClaudeAccountsState) {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64);
    for account in &state.accounts {
        println!("{}", line("local", account, &state.preferred, now_ms));
    }
    for peer in &state.peers {
        for account in &peer.accounts {
            println!("{}", line(&peer.name, account, &peer.preferred, now_ms));
        }
        match &peer.error {
            Some(error) => eprintln!("{}: {error}", peer.name),
            None if !peer.routed => eprintln!(
                "{0}: the AI proxy is off; turn it on with `okena ai route on --machine {0}`",
                peer.name
            ),
            None => {}
        }
    }
    for message in &state.messages {
        eprintln!("{message}");
    }
}
