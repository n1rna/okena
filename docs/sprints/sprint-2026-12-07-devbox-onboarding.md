# Sprint — devbox onboarding and moving people off cmd-twr (2026-12-07)

**Goal.** A nance engineer gets from a fresh devbox, or from their cmd-twr
setup, to a working okena on that box. Nobody types a pairing code or edits a
settings file, and nothing duplicates cmd-twr's automations.

**Theme.** The [cmd-twr parity sprint](../archive/sprint-2026-12-03-cmd-twr-parity.md)
gave okena everything cmd-twr *runs*. Getting someone *onto* it is still
manual (see `/data/okena/*.sh` on devbox-nima):
- the daemon is started by hand,
- the Mac is paired with a code from the daemon's output,
- the Linear key, the Slack token and the worktree hook are set by hand,
- automations are typed into `settings.json`,
- cmd-twr's duplicate automations are switched off in its TOML.

The cmd-twr image now ships the daemon (nance-ai/cmd-twr#366, opt-in).
Success looks like this:
1. On a box that ran cmd-twr, the person clicks **Open Okena** in cmd-twr and lands in okena's web client, already paired.
2. They click **Import from cmd-twr**: their projects, worktrees and in-flight agents, Linear, Slack, secret files and automations come across, and cmd-twr's copies switch off.
3. The **Setup** checklist shows what is left (GitHub, Claude login) and does it from the browser.
4. On the Mac, **Add devbox** asks only for the box's name.

## Refs re-verified at HEAD `67cdc995` (2026-12-07)

**Web client and pairing**
- ✔ The web client is pairing plus terminals and the workspace. It has no settings, secrets, tasks or machine screens. `api/types.ts:445-447` declares `get_settings`/`set_settings`, but nothing uses them (`web/src/components/`).
- ✔ `PairingScreen.tsx` pairs only with a typed code. `POST /v1/pair {code}` is public and rate-limited (`okena-remote-server/src/routes/pair.rs:10`).
- ✔ `okena pair` writes `<config>/pair_code`, which `try_pair` accepts (`okena-cli/src/commands.rs:13-53`, `auth.rs:501`). Anything on the box that can run `okena` can mint a code.
- ✔ `/v1/actions` forwards any `ActionRequest` from any bearer token (`routes/actions.rs:141-210`). Every setup action is already reachable from a browser.
- ⚠ `GetSettings` returns the whole settings, including `remote_connections[].saved_token` (`daemon_config.rs:122`). A Setup page must not render that object, and the action should redact it.

**SSH join**
- ✔ `machine join` probes for `~/.okena/bin/okena-daemon` with a matching `okena.commit`, else builds from source: up to 90 min and 6 GiB (`machines/probe.rs:60`, `install.rs:131,171`).
- ⚠ The probe does not see the image's `/usr/local/bin/okena-daemon`, nor the daemon the entrypoint already runs on 44100. So a join against a cmd-twr devbox would build a second copy and start a second daemon.
- ✔ `MachineReach::Direct` exists for a box reachable without a tunnel (`okena-core/src/machines.rs:60-68`).

**Credentials and project setup**
- ✔ Existing actions:
  - Linear: `TasksConnectApiKey {provider, api_key}` checks the key, then writes `tasks_credentials.json` (`api.rs:2998-3016`).
  - Slack token: `AutomationsSetSecret` (`slack_bot_token` only, `automations/integrations.rs:14`).
  - Projects: `CloneProject`/`AddProject` (`api.rs:1589-1613`).
  - Settings: `SetSettings` deep-merge (`remote_config.rs:120`).
- ✔ GitHub is the box's `gh` login only. okena stores no GitHub credential (`okena-git/src/repository/github.rs:398-470`).
- ✔ okena has no per-worktree copy/symlink rules, no secret-file sync and no port pool. It only detects ports (`docs/reference/services.md:140-166`). The nance setup on devbox-nima is a hand-written `on_worktree_create` hook.

**The cmd-twr box** (nance-ai/cmd-twr @ a614911)
- ✔ The container gets `GIT_USER_NAME`, `GIT_USER_EMAIL`, `GITHUB_OAUTH_CLIENT_ID` (device flow enabled, approved for nance-ai) and `TS_HOSTNAME=devbox-<name>-code` (`deploy/iac/cloud-init.yaml:148-193`).
- ✔ `HOME=/data`, and `gh` and `claude` are installed.
- ⚠ There is deliberately **no `op` CLI**. Secret files come from 1Password through the Python SDK in `/app/.venv` (`Dockerfile:62-65`, NAN-1330).
- ✔ cmd-twr state lives in `/data/.config/cmd-twr/`:
  - `config.toml`: global settings, the 1Password token, auto-approve.
  - `projects/<name>.toml`: per project. Linear, Slack, Sentry, Plain and HubSpot keys; `[worktree] copy_files/symlink/hardlink`; `[[project.secret_files]] {vault,item,field,dest}`; `[services.*]` with `auto_port`/`port_env`; `[loops.merge]`; `[linear_intake]`.
  - `crons.json`, `tower.json`.
- ✔ Worktrees are at `/data/.cmd-twr/worktrees/<project>/<branch>`. Each has a `.twr.json` holding `issue_identifier`, `claude_session_id` and `loop`.
- ✔ The tailnet ACL lets the owner reach `devbox-<name>-code` on 22, 443 and 40000-49999, including okena's 44100, plus Tailscale SSH as root (`deploy/iac/RUNBOOK.md:92-137`).

## Work units

### WU1 — Open Okena from cmd-twr, already paired (S)

- **Problem.** The first browser login on a box needs a pairing code that only the daemon's output or a shell can give.
- **Scope.**
  - **Web client:** read `#pair=<code>` from the URL fragment on load, pair with it, then clear the fragment. A fragment is never sent to a server or kept in logs.
  - **cmd-twr:** `POST /api/okena/open`.
    - It runs `okena pair` on the box and returns `http://<TS_HOSTNAME>:<port>/#pair=<code>`. The port comes from `okena health --port`.
    - An **Open Okena** button in the header and Settings opens that URL. The button shows only when the daemon answers.
    - cmd-twr is already owner-only on the tailnet, so it is the trust anchor while both exist.
- **Acceptance.** A web test: a fragment code pairs and leaves no fragment, and a bad code shows the pairing screen with its error. Witness on devbox-nima: the button lands in a paired web client.
- **Touch points.** `web/src/App.tsx`, `web/src/auth/`, `PairingScreen.tsx`; cmd-twr `src/cmd_twr/routers/` and the frontend header.

### WU2 — A devbox joins without building, by name (M)

- **Problem.** On a cmd-twr devbox, `machine join` would build and run a second daemon (see the ⚠ above). Adding a devbox also needs a host, a port and a code.
- **Scope.**
  - **The probe** also reports a system install (`command -v okena-daemon okena`, plus version) and a running daemon (`okena health --port`).
  - **The join decision:**
    - A running daemon whose version is compatible is *reused*: no install step, no run step, pair against its port.
    - A system install with no daemon running is started through the image's own run path.
    - A build happens only when neither exists.
  - **Reach:** `MachineReach::Direct` to `<name>-code:<port>` when the destination is a tailnet name.
  - **Desktop:** "Add devbox…" asks for the box name only. It joins `root@devbox-<name>-code` with direct reach.
- **Acceptance.**
  - Unit tests over probe outputs: running → reuse, installed → start, neither → build.
  - Witness: joining devbox-nima from the Mac reuses the 0.5.0 daemon, builds nothing and pairs.
- **Touch points.** `okena-daemon-core/src/machines/{probe,install,run,join}.rs`, `okena-core/src/machines.rs`, `okena-views-remote/src/machine_join_dialog.rs`, `docs/reference/remote.md`.

### WU3 — Setup checklist in the web client (L)

- **Problem.** Every setup action exists, but there is nowhere to do them except by hand.
- **Scope.** A daemon action `MachineSetupStatus` returns one row per check: `{id, state: done|todo|error, detail}`. The web client gets a **Setup** page that lists the rows and acts on each one:
  1. **GitHub:**
     - status from `gh auth status`;
     - sign-in by device flow (`GithubDeviceStart`/`GithubDevicePoll`, client id from `GITHUB_OAUTH_CLIENT_ID`);
     - on success, `gh auth login --with-token` and `gh auth setup-git`.
  2. **Claude:** status from `~/.claude/.credentials.json`. Sign-in opens a terminal running `claude` at its login, on the box, in the web client's own terminal view.
  3. **Repos:** `gh repo list` across the person's orgs, pick some, then `CloneProject` into `/data/repos`.
  4. **Linear:** `TasksConnectApiKey`.
  5. **Slack:**
     - the DM address is prefilled from `GIT_USER_EMAIL`;
     - the bot token is set via `AutomationsSetSecret`, unless an org-wide one is already set.
  6. **Automations:** presets for auto-approve authors, intake, morning brief and CI doctor, each toggled with `SetSettings`.
  7. **Mac:** a link to download the desktop, and how to add this devbox (WU2).
  - It also opens on first visit while any row is `todo`, and stays reachable from the sidebar.
  - `GetSettings` redacts `saved_token`s.
- **Acceptance.**
  - Daemon tests for `MachineSetupStatus` on a fixture home: no gh, gh logged in, no claude credentials, …
  - Web tests for each row's states.
  - Witness: on a fresh profile on devbox-nima every row reaches `done` from the browser.
- **Touch points.** `okena-core/src/api.rs`, `okena-daemon-core/src/machines/setup.rs` (new), `web/src/components/Setup*.tsx`, `web/src/api/types.ts`, `docs/reference/devbox.md` (new).

### WU4 — Per-repo worktree setup: files, secrets, ports (L)

- **Problem.** What cmd-twr's `[worktree]`, `[[project.secret_files]]` and `[services]` port env did, okena only gets from a per-person shell hook.
- **Scope.**
  - **Project setting `worktree_setup`**, kept per project in `workspace.json` like project hooks, holding:
    - `copy`, `symlink`, `hardlink`: paths relative to the repo;
    - `secret_files`: `[{vault, item, field, dest}]`;
    - `ports`: `[{name, env}]`.
  - **Applied** by the daemon on worktree create, before `worktree.on_create`, so hooks see the files and ports.
  - **Ports:** each named port gets a free port from a per-machine range (default 41000-49999, below the tailnet ACL's top). It is kept per worktree, so it survives restarts, and exported as its `env`. Hooks and services see it too.
  - **Secret files:** a small Python helper, run with the image's SDK venv when there is one, or an error that says what is missing. The 1Password token is a setup secret (`AutomationsSetSecret` name `onepassword_token`), never in settings.
  - **Setup page:** a row per project for its secret files.
- **Acceptance.**
  - Daemon tests: copy, symlink and hardlink land; ports are unique per worktree and stable across restarts; a missing secret names the item.
  - Witness: the nance repo on devbox-nima drops its hand-written hook for this.
- **Touch points.** `okena-state` (project data), `okena-workspace` (worktree create), `okena-daemon-core`, a `secret_sync.py` shipped beside the daemon, and `docs/reference/worktrees.md`.

### WU5 — Import from cmd-twr (L)

- **Problem.** Moving someone by hand took an afternoon on devbox-nima.
- **Scope.** `MachineImport {source: "cmd-twr", dry_run}` reads `/data/.config/cmd-twr` and returns a plan: what will be created, set, switched off or skipped, and why. Applying it:
  - **Projects:**
    - each `projects/<name>.toml` with a `main_repo` → `AddProject`, plus `worktree_setup` from `[worktree]`, `[[project.secret_files]]` and service `port_env`s (WU4);
    - each `/data/.cmd-twr/worktrees/<project>/<branch>` → `AddDiscoveredWorktree`;
    - a `.twr.json` `claude_session_id` → an agent session resumed with that id;
    - its `issue_identifier` → the session's task.
  - **Credentials:**
    - `[linear] api_key` → `TasksConnectApiKey`;
    - `[slack] bot_token`/`dm_user_email` → secret plus `automations.slack`;
    - `onepassword_token` → secret (WU4).
  - **Automations:**
    - `auto_approve_prs_*` → `automations.auto_approve`;
    - `[linear_intake]` → `automations.intake` with `label_prefix` kept as `cmd-twr`, so labelled tickets keep working;
    - `[loops.merge]` and `reviewers` → `automations.loops`;
    - `crons.json` → `automations.jobs`: `schedule` and `github_workflow` triggers, `prompt`/`skill`/`command` runs, `on_conflict`, `notify_slack`;
    - `tower.json` mode → `automations.orchestrator.mode`;
    - `fable_limit_fallback` → `automations.fable_fallback`.
  - **cmd-twr off:** through its own API, as done by hand on devbox-nima:
    - auto-approve, intake and plain/sentry triage off;
    - `[loops] enabled = false`;
    - crons disabled;
    - the TOMLs backed up first.
  - **Skipped, and named in the plan:** push devices, deploy watches, Plain/Sentry triage and HubSpot (okena has none), session titles.
  - **Entry points:** the Setup page shows **Import from cmd-twr** when `/data/.config/cmd-twr` exists; CLI `okena import cmd-twr [--dry-run]`.
- **Acceptance.**
  - Tests over a fixture `/data/.config/cmd-twr`, anonymised from devbox-nima's shape (no client data): the plan lists each mapping, a re-run imports nothing twice, and `dry_run` writes nothing.
  - Witness: importing on a copy of a colleague-shaped box, after which their in-flight agents resume in okena.
- **Touch points.** `okena-daemon-core/src/machines/import_cmd_twr.rs` (new), `okena-cli`, `web/src/components/Setup*.tsx`.

### WU6 — Rollout (S, cmd-twr)

- **Scope.**
  - The image starts the daemon by default (`OKENA_DAEMON` defaults on; `0` opts out).
  - cmd-twr shows a **Move to Okena** banner leading to WU1's button.
  - `deploy/RUNBOOK.md` gains an "Okena" section.
  - `docs/reference/devbox.md` describes the whole path.
- **Acceptance.** A nudged colleague box comes up with okena running, and the banner leads through WU1 → WU5 → WU3.

## Out of scope (explicit)

- **Plain/Sentry triage, deploy watches, push notifications, HubSpot:** okena has none of these, so the import names them as skipped. They are needed for support engineers before *they* move; each becomes a backlog item when that is planned.
- **Provisioning the box itself:** Pulumi and the Tailscale ACL stay as they are (admin work).
- **Tailscale-identity login:** pairing through cmd-twr (WU1) and over SSH (WU2) covers it; the header-trust design needs its own security review.
- **Retiring cmd-twr's server:** that waits until nobody depends on it.

## Decisions

- **The checklist lives in okena's web client,** not the desktop. It works from any browser before someone has the desktop, and it is one UI to build (decided 2026-12-07).
- **First browser access goes through cmd-twr's Open Okena,** using the tailnet-owner-only cmd-twr as the trust anchor. After cmd-twr, the desktop pairs over Tailscale SSH (WU2) (decided 2026-12-07).
- **No `op` CLI:** secret files go through the 1Password Python SDK, as cmd-twr does, because of NAN-1330.

## Sequencing

| Order | WU | Depends on |
|---|---|---|
| 1 | WU1 Open Okena | — |
| 1 | WU2 join without building | — (parallel with WU1) |
| 2 | WU3 Setup checklist | WU1 (to reach it) |
| 2 | WU4 worktree setup | — (parallel with WU3) |
| 3 | WU5 import | WU4 (its target schema), WU3 (its button) |
| 4 | WU6 rollout | WU1-WU5 |

## Run log

<!-- Append as you work: discoveries, deviations, blockers. -->

- 2026-12-07, WU1. The link uses the box's short MagicDNS name
  (`http://devbox-<name>-code:<port>/#pair=<code>`), taken from `TS_HOSTNAME`,
  which cmd-twr's server process inherits from the container. The `*.ts.net`
  name cannot be used: it is on the HSTS preload list, so a browser forces it to
  https and the daemon speaks plain http. Short names need MagicDNS on the
  viewer's machine. Fronting the daemon with Tailscale serve (TLS on the ts.net
  name, the way cmd-twr fronts dev ports in `services/tailscale.py`) would
  remove that dependency; left for later.
- 2026-12-07, WU1. Witnessed on devbox-nima: `okena health --port` prints
  `44100`, `okena pair` prints a code, and `POST /v1/pair` with it answers 200.
  cmd-twr side: nance-ai/cmd-twr branch `feat/open-okena`.
- 2026-12-07, WU2. Reach is chosen, not guessed from the destination:
  `MachineJoin.reach` (`--direct`, a "Reach" switch in the dialog). The dialog
  still asks for a destination, with a hint for devboxes
  (`root@devbox-<name>-code`, directly), instead of a name-only "Add devbox"
  that would hardcode nance's naming into okena. A direct join adopts a
  connection added by hand for the same `host:port`, so people who paired
  their devbox before keep one connection. A running daemon of okena's *own*
  install is still rebuilt and restarted when its commit differs (upgrades
  keep working); only the system's install is attached to as is.
- 2026-12-07, WU2. The new probe, run on devbox-nima with `/data/okena/current`
  on `PATH` (standing in for the image's `/usr/local/bin`), reports
  `system_bin`, `system_version=0.5.0`, `running_port=44100`,
  `running_version=0.5.0`: an attach. The full join against devbox-nima is not
  witnessed yet (it waits for the devbox to run the image with okena in
  `/usr/local/bin`, and for the person's go-ahead).
- 2026-12-09, WU3 (daemon and CLI half; the web page is a later unit).
  `MachineSetupStatus` rows carry `title` and `hint` beside the planned
  `{id, state, detail}`, and a fourth state, `optional`, for what okena works
  without (tasks, Slack, automations). Rows: `github`, `git_identity`, `agent`,
  `projects`, `tasks`, `slack`, `automations`, and `cmd_twr` only on a box with
  a cmd-twr config. CLI: `okena setup status [--json]`, exit 1 while a row is
  `todo` or `error`. Now in `docs/reference/devbox.md` § Setup checklist.
- 2026-12-09, WU3. The Claude row counts an expired access token as logged in
  (`okena_agent_usage::claude::login`): `claude` renews it when it next runs,
  and the usage poller's "expired is missing" would turn the row to `todo` a
  few hours after every login.
- 2026-12-09, WU3. Found by running it on a new profile: the profile starts
  with a project at the home directory and with `automations.enabled` and the
  loops on, so both rows read `done` on an empty box. The `projects` row does
  not count the home directory, and `automations` is `done` only with a job,
  the intake or auto-approve.
- 2026-12-09, WU3. The `cmd_twr` row stays `todo` until okena has a project
  and a signed-in task connection, so `okena setup status` keeps exiting 1 for
  someone who moves from cmd-twr without a task tracker. WU5's import should
  settle what clears it (a marker that the import ran).
- 2026-12-09, WU3. `GetSettings` did still return `saved_token`s (the ⚠ above).
  Replies to `GetSettings` and `SetSettings` now send them as `null`, and a
  patch's `remote_connections` is dropped, so sending redacted settings back
  cannot clear the held tokens. No client read a token from there: the desktop
  keeps its own connections (`replace_from_daemon`, `shared_settings_value`)
  and `save_settings` never wrote the list from a patch.
- 2026-12-09, WU4. Built as the setting, its merge, the apply step, the
  actions and the CLI; no secret fetching, no `secret_sync.py` and no Setup
  page row. `secret_files` is data and a seam
  (`okena_workspace::worktree_setup::SecretFileProvider`), reported as "not
  fetched: no secret provider". Fetching is its own unit.
- 2026-12-09, WU4. A setup has two sources, not one: `worktree_setup:` in the
  repository's `okena.yaml` and the project's own in `workspace.json`, merged
  per field (the project's when non-empty). The types live in `okena-core`
  (`worktree_setup`), re-exported by `okena-state`, because `ActionRequest`
  carries one and `okena-core` cannot depend on `okena-state`.
- 2026-12-09, WU4. Ports are kept on the worktree's project row
  (`worktree_ports`), which is what releases them with the worktree. They reach
  terminals, services and hooks by working directory
  (`okena_terminal::checkout_env`), since the three are launched from different
  crates and a worktree's terminals are launched under their parent project's
  id. The range is the top-level setting `worktree_ports`.
- 2026-12-09, WU4. The setup runs only in the daemon's `CreateWorktree` path.
  Discovered worktrees and `project add` of an existing checkout get no setup
  and no ports. The witness on devbox-nima (the nance repo dropping its hook)
  is not done.
- 2026-12-09, WU4 (secret files). The `op` CLI is used when it is on `PATH`,
  and the Python SDK only otherwise. This goes against the decision above
  ("No `op` CLI"): that one is about what the devbox image ships, and a box
  without `op` takes the SDK path as decided; a laptop or a box that has `op`
  needs no Python.
- 2026-12-09, WU4 (secret files). The helper is not a `secret_sync.py` shipped
  beside the daemon: it is embedded in the binary (`secret_file_read.py`) and
  written to the profile directory before it runs. It reads one field and
  prints it; the daemon does the writing, so both providers write the same way.
- 2026-12-09, WU4 (secret files). A failed fetch reports the provider's last
  stderr line (the token cut out of it) after the `op://` reference, not only
  the reference: without it "wrong token" and "no such item" read the same.
  Stdout, where the contents are, is never reported.
- 2026-12-09, WU4 (secret files). Unlike `copy`, a secret file that exists is
  replaced when its contents differ. A destination that is a symbolic link is
  refused, so a path under both `symlink` and `secret_files` fails in a
  worktree.
- 2026-12-09, WU4 (secret files). The checklist row is one `secrets` row for
  the machine (present when any project names secret files), not a row per
  project. No client has a field for the token yet: it is set with the
  `automations_set_secret` action from a shell, which puts it in that shell's
  argument list and history for the moment the command runs.
- 2026-12-09, WU4 (secret files). Not verified against 1Password: no account
  was available. Tests use fake `op` and Python executables, and the helper was
  run against a stand-in `onepassword` module. The check for someone with a
  token: set it, run `okena setup status` (the `secrets` row reads `done`),
  then `okena project worktree-setup <project> --sync-secrets` on a project
  whose setup names one item, and compare the file with the item.
- 2026-12-09, WU3 (the web page). GitHub signs in through a terminal on the
  box, not a device flow in the page: the daemon has no
  `GithubDeviceStart`/`GithubDevicePoll`. The agent row does the same with the
  agent CLI, and git identity with `git config --global`.
- 2026-12-09, WU3. Found by running it in headless Chrome: plain `gh auth
  login` cannot be used in the web client's terminal. Each of its menus ends
  with `could not prompt: unexpected escape sequence from terminal: ['\x1b'
  ']']`, also when the command is sent after the page has attached to the
  terminal; the terminal's answers to `gh`'s colour and cursor queries show up
  as typed input. The cause is not established (a guess: each query is
  answered twice, by the daemon's emulator and by xterm.js), and it was not
  tried in a browser with a window. The button runs `GH_PROMPT_DISABLED=1 gh
  auth login --hostname github.com --git-protocol https --web && gh auth
  setup-git`, which asks nothing and prints `gh`'s own device code. Other
  CLIs that ask the terminal questions may fail the same way in a web
  terminal; `claude`'s first screen did not. Not filed as a backlog item.
- 2026-12-09, WU3. A Linear key that is refused leaves the connection the
  page added for it, and the `tasks` row goes from `optional` to `todo`:
  `task_connection_remove` refuses a connection the Default space reads, which
  the first connection is at once. An action that adds and signs in together
  would avoid it.
- 2026-12-09, WU3. Repositories are a URL field, not a pick from `gh repo
  list`: no action lists the person's repositories. The clone goes to
  `~/repos` unless a directory is given, not a fixed `/data/repos`.
- 2026-12-09, WU3. The Slack DM address is not prefilled: the daemon does not
  report `GIT_USER_EMAIL`. An org-wide token cannot be told from the box's own,
  so the token field is always there.
- 2026-12-09, WU3. The automations row has four switches (automations, Linear
  intake, PR loops, `main_pull`), not presets for auto-approve authors, a
  morning brief and a CI doctor. Those are jobs and lists, set from the
  desktop's Settings or the CLI. Switching the intake on keeps the triggers of
  an intake that has some and writes `[{"name":"build"}]` only when it has none.
- 2026-12-09, WU3. No "Mac" row: `machine_setup_status` has none, and the page
  shows the daemon's rows only.
- 2026-12-09, WU3. The tracker is Linear only (Azure DevOps also needs an
  organization URL). As read in `connect_api_key`
  (`okena-app-core/.../execute/tasks.rs`), the key's `provider` is matched
  against `linear` and `azure_devops` literally, so a second Linear connection
  (`linear-2`) cannot be signed in from any client; the page signs in the first.
- 2026-12-09, WU3. The cmd-twr row is text, with a named place for the Import
  button (`CmdTwrImportSlot`); another for a setup file (`SetupFileSlot`).
- 2026-12-09, WU3. Web tests stay in the client's style: pure functions under
  bun, and the page rendered to a string. There is no DOM in the test runner,
  so a click and what follows it is tested as the function the click calls.
- 2026-12-09, setup file (not a planned WU; the from-scratch path beside
  WU5's import, which is to produce the same structure). One YAML document a
  team shares: `okena setup apply <file> [--dry-run]`, `okena setup export`,
  actions `machine_setup_apply {file, dry_run}` / `machine_setup_export`.
  Now in `docs/reference/devbox.md` § Setup file.
- 2026-12-09, setup file. Apply is one long request, not a job with a status
  action: it sits in the transport's eleven-minute bucket and stops waiting
  for clones after nine. A clone still running then goes on in the daemon;
  its step ends `failed` saying so, and applying again waits for it. A job
  would be needed for progress in a UI.
- 2026-12-09, setup file. There is no `harness` setting for a default model,
  so `agent.model` is written as `--model <model>` in
  `harness.agents.<agent>.extra_args` (`claude`, `codex`, `copilot`), and is
  `skipped` for any other agent. `agent.permission_mode` is Claude Code's
  and is `skipped` for another agent.
- 2026-12-09, setup file. Local clone sources are accepted outside tests
  (`file://` and absolute paths: a mirror on the box's disk); `http://`,
  `git://`, URLs with a user or password, relative paths and git's remote
  helpers (`ext::` runs a command) are refused. An export leaves out a
  project whose `origin` is a path.
- 2026-12-09, setup file. Beyond "arrays are unioned": list items with a
  `name` (intake triggers) are matched by name and merged, and strings in a
  list are compared without case, since GitHub logins are. A key under
  `automations` that the settings do not have fails the file instead of
  being dropped, as does `null`.
- 2026-12-09, setup file. Found by running it on two throwaway daemons: an
  export wrote the person's git name inside a job's prompt. The email is
  now replaced wherever it appears, the name too when it is more than one
  word. A single-word name inside a longer text is left; the docs tell the
  person to read the export before sharing it.
- 2026-12-09, WU5. cmd-twr's model differs from the brief here: `[loops]
  enabled` and `auto_pull_enabled` are read for the active project only (one
  loop supervisor, started at cmd-twr's start; main pull of the active
  checkout), so only the active project's are imported and switched off,
  and another project's `auto_pull_enabled` is `skipped`. The intake, by
  contrast, polls every project with it on. `reviewers` and
  `auto_approve_prs_authors` default to built-in lists when the key is
  missing: those are `skipped`, not guessed, and cmd-twr's auto-approve
  stays on. `tower.json` missing means mode `act`; nothing is imported then.
  The playbooks also claim an `analyze` label (an analysis gated on a
  person): `skipped`, so those tickets stay cmd-twr's. A worktree's
  conversation is `claude_session_id` in `.twr.json` as the brief says;
  `claude_session_ids` (older ones) is not read.
- 2026-12-09, WU5. A worktree is added with `AddProject {nest_worktree}`
  rather than `AddDiscoveredWorktree`, which needs the repository's
  project id first. A conversation becomes a closed session
  (`agent_adopt_session`, new) that `AgentReopen` resumes with `claude
  --resume <id>`; it is not started, since cmd-twr's own session may still
  hold the conversation. Plain and Sentry triage are left on in cmd-twr:
  okena has no counterpart, so switching them off would drop the work.
- 2026-12-09, WU5. Switching off goes through cmd-twr's API where it has
  an endpoint and answers (auto-approve and main pull through `PUT
  /api/settings/config`, intake through `PUT /api/linear-intake/schedule`,
  the orchestrator through `PUT /api/tower/mode`, a job through `PATCH
  /api/crons/<id>`), else the config key, edited with `toml_edit` so
  comments stay. Loops have no endpoint. Not run against a real cmd-twr.
