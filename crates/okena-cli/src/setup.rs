//! `okena setup …`: the setup checklist of the daemon's machine
//! (`machine_setup_status`; the checks are in
//! `okena-daemon-core/src/machines/setup.rs`).

use okena_core::api::ActionRequest;
use okena_core::setup::{SetupRow, SetupStatus};

use crate::{api_action, ensure_token};

/// `okena setup status`: one line per row. Exits 0 when no row is `todo` or
/// `error`, else 1, so a script can loop on it.
pub fn cli_status(json: bool) -> i32 {
    let reply = ensure_token().and_then(|token| {
        let body =
            serde_json::to_string(&ActionRequest::MachineSetupStatus).map_err(|e| e.to_string())?;
        api_action(&token, &body)
    });
    let reply = match reply {
        Ok(reply) => reply,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let status: SetupStatus = match serde_json::from_str(&reply) {
        Ok(status) => status,
        Err(e) => {
            eprintln!("unexpected answer: {e}");
            return 1;
        }
    };
    if json {
        println!("{reply}");
    } else {
        for row in &status.rows {
            println!("{}", line(row));
        }
    }
    exit_code(&status)
}

/// 0 when the setup is finished, 1 while a row is `todo` or `error`.
fn exit_code(status: &SetupStatus) -> i32 {
    if status.finished() { 0 } else { 1 }
}

/// `id<TAB>state<TAB>detail<TAB>hint`. A tab or line break inside a field
/// becomes a space, so a line is always four fields.
fn line(row: &SetupRow) -> String {
    let field = |text: &str| text.replace(['\t', '\n', '\r'], " ");
    format!(
        "{}\t{}\t{}\t{}",
        field(&row.id),
        row.state.as_str(),
        field(&row.detail),
        field(&row.hint)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use okena_core::setup::SetupState;

    fn row(id: &str, state: SetupState) -> SetupRow {
        SetupRow {
            id: id.into(),
            title: id.into(),
            state,
            detail: "found".into(),
            hint: String::new(),
        }
    }

    fn status(states: &[SetupState]) -> SetupStatus {
        SetupStatus {
            rows: states.iter().map(|s| row("x", *s)).collect(),
        }
    }

    #[test]
    fn exits_zero_only_without_todo_or_error_rows() {
        use SetupState::{Done, Error, Optional, Todo};
        assert_eq!(exit_code(&status(&[])), 0);
        assert_eq!(exit_code(&status(&[Done, Optional])), 0);
        assert_eq!(exit_code(&status(&[Done, Todo])), 1);
        assert_eq!(exit_code(&status(&[Done, Optional, Error])), 1);
    }

    #[test]
    fn a_line_is_four_tab_separated_fields() {
        let mut todo = row("github", SetupState::Todo);
        todo.detail = "not\tlogged in\n".into();
        todo.hint = "gh auth login".into();
        assert_eq!(line(&todo), "github\ttodo\tnot logged in \tgh auth login");
        // A done row keeps its empty hint field.
        assert_eq!(
            line(&row("projects", SetupState::Done)),
            "projects\tdone\tfound\t"
        );
    }

    #[test]
    fn setup_status_parses_with_and_without_json() {
        use crate::parser::{Cli, Command, SetupCmd};
        use clap::Parser as _;
        let json_of = |args: &[&str]| {
            let cli = Cli::try_parse_from(args).expect("parses");
            let Command::Setup {
                cmd: SetupCmd::Status { json },
            } = cli.command
            else {
                panic!("expected setup status");
            };
            json
        };
        assert!(!json_of(&["okena", "setup", "status"]));
        assert!(json_of(&["okena", "setup", "status", "--json"]));
        // `setup` alone names no command.
        assert!(Cli::try_parse_from(["okena", "setup"]).is_err());
    }

    #[test]
    fn reads_the_daemon_reply() {
        let reply = r#"{"rows":[
            {"id":"github","title":"GitHub","state":"done","detail":"logged in as alice","hint":""},
            {"id":"tasks","title":"Task tracker","state":"optional","detail":"no connection","hint":"Settings"}
        ]}"#;
        let status: SetupStatus = serde_json::from_str(reply).expect("parses");
        assert_eq!(status.rows.len(), 2);
        assert_eq!(status.rows[1].state, SetupState::Optional);
        assert_eq!(exit_code(&status), 0);
    }
}
