> **OUTCOME (2026-12-20).** Shipped (machines joined over
> SSH, Settings → Automations per machine, every automation prompt a flow, PR
> loops, unattended-box chores). Partly reversed by
> [ADR-0014](../decisions/0014-schedules-and-triggers-live-in-cmd-twr.md):
> jobs, the Linear label intake, PR auto-approve, Slack and the `main` pull
> chore moved back to cmd-twr, which drives okena through its actions;
> `okena import cmd-twr` no longer imports or switches off automations. Machines over SSH, loops, prompts as flows and the Fable-limit
> fallback stay. How it works now: [automations.md](../reference/automations.md),
> [remote.md](../reference/remote.md).

# Sprint — cmd-twr parity: machines, automations you can configure, loops (2026-12-03)

**Goal.** Everything nance's engineers ran on cmd-twr runs on okena, set up and
tuned from okena itself: a box joined over SSH alone, automations and their
secrets configured in Settings per machine, every prompt they send editable
from a knowledge store, and PRs carried through CI and review by loops.

**Theme.** Phase 2 put an automations engine in the daemon
([automations.md](../reference/automations.md)), but it is configured by hand
in a machine's `settings.json`, its secrets in a file, its prompts in code or
inline, and a devbox is set up by hand. This sprint makes it usable by someone
who did not write it. Success: a new engineer joins a box over SSH, turns on
intake and a morning brief from Settings, overrides a loop's nudge in their
team's knowledge store, and a ticket becomes a reviewed PR without them
chasing CI.

## Refs re-verified at HEAD (2026-12-03)

- ✔ Automations config is `settings.automations` (`okena-automations/src/config.rs`); the daemon reloads it each minute (`okena-daemon-core/src/automations/mod.rs`).
- ✔ The Slack token is read from `<profile>/automations_secrets.json` (`automations/slack.rs:2`); nothing writes it but a person.
- ✔ Launch prompts are flows + partials resolved over knowledge roots, first root wins, built-ins last (`okena-knowledge/src/prompts/`, [knowledge.md § Launch prompts](../reference/knowledge.md#launch-prompts)). Automation prompts do not use them: a job's prompt is inline (`config.rs` `JobRun::Prompt`), intake's note is inline.
- ✔ Each agent's PRs are already polled with readiness: merge state, review decision, unresolved threads (`okena-core/src/api.rs` `PrReadiness`, `git_poll.rs`). Nothing reacts to them.
- ✔ Settings → categories are a fixed list (`okena-app/src/views/overlays/settings_panel/categories.rs`); the panel edits only the local daemon's settings.
- ✔ A remote machine is a `remote_connections` entry paired with a token; the desktop reaches it over the network directly (Tailscale on the devbox). There is no SSH path.

## Work units

### WU1 — Settings → Automations, per machine (L)

- **Scope.**
  - A **Machine** picker at the top of the page: this machine and every connected remote. Everything below reads and writes *that* machine's `settings.automations` through `GetSettings`/`SetSettings` over its connection.
  - **Jobs**: list with enabled toggle, last run and outcome (`automations_status`), Run now; add/edit form: name, project (picked from that machine's projects), trigger (schedule: cron + time zone; GitHub runs: workflow, branch, conclusions, required/report jobs; manual), what to run (prompt, skill or command), model, on conflict, append prompt and limit, Slack notify. Problems from `Job::problem` shown inline.
  - **Linear intake**: enabled, teams, assigned-to-me, projects map, max concurrent, triggers with notes, model aliases.
  - **PR auto-approve**: enabled, authors, Dry run button showing what it would approve.
  - **Loops** (WU3's config) and **Slack** (channel, DM user, events).
  - **Secrets & integrations**: Slack bot token, write-only (shown as set/not set), stored by a new `AutomationsSetSecret { name, value }` action into `automations_secrets.json` (0600). Status rows for GitHub (`gh auth status` on that machine), Linear (task credentials present), Slack (`auth.test`), from a new `AutomationsIntegrations` action.
- **Acceptance.** Adding a job on the devbox from the Mac's Settings fires on the devbox; the token set from Settings posts to Slack; settings.json never holds the token.
- **Touch points.** `settings_panel/` (new `render_automations.rs`), `okena-core/src/api.rs`, `command_loop.rs`, `automations/`.

### WU2 — Every automation prompt is a flow (M)

- **Scope.**
  - New flows with built-in templates in `okena-knowledge/src/prompts/`: `automation-job` (`{prompt}`, `{event}`, `{job}`, `{project}`), `automation-append` (`{event}`, `{job}`), `intake-<trigger>` per intake trigger (`{key}`, `{title}`, `{url}`, `{note}`, … — falls back to `task-start` when absent), and the loop nudges of WU3 (`loop-ci-failed`, `loop-review`, `loop-conflict`, `loop-behind`, `loop-not-done`, `loop-stalled`), plus `machine-setup` (WU4).
  - A job's own prompt is rendered with the template engine, so `{>morning-brief}` in a job pulls the partial `templates/partials/morning-brief.md` from the first knowledge root that has it.
  - Resolution is the existing one, on the machine the automation runs on — a devbox reads its own knowledge roots.
- **Acceptance.** A test renders each new flow from built-ins; a test where a root overrides `loop-ci-failed` gets the override; a job prompt `{>x}` resolves from a root.
- **Touch points.** `okena-knowledge/src/prompts/{flows,templates}`, `automations/{jobs,intake}.rs`, [knowledge.md](../reference/knowledge.md) flow table.

### WU3 — Loops: carry a PR through CI, review and merge (L)

- **Scope.**
  - A session can be **looped** with a goal `reviewed` (approved, green, no open threads) or `merged`. Set by: the agent panel's **Loop** toggle and **Merge it** button, intake/jobs (`loop: reviewed|merged`), CLI `okena project loop <p> --goal`.
  - The supervisor, a tick in the automations loop, reads each looped session's tracked PRs (already polled) and CI, and sends the agent a rendered nudge (WU2 flows) once per new fact: CI failed (failing checks and the log tail), new review threads, conflicts, behind base, the agent reported done before the goal holds, idle past `stall_minutes`. A nudge budget (`max_nudges`) ends the loop as failed; waiting on reviewers never spends it.
  - `merged`: arm GitHub auto-merge (`merge.method`), request a reviewer from `merge.reviewers` round-robin once CI is green, remind after `remind_minutes`, escalate to the user (notification + Slack) after `escalate_minutes`. Ends on `MERGED`; cancel disarms auto-merge.
  - State persisted in `automations_state.json`; the panel shows the phase (`implementing → PR → CI + reviews → done/merged`).
- **Acceptance.** Unit tests over a fake PR timeline: one nudge per new failure, none while waiting on review, budget exhaustion fails the loop, `merged` arms auto-merge once. Witness on the devbox: an intake ticket with `loop: reviewed` gets its CI failure fed back.
- **Touch points.** `okena-automations` (config + pure decisions), `automations/loops.rs` (new), `agent_session/render.rs`, CLI.

### WU4 — Join a machine over SSH (L)

- **Scope.**
  - Settings → Machines → **Add over SSH**: an SSH destination (`user@host` or an `~/.ssh/config` alias). The local daemon, which has the user's SSH keys, does the rest and shows each step:
    1. Probe: OS, arch, `tmux`, `git`, free disk, whether okena is installed.
    2. Install: build `okena-daemon` + `okena` from this fork on the box (rustup in the user's home if missing), or reuse an install of the same commit.
    3. Run: a `run.sh` in a tmux session (or a systemd user unit when available), loopback port.
    4. Pair: create a token on the box (`okena` CLI over SSH), save a `remote_connections` entry.
    5. Reach: an SSH tunnel the local daemon keeps up (`ssh -N -L`), reconnecting with backoff, so no VPN is needed. A box already on a tailnet can be reached directly instead.
  - **Set up with an agent**: after joining, an optional local agent session briefed by the `machine-setup` flow (destination, probe results, what okena expects: git auth, `gh` login, Claude login, repos to clone, worktree hooks) that does the rest over SSH, asking for anything only the user can give.
- **Acceptance.** Joining a fresh Linux container over SSH ends with a connected remote in the sidebar; killing the tunnel reconnects; a second join of the same box reuses the install.
- **Touch points.** new `okena-daemon-core/src/machines/` (SSH steps, tunnel), `okena-core/src/api.rs` (`MachineJoin`, `MachineJoinStatus`), `okena-views-remote` dialog, settings page, CLI `okena machine join`.

### WU5 — Unattended-box chores (S)

- **Scope.**
  - **Fable fallback**: when an agent pane shows Claude's "You've reached your Fable limit" dialog, choose its "Switch to … and continue" row (setting `automations.fable_fallback`, default on).
  - **Keep main current**: every N minutes fetch each project's default branch and fast-forward its main checkout when clean (`automations.main_pull`).
- **Acceptance.** Tests on the dialog detector over captured screen text; main fast-forwards on the devbox.

### WU6 — The orchestrator: one agent that sees and steers the rest (M)

- **Problem.** cmd-twr's Sauron is the one place to ask what is going on and to tell work to start or change, from the desk or the phone. Okena agents can start work (`okena_start_work`) but cannot see, message, answer or stop other sessions, cannot wake themselves, and cannot reach the user.
- **Scope.**
  - MCP tools for agents: `okena_list_sessions`, `okena_read_session` (status, report, PRs, loop, last screen), `okena_message_session`, `okena_answer_question`, `okena_stop_session`, `okena_start_session` (free-form), `okena_loop_session`, `okena_wake_me` (one pending wake per session, delivered when idle, persisted), `okena_notify` (desktop/mobile notification + Slack when configured).
  - An autonomy setting `automations.orchestrator.mode` = `observe | nudge | act`, enforced by the daemon on every tool call by the orchestrator session, not by its prompt.
  - The `orchestrator` flow (brief), overridable from knowledge, with the Sauron playbook's intent: answer first, name sessions by ticket or branch, start real sessions not subagents, say what a refused tool would have done.
  - One pinned orchestrator session per machine: started from the sidebar ("Orchestrator") or `okena orchestrator`, resumed across restarts, reachable from desktop and mobile like any session.
- **Acceptance.** Tests: a tool call above the mode is refused; a wake is delivered once, only when idle, and survives a restart; list/read return the sessions the workspace holds. Witness on the devbox: ask it what is running and to message one session.
- **Touch points.** the agent MCP server (wherever `okena_start_work` is), `okena-core/src/api.rs`, `automations/` (wake ticker), `okena-knowledge` flows, sidebar, CLI.

## Out of scope (explicit)

- The cmd-twr Dockerfile/entrypoint and team IaC (later, per the user).
- Plain and Sentry triage, the inbound Slack bridge — next sprint; they reuse WU2 and WU3.

## Decisions

- Automations are configured on the machine they run on; the desktop edits a remote's settings over its connection rather than syncing them.
- Secrets never enter `settings.json`; they are write-only over the API.
- Prompts reuse the knowledge flow/partial system rather than a second template mechanism.
- The SSH join is deterministic code; the agent is for the open-ended environment setup after it.

## Sequencing

WU2 first (WU3 and WU4 render through it). Then WU1, WU3 and WU4 in parallel (separate modules). WU5 last.

## Run log
- WU2 → 897e7a7f. WU1 → c494aff1 (+ loops section at the WU3 merge). WU5 → 4f511075.
- WU3 merged from `t3/loops-ci-review-merge` (b91da443). Deviation: the supervisor reads each PR itself (`gh api graphql` once per loop per minute) because `git_poll` only polls projects a client is showing, so a headless box would never move a loop. Not ported yet: merge-queue eviction, marking a draft ready, re-requesting a reviewer after a dismissed approval, merging directly where auto-merge is off.
- WU4 merged from `t3/ssh-machine-join`. Reach runs before Pair (pairing goes through the tunnel). The box builds the desktop's own commit, so it must be pushed. **Not yet witnessed end to end**: no throwaway Linux box with SSH was available (no Docker on the Mac or the devbox, and joining the devbox itself would restart its live `okena-daemon` tmux session). A Settings → Machines page (remove, direct reach) is still to do.
- Devbox restart raced the old daemon's lock (held by an exiting child); `/data/okena/restart.sh` now waits on `flock` of the profile lock.
- WU6 on `t3/orchestrator-wu6-sauron-parity`. One `OrchestratorTool { terminal_id, tool, args }` action carries every session tool; the automations loop resolves the terminal to its session and checks `automations.orchestrator.mode` (`okena_automations::orchestrator::permit`) before acting, so the MCP server holds no policy. Deviations: `okena_wake_me` and `okena_notify` are orchestrator-only (nudge), not available to every session; `okena_start_session` takes `branch` (a worktree is cut, made from the branch when it exists) but no separate `worktree` flag; `okena_answer_question` types the answer like a message and is refused unless the session reports or shows `needs_input`, so a Claude permission dialog is answered the same way (the brief says to leave those to the person). The orchestrator is briefed through `SessionBrief::Orchestrator`, not as a goal wrapped in `agent-session`, so its own flow carries `{>reporting}` once. A mode changed while it runs is enforced at once but the agent only learns it from a refusal (cmd-twr sent an `Autonomy is now …` message). Wakes pause with `automations.enabled: false`, like loops. The desktop entry is in the sidebar's HARNESS nav under Agents/Projects (one per connected remote). **Not yet witnessed on the devbox.**
- WU6 witnessed on the devbox: `okena orchestrator open`; asked what is running, it listed every session with its PR from `okena_list_sessions`; asked to message NAN-4968, it did and the session answered. The first open ran in "Default" (`/data`, `$HOME`) and sat on Claude's folder-trust dialog; the default home project is now the first git checkout that is not the home folder.
