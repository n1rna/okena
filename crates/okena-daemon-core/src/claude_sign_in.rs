//! Signing in to another Claude account in the browser: runs
//! `claude setup-token` in a terminal nobody sees, hands out the page it wants
//! opened, and reads the token it prints. The page answers to a port `claude`
//! listens on, so nothing has to be copied. Checked on Claude Code 2.1.358.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use okena_core::ai_proxy::Secret;
use okena_terminal::terminal::{Terminal, TerminalSize, TerminalTransport};
use parking_lot::Mutex;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};

/// How long a person may take in the browser.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
const POLL: Duration = Duration::from_millis(200);
/// Wide, so the token and the errors stay on one line.
const COLS: u16 = 400;
const ROWS: u16 = 60;
const TOKEN_PREFIX: &str = "sk-ant-oat01-";
/// `claude` prints this under the token: with it on screen, the token is whole.
const AFTER_TOKEN: &str = "Store this token";

/// The keyboard of the hidden terminal: only the emulator's answers to what
/// `claude` asks a terminal go in.
struct Keyboard(Mutex<Box<dyn Write + Send>>);

impl TerminalTransport for Keyboard {
    fn send_input(&self, _: &str, data: &[u8]) {
        let mut writer = self.0.lock();
        if let Err(e) = writer.write_all(data).and_then(|()| writer.flush()) {
            log::debug!("[claude-accounts] sign-in terminal closed: {e}");
        }
    }
    fn resize(&self, _: &str, _: u16, _: u16) {}
    fn uses_mouse_backend(&self) -> bool {
        false
    }
}

/// Sign in with `claude` (a program name or path) and return the token.
/// `waiting` is called once, when the browser is up to the person, with the
/// page to open, or `None` where `claude` opens it itself. Blocks.
pub(crate) fn sign_in(
    claude: &str,
    cancelled: &AtomicBool,
    waiting: impl Fn(Option<String>),
) -> Result<Secret, String> {
    // Its own config directory: the login in use must not be touched, and
    // nothing of the new account stays behind.
    let dir = tempfile::Builder::new()
        .prefix("okena-claude-")
        .tempdir()
        .map_err(|e| format!("could not make a temporary folder: {e}"))?;
    let page = dir.path().join("page");

    let mut command = CommandBuilder::new(claude);
    command.arg("setup-token");
    command.cwd(dir.path());
    // A key or account in the environment would be used instead of asking.
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if text.starts_with("CLAUDE") || text.starts_with("ANTHROPIC") {
            command.env_remove(&name);
        }
    }
    command.env("CLAUDE_CONFIG_DIR", dir.path());
    command.env("TERM", "xterm-256color");
    #[cfg(unix)]
    {
        command.env("PATH", okena_terminal::session_backend::get_extended_path());
        command.env("BROWSER", page_catcher(dir.path())?);
    }

    let pty = native_pty_system()
        .openpty(PtySize {
            rows: ROWS,
            cols: COLS,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| format!("could not open a terminal: {e}"))?;
    let mut reader = pty
        .master
        .try_clone_reader()
        .map_err(|e| format!("could not read the terminal: {e}"))?;
    let writer = pty
        .master
        .take_writer()
        .map_err(|e| format!("could not write to the terminal: {e}"))?;
    let mut child = pty.slave.spawn_command(command).map_err(|e| {
        log::warn!("[claude-accounts] could not start claude: {e}");
        "could not start `claude`; is Claude Code installed on this machine?".to_string()
    })?;
    drop(pty.slave);

    let (send, output) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buffer) {
            if n == 0 || send.send(buffer[..n].to_vec()).is_err() {
                break;
            }
        }
    });

    let terminal = Terminal::new(
        "claude-sign-in".into(),
        TerminalSize {
            cols: COLS,
            rows: ROWS,
            ..TerminalSize::default()
        },
        Arc::new(Keyboard(Mutex::new(writer))),
        String::new(),
    );
    let started = Instant::now();
    let mut told = false;
    let result = loop {
        let mut closed = false;
        match output.recv_timeout(POLL) {
            Ok(bytes) => {
                terminal.process_output(&bytes);
                while let Ok(more) = output.try_recv() {
                    terminal.process_output(&more);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                closed = matches!(child.try_wait(), Ok(Some(_)));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => closed = true,
        }
        if cancelled.load(Ordering::SeqCst) {
            break Err("cancelled".into());
        }
        if let Some(result) = outcome(&terminal.visible_text(), closed) {
            break result;
        }
        if !told {
            let url = std::fs::read_to_string(&page)
                .ok()
                .map(|url| url.trim().to_string())
                .filter(|url| url.starts_with("https://"));
            if url.is_some() || !cfg!(unix) {
                told = true;
                waiting(url);
            }
        }
        if started.elapsed() > PATIENCE {
            break Err("nobody signed in within 10 minutes".into());
        }
    };
    if let Err(e) = child.kill() {
        log::debug!("[claude-accounts] claude had already ended: {e}");
    }
    let _ = child.wait();
    result
}

/// A "browser" that writes down the page instead of opening it, so the client
/// can open it, and again, or in another browser than the default one.
#[cfg(unix)]
fn page_catcher(dir: &Path) -> Result<std::path::PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("browser");
    let text = "#!/bin/sh\nd=$(dirname \"$0\")\nprintf '%s' \"$1\" >\"$d/page.new\" && mv \"$d/page.new\" \"$d/page\"\n";
    std::fs::write(&script, text)
        .and_then(|()| std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)))
        .map_err(|e| format!("could not prepare the sign-in: {e}"))?;
    Ok(script)
}

/// What the screen says about the end of the sign-in; `None` while it goes on.
fn outcome(screen: &str, closed: bool) -> Option<Result<Secret, String>> {
    if closed || screen.contains(AFTER_TOKEN) {
        let token = screen.split_whitespace().find(|word| {
            word.strip_prefix(TOKEN_PREFIX).is_some_and(|rest| {
                !rest.is_empty()
                    && rest
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
            })
        });
        if let Some(token) = token {
            return Some(Ok(Secret(token.to_string())));
        }
    }
    let error = screen
        .lines()
        .find_map(|line| line.split_once("OAuth error:"))
        .map(|(_, error)| error.trim().to_string());
    if let Some(error) = error {
        return Some(Err(error));
    }
    closed.then(|| {
        // Its last words, e.g. a policy that does not allow such tokens.
        let last = screen.lines().rev().map(str::trim).find(|l| !l.is_empty());
        Err(match last {
            Some(line) if !line.contains("sk-ant-") => format!("claude stopped: {line}"),
            _ => "claude stopped before the sign-in was done".into(),
        })
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A `claude` that asks for the browser like the real one, then runs `end`.
    fn fake(end: &str) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claude");
        let text = format!(
            "#!/bin/sh\n[ \"$1\" = setup-token ] || exit 9\n\"$BROWSER\" 'https://claude.example/authorize?a=1&b=2'\nprintf 'Opening browser to sign in\\r\\n'\n{end}\n"
        );
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let program = path.display().to_string();
        (dir, program)
    }

    fn run(end: &str) -> (Result<Secret, String>, Vec<Option<String>>) {
        let (_dir, claude) = fake(end);
        let pages = Mutex::new(Vec::new());
        let result = sign_in(&claude, &AtomicBool::new(false), |page| {
            pages.lock().push(page);
        });
        (result, pages.into_inner())
    }

    #[test]
    fn the_page_is_handed_out_and_the_token_is_read() {
        // Drawn in pieces, as `claude` redraws only the cells that change.
        let (result, pages) = run(
            "sleep 1\nprintf 'Your OAuth token (valid for 1 year):\\r\\n\\r\\nsk-ant-oat01-abc'\nsleep 0.5\nprintf '\\033[17Gdef_-9\\r\\n\\r\\nStore this token securely.\\r\\n'\nsleep 30",
        );
        assert_eq!(result.unwrap().0, "sk-ant-oat01-abcdef_-9");
        assert_eq!(
            pages,
            [Some("https://claude.example/authorize?a=1&b=2".to_string())]
        );
    }

    #[test]
    fn a_refusal_and_an_early_end_say_why() {
        let (result, _) = run("printf 'x OAuth error: That code was refused.\\r\\n'\nsleep 30");
        assert_eq!(result.unwrap_err(), "That code was refused.");
        let (result, _) = run("printf 'This policy does not permit it.\\r\\n'\nexit 1");
        assert_eq!(
            result.unwrap_err(),
            "claude stopped: This policy does not permit it."
        );
    }

    #[test]
    fn a_missing_claude_is_said_plainly() {
        let result = sign_in("/nonexistent/claude", &AtomicBool::new(false), |_| {});
        assert!(result.unwrap_err().contains("installed"));
    }

    #[test]
    fn cancelling_ends_it() {
        let (_dir, claude) = fake("sleep 30");
        let cancelled = AtomicBool::new(false);
        let started = Instant::now();
        let result = sign_in(&claude, &cancelled, |_| {
            cancelled.store(true, Ordering::SeqCst)
        });
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn half_a_token_is_not_taken() {
        assert!(outcome("sk-ant-oat01-abc", false).is_none());
    }
}
