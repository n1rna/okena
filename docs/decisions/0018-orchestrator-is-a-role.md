---
id: 0018
title: Orchestrator is a role an agent has, and a build is an orchestrator's work
status: accepted
date: 2026-12-28
---

# 0018 — Orchestrator is a role an agent has, and a build is an orchestrator's work

## Context

okena had three things that ran other agents. The machine's orchestrator was
one session with its own tools. A project run was a dispatcher in the daemon,
started from a form that asked for an agent, a model, a repository and a
number of workers; it started every ticket itself and kept a "lead" beside it
that was told not to start anything. And any agent that started another became
its parent, with no name for it.

So a person looking at a spec could not tell who was in charge of building it,
had to leave the spec to start that, and found an agent there that could not
decide anything.

## Decision

We will have one word for it. **Orchestrator** is a role on an agent session
(`AgentSessionState::orchestrator`): it runs agents of its own.

- A person gives the role and takes it away, on the agent. An agent takes it
  itself (`okena_become_orchestrator`, or by starting an agent), unless a
  person took it away or the machine's settings say no
  (`automations.orchestrator.self_promote`).
- The role reaches the agents under it and no others. The machine's
  orchestrator, which sees every session, stays a job of its own.
- The **builder** is the orchestrator of one spec or Linear project, with a
  brief for that. There is at most one, opened on the spec's page or the
  project's, and the other agents on the work are nested under it.
- The builder decides what starts. What was a project run is now a **build**:
  the daemon follows the tickets, says what can start, refuses a start that
  cannot be, carries pull requests to their goal and reports. It starts a
  ticket, QA or the close-out only when the builder or a person asks.

## Consequences

- One click opens the agent in charge, and what to build is said to it in its
  terminal. There is no form with an agent, a model and a repository.
- A build waits for its builder: when that agent is closed or stuck, nothing
  new starts. Agents at work carry on, and the page offers the builder again.
- A model now chooses the order. The checks that kept a run right (blockers,
  claims, the wireframe, a revision's hold, the limit) stay in code, on the
  call that starts a ticket.
- `ActionRequest::ProjectRunStart` is gone. The Rust names `ProjectRun*` stay,
  since they name the kept record.

## Alternatives considered

- **Keep the dispatcher and let the lead steer it.** Two things would still
  decide what starts, and the lead could not say why something had not.
- **A separate kind of session for orchestrators.** An agent often finds out
  halfway that it needs others; it would have to be started again.
