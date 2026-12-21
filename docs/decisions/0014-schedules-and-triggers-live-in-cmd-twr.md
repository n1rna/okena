---
id: 0014
title: Schedules and triggers live in cmd-twr; okena exposes actions and owns agent management
status: accepted
date: 2026-12-20
---

# 0014 — Schedules and triggers live in cmd-twr; okena exposes actions and owns agent management

## Context

The [cmd-twr parity sprint](../archive/sprint-2026-12-03-cmd-twr-parity.md)
moved everything cmd-twr ran on a devbox into okena's daemon: cron and
GitHub-run jobs, manual jobs, the Linear label intake, PR auto-approve,
Slack, a `main` pull chore, and `okena import cmd-twr` to bring a cmd-twr
setup over, automations included, and switch cmd-twr's off. The same engine also hosts what keeps agents
moving: PR loops, the orchestrator, the fleet curator, project runs and
ticket claims.

Two kinds of thing ended up in one place. Schedules and triggers decide
*when* work starts and are a dashboard concern for the whole box (what runs,
when it last ran, what failed). Loops, the orchestrator and claims are
*agent management*: they need the sessions, their PRs and their terminals,
which only okena has. cmd-twr already is the devbox's dashboard and has
users who were not moving; keeping two schedulers, two intakes and an
importer between them made both tools act on the same tickets and doubled
the surface okena had to keep working.

## Decision

We will keep schedules and triggers out of okena. Cron, GitHub-run and
manual jobs, the Linear label intake, PR auto-approve and Slack live in
cmd-twr, which is the dashboard for the box's schedules, workers and
automations.

okena exposes actions for cmd-twr (or any client with a token) to drive it:
`task_start_work` (with `claim: "automation"`) to start an agent on a ticket,
`agent_start_session` for a free-form run, `loop_set` to carry its PR,
`/v1/state`, `supervisor_status`, `loop_status` and `project_run_status` to
watch it. cmd-twr runs no coding agent of its own for this work.

okena owns agent management: once started, it carries the session through
PR, CI, review and merge (loops), keeps the orchestrator, the fleet curator
and project runs, follows ticket claims to their end, and answers the
Fable-limit dialog. Ticket settings for claims and project runs move from
`automations.intake` to a top-level `tickets` key; an old settings file is
read into it on load. The `slack` setup row goes. `okena import cmd-twr`
stays for projects, worktrees, conversations, worktree setup and keys, but
imports no automation and switches nothing off in cmd-twr (its
`--disable-source` is a deprecated no-op).

## Consequences

- One scheduler and one intake per box: no more switching cmd-twr off after
  an import, and no race between two intakes on one ticket. Claims
  ([ADR-0013](0013-ticket-claims.md)) still keep cmd-twr's starts and a
  person's starts off each other, across machines.
- cmd-twr needs a token for the local daemon and must call its actions
  (start, loop, watch); the outcome is also on the ticket (`<prefix>:done`,
  or the claim gone).
- Existing cmd-twr users keep working as they are; okena no longer offers to
  take their automations over, only their projects and sessions.
- Old settings and setup files keep loading: removed `automations` keys are
  ignored and dropped on save, and a setup file's removed keys are
  `skipped` steps.
- The settings key `automations` and the crate `okena-automations` keep
  their names for compatibility, though what is left is a supervisor of
  agents, not a scheduler.
- GitHub calls that serve agent sessions (loops, PR review requests, the
  Home page's PRs, test environments) stay in okena; only GitHub-run job
  triggers moved.

## Alternatives considered

- **Keep both, okena as the long-term home.** The original plan. It meant a
  second dashboard inside okena, an importer to maintain, and the two tools
  acting on the same tickets until every user moved.
- **Delete the importer.** Projects, worktrees and in-flight conversations
  are still worth bringing over; only its automations part conflicts.
- **Move agent management to cmd-twr too.** cmd-twr would have to read every
  agent's terminal, PR and state through okena anyway; loops and the
  orchestrator belong next to the sessions.
- **Move only the intake.** Leaves okena with a scheduler that cmd-twr also
  has; the dashboard for schedules would still be split.
