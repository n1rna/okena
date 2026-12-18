---
id: 05
title: Fleet view, later phases
blocked-by: [] # follows sprint-2026-12-17-fleet-view
---

# 05 — Fleet view, later phases

**Summary.** What the [fleet view sprint](../archive/sprint-2026-12-17-fleet-view.md)
left out: acting on work from the fleet, topics you make yourself, parked
work, saved layout, and other clients.

## Problem

Phase 1 is for seeing work and jumping into it. Every action still happens
in a terminal or a studio. Work that does not fit the automatic topics
cannot be grouped, and Linear projects or spec changes with no agent are
not on the fleet at all.

## Approach / acceptance

- **Act (phase 2):**
  - **Message** on an agent row.
  - The run controls on a Linear-project topic: Pause/Resume, − / + workers,
    Note, the same as in the project studio.
  - **New agent** on a topic, which starts a session briefed with the
    topic's project, change or ticket.
- **Your own topics (phase 3):**
  - A named topic that holds any sessions. It is kept on the daemon, so every
    client sees it, through a new action pair.
  - A session in a topic you made leaves its automatic topic.
- **Parked work (phase 3):** Linear projects and spec changes with no live
  session, shown as faded cards with **Start agent**. They are read from the
  task provider and the spec stores.
- **Edges between topics:** a ticket blocked by another topic's ticket, and
  a spec change tied to a Linear project, drawn as lines between cards. They
  need the blocked-by relation and the change's tracking ticket read per
  topic.
- **Saved layout:** card pins and the viewport kept per window in
  `window-layout.json`, as the projects canvas keeps them.
- **Other clients:** web and mobile versions over the same `okena_core::fleet`
  model.
- **Home:** decide whether Fleet absorbs Home, so that Home's PR and job lists
  become a strip under the canvas, once both have been used for a while.

Each part ships with its own tests and an update to `docs/reference/fleet.md`.

## Touch points

`crates/okena-core/src/fleet.rs`, `crates/okena-app/src/views/fleet/`, the
daemon's action surface for topics you make (`okena-core::api`,
`okena-daemon-core`), `okena-workspace` window layout.

<!-- Origin: the fleet-view idea (deleted on graduation) and the demo at
https://claude.ai/artifact/JGa9AT43rUCxDRBZPdQPfR -->
