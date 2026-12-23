# Residents

A resident is a long-lived agent a machine keeps one of, known by a name
("Jeff", "Gholam") rather than by the work it is on: a butler, an admin-work
agent. The orchestrator is the built-in one. A resident is not a pinned
agent: a pinned agent is ordinary task work held at the top of the list,
while a resident is not tied to one task, keeps one session that people come
back to, and has a name its session never changes.

## In the sidebar

Every client draws the residents in a row of faces above the sidebar's
lists, whichever list or view shows, and leaves their sessions out of those
lists (the Agents list, the Active view, the project tree and cards). The row
lists this machine's residents first, then each connected machine's.

Each face is a blob in the resident's colour, its name under it:

| Its session | Face | Ring |
|---|---|---|
| running, quiet | eyes open, a smile | none (a faint one while it is the session open) |
| working | glancing aside, a flat mouth | dashed, in the working colour |
| wants you (a question, a review, blocked) | eyes wide, an "o" | solid, in the attention colour, with a dot; the name turns that colour |
| none, or its agent stopped | grey, eyes shut | dashed, faint |

Hovering a face shows its name, role, machine (when not this one), state and
what its agent last said. A click opens its session there: the client sends
`resident_open`, which starts the resident when it has no open session,
resumes its agent when it was stopped, and otherwise hands back the open
session, which the client then focuses.

The face is drawn once, as SVG text, in `okena_core::residents::blob_svg`;
the web client's `web/src/utils/residents.ts` draws the same, and both are
tested against `crates/okena-core/fixtures/resident_faces.txt`.

On the web a resident waiting on you raises the same toast and tab-title
count as an agent in the list.

## Configuring

`settings.json` → `automations.residents`:

```jsonc
"automations": {
  "residents": [
    {
      "id": "jeff",                // lower-case letters, digits, - and _; its session is found by it
      "name": "Jeff",              // its session's name, which nothing renames
      "role": "Butler",            // optional, shown with its name
      "color": "#56b6c2",          // optional; else one picked by its id
      "prompt": "Keep my worktrees tidy, close what is merged, tell me what is stale.",
      "project": "",               // optional; where its session runs, as the orchestrator's `project`
      "model": null,               // optional; else the agent CLI's default
      "agent_command": null        // optional; else harness.agent_command
    },
    // Only names the orchestrator: how it runs stays automations.orchestrator's.
    { "id": "orchestrator", "name": "Otto", "color": "#c678dd" }
  ]
}
```

An entry without an id or a name, with an id that is not valid, or with an
id already used is left out. The orchestrator is a resident while
`automations.orchestrator.enabled`; it comes first, called "Orchestrator"
unless its entry names it.

A resident's session starts with one message: a line naming it and saying it
is long-lived and should not rename itself, then its `prompt`. It is a
free-form session (`AgentPurpose::Resident { id }`; the orchestrator keeps
`AgentPurpose::Orchestrator` and its own brief), so it shows on every client,
survives a restart and has the same agent tools as any other session. Only
the orchestrator has the steering tools (see
[automations](automations.md#orchestrator)).

`rename_project` refuses a resident's session, so neither its agent's
`okena_set_title` nor a client renames it; change its `name` instead.

## How it works

- The daemon sends `StateResponse::residents` (`ApiResident`: id, name, role,
  colour) on every state, whether or not each runs. A client finds a
  resident's session as the open session whose `agent_purpose` names it
  (`AgentPurpose::resident_id`). A daemon older than residents sends none;
  clients then treat its orchestrator as its one resident while
  `orchestrator_enabled` (`okena_core::residents::of_state`).
- `ActionRequest::ResidentOpen { resident }` is answered by the supervisor
  loop (`automations/orchestrator.rs`, `resident_open`). The orchestrator's
  id goes to `orchestrator_open`; the session ids of the others are kept in
  `automations_state.json` under `residents.sessions`.
- Desktop: `okena-views-sidebar` `sidebar/residents_dock.rs` draws the row
  in `render_sidebar_container`; a click is
  `WorkbenchRequest::OpenResident`, handled by the window
  (`open_resident`). Web: `components/agents/ResidentsDock.tsx`.
