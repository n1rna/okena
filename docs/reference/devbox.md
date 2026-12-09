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
   It reads what is there: the daemon, `gh`, git identity, the agent CLI, the
   persistent disk, a cmd-twr config.
2. **Gets the daemon running** on the box.
3. **Connects the clients** the person wants: web, desktop or both.
4. **Interviews** the person: repositories, the agent and its permission mode,
   the task tracker and intake, PR loops and auto-approve, schedules, Slack,
   what a fresh worktree of each repository needs, and which cmd-twr
   automations okena should take over.
5. **Applies** the answers with the `okena` CLI on the box.
6. **Proves it:** one agent session, one worktree with its hook, and
   `okena automations status`.

It never takes an API key or token through the conversation (the person enters
those in a client's Settings or runs one command themselves), and it does not
restart a running daemon without asking.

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
| Worktree setup | a script set as `hooks.on_worktree_create` ([hooks.md](hooks.md)) |
| Dev servers | `okena.yaml` in the repository ([services.md](services.md)) |

Coming from cmd-twr: whatever okena takes over (auto-approve, Linear intake,
loops, crons) has to be switched off in cmd-twr, or both act on the same
ticket or pull request.
