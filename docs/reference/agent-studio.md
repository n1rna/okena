# Agent studio

> The spec's page, the builder and revisions need the
> [software factory](automations.md#software-factory), which is off by default.
> Without it a project's studio opens on its board or canvas.

A canvas centred on one agent session, with every entity related to it as a
card: the agents around it, its project and worktrees, its task, its OpenSpec
change and wireframes, its pull requests with CI and the PR loop, its
verification run, its test environments, its resources, and what needs you.
Edges show how they hang together. Every card acts on a click. Desktop only.

## Opening it

- **From a session:** **Open studio** in the ⋯ menu on the session panel (the
  column's info panel and the Agents overview lanes), its network icon beside
  the menu while it is pinned there (it is by default), or `Cmd+Alt+O` /
  `Ctrl+Alt+O` for the focused session.
- **From a change:** **Change studio** in the panel's SPEC section. The studio
  centres on the session that drives the change — the one on it with no task
  group or ticket of its own, i.e. the agent that shaped it — else on the
  session it was opened from. Every agent on the change is a card either way.
- **From the [Fleet](fleet.md):** **Studio** on an agent row or a needs-you
  item, or a change's or ticket's topic card; a Linear project's card opens
  its project studio.
- **Moving between sessions:** **Studio** on another agent's card re-centres
  on it; **← Back** returns. Selecting another agent session in the sidebar
  re-centres the open studio on that session too, and **← Back** returns from
  that as well. Selecting a project that is not an agent session closes the
  studio and shows the project.

The studio covers the window's main area (the grid, a harness view or an
extension page) until closed with **Close** or Esc. The sidebar stays. Closing
focuses the session the studio was showing; closing a project studio
leaves you where it was opened. A studio opened from the Fleet reads
**← Fleet** in place of **Close**, and closing it goes back to the Fleet.

Clicking an agent's card (the agent, a sub-agent, a worker, an agent on the
change) opens its live terminal in a **drawer** on the right of the canvas,
typeable at once, with the agent's state and last status on its header. Drag
the drawer's left edge to resize it (up to three quarters of the area). Its
header has **Studio** (re-centre on that agent; not on the centre's own
drawer), **Open in its column** (close the studio and focus the session, as a
click did before) and close; Esc on the canvas closes the drawer first. A
session with no terminal, or on a machine not connected, still leaves for its
column. Opening a project from a card closes the studio and focuses it.

The studio has no box to write to an agent in: what you have to say to one,
you type in its terminal. **Answer** and **Request changes** open
the terminal of the agent they are for in the drawer, with the keyboard in it.

The toolbar floats in two bars: on the left Back, the centre's name, a
**N needs you** badge and how the cards stand (failing, waiting, under way,
good, by count); on the right zoom out / in, Fit, Auto layout, the controls on
hover of the keyboard icon, and Close. The legend floats at the bottom, one
icon chip per kind.
A card does what clicking it says; it carries no button that repeats its own
click (no **Open terminal** or **Open PR**), only buttons for other actions.

## Board and Map

A session studio has two views, switched with **Board** | **Map** in the
toolbar. It opens on the **Board** when the session drives more than a couple
of tickets or agents (three or more of either,
`okena_core::studio_board::suits`), else on the **Map**; the switch holds
for the studio while it is open. A project studio has the
[spec page](#spec-page) in place of the Board.

The **Board** (`okena_core::studio_board`) reads the session's work as rows:

- On top, the session: its state, name, what it works on, agent and model,
  branch, cost, idle time, its last status, and its question with **Answer**
  when it asks one. **Terminal** opens it in the drawer. Under that, how many
  tickets there are and how many need you, are working, open and done.
- Then one row per ticket, read across: the **ticket** (key, provider state,
  title; the title opens it), its **agents** (state mark, name, state, last
  status; a click opens the terminal in the drawer, the network icon its
  studio), its **pull requests** (number, state, conflicts or behind, review
  decision, unresolved threads; a click opens the PR) and **CI** (passed of all
  as a bar, the failing checks by name, for each open PR).
- What needs you is said on the row it is about, under it: an agent asking or
  blocked, a PR that conflicts, fails CI or has changes requested.
- Rows are grouped **Needs you**, **Working**, **Open**, **Done** (the ticket
  closed and no PR open; folded, **show** opens it), in the tickets' order
  within a group. Agents and open PRs on no ticket the session lists come last,
  under **On no ticket**.

An agent goes on the row of the ticket it is on; a PR on the row of the ticket
its branch, title or recorded task names (the key matched whole: `ENG-12` is in
`fix/eng-12-form`, not in `fix/eng-123`). A PR seen twice is one.

The **Map** is the canvas the rest of this page describes.

## The lanes

Cards are placed automatically in lanes around the agent:

| Lane | Cards |
|---|---|
| far left | spec change, wireframes |
| left | task, project, worktrees |
| centre | **needs you** (above the agent, most urgent nearest), the **agent**, then sub-agents and the other agents on the change (below) |
| right | pull requests still in play (with their CI), **Earlier PRs**, test environments, resources |
| far right | the PR loop, tests |

Every lane but the agent's has a small muted header naming the kinds in it.

Drag a card to place it; **Auto layout** hands every card back and fits.
Drag the background or scroll to pan, ⌘-scroll (Ctrl-scroll) to zoom around
the pointer. Cards and fonts are sized to read at 100 %. **Fit** (and the
first view) shows everything at up to 100 %, but never zooms out past 70 %:
when the studio is bigger than the window at 70 %, it centres on the agent
and what needs you instead, their top in sight. Zoomed out below 50 %, a card
shows only its title. Titles and lines end in an ellipsis; a two-line row in
two lines. Positions are kept while the studio is open, and reset when it
moves to another session.

Edges: agent → sub-agents (a parent → agent), agent → other agents on the
change (dashed), agent → task → spec → wireframes → the agent drawing one (agent → spec without a
task), agent → project → worktrees, agent → PR, PR → loop, PR → tests
(agent → … without a PR), agent → Earlier PRs, agent → test environments,
agent → resources, and from the agent to what it asks of you above it, in its
urgency colour.

Edges are bundled per lane (`okena_core::agent_studio::routes`): two or more
edges from one card into another lane share one trunk from the card to a
spine beside the lane, then a short branch with an arrow to each card.
Several cards stacked below their source (sub-agents under the agent) are
joined card to card down the stack. Edges from what needs you are never
bundled: each keeps its own thicker curve in its urgency colour.

## The cards

Every card has its kind as an icon tile and a small monospaced word over its
title, and its state as a pill with a dot: blue under way, green good, amber
waiting on someone, red failed, magenta notable, grey idle. What needs you has
a border in its urgency's colour; the agent has a primary border and a shadow.

| Card | Shows | Click |
|---|---|---|
| Agent | the hero: a wider card with a larger title. Name, what it works on, state chip (`working`, `idle · 3m`, `needs input`, …), what it is doing in words with how long it has been idle, agent command and model (`--model` from its launch), branch — with `pushed · no PR`, `local only · no PR` or `N not pushed · no PR` when the branch has no PR yet —, uncommitted changes, tokens and cost, its last status message | opens its terminal in the drawer; the branch row opens the branch |
| Sub-agent | sessions it started (`started_by`), the agents on its sub-tickets, and the agent that started it. More than three started: one **Sub-agents** card, a line each (ticket · name, state), the first seven and **Show all N** | opens its terminal in the drawer; **Studio** re-centres. On the list, a line opens that agent's terminal |
| Agent on the change | the other open sessions on the same OpenSpec change, with their ticket and group | same |
| Project | the repository the work is in | focuses the project |
| Worktrees | **Worktrees (N)**: every checkout the work is in, one dense line each — see [Worktrees](#worktrees) | a line focuses its checkout; the card opens or shuts the list when some are folded, or focuses its only one |
| Task | each ticket: key, title, provider state, labels. More than three: one **Tickets** card, a line each (key and title, state), done of all as a bar, the first seven and **Show all N** | opens the ticket (a line, on the list) |
| Spec change | title, change id, phase, ticked/total as a bar, each task group with its ticket, ticket state and ticks (this agent's group highlighted), the Verify ticket | a group's row opens its ticket; **Linear project** |
| Wireframe | each [wireframe](wireframes.md) the session waits on or draws, and the change's `design/` screens no wireframe covers as a draft: the first screen as a thumbnail, a status chip (`draft`, `in review`, `changes requested`, `approved`), the revision, each screen with its files, the open feedback, the tickets it was posted on. **Approve**, **Request changes** (the terminal of the agent that draws it, else of the session it is for), **Open in OpenPencil**, **Add to Linear**. One in review is also a needs-you card. With none: **Wireframe suggested** with its reasons when the work reads as UI, else a faded card, both with **Ask this agent** and **New wireframe agent** (and **Draw on this desktop** for a session on another machine) | opens the screen large: the large view pages through the wireframe's screens and carries Approve, Request changes and Open in OpenPencil (click elsewhere or Esc closes) |
| Pull request | number and title, state, merge state, review decision, unresolved threads, merge queue, uncommitted changes, and its CI: passed of all as the bar, a line saying how the checks stand, the first three failing checks by name (each opens its run). Only open and draft PRs, and the PR of the branch the agent is on whatever its state, get this card | opens the PR |
| Earlier PRs | one card for everything else: merged and closed PRs and branches with no PR the agent is no longer on, as `3 merged · 9 closed · 1 branch`. **Show the list** opens it in place into a dense list, one line each — number, title, a state chip — newest first, up to 24; **Hide the list** shuts it. Titled **Other branches** when it holds no PR | the card opens or shuts the list; a line opens its PR or branch |
| Loop | goal, phase, who it waits on, nudges, what it last did | opens its PR |
| Tests | the newest verification run: verdict or state, finished/total steps, each step's state | a step with a URL opens it; the card focuses the terminal |
| Test environment | dev server or preview, its checkout and backend, state, every URL | opens the first URL; each URL row opens that URL |
| Resources | what the agent registered over `okena_register_asset` (other than PRs and branches), and the services of the session and its checkouts with their ports | a registered link opens it |

Which PRs get a card is one pure rule, `okena_core::agent_studio::pr_place`:
a card for open and draft PRs and for the current branch's PR; a line on
**Earlier PRs** for every other PR and for a branch with no PR that is not
the current one; a line on the agent card for the current branch with no PR.
A PR seen twice (two checkouts, or detected and registered) is one card or
line. CI is shown only for PRs with a card.

The legend lists the kinds on the canvas, one line, never over the cards
(Fit leaves room for it and the toolbar). Kinds with nothing to show are left
out; **+N empty** lists them greyed, each saying on hover what would appear,
and adds a faded card for each saying the same; it is off by default, and the window remembers the choice
for the next studio it opens (until the app restarts). Clicking a kind in the
legend hides or shows its cards. The agent and **Needs you** always show.

## Worktrees

A session that has worked a while has many checkouts, so they are not a card
each: they are one **Worktrees (N)** card (one per repository when they span
several, each titled the same with its repository as subtitle), built by
`okena_core::studio_worktrees`. N counts the worktrees not hidden.

- **A line** per worktree: its branch (or name), then quieter on the right
  its repository when one card mixes them, whose it is in the project studio
  (the ticket key, or `QA`), its branch's PR as `#42 open` / `merged` /
  `closed` / `draft` when the mirror's git status has it, `●` for uncommitted
  changes, `↑2` for unpushed commits, and how long since it was last active
  (`now`, `5m`, `3h`, `2d`, `6w`, from the checkout's last activity). Its dot
  takes the PR's colour, else amber with uncommitted changes. Clicking a line
  focuses that checkout; **Diff** and **Hide** appear at the end of the line
  on hover.
- **Order:** most recently active first; never-active last, then by name.
- **Fold:** the 4 most recent show; the rest fold behind an **N older** line.
  It (and the card's click) opens the card in place into the full list, up to
  16 lines and a `+N more`, with **Show fewer** to shut it. Open cards are
  kept like **Earlier PRs**: while the studio stays on the same centre.
- **Hide:** **Hide** on a line hides that worktree; **Hide older** on the card
  hides all but the 4 most recent. Hidden ones leave the list and are counted
  in the subtitle and on an **N hidden · show** line, which shows them all
  again. Hiding only takes them off this studio: nothing is removed.
- **Where hidden is kept:** per window and per studio centre — the session's
  project id, or `project:<provider>:<group>` for a project studio — in the
  window's `studio_hidden_worktrees`, saved with the rest of the window's
  presentation in `window-layout.json` (client-owned; the daemon never sees
  it). It survives a restart.

Edges point at the card, not its lines: project → Worktrees (agent →
Worktrees with no project) in the agent studio, repository → Worktrees in the
project studio. In the project studio the card holds the checkouts of the
run's workers and sits in the repository's column, under it; worker →
worktree edges are not drawn, each line names its ticket instead.

## Needs you

What the agent itself asks of you is a red, amber or magenta card above it,
with a breathing ring. Anything else that needs you is said on the card it is
about, not on a second card: that card gets the urgency's border, and its
line on top (a sub-agent's or a PR's card already says it). Most urgent
first:

1. **Blocking** — the agent waits on a permission prompt (the card opens
   its terminal to approve it: okena never answers a prompt for you), asks a question
   (**Answer** opens its terminal; the agent's own suggestions are buttons
   that send it that one), or is
   blocked; a sub-agent or agent on the change needs input or is blocked; a
   change ticket is labelled `needs-you`, or an agent on the change waits.
2. **Failing** — a change ticket is labelled `failed`; the PR conflicts or has
   changes requested while no PR loop runs; the loop gave up; the newest
   verification run failed; a test environment failed.
3. **Your turn** — the agent or another is ready for review; the change is
   ready to test (with its Verify ticket) or to archive.

The toolbar counts them all, the cards and the marked cards.

## Spec page

What a project studio opens on: one spec, read from top to bottom, with who
works on it. `okena_core::spec_board::build` sorts the parts;
`views/agent_studio/spec_page.rs` draws them, in the pieces of
`okena_ui::factory`. A session studio has no such page, but it can show a
[revision's](#a-revisions-page).

A spec with no task project yet has the same page (`StudioCentre::change`): no
parts yet, and until it has an owner the agent that writes it stands in the
owner's place. **Map** is that agent's
canvas, with **Back** to the page.

- **The head card** has the spec's title, its change, the stage
  (Shape, Build, Verify, Done) and how many parts are finished. Parts are
  called *merged* only when the run's goal is Merged and none was skipped,
  else *done*. While the build waits for you to approve a wireframe it says so,
  and **Review the wireframe** shows that wireframe's card on the Map.
- **The tree** has the **spec agent** (the [spec owner](specs.md#the-spec-owner)),
  the **builder** with the orchestrator's icon, each with **Start** when it is
  not open, and a column for each part at work, at most four beside
  each other, those that need you first. The owner and the builder open their
  terminals on a click. **Show N more parts at work** opens the rest. A part has what it is doing, its PR, CI and what it asks. The
  button at its foot opens the worker's terminal in the drawer (**Answer** when
  it asks a question, else **Terminal**), or is **Retry** when the part failed.
- **Next up** lists the parts that can start. Click one to pick
  it; **Start now** starts it.
- **The bar** has a stretch for each standing, with its count. Beside it are
  **Map**, **Read the spec** (when a change is linked) and **Pause** or
  **Resume**.
- **Agents on this spec** has a row for each agent to talk to: the spec owner
  (the one agent that changes the spec), the builder, and every other open
  agent that is on the change or was started by one of those two. The workers on
  the parts and QA are not in it: they are in the tree and under **Verify**. A
  row has the agent's state and what it asks or last said; a click opens its
  terminal in the drawer. While there is no builder, each has **Make builder**.
  The spec agent's **Start** is off, with the reason on hover, when no spec is linked or its repository is not
  in the Library of the machine the run is on.
- **New agent**, on that card, starts another agent in the same place: beside
  the builder, else the owner, else any open agent on the spec
  (`AgentStartInGroup`, `views/agent_beside.rs`). It reads the change and waits
  for you, and its terminal opens once it is there. With no agent open on the
  spec the New agent dialog opens instead, filled in with the change and the
  run's repository.
- **Changes to the spec**, under the agents, lists the revisions the spec agent
  proposed that wait for you, with **Review**. Earlier ones are behind a
  button, with **View**.
- **What the spec asks for** lists the change's task groups, each ticked once
  its part is finished, or the parts themselves when the change was not found.
- **Verify** has the QA steps and their results, and the finished parts folded
  behind **Show**. **Run QA** and **Close the spec** are there once each can
  start; the builder does both by itself.

With no build the page is drawn from the project's tickets.

**Work without a spec**, a Linear project no change is found for, has the same
page with **No spec** in place of the stages: no spec agent, and its tickets
where the spec's task groups would be. This shows once the project was read;
the change is looked for in its write-up, its tickets and the sessions on it.

Esc steps back one thing at a time: a large wireframe, the drawer, a revision's
page, then the studio. Moving the studio to another centre
starts it on the spec page again.

The run and tickets are read as for the Map. The change's text comes from
`SpecChangeLocate`, with the Library origin it belongs to (a worktree belongs to
its repository's), and the origins from `LibraryOrigins`, each at
most once a minute; owners and revisions come from the mirrored factory state
(`GlobalFactory`).

### A revision's page

What changes in the spec's text and what happens to each part, with **Agree**
or the reasons a part needs you (`views/agent_studio/revision_page.rs`). It is
read from the machine that keeps the revision and opens
(`OverlayRequest::SpecRevision`) over the first of these there is:

1. the spec's page, with a task project or without: **←** goes there;
2. the studio of one of the spec's sessions, when its project is built on
   another machine: **←** goes to that session's studio;
3. nothing, when no session is open either: **←** closes it.

Esc does what **←** does. Agreeing works the same in all three. The first time
the machine is read it says so; a revision that is gone leaves you at 1 or 2,
and at 3 says that it is gone.

## Project studio

The same canvas centred on a Linear project and its
[build](automations.md#builds), built by `okena_core::project_studio`.

- **Opening it:** **Studio** in the BUILD section of a project
  in the Tasks view, or the network icon on a task's detail, which opens the
  studio of the task's project. It opens on the [spec page](#spec-page);
  **Map** there shows this canvas, and **Spec** on the canvas's toolbar goes
  back. The studio reads the machine the run is on.
- **The run** is in the middle: status, progress, its builder (the session its
  workers are nested under, with what it is doing; a click shows it), workers
  busy against the cap, the goal, QA's round, the notes and the last events.
  Its buttons are **Pause** / **Resume**, **Builder** (its terminal, while it is open),
  **Stop** and **−** / **+** workers. What later workers should
  know, tell the builder. The card opens the project in Linear. To its left is the repository
  the run works in, and under it the workers' checkouts as one
  [Worktrees](#worktrees) card.
- **Tickets** stand in bands left to right by how deep they sit in the
  blocked-by graph (what nothing blocks first), then the fixes QA asked for,
  then QA. Each ticket is a chain read across:
  - **The ticket:** the run's phase, its state in Linear, what it still waits
    on and why it failed. The card opens the ticket. Buttons: **Retry** /
    **Skip** when it failed, **Start now** / **Skip** while it waits,
    **Terminal** (its worker's) while it works.
  - **The worker on it:** activity and report. The card opens its terminal.
    Buttons: **Studio** (re-centres on it; **← Back** returns).
  - **Its PR:** the loop's phase, the branch, CI and failing checks.
- **QA** is the Verify ticket's chain. Its worker's newest verification run
  is the **QA plan** card, with each step's result. Its test environment has
  a card with its URLs.
- **Edges:** blocked-by (green once the blocker is done), ticket → worker →
  PR, the run to the first band, and every last build ticket to the Verify
  ticket, since QA waits for all of them. A fix hangs off the Verify ticket.
- **Needs you**, above the run: a worker asking a question (**Answer** opens
  its terminal) or blocked, a failed ticket
  (**Retry** / **Skip**), QA stopped or given up (**Retry QA**), a failed test
  environment, and the run's last error.

With no run the studio shows the project's tickets with their Linear state
only, read with `task_group_detail`, and nothing to steer. A finished run
keeps its cards; only **Resume** is offered. The studio reads
`project_run_status` every few seconds while open. Sessions come from the
workspace mirror, as in the agent studio. A daemon without builds says
so on the toolbar.

## Where the data comes from

The graph is built on the client by `okena_core::agent_studio::assemble` from:

- the workspace mirror — the session as the panel reads it
  (`AgentSessionInfo`: activity, report, question, suggestions, assets with
  PR readiness and CI, worktrees, tickets' parent and children, loop), its
  `verification_runs`, `AgentSessionState::test_envs`, `started_by`, the
  sessions on the same change, the services of its checkouts, and each
  checkout's last activity and git status (uncommitted lines, unpushed
  commits, its PR);
- `ActionRequest::AgentStudio { project_id }` — the change's status (as
  `SpecChangeStatus`) and the wireframes in the change's `design/` folder,
  read by the daemon that owns the session, off its workspace lock. Wireframes
  are listed only when the change was found as a directory; a change that
  exists only on `origin/spec/<id>` has none;
- `TaskGetMany` — the session's tickets and the change's tickets, at most
  once a minute;
- `ReadPathFileBytes` — each wireframe image, once per size and modification
  time (a registered screen: once per revision and update);
- `AgentSessionState::wireframes` from the mirror, and `StudioFacts::changed`
  (the files the session changed, for [detection](wireframes.md#create-wireframe)).

Everything goes through the client of the daemon that owns the session, so a
devbox session's studio reads the devbox. It is read every 3 s while open.
`okena_core::agent_studio::layout` places the cards.
