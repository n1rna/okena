# Remote Control API

Okena includes a local HTTP/WebSocket server for remote control — useful for mobile companion apps or access via [Cloudflare Tunnel](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/).

## Quick Start

1. Open Settings and enable **Remote Server** (under Appearance)
2. The status bar shows `REMOTE :19100 K7M2-9QFP` — click to copy the pairing code
3. Pair from another device:
   ```bash
   curl -X POST http://127.0.0.1:19100/v1/pair \
     -H 'Content-Type: application/json' \
     -d '{"code":"K7M2-9QFP"}'
   ```
4. Use the returned token for all subsequent requests

## Security

- Server **always** binds to `127.0.0.1` only — never exposed to the network
- For remote access, use a tunnel (e.g. Cloudflare Tunnel, SSH port forwarding)
- Pairing codes are 8-character base32, valid for 60 seconds, single-use
- Tokens are stored as HMAC-SHA256 digests (never plaintext) using a persistent app secret (`remote_secret` in your platform's config dir)
- Tokens expire 14 days after they were issued. `POST /v1/refresh` (with the current token) issues a new one; the old token stays valid until its own expiry. Clients refresh a token once it is 3 days old: the desktop and the mobile app while connected (the mobile app also right after each connect, and at once for a token of unknown age), the CLI on its next command. The CLI mints a new token only when the server answers 401, never when the daemon is unreachable or returns an error.
- Rate limiting: 5 attempts per IP per minute, 30 globally per minute
- 300ms delay on every failed pairing attempt

## Configuration

In `settings.json` in your platform's config dir (macOS: `~/Library/Application Support/okena/`, Linux: `~/.config/okena/`):

```json
{
  "remote_server_enabled": true
}
```

When running, the server writes `remote.json` to the same config dir:

```json
{
  "port": 19100,
  "pid": 12345
}
```

This file is deleted on shutdown.

## API Reference

### `GET /health`

No auth required.

```json
{ "status": "ok", "version": "0.1.3", "uptime_secs": 120 }
```

### `POST /v1/pair`

No auth required (has its own rate limiting).

**Request:**
```json
{ "code": "K7M2-9QFP" }
```

**Response (200):**
```json
{ "token": "base64url-encoded-token", "expires_in": 1209600 }
```

**Linked pairing:** `POST /v1/pair?linked=1` (the mobile app sends it) also
lists the other machines this daemon is connected to, each with a fresh code of
its own, so one code pairs a device with all of them:

```json
{ "token": "…", "expires_in": 1209600,
  "machines": [{ "name": "devbox", "host": "devbox.example", "port": 44100,
                 "code": "AB12-CD34", "expires_in": 60, "fingerprint": "…" }] }
```

The daemon asks each saved connection that has a token and an address another
device can use (not a tunnel's near end on this machine) through
`POST /v1/pair-code`, waiting up to 8 s each; one that does not answer is left
out. The device then pairs with each machine itself, so it gets its own token
and pins that machine's certificate: the listed `fingerprint` (the pin this
daemon saved) when there is one, else the first certificate it is shown. A query
parameter and not a body field, because older daemons refuse unknown body
fields.

**Errors:**
- `401` — invalid or expired code
- `429` — rate limited

### `POST /v1/pair-code`

A fresh pairing code for a new device: `{ "code": "K7M2-9QFP", "expires_in": 60 }`.
Requires `Authorization: Bearer <token>` or the local socket. Any token holder
may ask: a paired device or a daemon that joined this machine can pair another
device, which gives it nothing it does not have already. Before 0.15 only a
caller on the same machine was answered (403 otherwise). `DELETE` drops the
current code and stays same-machine only.

A daemon asks its saved connections for codes with the token it saved:
`okena pair --machine <name or id>` prints one, and the desktop's **Pair
Device** dialog has a button per connected machine
(`MachinePairTargets` / `MachinePairCode` actions; transport in
`okena_transport::pair_code`).

### `GET /v1/state`

Requires `Authorization: Bearer <token>`.

Returns the workspace state with a monotonic `state_version` counter. Clients can detect missed updates by comparing versions.

`supports_git_status_deltas: true` says the daemon sends git status as deltas
to a stream that asks (see [Git status](#git-status)); a daemon that predates
them omits it. With `?pr_checks=on_demand` the CI rollups in
`git_status.repo_pull_requests` come without their `checks`, for a client that
reads them with [`git_pr_checks`](#git_pr_checks); a daemon that predates the
option ignores it.

The example below is a subset of the full project shape. One field worth calling
out: `terminal_agent_status` maps terminal id → `{ "lifecycle", "custom"?,
"labels"? }` for panes running an AI agent (see [Agent Status](agent-status.md)).
It is **runtime-only** — omitted entirely for terminals with no status, and
absent after a daemon restart — and a change to it bumps `state_version`.
`claude_dialogs` (terminal id → open dialog count), `claude_sessions`
(terminals with a connected `claude`) and `claude_pr_links` (terminal id → the
session's pull requests) are runtime-only too; see
[Claude remote](claude-remote.md). So is `live_terminal_ids`: every terminal in
the daemon's registry, sorted (layout panes, panes no project layout lists any
more, service and hook terminals); the CLI resolves a bare id against it.

`status` on a project is a column id of **this daemon's** status board, and
`status_board` carries that board (`enabled`, `columns` with `id` / `name` /
`color`, `no_status_color`, and `no_status_at`, the number of columns before
*No status*) so a client can name and colour the status. It follows
`status_board` in the daemon's `settings.json`; an edit there bumps
`state_version`. A daemon from before the field omits it (see
[status-board.md](status-board.md#remote-projects)).

```json
{
  "state_version": 42,
  "projects": [
    {
      "id": "uuid",
      "name": "my-project",
      "path": "/home/user/my-project",
      "is_visible": true,
      "layout": {
        "type": "terminal",
        "terminal_id": "uuid",
        "minimized": false,
        "detached": false
      },
      "terminal_names": {},
      "status": "review",
      "terminal_agent_status": {
        "uuid": { "lifecycle": "working", "custom": "running tests 3/5" }
      }
    }
  ],
  "focused_project_id": "uuid",
  "fullscreen_terminal": null,
  "status_board": {
    "enabled": true,
    "columns": [
      { "id": "todo", "name": "To do", "color": "default" },
      { "id": "review", "name": "Review", "color": "purple" }
    ],
    "no_status_color": "default",
    "no_status_at": 2
  }
}
```

Layout nodes are recursive:

| Type | Fields |
|------|--------|
| `terminal` | `terminal_id`, `minimized`, `detached` |
| `split` | `direction` (horizontal/vertical), `sizes`, `children` |
| `tabs` | `children`, `active_tab` |

### `POST /v1/actions`

Requires `Authorization: Bearer <token>`.

Tagged enum body — the `action` field selects the operation.

#### `send_text`

Write raw text to a terminal (no newline appended).

```json
{ "action": "send_text", "terminal_id": "uuid", "text": "ls -la" }
```

#### `run_command`

Write text + newline to a terminal.

```json
{ "action": "run_command", "terminal_id": "uuid", "command": "echo hello" }
```

#### `set_project_status`

Set or clear a project's user status (a board column id; see
[status-board.md](status-board.md)). Omit `status` or send `null` to
clear. `status` on the project reflects it in the next state; it is
omitted while unset.

```json
{ "action": "set_project_status", "project_id": "uuid", "status": "review" }
```

#### `set_status_lanes`

Show (`on: true`) or flatten a project family's status lanes in a desktop
window. A worktree addresses its parent's family. Lanes are desktop
presentation: the daemon only checks the project exists, and after success
attached desktops receive a one-shot `status_lanes_requested` push and apply
it to `window` (`"main"` or an extra window's id), else their active window.
An extra window no attached desktop declared is rejected with
`window not found`.

```json
{ "action": "set_status_lanes", "project_id": "uuid", "on": true, "window": "main" }
```

#### `set_overview_status_lanes`

Show (`on: true`) or flatten the status lanes of a desktop window's
overview (no project focused: every visible column grouped by status).
Desktop presentation like `set_project_layout`: the daemon only validates
the window, and after success attached desktops receive a one-shot
`overview_status_lanes_requested` push and apply it to `window`, else their
active window. An extra window no attached desktop declared is rejected with
`window not found`.

```json
{ "action": "set_overview_status_lanes", "on": true, "window": "main" }
```

#### `send_special_key`

Send a named key.

```json
{ "action": "send_special_key", "terminal_id": "uuid", "key": "CtrlC" }
```

Available keys: `Enter`, `Escape`, `CtrlC`, `CtrlD`, `CtrlZ`, `Tab`, `ArrowUp`, `ArrowDown`, `ArrowLeft`, `ArrowRight`, `Home`, `End`, `PageUp`, `PageDown`

#### `split_terminal`

Split a pane at a layout path.

```json
{
  "action": "split_terminal",
  "project_id": "uuid",
  "path": [0],
  "direction": "horizontal"
}
```

#### `close_terminal`

```json
{ "action": "close_terminal", "project_id": "uuid", "terminal_id": "uuid" }
```

#### `focus_terminal`

```json
{ "action": "focus_terminal", "project_id": "uuid", "terminal_id": "uuid" }
```

#### `read_content`

Get the visible terminal viewport as text. With `scrollback` (a row count,
at least 1) it returns the last that many rows of scrollback and screen
instead, counted from the last non-empty row; an alternate-screen app has no
scrollback, so it returns that screen. Daemons that predate the field reject
it with `422`.

```json
{ "action": "read_content", "terminal_id": "uuid" }
{ "action": "read_content", "terminal_id": "uuid", "scrollback": 200 }
```

**Response:**
```json
{ "content": "user@host:~$ ls\nfile1  file2\nuser@host:~$ " }
```

#### `git_pr_checks`

The checks of one open pull request in the project's GitHub repository: what
a `repo_pull_requests` entry's `ci` leaves out for a client that takes git
status deltas or fetched the state with `pr_checks=on_demand`. Answered from
the daemon's last list of the repository when it holds the pull request,
else with one GitHub request.

```json
{ "action": "git_pr_checks", "project_id": "uuid", "number": 128 }
```

**Response:** a CI rollup with its checks, or `null` for a pull request
without checks.

```json
{
  "status": "Failure", "passed": 11, "failed": 1, "pending": 0, "total": 12,
  "checks": [
    { "name": "test", "workflow": "CI", "status": "Failure", "is_skipped": false,
      "link": "https://github.com/acme/widgets/actions/runs/1/job/2", "elapsed_ms": 84000 }
  ]
}
```

### `GET /v1/usage`

Claude Code / Codex / Grok rate-limit usage measured on the daemon's machine,
and the AI proxy's account pool while new shells route through it (`pool` on
the Claude entry, see [ai-proxy.md](ai-proxy.md)). Bearer
auth like the other `/v1` routes. Returns `ApiUsage`
(`crates/okena-core/src/usage.rs` is the schema, with field docs):

```json
{
  "providers": [
    {
      "provider": "claude", "status": "ok", "plan": "max",
      "fetched_at": 1792260185.0, "last_attempt_at": 1792260184.2,
      "next_attempt_at": 1792260485.0, "fetching": false,
      "error": null, "consecutive_failures": 0, "rate_limited_until": null,
      "windows": [
        {
          "id": "five_hour", "label": "Session", "kind": {"type": "five_hour"},
          "used_percent": 20.0, "window_seconds": 18000.0,
          "reset_at": 1792264800.0, "active": true,
          "history": [{"recorded_at": 1792259000.0, "used_percent": 18.0}]
        }
      ],
      "extra_usage": {"is_enabled": false, "monthly_limit_cents": 10000.0,
                      "used_credits_cents": 0.0, "utilization": 0.0},
      "credits": null, "reset_credits": null
    },
    { "provider": "codex", "status": "disabled", "windows": [] },
    {
      "provider": "grok", "status": "ok",
      "windows": [
        {
          "id": "included", "label": "Credits", "kind": {"type": "other"},
          "used_percent": 37.0, "window_seconds": 2678400.0,
          "reset_at": 1793404800.0, "active": true, "history": []
        }
      ],
      "prepaid_balance": 1200.0
    }
  ],
  "working_days": [0, 1, 2, 3, 4],
  "generated_at": 1792260190.0
}
```

- `status`: `disabled` (extension off in settings) · `no_credentials` ·
  `pending` · `ok` · `error` (windows are then the last good data, see
  `fetched_at`).
- Window `kind`: `five_hour`, `weekly`, `weekly_scoped` (+ `model`),
  `code_review`, `other`. Window ids double as history series names.
- Timestamps are epoch seconds. Time elapsed in a window is
  `(now - (reset_at - window_seconds)) / window_seconds`; a window with
  `window_seconds: 0` (Grok without a billing period) has none.
- `pool` and the `grok` entry come only from daemons that know them; older
  daemons omit both.
- `working_days`: `0 = Monday`; the desktop's weekly pace marker only advances
  on these days.
- Polling: every 5 min per enabled provider (`enabled_extensions` contains
  `claude-code` / `codex` / `grok`), backoff 30 s → 1 h on errors,
  `retry-after` on 429. Only while a client holds a `/v1/stream` WebSocket:
  with none, a fetch that falls due waits for the next client, which gets it
  at once. `POST /v1/usage/refresh` fetches without a client.
- The `claude` login is polled only while no `pool` is published. With a
  pool, new shells use the pool accounts; the login's entry keeps its last
  data and refresh requests for it are ignored.

### `GET /v1/usage/pool/{account_id}`

One AI proxy pool account's `five_hour` and `seven_day` windows with their
`history` (the pool in `GET /v1/usage` carries none), as
`ApiPoolAccountHistory` (`{"account_id": "…", "windows": [ApiUsageWindow]}`).
The daemon serves its own copy, loaded from the proxy at most once a minute;
an account that does not serve requests has no history. `404` while no pool
is published or the account is not in it, and from daemons older than the
route.

### `POST /v1/usage/refresh`

Body `{"provider": "claude"}`, `{"provider": "codex"}`, `{"provider": "grok"}`,
or empty / `{}` for all. Returns the `ApiUsage` snapshot as soon as the daemon has applied the
request (at most ~2 s): a requested provider with `fetching: true` is being
refetched, otherwise the request was ignored. The fetch result arrives as
`usage_changed`. Ignored per provider when its last attempt is under 60 s old,
it is fetching, rate limited (`rate_limited_until`) or disabled. An error
backoff does not block it: it only spaces the automatic poll. Unknown fields or providers → `400`, so a daemon
older than Grok support rejects `{"provider": "grok"}`.

### `WS /v1/stream`

Real-time PTY output and state change notifications.

**Authentication** — two modes:

1. **Query param:** `ws://127.0.0.1:19100/v1/stream?token=YOUR_TOKEN`
2. **First message:** connect without token, then send `{"type":"auth","token":"..."}` within 2 seconds

#### Inbound messages (client to server)

| Type | Fields | Description |
|------|--------|-------------|
| `subscribe` | `terminal_ids: string[]` | Start receiving PTY output |
| `unsubscribe` | `terminal_ids: string[]` | Stop receiving PTY output |
| `set_git_status_deltas` | `enabled: bool` | Take git status as deltas (see [Git status](#git-status)) |
| `send_text` | `terminal_id`, `text` | Write text to terminal |
| `send_special_key` | `terminal_id`, `key` | Send named key |
| `ping` | — | Keepalive |

#### Outbound messages (server to client)

**JSON text frames:**

| Type | Fields | Description |
|------|--------|-------------|
| `auth_ok` | — | Authentication succeeded |
| `auth_failed` | `error` | Authentication failed |
| `subscribed` | `mappings: {terminal_id: stream_id}` | Subscription confirmed with numeric stream IDs |
| `state_changed` | `state_version: u64` | Workspace state changed — refetch via `GET /v1/state` |
| `git_status_changed` | `projects: {project_id: ApiGitStatus}` | Every project's git status (see [Git status](#git-status)) |
| `git_status_delta` | `changed?: {project_id: ApiGitStatus}`, `removed?: string[]` | What changed since the last git status message, for a client that asked |
| `usage_changed` | `usage: ApiUsage` | Full agent usage snapshot (same as `GET /v1/usage`); sent right after `auth_ok` and on every change |
| `dropped` | `count: u64` | Subscriber fell behind, N events were dropped |
| `pong` | — | Keepalive response |

**Binary frames (PTY output):**

```
[u8 proto_version=1] [u8 frame_type=1] [u32 stream_id (big-endian)] [raw PTY bytes...]
```

The `stream_id` maps to terminal UUIDs via the `subscribed` response, avoiding UUID overhead in every frame.

#### Git status

A project's git status (branch, diff stat, ahead/behind, its pull request and
CI, its repository's open pull requests) is in `GET /v1/state` as
`projects[].git_status` and is pushed on the stream when it changes. A change
does not bump `state_version`.

By default every change sends `git_status_changed` with the status of every
project. A project missing from the map has no status.

A client can take deltas instead, from a daemon whose state says
`supports_git_status_deltas`:

1. It sends `{"type":"set_git_status_deltas","enabled":true}`. A daemon that
   predates the message answers `error` and goes on sending whole maps, so
   the client checks the flag first and must accept `git_status_changed` at
   any time.
2. The daemon answers at once with `git_status_changed`: the whole map, the
   baseline.
3. From then on each change sends `git_status_delta`: `changed` holds the
   projects whose status differs from what this connection was last sent
   (new ones included), `removed` the ids that no longer have one. An empty
   part is left out. Nothing is sent when nothing differs.

The daemon keeps what it sent per connection. A new connection starts
without deltas, so a client asks again after every reconnect. When the
connection falls behind (`dropped`), the daemon sends a whole
`git_status_changed` again and continues with deltas from there. Sending
`set_git_status_deltas` again asks for a new baseline; `enabled: false`
returns to whole maps.

**Shared pull request lists.** Every checkout of a repository shows the same
`repo_pull_requests`. On the wire the list is on one project and the others
carry `repo_pull_requests_from: "<that project's id>"` instead. A client
keeps the statuses as received and reads a pointer through to the list each
time it applies a message: a delta that changes the list re-sends only the
project carrying it, and when that project goes or stops showing the list,
the delta re-sends every project whose pointer moved.

**Checks of listed pull requests.** For a client that takes deltas, the `ci`
of a `repo_pull_requests` entry has the counts and status and an empty
`checks`; it reads one pull request's checks with
[`git_pr_checks`](#git_pr_checks) when it shows them. Without deltas each
entry carries its checks. A project's own `ci_checks` always carries them.

#### Backpressure

If a subscriber can't keep up, the server drops oldest events and sends a `dropped` message. The client should refetch state and/or resubscribe.

## Machines over SSH

A Linux box you can only `ssh` to joins okena from the desktop. Okena installs
and runs `okena-daemon` there, pairs with it and keeps an SSH tunnel to it; the
box then shows up as a remote connection in the sidebar, like any other.

- **Desktop:** **Add machine** in the sidebar's REMOTE section. It asks for a
  destination, an optional name and how to reach the box (**SSH tunnel** or
  **Directly (tailnet)**), then shows each step with its log. For a daemon
  that already runs somewhere SSH does not reach (another desktop, a
  Cloudflare tunnel, a non-Linux machine), its link **Add it with an address
  and a pairing code** opens **Add machine by address**: host, port and a
  code from `okena pair` or that machine's status bar. Both end as the same
  saved connection; a joined one also records its SSH destination and reach.
- **CLI:** `okena machine join <destination> [--name n] [--repo-url url] [--direct]`
  prints each step's progress and exits 0 once paired. `okena machine ls` lists
  the machines and their tunnels; `okena machine rm <name>` forgets one.
- **API:** `machine_join {destination, name?, repo_url?, reach?}` replies `{"job": id}`
  at once; `machine_join_status {job}` replies the steps (`pending`, `running`,
  `done`, `failed`), each with a one-line `summary` and its `log`, plus `error`,
  `connection_id` and, once done, `setup_brief`. `machine_list` and
  `machine_remove {name}` complete the set.

`destination` is what `ssh` takes: `user@host` or an alias from
`~/.ssh/config`. The **local daemon** runs every step, since it has your SSH
keys and agent. It runs the system `ssh` with `BatchMode=yes` (a password or
passphrase prompt fails instead of hanging; load the key into your agent
first), `ConnectTimeout=15` and `StrictHostKeyChecking=accept-new` (a host key
seen for the first time is accepted and checked from then on).

### The steps

| Step | What happens |
|---|---|
| **Probe** | `uname -sm`, the distribution, whether `tmux`, `git`, `cc`, `cargo` and `curl`/`wget` are there, free disk on `$HOME`, `systemctl --user`, whether `~/.okena/bin/okena-daemon` is installed and at which commit (`~/.okena/bin/okena.commit`), whether `okena-daemon` and `okena` are on `PATH` elsewhere (installed by the system or an image, with `okena-daemon --version`), and whether a daemon already answers (`okena health --port`). Only Linux is joined. |
| **Install** | An okena the system installed (on `PATH` outside `~/.okena/bin`, as `/usr/local/bin` in a cmd-twr devbox image) is used as it is: nothing is built, whatever its version. Otherwise an install of the same commit as this okena is kept. Otherwise okena is built from source on the box: rustup into `~/.cargo` if cargo is missing, the repository fetched at this build's commit into `~/.okena/src/okena`, `cargo build --release` of `okena-daemon` and the `okena-cli` binary, both copied into `~/.okena/bin/` (`okena-cli` as `okena`). A missing system package (a C compiler, git, tmux, curl) stops the join with the command that installs it; okena runs that command itself only when you joined as root. The build needs about 6 GiB free and takes a while the first time. |
| **Run** | A daemon already running from the system's install is attached to: nothing is written or started, and its port is used. Otherwise writes `~/.okena/run.sh` (running the system's `okena-daemon` when there is one, else `~/.okena/bin/okena-daemon`), which starts the daemon in the tmux session `okena-daemon` on a loopback port and logs to `~/.okena/daemon.log`, and does nothing while that session exists. The port is the first free one from 44100, kept in `~/.okena/port`. After a new install the session is restarted. When `systemctl --user` works, `~/.config/systemd/user/okena-daemon.service` is written too, not enabled: `systemctl --user enable --now okena-daemon` runs the daemon from there instead (stop the tmux session first). |
| **Reach** | Saves the connection. Reached directly, its host is the destination's host and its port the daemon's, and nothing more is done. Through a tunnel, it opens the tunnel: `ssh -N -L 127.0.0.1:<local port>:127.0.0.1:<box port> -o ServerAliveInterval=15 -o ExitOnForwardFailure=yes <destination>`. The connection's host is `127.0.0.1` and its port the tunnel's near end, chosen once and kept. |
| **Pair** | Runs `okena pair` on the box over SSH (the system's `okena`, else `~/.okena/bin/okena`) and exchanges the code for a token through the tunnel or directly, as the Connect dialog does. The token is saved on the connection in `settings.json`, where every paired connection keeps its token. |

The repository built from is `repo_url`, else `settings.machines.repo_url`,
else `https://github.com/n1rna/okena`. The commit is the one this okena was
built from (embedded at build time), so it has to be pushed there. Joining the
same destination again keeps its connection, port and, when the commit
matches, its install.

### Tunnels

The local daemon keeps one tunnel per machine reached through one, starting
them when it starts and checking the saved connections every 30 s (a
connection removed from the desktop stops its tunnel). A tunnel that exits is
started again after 1 s, doubling up to a minute, and back to 1 s once one
stayed up for a minute; the desktop's own 60 s reconnect then finds it.
`okena machine ls` shows each tunnel as `starting`, `up` or `down` with the
error and the wait. A tunnel a killed daemon left behind is ended when the next
one starts (pids in `<profile>/machines/tunnels.json`).

A box already reachable, on a tailnet say, needs no tunnel: join it with
`reach: "direct"` (`--direct`, **Directly (tailnet)**). The connection's
`host` is then the destination's host and its `port` the daemon's, so the
destination must be a name the desktop can reach too, and the box's daemon
must answer there. A cmd-twr devbox does: its tailscaled forwards tailnet
traffic to loopback, and the tailnet lets its owner reach 40000-49999. Join one
as `okena machine join root@devbox-<name>-code --direct` (Tailscale SSH as
root); its image's okena daemon is attached to and nothing is built.

A desktop picks up a machine joined from its own dialog at once; one joined
with the CLI shows up when the desktop next starts.

### Set up with an agent

Once a join is done, the dialog offers **Set up with an agent**: a local agent
session whose goal is the `machine-setup` flow ([knowledge.md](knowledge.md#launch-prompts)),
rendered with the machine's name, destination and what the probe found. The
agent works over `ssh` on what okena leaves to people: git access, `gh` and
agent CLI logins, the repositories to clone, their own setup. Override the flow
in a knowledge store to change what it is told.

## Reaching a machine through another (relay)

A machine clients cannot reach, such as a laptop behind NAT or a tailnet rule
that lets nothing in, can share itself through a daemon they can reach, such as
a devbox. The machine that shares itself is the *spoke*; the daemon it shares
itself through is the *hub*.

- **Turn it on (spoke):** `okena machine share <hub> [--off]`, or **Reach
  this computer through … too** in the desktop's **Pair Device** dialog with
  the hub selected (`MachineShare`). Either sets `share_through: true` on the
  saved connection to the hub in `remote_connections` (`settings.json`) and
  starts the link at once. The connection needs a saved token. The spoke's daemon reads saved connections every 30 s, as it
  does for tunnels, and keeps a link to each such hub: a WebSocket to
  `GET /v1/relay/link?name=<machine>`, authorized with the connection's bearer
  token and TLS pin. A link that drops is tried again after 1 s, doubling to a
  minute. The machine name is the spoke's host name, lowercased and cut at the
  first dot.
- **Ports (hub):** each machine name gets a port of its own on the hub, kept in
  `<profile>/relay.json` so it stays the same across links and restarts. The
  ports come from `OKENA_RELAY_PORTS=<start>-<end>`, else the 99 ports after
  the hub's own (`OKENA_REMOTE_PORT=44100` gives 44101–44199). The hub listens
  on a machine's port only while that machine is linked, on the same addresses
  as its own server. A second link with the same name replaces the first.
- **Connecting (clients):** a client adds the hub's host with the machine's
  port, as it would any server. `GET /v1/relay/machines` on the hub lists the
  names, ports and whether each is linked now.
- **What passes through:** the hub passes each connection to the spoke as a
  byte stream over the link (streams multiplexed over the one WebSocket). TLS
  runs end to end with the spoke's own certificate, generated if the spoke had
  none, so the hub cannot read or change the traffic, and the spoke's own
  tokens authorize. The spoke serves relayed clients as remote peers: they are
  never treated as local, whatever address the link has, so the same-host
  routes (daemon management, `DELETE /v1/pair-code`) refuse them and every
  other route wants a token.
- **Pairing codes:** the hub can ask a spoke linked to it for a fresh pairing
  code over the link. A linked pairing with the hub (`POST /v1/pair?linked=1`)
  lists every linked spoke at the host the device used for the hub and the
  spoke's port, with such a code, so pairing a phone with the hub pairs it
  with the spoke too (its certificate pinned on first use, end to end). Sharing a machine through a hub therefore lets anyone the
  hub authorizes pair a device with that machine: share only through a daemon
  you would trust with the machine itself.

### Calling back

A hub reaches every machine linked to it, so it also pairs with each one to
call it back: everything that works through a saved connection then works
from the hub to the spoke too, the orchestrator's
[session tools](automations.md#orchestrator) and [handover](handover.md)
included. Every 30 s the hub's daemon looks at the machines linked to it:

- For a linked machine it has no connection to, it asks the machine for a
  pairing code over the link, pairs on the machine's relay port on its own
  host (loopback when it listens there) and saves a connection `relay-<name>`
  named after the machine. TLS runs end to end, and the machine's certificate
  is pinned from that first pairing. Asking for the code replaces the
  machine's current one, as a linked pairing does.
- A machine it already has a connection of another kind to under the same
  name gets no second one.
- When the machine links again on another port, the connection follows. A
  machine that stopped linking keeps its connection, reported unreachable;
  remove it in settings to forget it.
- A call-back token the machine no longer takes is dropped, and the hub pairs
  again while the machine is linked. A pairing that fails is tried again
  after 5 minutes.

Sharing a machine therefore lets the hub's daemon call it. What the hub's
agents may do there is the machine's own
`automations.orchestrator.remote_access` (default `observe`: list and read).

**Tokens on saved connections.** Every daemon refreshes the tokens of its
saved connections once they are 3 days old, or of unknown age, through
`POST /v1/refresh` (HTTPS first for a connection saved without TLS), so a box
nobody opens a desktop on keeps its connections. A refresh that fails is
tried again after 5 minutes.

## Port Binding

The server tries ports 19100-19200 in order, falling back to an OS-assigned port if all are taken. The actual port is always reported in `remote.json` and the status bar.

## Architecture

```
[Tokio thread]                          [GPUI main thread]
   axum handler                            cx.spawn() loop
      |                                        |
  async_channel::Sender ──────────►  async_channel::Receiver
      |                                        |
  tokio::sync::oneshot::Receiver ◄── oneshot::Sender (reply)
```

All terminal and workspace operations go through a single bridge channel. The GPUI-side processor handles them sequentially, ensuring thread safety without locks on GPUI entities.
