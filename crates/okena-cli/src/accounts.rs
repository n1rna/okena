//! `okena accounts` — saved Claude logins and which one `claude` runs on.

use crate::parser::AccountsCmd;
use okena_core::api::ActionRequest;
use okena_core::claude_accounts::{
    ClaudeAccount, ClaudeAccountKind, ClaudeAccountsCommand, ClaudeAccountsState, Secret,
};
use std::io::{BufRead, IsTerminal};

pub fn run(cmd: AccountsCmd) -> i32 {
    match execute(cmd) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn execute(cmd: AccountsCmd) -> Result<(), String> {
    let request = match cmd {
        AccountsCmd::Ls { json } => {
            let state = send(ClaudeAccountsCommand::Status { peers: true })?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&state).map_err(|e| e.to_string())?
                );
            } else {
                print(&state);
            }
            return Ok(());
        }
        AccountsCmd::Add { name, local } => ClaudeAccountsCommand::AddToken {
            id: None,
            label: name,
            token: Secret(read_token()?),
            share: !local,
        },
        AccountsCmd::Save { name } => ClaudeAccountsCommand::SaveCurrent { label: name },
        AccountsCmd::Use {
            account,
            machine,
            everywhere,
            no_continue,
        } => ClaudeAccountsCommand::Use {
            account_id: account,
            machine,
            everywhere,
            continue_agents: !no_continue,
        },
        AccountsCmd::Share => ClaudeAccountsCommand::ShareAll,
        AccountsCmd::Rm {
            account,
            everywhere,
        } => ClaudeAccountsCommand::Remove {
            account_id: account,
            everywhere,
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

fn line(machine: &str, account: &ClaudeAccount) -> String {
    let field = |text: &str| text.replace(['\t', '\n', '\r'], " ");
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}",
        field(machine),
        if account.active { "*" } else { "" },
        field(&account.label),
        field(account.email.as_deref().unwrap_or("")),
        match account.kind {
            ClaudeAccountKind::Token => "token",
            ClaudeAccountKind::Login => "login",
        },
        account.id
    )
}

fn print(state: &ClaudeAccountsState) {
    for account in &state.accounts {
        println!("{}", line("local", account));
    }
    for peer in &state.peers {
        for account in &peer.accounts {
            println!("{}", line(&peer.name, account));
        }
        if let Some(error) = &peer.error {
            eprintln!("{}: {error}", peer.name);
        }
    }
    if state.unsaved_login {
        eprintln!("claude here uses a login that is not saved; a switch saves it.");
    }
    for message in &state.messages {
        eprintln!("{message}");
    }
}
