# Fleet

The second entry of the sidebar's HARNESS nav, after Home: every piece of work
in the **active space** on one canvas, each with the agents on it. A standing
agent, the **fleet curator**, sorts the work into topics and areas and writes
each up; live session state is drawn over its map. From here you open any
agent's terminal or studio, or a topic's studio, answer an agent, and come
back.

Code: the model is `crates/okena-core/src/fleet.rs` (pure: topics, heat,
lanes, layout, keyboard steps, filter, `with_map`) and
`crates/okena-core/src/fleet_map.rs` (the curator's map and the snapshot it
is given); the view is `crates/okena-app/src/views/fleet/` (`collect.rs`
builds the model's input and the snapshot from the mirror, `mod.rs` holds
state and actions, `render.rs` draws). The curator's daemon side is
`crates/okena-daemon-core/src/automations/fleet.rs`, its state
`okena_automations::fleet`, its brief the `fleet-curator` flow.

## Opening it

- The **Fleet** entry in the sidebar's HARNESS nav, or `Cmd+K Cmd+F`
  (`Ctrl+K Ctrl+F`) — `ShowFleet`. (`Cmd+Alt+F` is fullscreen.)
- `Cmd+Alt+[` / `]` step through it with the other main views; it sits after
  Home.
- The **← Fleet** chip in the status bar, or **← Fleet** in a studio opened
  from it (see [Coming back](#coming-back)).

Only the active space is shown. Switch spaces to see another one's fleet.

## The fleet curator

The curator is an agent session okena starts and keeps, one per machine (the
local daemon's), like the [orchestrator](automations.md#orchestrator). It
sorts; it does not act on other sessions.

1. The Fleet view builds a **snapshot** (`FleetSnapshot`) of every agent
   session in the space, on every machine: name, machine, repository,
   tickets with their Linear project and url, spec change, PRs and their
   state, what it is doing, who started it, how long it is idle, and the
   project runs. The curator's own session is not in it, nor on the fleet.
2. The view asks the local daemon to sort it (`fleet_sort`) when what the
   sessions are on changed since the last ask (the snapshot's
   `fingerprint`: sessions, names, repositories, tickets, changes, PR
   states; not live state), no sort is under way, and the last ask is
   `min_minutes` old. The first ask waits for the tickets' projects. **Re-sort**
   asks now.
3. The daemon keeps the snapshot and starts the curator if it is not open
   (resumes its agent if it stopped). A new curator's brief makes the first
   sort; an open one is told through the `fleet-sort` partial, with what
   changed, once its agent is idle (at once, or on a later minute).
4. The curator reads the snapshot (`okena_fleet_snapshot`, which also gives
   its last map), looks further where it needs to (sessions' screens,
   tickets, `gh`, `git log`), and publishes a **map** (`okena_fleet_publish`):
   a headline, 3–7 **areas**, and **topics**. A topic is one outcome: title,
   summary, state (`needs_you`, `in_progress`, `blocked`, `waiting`,
   `to_finish`, `done`), what is next, its sessions, its links (Linear
   project, tickets, change, PRs, repository, urls). Unfinished work stays on
   the map after its sessions close, as `to_finish`.
5. The daemon validates the map (unique slug ids, known areas, a session on
   one topic at most, length limits), drops sessions that are no longer in
   the snapshot, and keeps it in `automations_state.json`. The view reads it
   with `fleet_map_get` every 3 s, and the desktop every 10 s for the
   sidebar's Active view, which draws the agents of one topic together
   ([agent status](agent-status.md#the-active-view)).

Only the curator's own terminal may call its two tools. The **Curator**
button opens its session: watch it work, or tell it how you want the fleet
sorted.

Settings: `automations.fleet_curator` (see
[automations](automations.md#fleet-curator)).

## Topics

With a map, the topics are the curator's. Each session the map names goes on
its topic, ordered starter first as below; a topic's heat is its sessions'
(they are now, the map is minutes old), raised to Needs you when the curator
says so, and the curator's state when no session is on it. Sessions the map
does not place yet go into a first area, **New since the last sort**, grouped
by the rules below. `done` topics are hidden unless **Show done**.

Without a map (before the first sort, or with the curator off), every agent
session is grouped by fixed rules. Each agent session that is not closed and
is in the active space belongs to exactly one topic.

An agent started by another agent (`started_by`, else the parent it was
spawned from) goes in its starter's topic, under it, indented. A chain of
starters is followed to its root; in a cycle, the session listed first is the
root. Only the root's own topic counts, by the first of these rules that
applies:

1. **Project run** — a project run started it, as the lead or a worker. The
   topic is that Linear project; the card shows the run's progress
   (tickets done / total).
2. **Ticket's project** — one of its tickets belongs to a Linear project.
3. **Spec change** — it is on an OpenSpec change. The card shows the change's
   task progress.
4. **Ticket** — it is on a ticket in no known project. The title is the key
   and the ticket's title.
5. **Repository** — it works in a repository (its checkout's repo).
6. **Loose** — none of the above.

The rules are `fleet::topic_of`, in that order.

## Heat and lanes

Every agent has a **heat**, from what it is doing:

| Heat | When |
|---|---|
| **Needs you** | it asks a question, wants a permission, is blocked, its state is unknown, or it is ready for review ("Your turn") |
| **Working** | it is under way, or running with no state reported |
| **Waiting** | it has an open or draft PR, or a loop carries its work on; or it is idle for less than an hour |
| **Quiet** | idle (or stopped) for an hour or more |

A topic's heat is its hottest agent's. **By area** (the default with a map)
makes a lane per area of the map, in its order, with the unsorted area first.
**By state** (the default without one) lays topics out in four lanes, Needs you → Working → Waiting → Quiet, always all four so a
lane keeps its place. **By machine** makes one lane per machine, each topic
under the machine of its first agent. In a lane, topics are ordered by heat,
then by how many need you, then by most recent activity.

## Cards

A card shows the topic's kind (a curated topic: its state), a **N needs you**
badge, its title, the machines its agents run on, the progress bar when there
is one, and a row per agent: heat dot, name and ticket key, what it is doing,
how long it has been idle, **Studio**, and **Answer** when it needs you. A
curated card also shows the curator's summary, **Next:**, and its links as
chips. A card that needs you has an amber border; heat colours are
the sidebar's (amber needs you, green working, blue waiting, grey quiet), and
each row starts with the sidebar's state mark. A Quiet topic the curator did
not write up folds to its header. Below 50 % zoom a card shows only its
header and a dot per agent.

- **A row** opens the agent's live terminal in a drawer on the right of the
  canvas, as in the [studio](agent-studio.md#opening-it); the drawer's header
  has **Studio**, **Open in its column** and close, and Esc closes it.
  **Studio** (the network icon) opens its agent studio.
  **Answer** opens a box over the canvas: what it asked, and a line to reply;
  Enter sends it to the agent through the daemon that runs it
  (`agent_send_instruction`), as the studio's answer box does. Esc closes it.
- **A link chip** opens its ticket or PR in the browser.
- **A card** (a press that does not move) opens its topic:
  - curated → its Linear project's studio, else its first agent's studio
    (on the change when it links one), else its first link in the browser;
  - project → the project studio, read from the machine its run is on;
  - spec change → the agent studio of its first agent, on the change;
  - ticket → the agent studio of its first agent;
  - repository → the repository's main checkout, else its first agent;
  - loose → its first agent's terminal.
- **Dragging** a card moves it, for as long as the view is open. **Auto
  layout** puts every card back; **Fit** fits the whole fleet. Scroll pans,
  `Cmd`/`Ctrl`-scroll zooms.

## Toolbar

The curator's headline; counts of topics, agents and working agents; when the
map was sorted (or that a sort is under way); **Re-sort** and **Curator**;
the filter; **By area** and **Show done** (with a map), **By state**, **By
machine**; **Fit**, **Auto layout** and the zoom.

## Keys

While the canvas has the keyboard (it takes it when shown, and when you come
back to it):

| Key | Does |
|---|---|
| `↑` `↓` | the topic above / below in the same lane (the first press selects the first topic) |
| `←` `→` | the nearest non-empty lane that way, same position or its last card |
| `Enter` | open the selected topic |
| `1`–`9` | open the terminal of the agent that needs you, in order: **Blocking**, **Failing**, **Your turn**, most recent first within each |
| `/` | go to the filter |
| `Esc` | drop the selection |

The selected card has a highlighted border and is scrolled into sight.

The **filter** narrows the fleet as you type, case ignored: a topic whose
title matches keeps all its agents; any other keeps the agents whose name,
ticket key or what they are doing matches, and is hidden with none. A curated
topic also matches on its summary and next step. In the filter, `Esc` empties it, a second `Esc` gives the keyboard
back; `Enter` or `↓` gives it back on the first topic.

## Coming back

When the fleet sends you somewhere, the window remembers it
(`harness_state::ReturnTo`: the view and the session):

- **A studio** opened from the fleet covers it. Its **Close** reads
  **← Fleet**; Close or `Esc` goes back to the fleet instead of focusing the
  session. A studio opened from anywhere else closes as before.
- **A terminal** opened from the fleet shows a **← Fleet** chip in the status
  bar while that session is the focused one.

Showing any harness view forgets the way back. The fleet keeps its viewport,
selection and filter while you are away.

## Where the data comes from

- **Sessions** — the desktop's mirror of every daemon (local and connected
  remotes): agent state, question, idle time, PRs and loops, `started_by`,
  tickets, spec change, repository, space. Redrawn whenever the mirror
  changes.
- **Project runs** — `project_run_status` on every machine with a session in
  the space, every 3 s.
- **Tickets' projects** — `task_get_many` per machine and provider, once a
  minute.
- **The map** — `fleet_map_get` on the local daemon, every 3 s.

Nothing is read while the view is off screen (not drawn for 5 s). The first
draw after being away reads at once.

Not in the fleet yet: acting from a card beyond opening and answering, topics
of your own, parked work, a saved layout, the web and mobile clients — see
[backlog 05](../backlog/05-fleet-view-later-phases.md).
