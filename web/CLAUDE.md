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
    panes that report a status outside a session, the orchestrator card.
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
