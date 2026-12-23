# Okena Web Client

Remote web client for Okena terminal multiplexer. Connects to an Okena **daemon** via REST + WebSocket — the same protocol the desktop and mobile clients use.

## Stack

- **Runtime / Package manager:** Bun
- **Framework:** React 19
- **Language:** TypeScript (strict mode)
- **Build tool:** Vite
- **Styling:** Tailwind CSS 4 (utility classes, no CSS modules, no component library)
- **Terminal:** xterm.js (`@xterm/xterm`) with WebGL renderer + fit addon
- **State management:** React Reducer + Context API

## Commands

```bash
bun install        # Install dependencies
bun run dev        # Dev server with HMR (proxies API to localhost:19100)
bun run build      # TypeScript check + production build
bun run test       # Unit tests (`src/**/*.test.ts`, Bun's runner; excluded from tsc)
```

## Development

Vite dev server proxies `/v1/*` and `/health` to `http://localhost:19100`. Before running the web client, start a daemon — either `cargo run` (the desktop spawns one) or `cargo run -p okena-daemon` standalone.

## Architecture

- **Auth:** pairing code (typed, or from a `#pair=<code>` link that `auth/pairLink.ts` takes out of the address on load) → token in localStorage, auto-refresh at 75% TTL
- **Tests:** `bun run test` (bun's runner, `src/**/*.test.ts`, kept out of `tsc -b`)
- **REST API:** `/v1/pair`, `/v1/state`, `/v1/actions`, `/v1/refresh`, `/v1/usage` (+ `/v1/usage/refresh`), `/v1/claude/terminals/*` (Claude chat, see `docs/reference/claude-remote.md`)
- **WebSocket** (`/v1/stream`): binary frame protocol for PTY I/O, JSON for control messages, auto-reconnect with exponential backoff
- **Git status:** pushed on the stream, not refetched with the state. Once per connection, after
  a state that says `supports_git_status_deltas`, `App.tsx` sends `set_git_status_deltas`; the
  daemon answers with a whole `git_status_changed` map and then `git_status_delta`s, which the
  store merges into `gitStatuses` (`apply_git_status_delta`). A daemon without the flag keeps
  sending whole maps. See `docs/reference/remote.md` § Git status.
- **Layout:** recursive tree of splits/tabs/terminals, mirroring desktop's `LayoutNode`
- **Spaces:** the daemon sends `spaces` / `active_space` and a `space_id` on every project and
  folder; `utils/sidebar.ts` lists only the active space's and `components/SpaceSelector.tsx`
  switches with `space_activate`. Spaces are added, renamed and deleted on the desktop. See
  [`../docs/reference/spaces.md`](../docs/reference/spaces.md).
- **Agents:** the sidebar has two tabs, AGENTS and PROJECTS. Everything about agent sessions is
  read from `/v1/state` (`agent`, `agent_activity`, `agent_usage`, `task_ref`, `started_by`,
  `closed_at`, `live_terminal_ids`, …) and changed with `agent_*` actions; nothing is computed
  that the daemon already decided.
  - `utils/agents.ts` is the pure model: which projects are sessions (`agentRole`), what a
    session's agent is doing (`sessionActivity`), the list's grouping, nesting and order
    (`buildAgentsModel`), `resumable`. It mirrors the desktop's rules (`okena-state`
    `agent_role` / `agent_links` / `agent_order` / `agent_tree`, `card_state`); change both
    together. `utils/sessionAssets.ts` mirrors `okena_core::session_assets`.
  - `components/agents/AgentsList.tsx`: sessions per project, sub-agents nested, closed agents,
    panes that report a status outside a session. Residents' sessions (the orchestrator among
    them) are left out: `components/agents/ResidentsDock.tsx` draws them as a row of faces
    above the tabs, `utils/residents.ts` is its model and the face (the same SVG as
    `okena_core::residents::blob_svg`, held to `crates/okena-core/fixtures/resident_faces.txt`).
    See [`../docs/reference/residents.md`](../docs/reference/residents.md).
  - `components/agents/AgentSessionPanel.tsx`: the session info panel. Beside the terminals in
    a session's column (the `info` toggle); on a phone, the Info tab of the session.
  - Opening a session (`open_session`) focuses it: `focusedProjectId` shows that one project
    alone in place of the overview's columns. The column's `focus` / `all` button toggles it
    for any project; selecting another project returns to the columns.
  - `components/agents/NewAgentDialog.tsx`: `agent_start_session`.
  - `hooks/useSessionShortcuts.ts` + `utils/sessionCommands.ts`: Alt+Shift (Option+Shift on a
    Mac) shortcuts for the selected session. `R` starts it again (reopen a closed one, resume a
    stopped one, restart a running one), `N` starts from the brief, `S` stops, `W` closes,
    `Backspace` asks to delete (Enter confirms, Escape cancels). Caught in the capture phase,
    ahead of a focused terminal; with no session selected the keys pass through.
  - `hooks/useAgentAttention.ts`: a toast and a tab-title count when an agent starts waiting.
  - Not here: starting work on a task (the Tasks view), drag-to-pin, handover to another
    machine, wakes and orchestrator settings. Those stay on the desktop.
- **Setup:** the daemon's setup checklist (`machine_setup_status`), each row with the controls
  that finish it. What every row does is in
  [`../docs/reference/devbox.md`](../docs/reference/devbox.md#in-the-web-client). The daemon
  decides each row's state; the client only shows it.
  - `utils/setup.ts` is the pure model, and where the tests are: the count, when the page opens
    by itself and its dismissal (`okena_setup_dismissed` in localStorage, which is per origin
    and so per daemon, like the token), `mayPoll`, the command and request of every row, the
    action sequences (`openSetupTerminal` then `runInSetupTerminal`, `connectTasks`,
    `saveOnePasswordToken`), how a background clone is followed in the state (`cloneState`), the
    settings the page reads (`readSetupSettings`) and the patches it writes (`automationPatch`).
  - A row's command is sent only after the page has attached to its terminal (`SetupPage`), and
    `gh` is run with its prompts off (`GITHUB_LOGIN_COMMAND`): its menus fail in this client's
    terminal with "unexpected escape sequence from terminal".
  - `hooks/useSetupStatus.ts` keeps the rows in the store (`setupStatus`), reads them on load,
    on `refresh_setup` and by itself (30 s while the page is open, never hidden, at most once
    per 15 s), and opens the page on the first read when a row is `todo` or `error`.
  - `components/setup/SetupPage.tsx` holds the data and the terminal a row opened;
    `SetupView.tsx` is the page as a function of its props (rendered in tests with
    `renderToStaticMarkup`); `SetupRowActions.tsx` has one component per row.
  - The page shows in place of the projects while `setupOpen`. Picking a project or a session
    closes it; the app's own first pick on load (`select_project` with `auto`) does not.
  - **Secrets.** The API key and the 1Password token are uncontrolled
    password fields emptied by
    `takeSecret` on submit. Never put one in React state, a log or a message: `Outcome`
    messages go through `withoutSecret`. `get_settings` returns every setting, so only
    `readSetupSettings`'s fields are kept.
  - **Setup file and import.** `utils/setupFile.ts` is their pure model and
    `components/setup/SetupFile.tsx` their components; both actions answer a plan
    (`{steps: [{id, kind, title, detail, state}]}`), shown by `PlanList`.
    - The header's **Setup file** button opens `SetupFilePanel`: paste or pick a file, YAML
      or JSON (`parseSetupText`, the `yaml` package; only "is it a mapping" is checked here,
      the daemon refuses the rest in its own words), **Preview** (`machine_setup_apply`,
      `dry_run: true`), **Apply** (`dry_run: false`, one long request) and **Export**
      (`machine_setup_export`, shown as YAML by `toSetupYaml`).
    - Apply is for the text that was previewed (`canApply`). The panel's whole state is one
      reducer in `SetupView` (`filePanelReducer`) and `close` resets it: a pasted file is
      never kept past the panel, and never goes to localStorage or the store.
    - `CmdTwrImport` in the `cmd_twr` row sends `machine_import` (`source: "cmd-twr"`,
      `disable_source: false` always): **Preview import**, then **Import**. It brings over
      projects, worktrees, conversations, worktree setup and the Linear and 1Password keys, and
      changes nothing in cmd-twr, which keeps its automations and schedules and starts agents in
      okena. There is no switch-off step any more: a daemon asked for `disable_source` only
      answers with a skipped `cmd_twr.disable_source` step.
    - `postAction` throws `ActionError` with the HTTP status and body. A daemon that does
      not know an action answers 422 without JSON, which is how `importUnsupported` tells
      "this daemon cannot import yet" from an import that failed.
