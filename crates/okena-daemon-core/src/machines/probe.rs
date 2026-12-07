//! Step 1: what the box is and what it has.
//!
//! One script prints `key=value` lines; [`parse`] reads them. Unknown keys
//! are ignored, so a newer probe against an older parser still reads.

/// What the probe found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Probe {
    /// `uname -s`.
    pub os: String,
    /// `uname -m`.
    pub arch: String,
    /// `ID` from `/etc/os-release` (`ubuntu`, `debian`, `fedora`, …).
    pub distro: String,
    /// `PRETTY_NAME` from `/etc/os-release`.
    pub distro_name: String,
    pub home: String,
    pub user: String,
    pub root: bool,
    pub tmux: bool,
    pub git: bool,
    /// A C compiler (`cc`), which the Rust build needs for its C parts.
    pub cc: bool,
    pub curl: bool,
    pub wget: bool,
    /// `cargo` on `PATH` or in `~/.cargo/bin`.
    pub cargo: bool,
    /// `systemctl --user` answers.
    pub systemd_user: bool,
    /// Free space on `$HOME`, in KiB.
    pub free_kib: Option<u64>,
    /// `~/.okena/bin/okena-daemon` and `okena` are both there.
    pub installed: bool,
    /// The commit `~/.okena/bin/okena.commit` says they were built from.
    pub installed_commit: Option<String>,
    /// The directory of an `okena-daemon` and `okena` on `PATH` outside
    /// `~/.okena/bin`: installed by the system or an image (a cmd-twr devbox
    /// has them in `/usr/local/bin`). okena does not replace these.
    pub system_bin: Option<String>,
    /// What that `okena-daemon --version` says (`0.5.0`).
    pub system_version: Option<String>,
    /// The port of a daemon already answering there, whoever started it.
    pub running_port: Option<u16>,
    /// The version that daemon reports.
    pub running_version: Option<String>,
}

/// The probe, as one script. Plain POSIX `sh`; prints only `key=value`.
pub const SCRIPT: &str = r#"
have() { command -v "$1" >/dev/null 2>&1; }
yn() { if "$@" >/dev/null 2>&1; then echo yes; else echo no; fi; }
echo "os=$(uname -s)"
echo "arch=$(uname -m)"
if [ -r /etc/os-release ]; then
  . /etc/os-release
  echo "distro=${ID:-}"
  echo "distro_name=${PRETTY_NAME:-}"
fi
echo "home=$HOME"
echo "user=$(id -un)"
echo "root=$( [ "$(id -u)" = 0 ] && echo yes || echo no )"
echo "tmux=$(yn have tmux)"
echo "git=$(yn have git)"
echo "cc=$(yn have cc)"
echo "curl=$(yn have curl)"
echo "wget=$(yn have wget)"
if have cargo || [ -x "$HOME/.cargo/bin/cargo" ]; then echo cargo=yes; else echo cargo=no; fi
echo "systemd_user=$(yn systemctl --user show-environment)"
echo "free_kib=$(df -Pk "$HOME" 2>/dev/null | awk 'NR==2 {print $4}')"
if [ -x "$HOME/.okena/bin/okena-daemon" ] && [ -x "$HOME/.okena/bin/okena" ]; then
  echo installed=yes
  echo "installed_commit=$(cat "$HOME/.okena/bin/okena.commit" 2>/dev/null)"
else
  echo installed=no
fi
CLI=
[ -x "$HOME/.okena/bin/okena" ] && CLI="$HOME/.okena/bin/okena"
if have okena-daemon && have okena; then
  d=$(dirname "$(command -v okena-daemon)")
  if [ "$d" != "$HOME/.okena/bin" ] && [ -x "$d/okena" ]; then
    echo "system_bin=$d"
    echo "system_version=$("$d/okena-daemon" --version 2>/dev/null | awk '{print $2}')"
    CLI="$d/okena"
  fi
fi
if [ -n "$CLI" ]; then
  echo "running_port=$("$CLI" health --port 2>/dev/null)"
  echo "running_version=$("$CLI" health 2>/dev/null | cut -f2)"
fi
"#;

pub fn parse(output: &str) -> Probe {
    let mut p = Probe::default();
    for line in output.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let yes = value == "yes";
        match key.trim() {
            "os" => p.os = value.into(),
            "arch" => p.arch = value.into(),
            "distro" => p.distro = value.trim_matches('"').to_ascii_lowercase(),
            "distro_name" => p.distro_name = value.trim_matches('"').into(),
            "home" => p.home = value.into(),
            "user" => p.user = value.into(),
            "root" => p.root = yes,
            "tmux" => p.tmux = yes,
            "git" => p.git = yes,
            "cc" => p.cc = yes,
            "curl" => p.curl = yes,
            "wget" => p.wget = yes,
            "cargo" => p.cargo = yes,
            "systemd_user" => p.systemd_user = yes,
            "free_kib" => p.free_kib = value.parse().ok(),
            "installed" => p.installed = yes,
            "installed_commit" => {
                p.installed_commit = Some(value)
                    .filter(|v| v.len() >= 7 && v.bytes().all(|b| b.is_ascii_hexdigit()))
                    .map(str::to_ascii_lowercase)
            }
            "system_bin" => p.system_bin = Some(value).filter(|v| safe_path(v)).map(str::to_string),
            "system_version" => p.system_version = version(value),
            "running_port" => p.running_port = value.parse().ok().filter(|p| *p != 0),
            "running_version" => p.running_version = version(value),
            _ => {}
        }
    }
    p
}

/// An absolute path okena can put in a script unquoted-safe: no quotes,
/// spaces or shell syntax.
fn safe_path(v: &str) -> bool {
    v.starts_with('/')
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._+-".contains(&b))
}

/// A version as `okena-daemon --version` or `/health` print it.
fn version(v: &str) -> Option<String> {
    Some(v)
        .filter(|v| !v.is_empty() && v.len() <= 40)
        .filter(|v| {
            v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        })
        .map(str::to_string)
}

impl Probe {
    /// Refuse a box okena cannot run on, before anything is changed there.
    pub fn check(&self) -> Result<(), String> {
        if self.os.is_empty() {
            return Err("the probe printed nothing; is this a POSIX shell account?".into());
        }
        if self.os != "Linux" {
            return Err(format!(
                "{} is not supported yet: okena joins Linux boxes over SSH",
                self.os
            ));
        }
        Ok(())
    }

    /// One line per fact, for the step's log and the `machine-setup` brief.
    pub fn describe(&self) -> String {
        let yn = |b: bool| if b { "yes" } else { "no" };
        let distro = if self.distro_name.is_empty() {
            self.distro.as_str()
        } else {
            self.distro_name.as_str()
        };
        let free = self
            .free_kib
            .map(|k| format!("{:.1} GiB", k as f64 / (1024.0 * 1024.0)))
            .unwrap_or_else(|| "unknown".into());
        let installed = match (&self.installed, &self.installed_commit) {
            (false, _) => "no".to_string(),
            (true, Some(c)) => format!("yes, commit {}", short(c)),
            (true, None) => "yes, commit unknown".to_string(),
        };
        [
            format!("- System: {} {} ({distro})", self.os, self.arch),
            format!(
                "- User: {}{} (home {})",
                self.user,
                if self.root { ", root" } else { "" },
                self.home
            ),
            format!(
                "- Tools: tmux {}, git {}, cc {}, cargo {}, curl {}",
                yn(self.tmux),
                yn(self.git),
                yn(self.cc),
                yn(self.cargo),
                yn(self.curl || self.wget)
            ),
            format!("- systemd user units: {}", yn(self.systemd_user)),
            format!("- Free disk on home: {free}"),
            format!("- okena installed: {installed}"),
            format!(
                "- okena from the system: {}",
                match (&self.system_bin, &self.system_version) {
                    (None, _) => "no".to_string(),
                    (Some(bin), Some(v)) => format!("{v} in {bin}"),
                    (Some(bin), None) => format!("in {bin}"),
                }
            ),
            format!(
                "- okena daemon running: {}",
                match (self.running_port, &self.running_version) {
                    (None, _) => "no".to_string(),
                    (Some(port), Some(v)) => format!("{v} on port {port}"),
                    (Some(port), None) => format!("on port {port}"),
                }
            ),
        ]
        .join("\n")
    }
}

/// The first seven characters of a commit.
pub fn short(commit: &str) -> &str {
    &commit[..commit.len().min(7)]
}

#[cfg(test)]
mod tests {
    use super::*;

    const UBUNTU: &str = "os=Linux
arch=x86_64
distro=ubuntu
distro_name=Ubuntu 24.04.1 LTS
home=/home/dev
user=dev
root=no
tmux=yes
git=yes
cc=no
curl=yes
wget=no
cargo=no
systemd_user=yes
free_kib=52428800
installed=yes
installed_commit=897E7A7F0123456789abcdef0123456789abcdef
";

    #[test]
    fn probe_output_is_parsed() {
        let p = parse(UBUNTU);
        assert_eq!(p.os, "Linux");
        assert_eq!(p.arch, "x86_64");
        assert_eq!(p.distro, "ubuntu");
        assert_eq!(p.distro_name, "Ubuntu 24.04.1 LTS");
        assert_eq!(p.home, "/home/dev");
        assert!(!p.root && p.tmux && p.git && !p.cc && p.curl && !p.cargo);
        assert!(p.systemd_user && p.installed);
        assert_eq!(p.free_kib, Some(52_428_800));
        assert_eq!(
            p.installed_commit.as_deref(),
            Some("897e7a7f0123456789abcdef0123456789abcdef")
        );
        assert!(p.check().is_ok());
    }

    #[test]
    fn noise_and_unknown_keys_are_ignored() {
        let p =
            parse("Welcome to the box!\nos=Linux\nnew_key=1\ninstalled=no\ninstalled_commit=\n");
        assert_eq!(p.os, "Linux");
        assert!(!p.installed);
        assert_eq!(p.installed_commit, None);
        assert_eq!(p.free_kib, None);
    }

    #[test]
    fn a_garbage_commit_file_is_no_commit() {
        let p = parse("installed=yes\ninstalled_commit=not a sha\n");
        assert!(p.installed);
        assert_eq!(p.installed_commit, None);
    }

    #[test]
    fn a_system_install_and_a_running_daemon_are_read() {
        let p = parse(
            "installed=no\nsystem_bin=/usr/local/bin\nsystem_version=0.5.0\nrunning_port=44100\nrunning_version=0.5.0\n",
        );
        assert_eq!(p.system_bin.as_deref(), Some("/usr/local/bin"));
        assert_eq!(p.system_version.as_deref(), Some("0.5.0"));
        assert_eq!(p.running_port, Some(44100));
        assert_eq!(p.running_version.as_deref(), Some("0.5.0"));
        let d = p.describe();
        assert!(d.contains("okena from the system: 0.5.0 in /usr/local/bin"));
        assert!(d.contains("okena daemon running: 0.5.0 on port 44100"));
    }

    #[test]
    fn nothing_running_and_unsafe_paths_read_as_absent() {
        let p = parse("system_bin=/opt/my okena\"; rm -rf ~\nrunning_port=\nrunning_version=\n");
        assert_eq!(p.system_bin, None);
        assert_eq!(p.running_port, None);
        assert_eq!(p.running_version, None);
        assert!(parse("").describe().contains("okena daemon running: no"));
    }

    #[test]
    fn only_linux_is_joined() {
        assert!(parse("os=Darwin\n").check().is_err());
        assert!(parse("").check().is_err());
    }

    #[test]
    fn the_description_names_what_is_missing() {
        let d = parse(UBUNTU).describe();
        assert!(d.contains("Linux x86_64 (Ubuntu 24.04.1 LTS)"));
        assert!(d.contains("cc no"));
        assert!(d.contains("50.0 GiB"));
        assert!(d.contains("commit 897e7a7"));
    }
}
