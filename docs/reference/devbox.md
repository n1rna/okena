# Okena on a devbox

How someone starts using okena on an always-on Linux box. The daemon runs on
the box and owns the agents, worktrees, schedules and task intake; the web
client, the desktop and the phone only show it, so work goes on while the
laptop sleeps.

There are three parts: the daemon runs, a client reaches it, and the person's
work environment is set up on it. The `setup-okena` skill does all three
through an interview.

## The short way: `/setup-okena`

On the box, or on a laptop that can `ssh` to it:

```bash
okena skill install     # writes ~/.claude/skills/okena and ~/.claude/skills/setup-okena
claude                  # then type /setup-okena
```

The skill is shipped inside the `okena` binary
(`crates/okena-cli/src/setup_skill.md`), so it matches the build that installed
it. `okena skill install setup-okena` installs only this one, `--project` writes
it under `./.claude/skills/`, and `okena skill show setup-okena` prints it.

What it does, each step checking first and changing only what is missing:

1. **Finds out where it is:** on the box, or on a laptop with the box over SSH.
   It reads what is there: the daemon, the persistent disk, and the
   [setup checklist](#setup-checklist) (`okena setup status`) for GitHub, git
   identity, the agent CLI, projects, the task tracker, Slack, automations and
   a cmd-twr config.
2. **Gets the daemon running** on the box.
3. **Connects the clients** the person wants: web, desktop or both.
4. **Interviews** the person: repositories, the agent and its permission mode,
   the task tracker and intake, PR loops and auto-approve, schedules, Slack,
   what a fresh worktree of each repository needs, and which cmd-twr
   automations okena should take over.
5. **Applies** the answers with the `okena` CLI on the box.
6. **Proves it:** one agent session, one worktree with its setup and hook,
   `okena automations status`, and `okena setup status` exiting 0.

It never takes an API key or token through the conversation (the person enters
those in a client's Settings or runs one command themselves), and it does not
restart a running daemon without asking.

## Setup checklist

The daemon answers what is set up on its machine and what is left with one
action, `machine_setup_status`. The CLI, the `setup-okena` skill and any client
read the same rows.

```bash
okena setup status          # id<TAB>state<TAB>detail<TAB>hint, one line per row
okena setup status --json   # the daemon's reply
```

It exits 0 when no row is `todo` or `error`, else 1, so a script can loop on
it. The reply is `{"rows": [{"id", "title", "state", "detail", "hint"}]}`.
`detail` is one line of what was found and never a secret's value; `hint` is
the one thing to do next, a command or a place in Settings, and is empty when
the row is `done`.

| State | Meaning |
|---|---|
| `done` | nothing left to do |
| `todo` | the person has to do what the hint says |
| `error` | what the check needs is not installed, or the check could not be made |
| `optional` | not set up, and okena works without it |

The rows, in order:

| Row | `done` when | Otherwise |
|---|---|---|
| `github` | `gh auth status` succeeds; the detail names the login | `todo` when not logged in; `error` when `gh` is not installed or does not answer in time |
| `git_identity` | global `user.name` and `user.email` are set | `todo`, naming the missing one; `error` without `git` |
| `agent` | the agent CLI of `harness.agent_command` (`claude` when unset) is installed and, for `claude`, logged in | `todo` when `claude` has no credentials; `error` when the CLI is not installed |
| `projects` | the daemon has at least one project that is not a worktree, not counting the home directory a new profile starts with; the detail is the count | `todo` |
| `tasks` | a task connection is signed in | `todo` when a connection has no credential; `optional` when there is none |
| `slack` | the bot token secret is set and `automations.slack` has a `channel` or `dm_user` | `todo` when only one of the two is there; `optional` when neither |
| `automations` | `automations.enabled` with at least one job, the intake or auto-approve; the detail counts the jobs and says whether intake, auto-approve and loops are on | `optional`: switched off, or on with none of the three (the switch and the loops are on in a new profile) |
| `secrets` | the row is there only when some project's effective [worktree setup](worktrees.md#secret-files) names `secret_files`. `done` when the `onepassword_token` secret is set and a provider is found (the `op` CLI, or a Python with the 1Password SDK); the detail counts the projects and names the provider | `todo`: without the token, the hint is the `automations_set_secret` command to run yourself; with the token but no provider, how to install one |
| `cmd_twr` | never: the row is there only on a box with a cmd-twr config | `todo`, with the hint `okena import cmd-twr --dry-run`; `optional` once okena has a project and a signed-in task connection |

How each check is made:

- **`agent`.** The CLI is looked up on the daemon's `PATH`, then in
  `~/.local/bin`, `~/.claude/local`, `~/bin`, `/usr/local/bin` and
  `/opt/homebrew/bin`, since a daemon started at boot has not read the
  person's shell profile. `claude` counts as logged in when its credentials
  exist: `.credentials.json` in its config directory (`~/.claude`, or the one
  okena is configured with), or the macOS Keychain. An expired access token
  still counts, because `claude` renews it when it next runs. For any other
  agent only the install is checked, and the detail says its login was not.
- **`github`** runs `gh auth status`, which asks GitHub, with a 6 s limit.
  `gh` is found the way every other GitHub call finds it (`gh_path` in
  settings, `PATH`, the usual install directories).
- **`slack`** does not call Slack. Whether the token works is what the
  `automations_integrations` action answers.
- **`cmd_twr`** looks for `/data/.config/cmd-twr` (`OKENA_CMD_TWR_DIR` names
  another directory) and counts `projects/*.toml` in it.

The checks run off the daemon's command loop, `github` beside the others, so
the action answers within a few seconds even when GitHub does not.

### In the web client

The web client has a **Setup** page that shows these rows and finishes each
one from the browser. The **Setup** button at the top of the sidebar opens it
and counts the rows that are `todo` or `error`. On a visit where any row is,
the page opens by itself, until **Don't open by itself** is pressed; that is
remembered in the browser for that daemon's address.

The rows are read again after each action, with **Refresh**, every 30 s while
the page is open, and when the tab comes back; never in a hidden tab, and the
reads nobody asked for at most once per 15 s.

| Row | What its controls do |
|---|---|
| `github` | **Sign in** opens a terminal on the box, shown under the row, running `GH_PROMPT_DISABLED=1 gh auth login --hostname github.com --git-protocol https --web && gh auth setup-git`: `gh` prints a one-time code and the address to enter it at. The flags and the variable leave `gh` nothing to ask; its menus do not work in the web client's terminal. For another host, run the row's hint in a terminal outside the web client. Offered only while the row is `todo`: with `gh` missing there is nothing to sign in to. |
| `agent` | **Sign in** opens a terminal running the agent CLI (`claude`, or the program of `harness.agent_command`) at its own login. |
| `git_identity` | Name and email, applied by running `git config --global …` in a terminal the same way. |
| `projects` | A repository URL and an optional directory to clone into (`~/repos` when empty) send `clone_project`; the checkout is named after the repository. The daemon runs the clone in the background; the page shows git's progress line from the project's `creating_progress`, then that it finished, or that it failed when the daemon takes the project away again (its toast says why). A second field adds a directory that is already on the box (`add_project`). |
| `tasks` | Linear and its API key. The first Linear connection is used, added when there is none (`task_connection_add`), then the key is checked and stored by the daemon (`tasks_connect_api_key`). A key that is refused leaves the added connection, so the row then reads `todo` until a key is accepted. |
| `slack` | The bot token goes to `automations_set_secret`, after which `automations_integrations` says whether Slack accepts it. A DM user (member id or email) and a channel id are a `set_settings` patch on `automations.slack`. |
| `automations` | Four switches, each a `set_settings` patch: `automations.enabled`; the Linear intake (`automations.intake`: `enabled`, every team mapped to the project picked, `require_assigned_to_me`, and a `build` trigger when the intake has none); `automations.loops.enabled`; `automations.main_pull.enabled`. They show what `get_settings` says. |
| `secrets` | The 1Password service-account token, sent to `automations_set_secret` (`onepassword_token`). With the token set and no provider, the row's hint says what to install. Fetching the files stays `okena project worktree-setup <project> --sync-secrets`. |
| `cmd_twr` | Text only: the row's detail and hint. |

A terminal opens in the daemon's project with the shortest path that is not a
worktree or an agent session, which is the home directory a new profile starts
with. It is an ordinary terminal of that project and stays there when the page
is left. The command is sent once the page has attached to the terminal, and
the row is read again when the terminal closes. With no such project the page
shows the command to run instead of the button.

The API key, the bot token and the 1Password token are password fields that
are emptied when submitted. Each is sent in one request and kept nowhere in the page, and a
message from the daemon that repeats one is shown with it masked. Of
`get_settings` the page keeps the fields above and `harness.agent_command`,
nothing else.

Azure DevOps, a second connection of one tracker, auto-approve, jobs and the
rest of `automations` are set from the desktop's Settings or the CLI.

## By hand

### 1. The daemon

- **A cmd-twr devbox.** The image ships `okena-daemon` and `okena` in
  `/usr/local/bin` and starts the daemon on boot once `/data/.config/okena`
  exists (or with `OKENA_DAEMON=1`; `OKENA_DAEMON=0` keeps it off). Opt in and
  start it without waiting for a restart:
  ```bash
  mkdir -p /data/.config/okena /data/okena
  tmux new-session -d -s okena-daemon \
    "OKENA_REMOTE_PORT=44100 exec okena-daemon >>/data/okena/daemon.log 2>&1"
  ```
  It listens on loopback port 44100 and keeps its state under
  `/data/.config/okena`.
- **Any other Linux box.** Joining it from the desktop installs and starts the
  daemon; see [Machines over SSH](remote.md#machines-over-ssh).

`okena health --port` on the box prints the port once the daemon answers.

### 2. A client

- **Web.** On a cmd-twr devbox, the **okena** button at the foot of cmd-twr's
  sidebar opens the web client already paired. Elsewhere, `okena pair` on the
  box prints a single-use code that lasts a minute; open
  `http://<host>:<port>/#pair=<code>`. On a tailnet use the short MagicDNS name
  (`devbox-<name>-code`): `*.ts.net` names are forced to https by browsers, and
  the daemon speaks plain http there.
- **Desktop.** Install it from the repository's releases, then **Add
  Connection → Add machine over SSH…** in the sidebar's REMOTE section, or
  `okena machine join root@devbox-<name>-code --direct`. A box that already
  runs the daemon is attached to: nothing is built, it only pairs
  ([remote.md](remote.md#machines-over-ssh)).

### 3. The work environment

All on the box, with the `okena` CLI there or from a client's Settings with the
box picked.

| What | How |
|---|---|
| GitHub | `gh auth login`, `gh auth setup-git`; okena uses `gh`'s login and stores none of its own |
| Agent CLI | log in once (`claude`), and start it once in each repository to answer its trust question |
| Repositories | `okena project clone <url> --into <dir>` or `okena project add <path>` |
| Agent defaults | `okena settings set harness.agent_command claude`, `harness.agents.claude.permission_mode` ([configuration.md](configuration.md)) |
| Task tracker | Settings → Tasks, or the `tasks_connect_api_key` action |
| Automations | `okena settings set automations.<key> <json>`: intake, auto-approve, loops, jobs, `main_pull`, Slack ([automations.md](automations.md)) |
| Slack token | Settings → Automations, or the `automations_set_secret` action |
| Secret files | `secret_files` in the worktree setup, the 1Password service-account token set by the person with `automations_set_secret` (`onepassword_token`), then `okena project worktree-setup <project> --sync-secrets` ([worktrees.md](worktrees.md#secret-files)) |
| Worktree setup | `worktree_setup:` in the repository's `okena.yaml`, or `okena project worktree-setup <project> --set '<json>'` for one project: files copied or linked from the main checkout and a port per worktree ([worktrees.md](worktrees.md#worktree-setup)). A script set as `hooks.on_worktree_create` for what that cannot express, such as installing dependencies ([hooks.md](hooks.md)) |
| Dev servers | `okena.yaml` in the repository ([services.md](services.md)) |

Coming from cmd-twr: whatever okena takes over (auto-approve, Linear intake,
loops, crons) has to be switched off in cmd-twr, or both act on the same
ticket or pull request.
