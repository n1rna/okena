//! `okena setup apply` and `okena setup export`: setup files
//! (`machine_setup_apply`, `machine_setup_export`; the planning and applying
//! are the daemon's, `okena-daemon-core/src/machines/setup_apply.rs`).
//!
//! The file is read here, on the machine the command runs on, and sent as
//! JSON. See `docs/reference/devbox.md` § Setup file.

use std::io::Read as _;
use std::time::Duration;

use okena_core::api::ActionRequest;
use okena_core::setup_file::{SetupFile, SetupPlan, SetupStep};
use serde_json::Value;

use crate::{api_action, ensure_token};

/// A setup file is a page or two of YAML.
const MAX_BYTES: u64 = 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// Where `okena setup apply` reads its file from.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// `-`
    Stdin,
    Path(String),
    Https(String),
    /// `gh:<owner>/<repo>/<path>[@ref]`, fetched with this machine's `gh`.
    Github {
        owner: String,
        repo: String,
        path: String,
        git_ref: Option<String>,
    },
}

/// Read the argument of `okena setup apply`. Only `https://` and `gh:` name
/// something to fetch; any other `scheme://` is refused, `http://` because
/// nothing would check who answers.
pub(crate) fn parse_source(arg: &str) -> Result<Source, String> {
    let arg = arg.trim();
    if arg == "-" {
        return Ok(Source::Stdin);
    }
    if let Some(spec) = arg.strip_prefix("gh:") {
        return parse_github(spec);
    }
    if let Some((scheme, rest)) = arg.split_once("://") {
        return match scheme.to_ascii_lowercase().as_str() {
            "https" if !rest.is_empty() && !rest.starts_with('/') => {
                Ok(Source::Https(arg.to_string()))
            }
            "https" => Err(format!("{arg}: no host")),
            "http" => Err(format!(
                "{arg}: a setup file is not fetched over http; use https://, gh:<owner>/<repo>/<path> or a local path"
            )),
            other => Err(format!(
                "{arg}: {other}:// is not read; use https://, gh:<owner>/<repo>/<path> or a local path"
            )),
        };
    }
    if arg.is_empty() {
        return Err("no setup file named".into());
    }
    Ok(Source::Path(arg.to_string()))
}

fn parse_github(spec: &str) -> Result<Source, String> {
    let usage = "gh:<owner>/<repo>/<path>[@ref]";
    let (location, git_ref) = match spec.rsplit_once('@') {
        Some((location, git_ref)) => (location, Some(git_ref)),
        None => (spec, None),
    };
    let mut parts = location.splitn(3, '/');
    let (Some(owner), Some(repo), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(format!("gh:{spec}: expected {usage}"));
    };
    let name_ok = |name: &str| {
        !name.is_empty()
            && !name.starts_with(['-', '.'])
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    let segment_ok = |segment: &str| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && !segment
                .chars()
                .any(|c| c.is_control() || matches!(c, '?' | '#' | '%' | '\\'))
    };
    if !name_ok(owner) || !name_ok(repo) {
        return Err(format!("gh:{spec}: expected {usage}"));
    }
    if !path.split('/').all(segment_ok) {
        return Err(format!("gh:{spec}: {path:?} is not a path in a repository"));
    }
    if let Some(git_ref) = git_ref
        && (git_ref.is_empty()
            || git_ref.starts_with('-')
            || !git_ref
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/')))
    {
        return Err(format!("gh:{spec}: {git_ref:?} is not a branch, tag or commit"));
    }
    Ok(Source::Github {
        owner: owner.to_string(),
        repo: repo.to_string(),
        path: path.to_string(),
        git_ref: git_ref.map(str::to_string),
    })
}

/// The arguments of the `gh api` call that prints the file.
pub(crate) fn gh_api_args(
    owner: &str,
    repo: &str,
    path: &str,
    git_ref: Option<&str>,
) -> Vec<String> {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    let encode = |text: &str| utf8_percent_encode(text, NON_ALPHANUMERIC).to_string();
    let path: Vec<String> = path.split('/').map(encode).collect();
    let mut endpoint = format!("repos/{owner}/{repo}/contents/{}", path.join("/"));
    if let Some(git_ref) = git_ref {
        endpoint.push_str(&format!("?ref={}", encode(git_ref)));
    }
    vec![
        "api".into(),
        "-H".into(),
        "Accept: application/vnd.github.raw".into(),
        endpoint,
    ]
}

fn read_source(source: &Source) -> Result<String, String> {
    let too_large = || format!("more than {} KiB: not a setup file", MAX_BYTES / 1024);
    match source {
        Source::Stdin => {
            let mut text = String::new();
            std::io::stdin()
                .take(MAX_BYTES + 1)
                .read_to_string(&mut text)
                .map_err(|e| format!("stdin: {e}"))?;
            if text.len() as u64 > MAX_BYTES {
                return Err(too_large());
            }
            Ok(text)
        }
        Source::Path(path) => {
            let size = std::fs::metadata(path)
                .map_err(|e| format!("{path}: {e}"))?
                .len();
            if size > MAX_BYTES {
                return Err(format!("{path}: {}", too_large()));
            }
            std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
        }
        Source::Https(url) => {
            // A redirect may not leave https.
            let https_only = reqwest::redirect::Policy::custom(|attempt| {
                if attempt.url().scheme() != "https" {
                    attempt.error("redirected away from https")
                } else if attempt.previous().len() > 5 {
                    attempt.error("too many redirects")
                } else {
                    attempt.follow()
                }
            });
            let client = reqwest::blocking::Client::builder()
                .timeout(FETCH_TIMEOUT)
                .redirect(https_only)
                .build()
                .map_err(|e| e.to_string())?;
            let response = client.get(url).send().map_err(|e| format!("{url}: {e}"))?;
            if !response.status().is_success() {
                return Err(format!("{url}: {}", response.status()));
            }
            let mut text = String::new();
            response
                .take(MAX_BYTES + 1)
                .read_to_string(&mut text)
                .map_err(|e| format!("{url}: {e}"))?;
            if text.len() as u64 > MAX_BYTES {
                return Err(format!("{url}: {}", too_large()));
            }
            Ok(text)
        }
        Source::Github {
            owner,
            repo,
            path,
            git_ref,
        } => {
            let output = std::process::Command::new("gh")
                .args(gh_api_args(owner, repo, path, git_ref.as_deref()))
                .env("GH_PROMPT_DISABLED", "1")
                .env("NO_COLOR", "1")
                .stdin(std::process::Stdio::null())
                .output()
                .map_err(|e| format!("gh: {e} (the GitHub CLI reads gh: files)"))?;
            if !output.status.success() {
                let said = String::from_utf8_lossy(&output.stderr);
                return Err(format!(
                    "gh api {owner}/{repo}/{path}: {}",
                    said.lines().next().unwrap_or("failed").trim()
                ));
            }
            if output.stdout.len() as u64 > MAX_BYTES {
                return Err(too_large());
            }
            String::from_utf8(output.stdout).map_err(|_| "the file is not text".to_string())
        }
    }
}

/// YAML (or JSON, which YAML reads) as the JSON the daemon is sent, checked
/// as a setup file first so a mistake is reported before anything is sent.
pub(crate) fn parse_document(text: &str) -> Result<Value, String> {
    let value: Value =
        serde_yaml_ng::from_str(text).map_err(|e| format!("not a setup file: {e}"))?;
    SetupFile::from_json(value.clone())?;
    Ok(value)
}

/// `okena setup apply <source>`: one line per step. Exits 1 when a step is
/// `failed` or `blocked`.
pub fn cli_apply(source: &str, dry_run: bool, json: bool) -> i32 {
    let reply = parse_source(source)
        .and_then(|source| read_source(&source))
        .and_then(|text| parse_document(&text))
        .and_then(|file| {
            let token = ensure_token()?;
            let body = serde_json::to_string(&ActionRequest::MachineSetupApply { file, dry_run })
                .map_err(|e| e.to_string())?;
            api_action(&token, &body)
        });
    print_plan(reply, json)
}

/// `okena import <source> [--dry-run] [--json]`
/// (`machine_import`): the same plan lines and exit code as `setup apply`.
/// The config is read by the daemon, on its machine. `disable_source` is
/// deprecated: the daemon only answers that there is nothing to switch off.
pub fn cli_import(source: &str, dry_run: bool, disable_source: bool, json: bool) -> i32 {
    let reply = ensure_token().and_then(|token| {
        let body = serde_json::to_string(&ActionRequest::MachineImport {
            source: source.to_string(),
            dry_run,
            disable_source,
        })
        .map_err(|e| e.to_string())?;
        api_action(&token, &body)
    });
    print_plan(reply, json)
}

/// Print a plan reply, one line per step or as JSON; the exit code.
fn print_plan(reply: Result<String, String>, json: bool) -> i32 {
    let reply = match reply {
        Ok(reply) => reply,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let plan: SetupPlan = match serde_json::from_str(&reply) {
        Ok(plan) => plan,
        Err(e) => {
            eprintln!("unexpected answer: {e}");
            return 1;
        }
    };
    if json {
        println!("{reply}");
    } else {
        for step in &plan.steps {
            println!("{}", line(step));
        }
    }
    exit_code(&plan)
}

/// 0 unless a step is `failed` or `blocked`.
fn exit_code(plan: &SetupPlan) -> i32 {
    if plan.ok() { 0 } else { 1 }
}

/// `state<TAB>kind<TAB>title<TAB>detail`. A tab or line break inside a field
/// becomes a space, so a line is always four fields.
fn line(step: &SetupStep) -> String {
    let field = |text: &str| text.replace(['\t', '\n', '\r'], " ");
    format!(
        "{}\t{}\t{}\t{}",
        step.state.as_str(),
        field(&step.kind),
        field(&step.title),
        field(&step.detail)
    )
}

const EXPORT_HEADER: &str = "\
# An okena setup file: what this machine's setup has that a teammate's
# should too. Apply it with `okena setup apply <this file>`.
# It holds no keys or tokens: each person enters their own.
";

/// The file as the YAML a team keeps.
pub(crate) fn to_yaml(file: &SetupFile) -> Result<String, String> {
    let yaml = serde_yaml_ng::to_string(file).map_err(|e| e.to_string())?;
    Ok(format!("{EXPORT_HEADER}{yaml}"))
}

/// `okena setup export`: this machine's setup as a setup file, on stdout or
/// in `output`.
pub fn cli_export(output: Option<&str>) -> i32 {
    let yaml = ensure_token()
        .and_then(|token| {
            let body = serde_json::to_string(&ActionRequest::MachineSetupExport)
                .map_err(|e| e.to_string())?;
            api_action(&token, &body)
        })
        .and_then(|reply| {
            let value: Value =
                serde_json::from_str(&reply).map_err(|e| format!("unexpected answer: {e}"))?;
            SetupFile::from_json(value).map_err(|e| format!("unexpected answer: {e}"))
        })
        .and_then(|file| to_yaml(&file));
    match (yaml, output) {
        (Err(e), _) => {
            eprintln!("{e}");
            1
        }
        (Ok(yaml), None) => {
            print!("{yaml}");
            0
        }
        (Ok(yaml), Some(path)) => match std::fs::write(path, yaml) {
            Ok(()) => {
                println!("{path}");
                0
            }
            Err(e) => {
                eprintln!("{path}: {e}");
                1
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use okena_core::setup_file::StepState;

    fn github(owner: &str, repo: &str, path: &str, git_ref: Option<&str>) -> Source {
        Source::Github {
            owner: owner.into(),
            repo: repo.into(),
            path: path.into(),
            git_ref: git_ref.map(str::to_string),
        }
    }

    #[test]
    fn import_cmd_twr_parses() {
        use crate::parser::{Cli, Command, ImportCmd};
        use clap::Parser as _;
        let parse = |args: &[&str]| match Cli::try_parse_from(args) {
            Ok(Cli {
                command: Command::Import { cmd },
                ..
            }) => Some(cmd),
            _ => None,
        };
        assert!(matches!(
            parse(&["okena", "import", "cmd-twr"]),
            Some(ImportCmd::CmdTwr {
                dry_run: false,
                disable_source: false,
                json: false
            })
        ));
        assert!(matches!(
            parse(&["okena", "import", "cmd-twr", "--dry-run", "--disable-source", "--json"]),
            Some(ImportCmd::CmdTwr {
                dry_run: true,
                disable_source: true,
                json: true
            })
        ));
        assert!(parse(&["okena", "import"]).is_none());
        assert!(parse(&["okena", "import", "other-tool"]).is_none());
        // What the daemon is sent: the web client sends the same.
        let body = serde_json::to_value(ActionRequest::MachineImport {
            source: "cmd-twr".into(),
            dry_run: true,
            disable_source: false,
        })
        .expect("json");
        assert_eq!(
            body,
            serde_json::json!({"action": "machine_import", "source": "cmd-twr", "dry_run": true})
        );
    }

    #[test]
    fn sources() {
        assert_eq!(parse_source("-"), Ok(Source::Stdin));
        assert_eq!(
            parse_source("team/okena-setup.yaml"),
            Ok(Source::Path("team/okena-setup.yaml".into()))
        );
        assert_eq!(
            parse_source("/srv/okena-setup.yaml"),
            Ok(Source::Path("/srv/okena-setup.yaml".into()))
        );
        assert_eq!(
            parse_source("https://example.com/acme/okena-setup.yaml"),
            Ok(Source::Https(
                "https://example.com/acme/okena-setup.yaml".into()
            ))
        );
        assert_eq!(
            parse_source("gh:acme/handbook/okena/setup.yaml"),
            Ok(github("acme", "handbook", "okena/setup.yaml", None))
        );
        assert_eq!(
            parse_source("gh:acme/handbook/setup.yaml@release/1.2"),
            Ok(github("acme", "handbook", "setup.yaml", Some("release/1.2")))
        );
    }

    #[test]
    fn http_and_other_schemes_are_refused() {
        let refused = |arg: &str| parse_source(arg).expect_err("refused");
        assert!(refused("http://example.com/setup.yaml").contains("not fetched over http"));
        assert!(refused("HTTP://example.com/setup.yaml").contains("not fetched over http"));
        assert!(refused("ftp://example.com/setup.yaml").contains("ftp://"));
        assert!(refused("file:///etc/setup.yaml").contains("file://"));
        assert!(refused("https://").contains("no host"));
        assert!(refused("").contains("no setup file"));
    }

    #[test]
    fn github_sources_are_checked() {
        for bad in [
            "gh:acme",
            "gh:acme/handbook",
            "gh:acme/handbook/",
            "gh:/handbook/setup.yaml",
            "gh:acme/../setup.yaml",
            "gh:acme/handbook/../../other/contents/x",
            "gh:acme/handbook/a//b.yaml",
            "gh:acme/handbook/setup.yaml?ref=x",
            "gh:-X/handbook/setup.yaml",
            "gh:acme/hand book/setup.yaml",
            "gh:acme/handbook/setup.yaml@",
            "gh:acme/handbook/setup.yaml@-X",
            "gh:acme/handbook/setup.yaml@a b",
        ] {
            assert!(parse_source(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_gh_call_asks_for_the_raw_file() {
        assert_eq!(
            gh_api_args("acme", "handbook", "okena/team setup.yaml", None),
            [
                "api",
                "-H",
                "Accept: application/vnd.github.raw",
                "repos/acme/handbook/contents/okena/team%20setup%2Eyaml",
            ]
        );
        assert_eq!(
            gh_api_args("acme", "handbook", "setup", Some("release/1.2"))[3],
            "repos/acme/handbook/contents/setup?ref=release%2F1%2E2"
        );
    }

    #[test]
    fn a_document_is_yaml_checked_before_it_is_sent() {
        let value = parse_document(
            "version: 1\n\
             repositories:\n\
             \x20 - url: https://example.com/acme/app.git\n\
             \x20   worktree_setup:\n\
             \x20     copy: [.env]\n\
             agent:\n\
             \x20 command: claude\n\
             automations:\n\
             \x20 loops:\n\
             \x20   merge:\n\
             \x20     reviewers: [bob, '{github_login}']\n",
        )
        .expect("parses");
        assert_eq!(
            value["repositories"][0]["worktree_setup"]["copy"][0],
            ".env"
        );
        assert_eq!(
            value["automations"]["loops"]["merge"]["reviewers"][1],
            "{github_login}"
        );
        // JSON is YAML too.
        assert!(parse_document(r#"{"version": 1}"#).is_ok());

        let refused = |text: &str| parse_document(text).expect_err("refused");
        assert!(refused("version: 1\nhooks:\n  on_project_open: make\n").contains("hooks"));
        assert!(refused("version: 3\n").contains("version 3"));
        assert!(refused("repositories: []\n").contains("version"));
        assert!(refused("version: 1\nrepos: []\n").contains("unknown field"));
        assert!(refused("version: [1\n").contains("not a setup file"));
        assert!(
            refused("version: 1\nrepositories:\n  - url: http://example.com/a/b\n")
                .contains("https")
        );
    }

    fn step(state: StepState) -> SetupStep {
        SetupStep::new(
            "repositories.app",
            "repository",
            "Repository app",
            "clone",
            state,
        )
    }

    #[test]
    fn a_line_is_four_tab_separated_fields() {
        let mut todo = step(StepState::Todo);
        todo.detail = "clone\thttps://example.com/acme/app.git\nto /data/repos/app".into();
        assert_eq!(
            line(&todo),
            "todo\trepository\tRepository app\tclone https://example.com/acme/app.git to /data/repos/app"
        );
        let mut done = step(StepState::Done);
        done.detail.clear();
        assert_eq!(line(&done), "done\trepository\tRepository app\t");
    }

    #[test]
    fn exits_one_when_a_step_failed_or_is_blocked() {
        use StepState::{Blocked, Done, Failed, Skipped, Todo};
        let plan = |states: &[StepState]| SetupPlan {
            steps: states.iter().map(|s| step(*s)).collect(),
        };
        assert_eq!(exit_code(&plan(&[])), 0);
        // A dry run's `todo` steps are not a failure.
        assert_eq!(exit_code(&plan(&[Done, Todo, Skipped])), 0);
        assert_eq!(exit_code(&plan(&[Done, Failed])), 1);
        assert_eq!(exit_code(&plan(&[Done, Blocked, Todo])), 1);
    }

    #[test]
    fn setup_apply_and_export_parse() {
        use crate::parser::{Cli, Command, SetupCmd};
        use clap::Parser as _;
        let parse = |args: &[&str]| match Cli::try_parse_from(args) {
            Ok(Cli {
                command: Command::Setup { cmd },
                ..
            }) => Some(cmd),
            _ => None,
        };
        match parse(&["okena", "setup", "apply", "gh:acme/handbook/setup.yaml"]) {
            Some(SetupCmd::Apply {
                source,
                dry_run,
                json,
            }) => {
                assert_eq!(source, "gh:acme/handbook/setup.yaml");
                assert!(!dry_run && !json);
            }
            _ => panic!("expected setup apply"),
        }
        match parse(&["okena", "setup", "apply", "--dry-run", "--json", "-"]) {
            Some(SetupCmd::Apply {
                source,
                dry_run,
                json,
            }) => {
                assert_eq!(source, "-");
                assert!(dry_run && json);
            }
            _ => panic!("expected setup apply"),
        }
        // The file is not optional.
        assert!(parse(&["okena", "setup", "apply"]).is_none());
        assert!(matches!(
            parse(&["okena", "setup", "export"]),
            Some(SetupCmd::Export { output: None })
        ));
        match parse(&["okena", "setup", "export", "--output", "team.yaml"]) {
            Some(SetupCmd::Export { output }) => assert_eq!(output.as_deref(), Some("team.yaml")),
            _ => panic!("expected setup export"),
        }
    }

    #[test]
    fn an_export_is_yaml_that_reads_back() {
        let file = SetupFile::from_json(serde_json::json!({
            "version": 1,
            "repositories": [{"url": "git@example.com:acme/app.git", "dir": "app-main"}],
            "agent": {"command": "claude", "permission_mode": "auto"},
            "tasks": {"provider": "linear"},
            "automations": {"loops": {"merge": {"reviewers": ["{github_login}"]}}}
        }))
        .expect("a setup file");
        let yaml = to_yaml(&file).expect("yaml");
        assert!(yaml.starts_with("# An okena setup file"));
        assert!(yaml.contains("version: 1"));
        let read = SetupFile::from_json(parse_document(&yaml).expect("parses")).expect("reads");
        assert_eq!(read, file);
    }
}
