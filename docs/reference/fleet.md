# Fleet (the Factory view)

> The factory is off until it is turned on
> ([software factory](automations.md#software-factory)). While it is off this view
> is called **Fleet** and is the canvas described under **All agents**.

The second entry of the sidebar's HARNESS nav, after Home, called **Factory**:
every piece of work in the **active space**. It opens on
[the factory](#the-factory), which has two sides: **Specs** (what needs you,
then your lines with their specs) and **Threads** (every agent that is not
part of a spec).
**All agents** is the canvas behind it: every topic with the agents on it. A
standing agent, the **fleet curator**, sorts the work into topics and areas and
writes each up; live session state is drawn over its map. From here you open
any agent's terminal or studio, or a topic's studio, start an agent, and come
back. You talk to an agent in its terminal: nothing here sends it text.

Code: the factory's model is `crates/okena-core/src/factory_floor.rs` (pure:
which work is a spec, its line, its stage, what needs you, the threads and
their order), with
`okena_core::work_facts` (what is known of a piece of work before a line is
picked) and `spec_board::stage_of`, which the spec page reads too, drawn by
`views/fleet/factory.rs` with the lines' edits in `views/fleet/lines.rs`, and
the switch, the threads and starting agents in `views/fleet/threads.rs`. The
canvas's model is `crates/okena-core/src/fleet.rs` (pure: topics, heat,
lanes, layout, keyboard steps, filter, `with_map`) and
`crates/okena-core/src/fleet_map.rs` (the curator's map and the snapshot it
is given); the view is `crates/okena-app/src/views/fleet/` (`collect.rs`
builds the model's input and the snapshot from the mirror, `mod.rs` holds
state and actions, `render.rs` draws). The curator's daemon side is
`crates/okena-daemon-core/src/automations/fleet.rs`, its state
`okena_automations::fleet`, its brief the `fleet-curator` flow.

## Opening it

- The **Factory** entry in the sidebar's HARNESS nav, or `Cmd+K Cmd+F`
  (`Ctrl+K Ctrl+F`) — `ShowFleet`. (`Cmd+Alt+F` is fullscreen.)
- `Cmd+Alt+[` / `]` step through it with the other main views; it sits after
  Home.
- The **← Factory** chip in the status bar, or **← Factory** in a studio opened
  from it (see [Coming back](#coming-back)).

Only the active space is shown. Switch spaces to see another one's fleet.

## The factory

Four pages in one view: **Specs**, **Threads**, a line, and the canvas (**All
agents**; **Factory** in its toolbar goes back). The switch at the top goes
between the first two. Each side shows how many it has and, in amber, how many
of them wait on you. The window remembers the side while the app runs.

**What is what.** A **spec** is work with an OpenSpec change or a build,
one per change. A run and its change are one spec: the run names its change,
else a curated topic that links both, a session linked to the run's project,
or one of the run's agents does. On it are the run's sessions, the spec owner,
every session on the change, an agent on a ticket of a run that is under way,
those of a curated topic about that change alone, and the agents they started
(also when the run's agent that started them is closed). Every other open
session is a **thread**. A spec leaves the
factory when nobody is on it, no topic of the curator is about it, no revision
needs you, and it has no run or its run is over (done, unless closing its
change failed, or stopped). An owner that is closed does not keep it there.

**Lines** are yours (`okena_core::lines`), in your order. Each spec and
thread is on the line its pin, your rules, the session that started it, or the
curator's open proposal says, the first of these that applies; else it is
under **Unsorted**. A pin counts under every id the work is known by (change,
project, tickets, curated topic), so a ticket's pin holds when it becomes a
spec. Moving work keeps one pin, under its strongest id, and takes it off the
others in the same edit (`LineEdit::Place`). For a repository rule, where the
work is built counts before where the spec is written. A resident or one of
okena's own agents gives what it starts no line: it starts work on every one.

**Stage.** Accept once an agent reported the change archived. Else with a run:
the run's (`spec_board`). Without one, what its agents last reported
(`okena_report_spec`), else Build when one of them is on a ticket of it, else
Shape. The spec page of a project with no run and nobody on its change goes by
the project's tickets, which the factory does not read.

A line's card on Specs has its specs, then up to four tiles **Without a
spec**: work with only a ticket, a Linear project or an agent. A tile opens its
agent's terminal; work nobody is on any more reads "To finish". **Unsorted**
has a card when any work is on it.

**A new agent is placed at once**, without waiting for the curator
(`okena_state::spec_index`). Its spec is the one it reported or was started on,
else the one change its tickets, its Linear project or a ticket key in its name
point at, else that of the session that started it. Keys that point at several
changes say nothing. The Factory, the sidebar, the agents picker and the spec's
page all read this, so an agent that was on the work before a builder is listed
with it. An agent started from a prompt that names exactly one change or Linear
project page is linked to it from its first moment.

**What needs you** is at most four cards, one per spec (a thread that waits is
at the top of Threads), with the most urgent thing it asks and one button for
it:

1. an agent asks or is blocked: **Answer** opens its terminal beside the page;
2. something failed or is held for you: a failed ticket, QA without a verdict,
   an agreed revision with a part that needs you (**Review** opens the
   revision), a wireframe to approve (**Open spec**: the spec's page has the
   button to the wireframe);
3. a proposed revision: **Review** opens it;
4. finished work to look at. At the Accept stage that is your sign-off. A run
   worker that is ready for review is left to its builder and its loop.

What the curator calls "needs you" counts when nothing above does. The big
number counts every spec that waits on you, also those without a card.

**A line's page** has a card per spec with a row for its owner (or the agent
shaping it), builder, parts, QA and open revision, each left out when unknown;
an agent's row opens its terminal and a revision's row the revision. When a
revision is what needs you, the card has **Review** beside **Open spec**.
**New agent** on a card starts one [on that spec](#new-agents).
Below: the line's threads, in the same rows as on Threads; what the **curator suggests** (**Add to** pins
the work, **Not** is remembered); and **What belongs here**, the line's rules.
**Edit rules** changes its name, summary, projects, words in a spec's name,
tickets (a team's prefix such as `NAC`, or one key), labels, words in a title
and repositories in place; **Move up**, **Move down** and **Remove** are
beside it. **Put on a line** (on a thread, with **Unsorted** chosen on Threads) and
**Move** (on a spec) pin work to a line; **Let the rules decide** takes the pin
back. A thread's pin is its work's, so the other threads on the same work go
along, and the choice says how many. **New line** adds one. Lines
are kept by the local daemon (`FactoryCall::EditLines`), and its answer is
shown at once.

**Opening.** A spec opens its [page](agent-studio.md#spec-page), the same one
whether it has a task project yet or not. A spec
on the floor whose revision needs you opens on [that
revision](agent-studio.md#a-revisions-page) instead, with its page one step
back. A thread opens its terminal beside the list.

| Key | Does |
|---|---|
| `1` to `4` | on Specs, the button of that card |
| `↑` `↓` | on Threads and a line's page, the thread above / below |
| `Enter` | there, open the selected thread's terminal |
| `Esc` | closes the terminal, form or choice that is open, else goes from a line to the side you came from, or from one line's threads to all |

### Threads

One row per open agent session that is on no spec, with those it started
indented under it: its state mark, its name, one line with its ticket, its
repository and what it asks or last reported, its line as a small tag, its
state in a word, and how long ago it was active. A narrow list drops the tag,
then the time, then the word. Okena's own agents and residents are left out, as
in the sidebar; what they started for you is not.

A row opens the agent's terminal in the drawer beside the list, with the
keyboard in it. The button at its end opens the session in full.

The threads that wait on you come first (a question before a finished turn),
then those at work, then the rest by most recent activity. An agent and those
it started stay together, at the place of the most urgent of them. Those at
work are in order of name, so rows do not jump while they report. Above the
list are the lines that have threads: press one to see only its own.

### New agents

- **On Threads**: the app's agent launcher.
- **On a line's page**: the New agent dialog, with the line's repository chosen
  when its rules name exactly one.
- **On a spec's card**: at once, beside the spec's builder, else its owner,
  else any open session of it, on that session's machine and on the spec's
  change (`views::agent_beside`). Its terminal opens in the drawer when the
  session has arrived, within 30 s, unless you opened something else
  meanwhile. When nobody is on the spec it is the New agent dialog, with the
  change named in the goal.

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
   (on Specs, and on the canvas) asks now.
3. The daemon keeps the snapshot and starts the curator if it is not open
   (resumes its agent if it stopped). A new curator's brief makes the first
   sort; an open one is told through the `fleet-sort` partial, with what
   changed, once its agent is idle (at once, or on a later minute).
4. The curator reads the snapshot (`okena_fleet_snapshot`, which also gives
   its last map, the person's [lines](#lines) and the proposals they turned
   down), looks further where it needs to (sessions' screens,
   tickets, `gh`, `git log`), and publishes a **map** (`okena_fleet_publish`):
   a headline, **areas** (the lines; 3–7 of its own while there are none),
   and **topics**. A topic is one outcome: title,
   summary, state (`needs_you`, `in_progress`, `blocked`, `waiting`,
   `to_finish`, `done`), what is next, its sessions, its links (Linear
   project, tickets, change, PRs, repository, urls). Unfinished work stays on
   the map after its sessions close, as `to_finish`.
5. The daemon validates the map (unique slug ids, known areas, a session on
   one topic at most, length limits), lays it on the lines, drops sessions that are no longer in
   the snapshot, and keeps it in `automations_state.json`. The view reads it
   with `fleet_map_get` every 3 s, and the desktop every 10 s for the
   sidebar's Active view, which draws the agents of one topic together
   ([agent status](agent-status.md#the-active-view)).

Only the curator's own terminal may call its two tools. The **Curator**
button opens its session: watch it work, or tell it how you want the fleet
sorted.

Settings: `automations.fleet_curator` (see
[automations](automations.md#fleet-curator)).

### Lines

A **line** is a product area the person owns: its name, its place in the
order, and rules for what belongs in it, tried in this order: Linear projects,
words in a change's name, tickets (`NAC` or `NAC-840`), labels, words in the
title of work without a spec, repositories. The local daemon keeps them (`LineBook` in
`okena_core::lines`, under `factory.book` in `automations_state.json`), with
the **pins** (work the person put on a line), the curator's open
**proposals**, and the ones the person **rejected**. They are edited with
`FactoryCall::EditLines`; the kept map follows an edit at once. Why:
[ADR-0016](../decisions/0016-lines-belong-to-the-person.md).

- **The first lines** are made once, from the areas of the curator's map,
  with nothing pinned. Somebody who made lines of their own, or removed them
  all, gets none made for them again.
- **With lines, they are the map's areas.** The daemon writes the areas'
  titles, summaries and order from them. A line the curator left out comes
  back empty, and an area it added is dropped. A topic in an area that is
  neither a line nor `unsorted` gets the whole map refused, with what to fix.
- **A topic a pin or a rule places** goes there, wherever the curator put it.
  The reply names the topics that moved (`moved`).
- **Any other topic on a line is a proposal** to the person, kept by its
  change, else its project, its first ticket, or the topic itself. Yes pins
  the work; no is remembered: a later sort that puts it there again finds the
  topic in `unsorted`. Each sort replaces the open proposals.
- **A line the person misses** can be suggested: the curator publishes it in
  `new_lines`, with rules, and puts topics in it. Those topics stay unsorted
  and the line shows on Specs as **Curator suggests a line** (`LineBook::ideas`).
  **Add this line** adds it and pins its work; **No** is remembered
  (`dismissed`), and the line is not suggested again.
- **Without lines** the areas are the curator's own. The Factory pages show them
  as cards all the same, with nothing to edit: a local daemon too old to keep
  lines has only those (`FleetView::shown_book`).

## Agents on the same work

Agents with the same change, else the same Linear project, else the same ticket
are a team (`SpecIndex::team`). Every agent okena runs has two tools:

- `okena_teammates`: who is on the work, their role, tickets and state, and the
  last 20 notes.
- `okena_share_note { text, to? }`: keeps a note for everyone on the work. With
  `to` (a teammate, or `all`) it is also sent to them through the `team-note`
  partial, which says it comes from another agent and is not an instruction. A
  teammate that is asking the person something gets it once answered. One
  session sends at most 10 in 10 minutes, so two agents cannot keep each other
  busy.

When its MCP server starts, an agent is told who is on its work. Sessions
that were open before an update get the tools when their agent restarts. The
spec's page shows the last four notes. Notes are kept by the machine the agents
run on (`factory.notes`, 40 per piece of work, 400 in all) and do not cross to
agents on another machine.

## Topics

The topics of the canvas. A topic with nobody on it shows only there; the
factory's threads are open sessions.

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

1. **Build** — it is the builder or an agent of a build. The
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
  **Answer** opens the terminal too: you reply there.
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

The canvas's: **Factory** (back to the side you were on); the curator's headline; counts of topics, agents and working agents; when the
map was sorted (or that a sort is under way); **Re-sort** and **Curator**;
the filter; **By area** and **Show done** (with a map), **By state**, **By
machine**; **Fit**, **Auto layout** and the zoom.

## Keys of the canvas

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
  **← Factory**; Close or `Esc` goes back to the fleet instead of focusing the
  session. A studio opened from anywhere else closes as before.
- **A terminal** opened from the fleet shows a **← Factory** chip in the status
  bar while that session is the focused one.

Showing any harness view forgets the way back. The view keeps its page
(Specs, Threads, the line or the canvas you left from), and the canvas its viewport,
selection and filter, while you are away.

## Where the data comes from

- **Sessions** — the desktop's mirror of every daemon (local and connected
  remotes): agent state, question, idle time, PRs and loops, `started_by`,
  tickets, spec change, repository, space. Redrawn whenever the mirror
  changes.
- **Project runs** — `project_run_status` on every machine with a session in
  the space, every 3 s.
- **Tickets' projects** — `task_get_many` per machine and provider, once a
  minute. Labels are what any view of the app last heard
  (`views/known_tasks.rs`).
- **The map** — `fleet_map_get` on the local daemon, every 3 s.
- **Lines, spec owners and revisions** — `GlobalFactory`, which the desktop
  reads from every connected machine every 5 s. Each machine is asked on its
  own, its answer is shown when it arrives, and it is given up after 10 s, so
  one that hangs holds up no other. What you change is shown from the daemon's
  answer, and a read that began before it is dropped
  (`views/factory_mirror.rs`). The lines are the local daemon's. Runs and
  owners of another space are left out.

Nothing is read while the view is off screen (not drawn for 5 s). The first
draw after being away reads at once.

Not in the fleet yet: acting from a card beyond opening and answering, topics
of your own, parked work, a saved layout, the web and mobile clients — see
[backlog 05](../backlog/05-fleet-view-later-phases.md).
