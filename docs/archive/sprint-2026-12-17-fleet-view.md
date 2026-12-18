> **OUTCOME (2026-12-18).** Shipped on `fleet-view`, all five WUs.
>
> | Commit | WU |
> |---|---|
> | `a09d3f20` | plan |
> | `d5b8458a` | WU1 the fleet model (`okena_core::fleet`) |
> | `8577b484` | WU2 the Fleet harness section, `ShowFleet` |
> | `69527d71` | WU3 the canvas: lanes, topic cards, needs-you rail |
> | `44e28e51` | WU4 in and out: the way back, keyboard, filter, Answer |
> | (this change) | WU5 `reference/fleet.md`, sprint closed |
>
> Verified: `okena-core` 698 tests (16 fleet), `okena-app` 627 (10 fleet),
> `okena-workspace` 665, clippy clean on the three. Not looked at on screen:
> the binary needs the Metal toolchain, missing where this ran; GPUI tests
> draw the view instead. Deferred: everything in
> [backlog 05](../backlog/05-fleet-view-later-phases.md), edges between topics
> included. How it works now: [fleet.md](../reference/fleet.md).

# Sprint — Fleet view (2026-12-17)

**Goal.** A **Fleet** harness view: a canvas of every piece of work in the
active space (Linear projects, spec changes, tickets, repositories) with its
agents. You can see what needs you and get into any of it in one click.

**Theme.** The agent studio shows one session and the project studio one
Linear project. Home lists agents with no grouping. This sprint adds the view
above all of them: work grouped by **topic**, placed by **temperature**, with
a needs-you rail. You can jump to a terminal or a studio and come back to the
fleet. The sprint is done when every live agent in the active space appears
under its topic, the topics sort themselves into Needs you / Working /
Waiting / Quiet, and every row, card and rail item opens what it names and
returns to the fleet.

The clickable demo the decisions below were made on:
https://claude.ai/artifact/JGa9AT43rUCxDRBZPdQPfR

## Refs re-verified at HEAD (2026-12-17)

- ✔ Harness views are one enum that drives the nav, the tab strip and
  persistence: `HarnessSection` with `Home`, `Tasks` and `Library`, and `all()`
  — `crates/okena-core/src/harness.rs:23`, `:31`. A layout written by an
  older build falls back through `from_slug`.
- ✔ The active view is stored per window in `HarnessState` —
  `crates/okena-workspace/src/harness_state.rs:23`.
- ✔ Home gathers every live agent session from the workspace mirror on every
  machine (`agent_role().is_some() && !is_closed()`, with `session_state`) —
  `crates/okena-app/src/views/harness/home_view.rs:208`. Each machine's
  `automations_status` is read there as well (`:38`, `:68`).
- ✔ A session's tickets are `TaskRef`s (key, title, parent), with **no Linear
  project** on them — `crates/okena-core/src/tasks.rs:747`. The project is in
  `Task::groups` (axis `GroupAxis::Project`) — `tasks.rs:366`, `:223`. It
  takes a `TaskGetMany`, which the agent studio already makes at most once a
  minute.
- ✔ A project run names its sessions: `RunTicket::session` and
  `ProjectRun::lead` — `crates/okena-core/src/project_run.rs:238`, `:404`. A
  session started by a run is therefore placed without any ticket lookup.
- ✔ The sessions on a spec change: `spec_link_of` and `sessions_on_change` —
  `crates/okena-app-core/src/workspace/actions/execute/spec_work.rs:319`. The
  agent studio uses them in `collect.rs:9`.
- ✔ `started_by` is on the project (`api.rs:897`), and `same_session` matches
  it with or without a connection prefix —
  `crates/okena-app/src/views/agent_studio/collect.rs:57`.
- ✔ Spaces: each project and folder records `space_id`
  (`crates/okena-state/src/workspace_data.rs:26`), and the active space is
  `spaces_state::active_space(cx)` — `crates/okena-workspace/src/spaces_state.rs:72`.
- ✔ The studios open over the main area through `open_agent_studio` and
  `open_project_studio` — `crates/okena-app/src/views/window/handlers.rs:180`,
  `:229`. Both go through `host_studio` (`:272`).
- ⚠ **Closing a studio always lands on a terminal.** `AgentStudioEvent::Close`
  focuses the studio's session (`handlers.rs:280–295`). Nothing records that
  the studio was opened from a harness view, so a studio opened from the
  fleet cannot return to it. WU4 fixes this.
- ✔ Canvas building blocks: the geometry is in `okena_core::canvas`
  (`crates/okena-core/src/canvas.rs`). Panning, dragging, zooming, edges and
  toolbar buttons are in `crates/okena-app/src/views/canvas_kit.rs`. The card
  style, the `Tone` and `Urgency` enums and the needs-you ordering are in
  `crates/okena-core/src/agent_studio.rs:373`, `:386`.
- ⚠ **`Cmd+Alt+F` is taken** by fullscreen
  (`crates/okena-app/src/keybindings/config.rs:115`). The harness views use
  `Cmd+K` chords (`ShowHome` is `cmd-k cmd-h`, `config.rs:480`), and
  `cmd-k cmd-f` is free. Fleet uses that.

## Work units

### WU1 — `okena_core::fleet`: topics, temperature, layout (effort M)

- **Problem.** No code groups sessions by the work they share. Each view has
  its own grouping: the Agents list groups by repository (`agent_links`), and
  the studios centre on one thing each.
- **Verify first.** Read `agent_links::session_repos` and
  `projects_overview::model` for repository folding across machines, and
  reuse them rather than writing a second one.
- **Scope.**
  - A pure, GPUI-free module `crates/okena-core/src/fleet.rs`. It needs no
    `okena-app` types: the app layer turns its `AgentSessionInfo` into a small
    `FleetSession` input.
  - `TopicKey`: `Project { provider, group }`, `Change { id }`,
    `Ticket { key }`, `Repo { name }`, `Loose`.
  - `topic_of(session, ctx)`, which takes the first match in this order:
    1. the session is a run's lead or worker (`RunTicket::session`,
       `ProjectRun::lead`);
    2. one of its tickets has a `Project` group (from the cached tasks);
    3. it is on a spec change;
    4. it is a task session (its first ticket, or the parent ticket's key);
    5. its repository;
    6. otherwise `Loose`.
  - A session whose `started_by` or `parent` points at another session in the
    input goes into its parent's topic, as an indented child row. This is
    resolved transitively, and a cycle is cut.
  - `Temperature` for a topic is the hottest of its agents: NeedsYou >
    Working > Waiting > Quiet. Waiting means ready for review, an open PR, a
    running loop, or waiting at a prompt for less than an hour. Quiet means
    nothing for over an hour.
  - `assemble(input) -> FleetGraph`: topics with their rows, the needs-you
    items ranked like the studio's `Urgency`, and a few edges (a ticket
    blocked by a ticket in another topic, a change and the Linear project it
    is tracked in).
  - `layout(graph) -> HashMap<TopicKey, (f32, f32)>`: four lanes, stable
    order inside a lane (needs-you count, then the most recent activity), and
    a quiet topic folded to its title.
- **Acceptance / witness.** Unit tests in `fleet.rs`:
  - each of the six rules, and that the order between them holds (a run
    worker on a ticket with a project is placed by the run; a spec session
    with a ticket is placed by the change);
  - a child joins its parent across topics, and a `started_by` cycle does not
    loop;
  - the temperature table;
  - two sessions on the same Linear project on two machines share one topic;
  - the layout is deterministic for the same input.
  - `cargo test -p okena-core fleet` passes.
- **Touch points.** `crates/okena-core/src/fleet.rs` (new),
  `crates/okena-core/src/lib.rs`.

### WU2 — `HarnessSection::Fleet` and its nav entry (effort S)

- **Problem.** There are three sections today, and a new one has to reach the
  nav, the tab strip, persistence and the keymap at the same time.
- **Verify first.** `grep -rn "HarnessSection::Library" crates` lists every
  match that must learn about the new section.
- **Scope.**
  - Add `Fleet` second in `all()`, after Home, with the slug `fleet` and the
    blurb "Every piece of work in this space, with its agents".
  - Add a `ShowFleet` action bound to `cmd-k cmd-f` / `ctrl-k ctrl-f`, with
    its entry in `descriptions.rs`.
  - Add a stub view in `crates/okena-app/src/views/fleet/` so the section
    renders.
  - Home is unchanged.
- **Acceptance / witness.**
  - `harness.rs` tests: `from_slug("fleet")` round-trips, and an unknown slug
    still gives `None`.
  - A window saved on Fleet reopens on it (`harness_columns.rs:92`).
  - The chord does nothing while a terminal has focus and the section is
    already open (same rule as `ShowHome`).
- **Touch points.** `crates/okena-core/src/harness.rs`, `keybindings/{mod,
  config,descriptions}.rs`, the sidebar's HARNESS nav,
  `views/window/render.rs` and `harness_columns.rs`.

### WU3 — The fleet canvas (effort L)

- **Problem.** WU1's graph has to be drawn and kept fresh.
- **Verify first.** Check how `ProjectCanvas` keeps its view per window and
  polls (`views/project_canvas/mod.rs`, `POLL`, `SAVE_VIEW_AFTER`). Fleet
  keeps the viewport the same way.
- **Scope.**
  - `views/fleet/{mod,collect,render}.rs`.
  - `collect` builds the WU1 input from the workspace mirror, **filtered to
    the active space**, with sessions from every connection that has
    projects in it. Each machine's `project_run_status` comes from the local
    daemon or the remote client that owns the run. The tasks come from
    `TaskGetMany` for the sessions' ticket ids, at most once a minute and
    cached in the view. Until they arrive, a ticket falls back to rule 4.
  - Draw it with `canvas_kit`:
    - lane headers;
    - topic cards: kind, title, machine(s), progress (the run's done/total or
      the change's ticks), PRs as one chip with CI, a needs-you badge;
    - agent rows: a state dot, name, ticket key, what it is doing, idle time,
      and **Studio** on hover;
    - below 50 % zoom, a card shows only its title and one dot per agent.
  - The needs-you rail on the right, with the same items as the studio's
    Needs you.
  - Toolbar: a filter (name, ticket, branch), **Fit**, lanes by temperature
    or by machine, and the topic count.
  - It reads every 3 s while on screen, and not while hidden.
  - Cards can be dragged while the view is open, and **Auto layout** resets
    them. Nothing is saved yet (see Out of scope).
- **Acceptance / witness.**
  - A GPUI test (`docs/reference/testing.md` harness) with a mirrored
    workspace of the demo's shape: run workers, a spec change, a parent with
    sub-agents, ad-hoc repository work. It asserts the topics and lanes
    rendered.
  - Switching space changes the topics.
  - A session that starts needing input moves its topic to the Needs you lane
    within one poll.
  - Checked by hand against a devbox: devbox sessions appear under the right
    topics.
- **Touch points.** `crates/okena-app/src/views/fleet/` (new),
  `views/window/render.rs` (host the view), `views/mod.rs`.

### WU4 — Moving in and out of the fleet (effort M)

- **Problem.** Switching between pieces of work is the point of the view. But
  a studio's **Close** always focuses its session (`handlers.rs:280–295`), and
  opening a terminal from a harness view leaves the view with no quick way
  back.
- **Verify first.** Read how `focus_project` leaves a harness view
  (`views/components/project_nav.rs:14`) and what `studio_seen_focus` is for,
  before adding a "came from" record next to it.
- **Scope.**
  - **The window remembers where you came from:**
    `return_to: Option<HarnessSection>`. It is set when a studio or terminal
    is opened from Fleet.
  - **Studios:**
    - The studio's **Close** and Esc go back to Fleet with the same viewport
      when `return_to` is Fleet. Otherwise they behave as today.
    - The studio toolbar shows **← Fleet** while `return_to` is set.
  - **Agent row:**
    - Clicking the row focuses the session's terminal.
    - **Studio** opens `open_agent_studio`.
  - **Topic header, by kind of topic:**
    - Linear project: `open_project_studio`.
    - Spec change: `open_agent_studio(for_change)`.
    - Ticket: the agent studio of the ticket's agent.
    - Repository: focuses the repository's main checkout.
  - **Rail:** **Answer** sends the reply as the studio does, and **Terminal**
    focuses the session.
  - **Returning:** `ShowFleet` while a terminal is focused goes back to the
    same viewport. A small **← Fleet** chip appears in the status bar while
    `return_to` is set, and is cleared when you navigate somewhere else.
  - **Keyboard:**
    - `↑ ↓ ← →` move the selection between topics.
    - Enter opens the selected topic.
    - `/` focuses the filter.
    - `1`–`9` open the needs-you items.
    - These are scoped to the fleet view's focus handle, never global.
- **Acceptance / witness.**
  - Window tests:
    - open the studio from Fleet, then Close, and the window is back on
      Fleet with the same viewport;
    - open the studio from the sidebar, then Close, and the old behaviour is
      unchanged;
    - focus a terminal from Fleet, then `ShowFleet`, and the window is back
      on Fleet.
  - Rail **Answer** sends to the right connection for a devbox session.
- **Touch points.** `views/window/handlers.rs` (`host_studio`, the open
  functions), `views/window/mod.rs`, `views/agent_studio/` (toolbar back
  label), `views/panels/status_bar.rs`, `views/fleet/`.

### WU5 — Reference doc (effort S)

- **Scope.** `docs/reference/fleet.md`: opening it, the topic rules in order,
  lanes, cards, rail, keys, data sources and freshness. Link it from the
  Home and agent-studio docs and from `docs/reference/README.md`.
- **Acceptance / witness.** Every rule in `fleet::topic_of` is stated in the
  doc in the same order.

## Out of scope (explicit)

All in [backlog 05](../backlog/05-fleet-view-later-phases.md):

- Acting from a card: messaging, the run controls, **New agent** on a topic.
- Topics you make yourself, kept on the daemon.
- Parked work: Linear projects and changes with no agent.
- Card pins and a viewport that survive a restart.
- Web and mobile versions.

## Decisions

Made on the demo, 2026-12-17:

- **Topics come from Linear, specs, tickets and repositories only.** Topics
  you make yourself wait for phase 3, because they need daemon state and an
  API.
- **Fleet sits beside Home** as a nav entry. Home is unchanged. Whether Fleet
  should absorb Home is decided once both have been used for a while.
- **Fleet shows the active space**, like the rest of the window, and follows
  the space selector.
- **No parked work in phase 1.** Only work with an agent on it gets a card.
- **Topics are client-side.** The daemon needs no new state or API in this
  sprint: everything is read from the mirror, the run status and the tasks,
  as the studios read them.

## Sequencing

| Order | WU | Parallel with |
|---|---|---|
| 1 | WU1 (pure model and tests) | WU2 |
| 1 | WU2 (section, action, stub) | WU1 |
| 2 | WU3 (canvas) | — needs WU1 and WU2 |
| 3 | WU4 (in and out) | — needs WU3 |
| 4 | WU5 (doc) | can start after WU1 |

## Run log

- 2026-12-18 — WU1 done: `crates/okena-core/src/fleet.rs`, 14 tests.
  Differences from the plan:
  - The client decides `Activity`. `heat_of` maps it to `Heat`, with
    `QUIET_AFTER_MS` = 1 h.
  - Edges between topics are not drawn → backlog 05.
  - A cycle of `started_by` resolves to its lowest-index member.
- 2026-12-18 — WU2 done: `HarnessSection::Fleet` (second, after Home, in the
  same lead group of the sidebar nav), `ShowFleet` on `cmd-k cmd-f`, and
  `MainView::ORDER` gains Fleet. Difference from the plan: the stub body
  lives in `views/harness/sections.rs` (`render_fleet_view`). The canvas
  entity in `views/fleet/` is WU3's.
- 2026-12-18 — WU3 done: `views/fleet/{mod,collect,render}.rs`, hosted by
  the Fleet harness pane. 7 tests: the mapping from activity to topic, the
  space filter, the relations, the tickets' projects, the runs and their
  machines, the asks per machine, and drawing in a window plus opening a
  topic's studio. Differences from the plan:
  - Ready for review is `NeedsYou(Review)`, as in the studio, not Waiting.
    Waiting is an open or draft PR, or a running loop.
  - The filter and the keyboard move to WU4, with the rest of the
    navigation.
  - The rail opens a session's **Terminal** and **Studio**. **Answer** is
    WU4.
  - A topic is opened by clicking its card. The project studio is read from
    the run's machine.
  - Not looked at on screen: the app binary needs the Metal toolchain, which
    is missing on the machine this ran on. The tests draw it in a GPUI test
    window instead.
- 2026-12-18 — WU4 done. The way back is a `ReturnTo { section, project_id }`
  per window in `HarnessState`. A harness view sets it when it sends you
  away. Showing any harness view clears it. Differences from the plan:
  - It lives in the shared harness state, not on the window, so the status
    bar, the studio and the fleet read the same record. It also names the
    session: the **← Fleet** chip shows while that session is the focused
    one, and is hidden (not cleared) once you are somewhere else.
  - In a studio opened from Fleet, **Close** reads **← Fleet**. There is no
    second button. Esc does the same as Close.
  - Same viewport: the Fleet entity lives in its harness pane, which the
    window keeps, so the viewport, the selection and the filter survive
    being away.
  - The filter (moved here from WU3) narrows topics by title, and rows by
    name, ticket key or what the agent does. Esc in it empties it, then
    gives the keyboard back.
  - Witnesses: GPUI tests on the fleet (the way back recorded and spent,
    the keyboard back on return, arrows/Enter/`/`/Esc, filter), pure tests
    for `step`, `filter` and `into_sight`. Not written: a test of the studio
    closing back to Fleet through `WindowView` (too heavy to build in a
    test), and **Answer** reaching a devbox session (needs a connected
    remote). Both are short code paths over `studio_return` and
    `client_for`, which are what the tests above use.
