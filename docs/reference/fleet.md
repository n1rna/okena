# Fleet

The second entry of the sidebar's HARNESS nav, after Home: every piece of work
in the **active space** on one canvas, each with the agents on it, beside a
rail of what needs you. From here you open any agent's terminal or studio, or
a topic's studio, and come back.

Code: the model is `crates/okena-core/src/fleet.rs` (pure: topics, heat,
lanes, layout, keyboard steps, filter); the view is
`crates/okena-app/src/views/fleet/` (`collect.rs` builds the model's input
from the mirror, `mod.rs` holds state and actions, `render.rs` draws).

## Opening it

- The **Fleet** entry in the sidebar's HARNESS nav, or `Cmd+K Cmd+F`
  (`Ctrl+K Ctrl+F`) — `ShowFleet`. (`Cmd+Alt+F` is fullscreen.)
- `Cmd+Alt+[` / `]` step through it with the other main views; it sits after
  Home.
- The **← Fleet** chip in the status bar, or **← Fleet** in a studio opened
  from it (see [Coming back](#coming-back)).

Only the active space is shown. Switch spaces to see another one's fleet.

## Topics

A **topic** is what a group of agents is working on. Each agent session that
is not closed and is in the active space belongs to exactly one.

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

A topic's heat is its hottest agent's. **By state** (the default) lays topics
out in four lanes, Needs you → Working → Waiting → Quiet, always all four so a
lane keeps its place. **By machine** makes one lane per machine, each topic
under the machine of its first agent. In a lane, topics are ordered by heat,
then by how many need you, then by most recent activity.

## Cards

A card shows the topic's kind, a **N needs you** badge, its title, the
machines its agents run on, the progress bar when there is one, and a row per
agent: heat dot, name and ticket key, what it is doing, how long it has been
idle, and **Studio**. A card that needs you has a red border. A Quiet topic
folds to its header. Below 50 % zoom a card shows only its header and a dot
per agent.

- **A row** opens the agent's terminal. **Studio** opens its agent studio.
- **A card** (a press that does not move) opens its topic:
  - project → the project studio, read from the machine its run is on;
  - spec change → the agent studio of its first agent, on the change;
  - ticket → the agent studio of its first agent;
  - repository → the repository's main checkout, else its first agent;
  - loose → its first agent's terminal.
- **Dragging** a card moves it, for as long as the view is open. **Auto
  layout** puts every card back; **Fit** fits the whole fleet. Scroll pans,
  `Cmd`/`Ctrl`-scroll zooms.

## Needs you

The rail lists every agent that needs you, across all topics: **Blocking**
first, then **Failing**, then **Your turn**; most recent first within each.
Each item shows its number, the agent and its topic, what it asked, and:

- **Terminal** — open its terminal;
- **Studio** — open its agent studio;
- **Answer** — type a reply in place; Enter sends it to the agent through the
  daemon that runs it (`agent_send_instruction`), as the studio's answer box
  does. Esc closes the box.

## Keys

While the canvas has the keyboard (it takes it when shown, and when you come
back to it):

| Key | Does |
|---|---|
| `↑` `↓` | the topic above / below in the same lane (the first press selects the first topic) |
| `←` `→` | the nearest non-empty lane that way, same position or its last card |
| `Enter` | open the selected topic |
| `1`–`9` | open the terminal of that needs-you item |
| `/` | go to the filter |
| `Esc` | drop the selection |

The selected card has a highlighted border and is scrolled into sight.

The **filter** narrows the fleet as you type, case ignored: a topic whose
title matches keeps all its agents; any other keeps the agents whose name,
ticket key or what they are doing matches, and is hidden with none. The rail
follows. In the filter, `Esc` empties it, a second `Esc` gives the keyboard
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

Nothing is read while the view is off screen (not drawn for 5 s). The first
draw after being away reads at once.

Not in the fleet yet: acting from a card beyond opening and answering, topics
of your own, parked work, a saved layout, the web and mobile clients — see
[backlog 05](../backlog/05-fleet-view-later-phases.md).
