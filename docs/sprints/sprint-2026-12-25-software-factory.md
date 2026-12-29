# Sprint — Software factory (2026-12-25)

**Goal.** See and steer all work as a factory: product **lines**, the **specs**
on each, and per spec one **spec owner** and one **builder** a person talks to.

**Theme.** Today the fleet clusters sessions and the studio draws every ticket,
agent and PR as its own card. The unit a person thinks in is the spec. Success:
from the first screen it takes one click to a line, one to a spec, and one to
talk to its owner; and a spec change agreed with the owner reaches every
affected agent, with proof that it did.

Scratch pads: <https://claude.ai/artifact/EXugsaC4Diwjkt1MQB5h3H>

## The model

- **Line** — a product area that lasts (ERP, Receivables, Internal tools). The
  person owns it: name, order, and rules for what belongs in it. The curator
  proposes; it does not rename, merge or drop lines.
- **Spec** — an OpenSpec change on one line, at one of four stages: **Shape →
  Build → Verify → Accept**. Work with no spec sits beside the specs on its
  line and can be promoted to one.
- **Part** — one ticket of the spec with its worker and its PR: one row.
- **Spec owner** — one long-lived session per spec, from shaping until it is
  archived. It answers for the spec and is the only agent that changes it. It
  writes no product code.
- **Builder** — the project run's lead. One per spec. It steers workers. okena
  keeps dispatching (which ticket starts when), as now.
- **Revision** — a numbered, agreed change to the spec, with the parts it
  affects. okena delivers it and tracks who confirmed.

## The look

Asked for by the person on 2026-12-25, after [UI Stacks](https://uistacks.dev/)
and its agent-tree panel. It applies to the factory, line, spec and revision
pages and to the sidebar's By line grouping.

- **One tree per spec.** Spec owner → builder → workers, joined by lines. A
  worker's ticket, PR, checks and review hang under it as rows, never as cards.
- **Three surfaces only.** Page, card (radius 20, hairline ring), inset (radius
  16). No card inside an inset.
- **One big number per page**, top right, and one segmented bar for the whole.
- **Colour means state.** Amber needs you, blue is running, green is done. All
  else is grey. One white button per thing that waits on the person.
- **Stages are four dots and a word.**
- **Motion** only while work runs (a glint on the wires, a spinner), and off
  when the system asks for less motion.
- Pads use `#111111` / `#292929` / `#1F1F1F`. In Okena the surfaces come from
  the active theme, so light and custom themes keep working.

## Refs re-verified at HEAD (2026-12-25, `e0eab6de`)

- ✔ A run's note is only put in the brief of workers started later: no running
  worker sees it — `okena-daemon-core/src/automations/project_run.rs`
  (`worker_note`), `okena-automations/src/project_run.rs` (`RunControl::Note`).
- ✔ `RunControl::Message` reaches one ticket's agent, with no confirmation.
- ✔ A run opens its own lead and nests its workers under it
  (`ProjectRun::lead`, `lead_opened`); a lead a person closed is not reopened.
- ✔ Nothing owns a change after shaping: `spec_build_start` starts the shaping
  agent, `spec-close` starts another after QA. `AgentPurpose` has no spec owner.
- ✔ Areas come from the curator on every sort; ids are kept only because its
  brief asks — `okena-core/src/fleet_map.rs` (`Area`), `briefs/fleet-curator.md`.
- ✔ The Board exists for a session's studio only; a project studio has only the
  Map — `docs/reference/agent-studio.md`.
- ✔ Loops can disarm auto-merge (`LoopAction::DisarmAutoMerge`), which holding a
  PR during a revision can reuse — `okena-automations/src/loops.rs`.

## Work units

### WU1 — One row per part (effort S)

- **Problem.** 26 tickets draw as about 75 cards, and a merged ticket's PR card
  still says "CI and reviews".
- **Scope.** `okena_core::spec_board`: stage and parts from the input the
  project studio already has.
- **Acceptance.** Unit tests: ticket, worker and PR are one part; what needs a
  person is first; a finished part shows no stale CI; stages advance.
- **Touch points.** `crates/okena-core/src/spec_board.rs`.

### WU2 — The spec page (effort M)

- **Problem.** The project studio cannot be read at real size.
- **Scope.** The project studio opens on the spec page (pad 3): the tree of
  Spec owner, Builder and running workers, then the owner's message box, what
  the spec asks for, and Verify. Merged parts are folded. The shared pieces
  (card, inset, node, wires, segmented bar, stage dots) go in `okena-ui`. The Map stays behind a button. Until WU4 the owner's box
  offers to start one.
- **Acceptance.** `gpui::test` that the page opens by default and a part's click
  opens its worker's terminal; checked by eye on Connectivity foundations.
- **Touch points.** `okena-app/src/views/agent_studio/` (a new `spec_page.rs`).

### WU3 — Lines (effort M)

- **Problem.** Areas are re-invented by an agent, and an area has no page.
- **Scope.** `Line { id, title, summary, rules, order }` and pins (work → line)
  kept by the daemon. Placement, first match: a pin, a rule (Linear project,
  label, change name, repository), the starter's line, the curator's proposal,
  else **Unsorted**. The curator's brief and `fleet_publish` take lines as given
  and return proposals; a rejected one is remembered. Lines are seeded once from
  the current map's areas.
- **Acceptance.** Pure tests of the placement order; a published map cannot
  rename or drop a line; a rejected proposal does not return on the next sort.
- **Touch points.** `okena-core/src/{fleet_map,fleet}.rs` + a new `lines.rs`,
  `okena-daemon-core/src/automations/fleet.rs`, `briefs/fleet-curator.md`.

### WU4 — The spec owner (effort M)

- **Problem.** The agent that shaped a spec goes idle or is closed; nobody can
  be asked about it, and any agent may edit it.
- **Scope.** `AgentPurpose::SpecOwner { root, change }`, a `spec-owner` brief
  (consult, change the spec, weigh the effect on parts, never build), an action
  that opens the spec's owner or starts it. The shaping session becomes the
  owner instead of ending. The run's close-out is done by the owner when it is
  open. Worker briefs say: do not edit the change, ask through the builder.
- **Acceptance.** Two opens give one session; it survives a daemon restart; a
  closed owner is started again with the spec, its revisions and the run's state.
- **Touch points.** `okena-core/src/harness.rs`, `okena-knowledge` briefs,
  `okena-app-core` execute, `okena-daemon-core/src/automations/orchestrator.rs`.

### WU5 — Revisions that reach every agent (effort L)

- **Problem.** See the first ref: a changed spec does not reach running workers.
- **Scope.**
  - The owner proposes a revision over MCP: summary, spec commit, and per
    affected part one of `steer`, `rebrief`, `follow_up`, `drop`. A person
    agrees; nothing is sent before that.
  - On agreement okena, not a model, delivers it. **steer** (a worker is on it):
    message the worker, hold its merge until it confirms. **rebrief** (not
    started): update the ticket; it starts on the new revision. **follow_up**
    (merged): file a new part. **drop**: ask the person, then stop and cancel.
  - The builder is told the revision and handles workers that object or stall.
  - Workers confirm with `okena_ack_revision`. No confirmation after two nudges
    raises it to the person. QA does not start with one outstanding.
- **Acceptance.** Daemon tests: a merge is held until the ack; a queued ticket
  starts with the new revision; a restart mid-delivery neither loses nor repeats
  a message; a ticket not listed gets nothing.
- **Touch points.** `okena-core/src/project_run.rs` (persisted, with defaults
  for older state), `okena-automations/src/{project_run,loops}.rs`,
  `okena-daemon-core/src/automations/project_run.rs`, `okena-cli/src/mcp.rs`.

### WU6 — Factory floor and line page (effort L)

- **Problem.** The fleet is columns of session cards; specs are not visible.
- **Scope.** Fleet becomes **Factory** (pad 1): what needs you, then a card per
  line with its specs, their stage dots, and its work without a spec. A line opens its page
  (pad 2). The present canvas stays as **All agents** until the new page has
  replaced its uses.
- **Acceptance.** Pure tests of the floor's model; `gpui::test` for floor → line
  → spec → back.
- **Touch points.** `okena-core/src/fleet.rs`, `okena-app/src/views/fleet/`.

### WU7 — The sidebar follows the factory (effort M, proposal)

- **Problem.** The Agents list groups by repository, or by curator topic. A
  spec's group is headed by one of its sessions, so owner, builder and up to a
  dozen workers read as loose agents.
- **Scope.**
  - A third list grouping, **By line**: line → spec → its agents. A spec is a
    heading of its own (name, stage, parts done), not a session.
  - Under it only the spec owner and the builder. Workers fold into the
    builder's row as a count; one that needs a person shows by name.
  - Work without a spec is listed under its line as now.
  - Clicking a spec opens its page; clicking an agent opens its terminal.
  - **Needs you**, residents, snooze and the next-agent keys keep working. The
    strip names the spec beside the agent.
  - By project and Active first stay. Active first frames by spec, then line,
    in place of curator topics.
- **Acceptance.** Pure tests for grouping and the worker fold; a worker's
  question is never hidden by the fold; next-agent steps in the drawn order.
- **Touch points.** `okena-state/src/{active_agents,agent_groups}.rs`,
  `okena-views-sidebar/src/sidebar/`.

## Out of scope (explicit)

- Web and mobile versions: after the desktop pages settle.
- Dependencies between specs, and capacity shared across runs.

## Decisions

- **Code delivers revisions, agents judge them.** A model relaying a change to
  each worker can skip one silently. An ADR comes with WU5.
- **Lines belong to the person.** An ADR comes with WU3.
- **The builder is the existing run lead**, not a third kind of orchestrator.

## Sequencing

WU1 → WU2 ships first and fixes the page that hurts most. WU3 and WU4 are
independent of each other. WU5 needs WU4. WU6 needs WU1 and WU3.
WU7 needs WU3 and WU4.

## Run log

- 2026-12-25: WU1 written with the plan.
- 2026-12-25: pads redrawn in the UI Stacks look; WU2 and WU6 scope follow them.
- 2026-12-25: WU2 to WU7 built in parallel worktrees and merged. ADR-0016 and
  ADR-0017 written.
- 2026-12-26: two reviews of the merged code gave 23 findings, all fixed with
  a regression test where one was possible: merges that could pass an
  unconfirmed revision, messages typed at an agent that was asking something,
  and the floor, sidebar and spec page placing the same work differently.
- Left open: the desktop still finds an owner and its revisions by change name
  alone, so two origins with a same-named change can show each other's; the
  daemon never forgets the owner of an archived change; the revision page has
  no chat with the owner and no "Pause the build"; "Make a spec" is
  not on the line page; nothing was tried with a real agent, pull
  request or Linear project yet.
- 2026-12-26: the sidebar's By line list is taken out again: the person could
  not find their threads in it. The Agents list is By project and Active first.
- 2026-12-26: no page sends typed text to an agent any more: its button opens
  the agent's terminal. The Factory shows specs and threads (agents on no
  spec) apart. "New agent" is on the spec page, on every spec card, on a line's
  page and in a project's right-click menu.
- 2026-12-26: every spec opens the same page. One still being shaped, with no
  task project, used to open the agent's map instead (`StudioCentre::change`).
