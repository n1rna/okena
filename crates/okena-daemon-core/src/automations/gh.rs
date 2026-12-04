//! GitHub through the `gh` CLI, under whatever account it is logged in as.
//! Blocking: call from the blocking pool.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

use parking_lot::Mutex;

/// ETag and body per REST path: a 304 costs no rate-limit quota.
static ETAGS: Mutex<Option<HashMap<String, (String, String)>>> = Mutex::new(None);

fn gh() -> Command {
    let mut cmd = match okena_git::repository::resolved_gh_path() {
        Some(path) => Command::new(path),
        None => Command::new("gh"),
    };
    cmd.env("GH_PROMPT_DISABLED", "1").env("NO_COLOR", "1");
    cmd
}

/// Run gh with `args` in `cwd`, returning stdout, or stderr's gist on failure.
pub fn run(args: &[&str], cwd: Option<&Path>) -> Result<String, String> {
    let mut cmd = gh();
    cmd.args(args);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    let out = cmd.output().map_err(|e| format!("could not run gh: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("gh failed");
        Err(line.trim().to_string())
    }
}

/// `GET <path>` over REST, sending the last ETag seen for it.
pub fn rest_get(path: &str) -> Result<String, String> {
    let cached = ETAGS.lock().as_ref().and_then(|m| m.get(path).cloned());
    let mut args = vec!["api", "-i", "-X", "GET", path];
    let header;
    if let Some((etag, _)) = &cached {
        header = format!("If-None-Match: {etag}");
        args.extend(["-H", &header]);
    }
    let mut cmd = gh();
    cmd.args(&args);
    let out = cmd.output().map_err(|e| format!("could not run gh: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (status, headers, body) = split_response(&text);
    if status == 304
        && let Some((_, body)) = cached
    {
        return Ok(body);
    }
    if status != 200 {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().find(|l| !l.trim().is_empty());
        return Err(match line {
            Some(line) => line.trim().to_string(),
            None => format!("GitHub answered HTTP {status} for {path}"),
        });
    }
    if let Some(etag) = header_value(headers, "etag") {
        ETAGS
            .lock()
            .get_or_insert_with(HashMap::new)
            .insert(path.to_string(), (etag.to_string(), body.to_string()));
    }
    Ok(body.to_string())
}

/// `gh api -i` output: the status line's code, the headers, the body.
fn split_response(text: &str) -> (u16, &str, &str) {
    let (head, body) = text
        .split_once("\r\n\r\n")
        .or_else(|| text.split_once("\n\n"))
        .unwrap_or((text, ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    (status, head, body)
}

fn header_value<'a>(headers: &'a str, name: &str) -> Option<&'a str> {
    headers.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

/// The newest PR whose head is `branch`, in the repository at `cwd`.
pub fn pr_for_branch(cwd: &Path, branch: &str) -> Result<Option<(String, String)>, String> {
    let out = run(
        &[
            "pr",
            "list",
            "--head",
            branch,
            "--state",
            "all",
            "--json",
            "state,url",
            "--limit",
            "1",
        ],
        Some(cwd),
    )?;
    let list: Vec<serde_json::Value> =
        serde_json::from_str(&out).map_err(|e| format!("could not read gh's PR list: {e}"))?;
    Ok(list.first().and_then(|pr| {
        Some((
            pr.get("state")?.as_str()?.to_string(),
            pr.get("url")?.as_str()?.to_string(),
        ))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_response_splits_into_status_headers_and_body() {
        let text = "HTTP/2.0 304 Not Modified\r\nEtag: W/\"abc\"\r\n\r\n";
        let (status, headers, body) = split_response(text);
        assert_eq!(status, 304);
        assert_eq!(header_value(headers, "ETag"), Some("W/\"abc\""));
        assert_eq!(body, "");
        let (status, _, body) = split_response("HTTP/2.0 200 OK\nX: y\n\n{\"a\":1}");
        assert_eq!((status, body), (200, "{\"a\":1}"));
    }
}
