//! Step 2: okena on the box, built from source at this build's commit.
//!
//! An install of the same commit is kept. Otherwise the box clones the
//! repository at that commit, builds `okena-daemon` and the headless `okena`
//! CLI in release mode, and installs both into `~/.okena/bin/` with the
//! commit beside them (`okena.commit`), which the next probe reads.
//!
//! An install the system made (an image's `/usr/local/bin`, as on a cmd-twr
//! devbox) wins over all of that: okena runs it, or attaches to the daemon
//! it already runs, and builds nothing.

use super::probe::{Probe, short};

/// Free space a release build needs on `$HOME`, in KiB (the toolchain, the
/// checkout and `target/`).
pub const BUILD_FREE_KIB: u64 = 6 * 1024 * 1024;

/// What the install and run steps do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// okena is installed by the system in `bin`, and its daemon already
    /// answers on `port`: nothing to install or start.
    Attach {
        bin: String,
        port: u16,
        version: Option<String>,
    },
    /// okena is installed by the system in `bin` but not running: start it.
    System {
        bin: String,
        version: Option<String>,
    },
    /// The box already runs this commit.
    Reuse { commit: String },
    /// Build from source. `reason` says why the install there is not kept.
    Build { reason: String },
}

impl Plan {
    /// The directory the box's `okena-daemon` and `okena` are in, as a
    /// script writes it inside double quotes.
    pub fn bin(&self) -> &str {
        match self {
            Plan::Attach { bin, .. } | Plan::System { bin, .. } => bin,
            Plan::Reuse { .. } | Plan::Build { .. } => OWN_BIN,
        }
    }
}

/// Where okena installs what it builds, for a script.
pub const OWN_BIN: &str = "$HOME/.okena/bin";

/// Attach, start the system's install, keep okena's own, or build? `local`
/// is the commit this daemon was built from; empty when unknown, which never
/// matches.
pub fn plan(probe: &Probe, local: &str) -> Plan {
    if let Some(bin) = &probe.system_bin {
        return match probe.running_port {
            Some(port) => Plan::Attach {
                bin: bin.clone(),
                port,
                version: probe.running_version.clone(),
            },
            None => Plan::System {
                bin: bin.clone(),
                version: probe.system_version.clone(),
            },
        };
    }
    own_plan(probe, local)
}

/// Keep okena's own install in `~/.okena/bin`, or build?
fn own_plan(probe: &Probe, local: &str) -> Plan {
    if !probe.installed {
        return Plan::Build {
            reason: "okena is not installed there".into(),
        };
    }
    match probe.installed_commit.as_deref() {
        Some(installed) if !local.is_empty() && installed.eq_ignore_ascii_case(local) => {
            Plan::Reuse {
                commit: installed.to_string(),
            }
        }
        Some(installed) if local.is_empty() => Plan::Build {
            reason: format!(
                "this okena does not know its own commit, so the install there ({}) cannot be matched",
                short(installed)
            ),
        },
        Some(installed) => Plan::Build {
            reason: format!(
                "the install there is {}, this okena is {}",
                short(installed),
                short(local)
            ),
        },
        None => Plan::Build {
            reason: "the install there does not say which commit it is".into(),
        },
    }
}

/// System packages a build needs that the box lacks, as tool names.
pub fn missing_tools(probe: &Probe) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if !probe.git {
        missing.push("git");
    }
    if !probe.cc {
        missing.push("cc");
    }
    if !probe.tmux {
        missing.push("tmux");
    }
    // rustup's installer is fetched with one of them.
    if !probe.cargo && !probe.curl && !probe.wget {
        missing.push("curl");
    }
    missing
}

/// The command that installs `tools` on the box's distribution, with `sudo`
/// unless the user is root. `None` for a distribution okena does not know.
pub fn package_command(distro: &str, tools: &[&str], root: bool) -> Option<String> {
    let (installer, package): (&str, fn(&str) -> &'static str) = match distro {
        "ubuntu" | "debian" | "pop" | "linuxmint" | "raspbian" => {
            ("apt-get update && apt-get install -y", |t| match t {
                "cc" => "build-essential",
                "git" => "git",
                "tmux" => "tmux",
                _ => "curl",
            })
        }
        "fedora" | "rhel" | "centos" | "rocky" | "almalinux" | "amzn" => {
            ("dnf install -y", |t| match t {
                "cc" => "gcc gcc-c++ make",
                "git" => "git",
                "tmux" => "tmux",
                _ => "curl",
            })
        }
        "arch" | "manjaro" | "endeavouros" => ("pacman -Sy --noconfirm", |t| match t {
            "cc" => "base-devel",
            "git" => "git",
            "tmux" => "tmux",
            _ => "curl",
        }),
        "alpine" => ("apk add", |t| match t {
            "cc" => "build-base",
            "git" => "git",
            "tmux" => "tmux",
            _ => "curl",
        }),
        "opensuse" | "opensuse-leap" | "opensuse-tumbleweed" | "sles" => {
            ("zypper install -y", |t| match t {
                "cc" => "gcc gcc-c++ make",
                "git" => "git",
                "tmux" => "tmux",
                _ => "curl",
            })
        }
        _ => return None,
    };
    let packages: Vec<&str> = tools.iter().map(|t| package(t)).collect();
    let command = format!("{installer} {}", packages.join(" "));
    Some(if root {
        command
    } else if command.contains("&&") {
        format!("sudo sh -c '{command}'")
    } else {
        format!("sudo {command}")
    })
}

/// Refuse a build the box cannot finish, before cloning anything: missing
/// packages (installed when the user is root) and too little disk.
/// `Ok(Some(cmd))` asks the caller to run `cmd` as root first.
pub fn preflight(probe: &Probe) -> Result<Option<String>, String> {
    let missing = missing_tools(probe);
    let packages = if missing.is_empty() {
        None
    } else {
        let command = package_command(&probe.distro, &missing, probe.root);
        match (command, probe.root) {
            (Some(command), true) => Some(command),
            (Some(command), false) => {
                return Err(format!(
                    "the box lacks {}; install them there with `{command}` and join again",
                    missing.join(", ")
                ));
            }
            (None, _) => {
                return Err(format!(
                    "the box lacks {}; install them there and join again",
                    missing.join(", ")
                ));
            }
        }
    };
    if let Some(free) = probe.free_kib
        && free < BUILD_FREE_KIB
    {
        return Err(format!(
            "building okena needs about {} GiB free on the home disk; it has {:.1} GiB",
            BUILD_FREE_KIB / (1024 * 1024),
            free as f64 / (1024.0 * 1024.0)
        ));
    }
    Ok(packages)
}

/// Quote `s` for `sh` in single quotes.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The build, as one script. `commit` empty builds the default branch's tip.
pub fn build_script(repo_url: &str, commit: &str) -> String {
    let repo = sh_quote(repo_url);
    let commit = sh_quote(commit);
    format!(
        r#"set -eu
REPO={repo}
COMMIT={commit}
OKENA="$HOME/.okena"
SRC="$OKENA/src/okena"
mkdir -p "$OKENA/bin" "$OKENA/src"
export PATH="$HOME/.cargo/bin:$PATH"
if ! command -v cargo >/dev/null 2>&1; then
  echo "okena: installing the Rust toolchain into $HOME/.cargo (rustup)"
  if command -v curl >/dev/null 2>&1; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path
  else
    wget -qO- https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path
  fi
fi
if [ ! -d "$SRC/.git" ]; then
  echo "okena: cloning $REPO"
  git init -q "$SRC"
fi
cd "$SRC"
git remote remove origin >/dev/null 2>&1 || true
git remote add origin "$REPO"
if [ -n "$COMMIT" ]; then
  echo "okena: fetching commit $COMMIT"
  if ! git fetch -q --depth 1 origin "$COMMIT"; then
    git fetch -q origin
    git cat-file -e "$COMMIT^{{commit}}" 2>/dev/null || {{
      echo "okena: commit $COMMIT is not in $REPO; push it there, or join from a build of a pushed commit" >&2
      exit 3
    }}
  fi
  git checkout -q --force --detach "$COMMIT"
else
  echo "okena: this okena does not know its commit; building the default branch"
  git fetch -q --depth 1 origin HEAD
  git checkout -q --force --detach FETCH_HEAD
fi
BUILT=$(git rev-parse HEAD)
echo "okena: building okena-daemon at $BUILT (this takes a while the first time)"
cargo build --release -p okena-daemon
echo "okena: building the okena CLI"
cargo build --release -p okena-cli --bin okena-cli
# The binaries may be running: copy beside them, then rename over.
cp target/release/okena-daemon "$OKENA/bin/okena-daemon.new"
mv -f "$OKENA/bin/okena-daemon.new" "$OKENA/bin/okena-daemon"
cp target/release/okena-cli "$OKENA/bin/okena.new"
mv -f "$OKENA/bin/okena.new" "$OKENA/bin/okena"
echo "$BUILT" > "$OKENA/bin/okena.commit"
echo "okena: installed $BUILT into $OKENA/bin"
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: &str = "897e7a7f0123456789abcdef0123456789abcdef";

    fn installed(commit: Option<&str>) -> Probe {
        Probe {
            installed: true,
            installed_commit: commit.map(str::to_string),
            ..Probe::default()
        }
    }

    #[test]
    fn the_same_commit_is_reused() {
        assert_eq!(
            plan(&installed(Some(LOCAL)), LOCAL),
            Plan::Reuse {
                commit: LOCAL.into()
            }
        );
        // Case does not matter.
        assert!(matches!(
            plan(&installed(Some(&LOCAL.to_uppercase())), LOCAL),
            Plan::Reuse { .. }
        ));
    }

    #[test]
    fn anything_else_is_built() {
        assert!(matches!(plan(&Probe::default(), LOCAL), Plan::Build { .. }));
        assert!(matches!(plan(&installed(None), LOCAL), Plan::Build { .. }));
        let Plan::Build { reason } = plan(&installed(Some("0123456aaaa")), LOCAL) else {
            panic!("an install of another commit is rebuilt");
        };
        assert_eq!(
            reason,
            "the install there is 0123456, this okena is 897e7a7"
        );
        // A build that does not know its commit never matches one.
        assert!(matches!(
            plan(&installed(Some(LOCAL)), ""),
            Plan::Build { .. }
        ));
    }

    fn system(running: Option<u16>) -> Probe {
        Probe {
            system_bin: Some("/usr/local/bin".into()),
            system_version: Some("0.5.0".into()),
            running_port: running,
            running_version: running.map(|_| "0.5.0".into()),
            ..Probe::default()
        }
    }

    #[test]
    fn a_running_daemon_from_the_system_is_attached_to() {
        let plan = plan(&system(Some(44100)), LOCAL);
        assert_eq!(
            plan,
            Plan::Attach {
                bin: "/usr/local/bin".into(),
                port: 44100,
                version: Some("0.5.0".into())
            }
        );
        assert_eq!(plan.bin(), "/usr/local/bin");
    }

    #[test]
    fn a_system_install_not_running_is_started_not_rebuilt() {
        // Even beside an own install of another commit.
        let mut p = system(None);
        p.installed = true;
        p.installed_commit = Some("0123456aaaa".into());
        assert_eq!(
            plan(&p, LOCAL),
            Plan::System {
                bin: "/usr/local/bin".into(),
                version: Some("0.5.0".into())
            }
        );
    }

    #[test]
    fn a_running_daemon_of_its_own_install_is_still_upgraded() {
        // okena's own install of another commit, running: rebuilt and
        // restarted as before, not attached to.
        let mut p = installed(Some("0123456aaaa"));
        p.running_port = Some(44100);
        let plan = plan(&p, LOCAL);
        assert!(matches!(plan, Plan::Build { .. }));
        assert_eq!(plan.bin(), OWN_BIN);
    }

    fn bare(distro: &str, root: bool) -> Probe {
        Probe {
            distro: distro.into(),
            root,
            git: true,
            free_kib: Some(BUILD_FREE_KIB * 2),
            ..Probe::default()
        }
    }

    #[test]
    fn missing_packages_are_named_with_the_command_that_installs_them() {
        let err = preflight(&bare("ubuntu", false)).unwrap_err();
        assert_eq!(
            err,
            "the box lacks cc, tmux, curl; install them there with \
             `sudo sh -c 'apt-get update && apt-get install -y build-essential tmux curl'` and join again"
        );
        // Root runs it itself.
        assert_eq!(
            preflight(&bare("fedora", true)).unwrap(),
            Some("dnf install -y gcc gcc-c++ make tmux curl".into())
        );
        // An unknown distribution still names the tools.
        assert!(
            preflight(&bare("nixos", true))
                .unwrap_err()
                .contains("cc, tmux, curl")
        );
    }

    #[test]
    fn a_ready_box_needs_nothing_but_disk() {
        let mut p = bare("debian", false);
        p.cc = true;
        p.tmux = true;
        p.cargo = true;
        assert_eq!(preflight(&p), Ok(None));
        p.free_kib = Some(1024 * 1024);
        assert!(preflight(&p).unwrap_err().contains("1.0 GiB"));
    }

    #[test]
    fn the_build_script_pins_the_commit_and_swaps_binaries_in() {
        let s = build_script("https://github.com/n1rna/okena", LOCAL);
        assert!(s.contains("REPO='https://github.com/n1rna/okena'"));
        assert!(s.contains(&format!("COMMIT='{LOCAL}'")));
        assert!(s.contains("cargo build --release -p okena-daemon\n"));
        assert!(s.contains("cargo build --release -p okena-cli --bin okena-cli"));
        assert!(s.contains("mv -f \"$OKENA/bin/okena.new\" \"$OKENA/bin/okena\""));
        assert!(s.contains("\"$COMMIT^{commit}\""));
        // A URL with a quote cannot break out of the script.
        assert!(build_script("x'; rm -rf ~; '", "").contains(r"REPO='x'\''; rm -rf ~; '\'''"));
    }
}
