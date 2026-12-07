//! Step 3: the daemon running on the box, on a loopback port.
//!
//! `~/.okena/run.sh` starts `okena-daemon` in a tmux session named
//! `okena-daemon`, logging to `~/.okena/daemon.log`, and does nothing when
//! that session exists, so it can be run again at will (from a login script,
//! a cron `@reboot`). The port is chosen once on the box (the first free one
//! from 44100) and kept in `~/.okena/port`.
//!
//! tmux is the default. A systemd user unit is written beside it when
//! `systemctl --user` works, for whoever wants the daemon to survive a reboot
//! (`systemctl --user enable --now okena-daemon`); okena does not enable it.
//!
//! The binaries are okena's own in `~/.okena/bin`
//! ([`OWN_BIN`](super::install::OWN_BIN)) or the
//! system's (`/usr/local/bin` in a cmd-twr devbox image).

/// The first port tried on the box.
pub const FIRST_PORT: u16 = 44100;
/// How many ports from [`FIRST_PORT`] are tried.
pub const PORT_SPAN: u16 = 100;

/// `~/.okena/run.sh` for the daemon in `bin` on `port`.
pub fn run_sh(port: u16, bin: &str) -> String {
    let bin = bin.replace('$', "\\$");
    format!(
        r#"#!/bin/sh
# Written by okena when it joined this machine over SSH. Starts okena-daemon
# in the tmux session `okena-daemon`; does nothing while that session exists.
set -eu
if tmux has-session -t okena-daemon 2>/dev/null; then
  exit 0
fi
tmux new-session -d -s okena-daemon "OKENA_REMOTE_PORT={port} RUST_LOG=info exec \"{bin}/okena-daemon\" >>\"\$HOME/.okena/daemon.log\" 2>&1"
"#
    )
}

/// `~/.config/systemd/user/okena-daemon.service` for the daemon in `bin`
/// on `port`.
pub fn systemd_unit(port: u16, bin: &str) -> String {
    let bin = bin.replace("$HOME", "%h");
    format!(
        r#"# Written by okena when it joined this machine over SSH. Not enabled:
# `systemctl --user enable --now okena-daemon` runs the daemon from here
# instead of ~/.okena/run.sh (stop that tmux session first).
[Unit]
Description=okena daemon

[Service]
Environment=OKENA_REMOTE_PORT={port}
Environment=RUST_LOG=info
ExecStart={bin}/okena-daemon
Restart=on-failure
StandardOutput=append:%h/.okena/daemon.log
StandardError=append:%h/.okena/daemon.log

[Install]
WantedBy=default.target
"#
    )
}

/// The script that picks the port, writes `run.sh` (and the unit when
/// `systemd`), starts the daemon — restarting it first when `restart`, after
/// a new install — and waits until it answers. Prints `port=<n>` last.
/// `bin` is the directory of `okena-daemon` and `okena`.
pub fn start_script(restart: bool, systemd: bool, bin: &str) -> String {
    let unit = if systemd {
        format!(
            "mkdir -p \"$HOME/.config/systemd/user\"\ncat > \"$HOME/.config/systemd/user/okena-daemon.service\" <<'OKENA_UNIT'\n{}OKENA_UNIT\nsystemctl --user daemon-reload >/dev/null 2>&1 || true\n",
            systemd_unit(0, bin).replace("OKENA_REMOTE_PORT=0", "OKENA_REMOTE_PORT=__PORT__")
        )
    } else {
        String::new()
    };
    let restart = if restart {
        "if tmux has-session -t okena-daemon 2>/dev/null; then\n  echo \"okena: restarting the daemon on the new build\"\n  tmux kill-session -t okena-daemon\n  sleep 1\nfi\n"
    } else {
        ""
    };
    let run_sh = run_sh(0, bin).replace("OKENA_REMOTE_PORT=0", "OKENA_REMOTE_PORT=__PORT__");
    format!(
        r#"set -eu
OKENA="$HOME/.okena"
BIN="{bin}"
mkdir -p "$OKENA"
listening() {{
  (ss -Htln 2>/dev/null || netstat -tln 2>/dev/null) | grep -Eq "[:.]$1( |$)"
}}
PORT=$(cat "$OKENA/port" 2>/dev/null || true)
case "$PORT" in ''|*[!0-9]*) PORT= ;; esac
if [ -z "$PORT" ]; then
  P={first}
  while [ "$P" -lt {end} ]; do
    if ! listening "$P"; then PORT=$P; break; fi
    P=$((P + 1))
  done
  [ -n "$PORT" ] || {{ echo "okena: no free port in {first}-{last}" >&2; exit 3; }}
  echo "$PORT" > "$OKENA/port"
fi
echo "okena: daemon port $PORT"
cat > "$OKENA/run.sh" <<'OKENA_RUN'
{run_sh}OKENA_RUN
sed -i "s/__PORT__/$PORT/" "$OKENA/run.sh"
chmod +x "$OKENA/run.sh"
{unit}if [ -f "$HOME/.config/systemd/user/okena-daemon.service" ]; then
  sed -i "s/__PORT__/$PORT/" "$HOME/.config/systemd/user/okena-daemon.service"
fi
{restart}"$OKENA/run.sh"
i=0
until "$BIN/okena" health >/dev/null 2>&1; do
  i=$((i + 1))
  if [ "$i" -ge 30 ]; then
    echo "okena: the daemon did not answer within 30 s; the end of $OKENA/daemon.log:" >&2
    tail -n 20 "$OKENA/daemon.log" >&2 || true
    exit 4
  fi
  sleep 1
done
# A daemon started by hand on another port is the one that answers.
ACTUAL=$("$BIN/okena" health --port 2>/dev/null || echo "$PORT")
echo "port=$ACTUAL"
"#,
        first = FIRST_PORT,
        end = FIRST_PORT + PORT_SPAN,
        last = FIRST_PORT + PORT_SPAN - 1,
    )
}

/// The `port=` line [`start_script`] prints last.
pub fn parse_port(stdout: &str) -> Option<u16> {
    stdout
        .lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix("port="))
        .and_then(|p| p.trim().parse().ok())
        .filter(|p| *p != 0)
}

#[cfg(test)]
mod tests {
    use super::super::install::OWN_BIN;
    use super::*;

    #[test]
    fn run_sh_is_idempotent_and_on_loopback_port() {
        let s = run_sh(44107, OWN_BIN);
        assert!(s.starts_with("#!/bin/sh\n"));
        assert!(s.contains("if tmux has-session -t okena-daemon 2>/dev/null; then\n  exit 0\nfi"));
        assert!(s.contains(
            "tmux new-session -d -s okena-daemon \"OKENA_REMOTE_PORT=44107 RUST_LOG=info exec \\\"\\$HOME/.okena/bin/okena-daemon\\\" >>\\\"\\$HOME/.okena/daemon.log\\\" 2>&1\""
        ));
    }

    #[test]
    fn the_start_script_writes_run_sh_with_the_chosen_port() {
        let s = start_script(false, false, OWN_BIN);
        assert!(s.contains("OKENA_REMOTE_PORT=__PORT__"));
        assert!(s.contains("sed -i \"s/__PORT__/$PORT/\" \"$OKENA/run.sh\""));
        assert!(s.contains("P=44100"));
        assert!(s.contains("-lt 44200"));
        assert!(!s.contains("tmux kill-session"));
        assert!(!s.contains("okena-daemon.service <<"));
        let s = start_script(true, true, OWN_BIN);
        assert!(s.contains("tmux kill-session -t okena-daemon"));
        assert!(s.contains("okena-daemon.service\" <<'OKENA_UNIT'"));
        assert!(s.contains("ExecStart=%h/.okena/bin/okena-daemon"));
    }

    #[test]
    fn a_system_install_is_run_from_where_it_is() {
        let s = run_sh(44100, "/usr/local/bin");
        assert!(s.contains("exec \\\"/usr/local/bin/okena-daemon\\\" >>"));
        assert!(
            systemd_unit(44100, "/usr/local/bin")
                .contains("ExecStart=/usr/local/bin/okena-daemon\n")
        );
        let s = start_script(false, true, "/usr/local/bin");
        assert!(s.contains("BIN=\"/usr/local/bin\"\n"));
        assert!(s.contains("until \"$BIN/okena\" health"));
        assert!(!s.contains(".okena/bin"));
    }

    #[test]
    fn the_port_comes_from_the_last_line() {
        assert_eq!(
            parse_port("okena: daemon port 44100\nport=44100\n"),
            Some(44100)
        );
        assert_eq!(parse_port("port=44100\nport=44102"), Some(44102));
        assert_eq!(parse_port("nothing"), None);
        assert_eq!(parse_port("port=0"), None);
    }
}
