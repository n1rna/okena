---
id: 0017
title: Code delivers revisions, agents judge them
status: accepted
date: 2026-12-25
---

# 0017 — Code delivers revisions, agents judge them

## Context

A spec changes while a [project run](../reference/automations.md#project-runs)
builds it. Until now the change reached only workers started later (a run's
note goes into their brief), or the one agent a person messaged by hand,
with nothing to show that it was read. A pull request could merge on a spec
that no longer held.

A model already leads each run and could pass the change on. But a model that
relays to twelve workers can skip one without saying so, tell one twice after
a restart, or word it differently each time, and nobody would know.

## Decision

We will keep the judging with agents and the delivering with okena.

- The spec's **owner** (an agent) writes the revision: what changes, which
  tickets it affects and what each must do differently.
- A **person** agrees. Nothing is sent before that.
- **okena's daemon** brings it to each part by where its ticket is at that
  moment: it messages a worker, rewrites a ticket, files a new one, or asks
  the person about a drop. It keeps the state of each part on disk, holds the
  pull requests of the workers it told, and holds QA and the end of the run.
- The **worker** judges whether its work can follow, and answers with
  `okena_ack_revision`. Silence is reminded twice, then goes to the person.
- The **builder** (the run's lead) is told once and helps workers that object
  or stall. It does not relay.

A message or a new ticket is saved as begun before it is sent. One that a
restart cut off is not sent again by okena: it is shown to the person as "may
not have been delivered".

## Consequences

- Every affected part ends confirmed, or stands in front of a person with a
  reason. A list of confirmations is proof that the change arrived, not that
  the code follows it; QA is.
- One silent worker holds its own merge and the run's QA. That is the intent,
  and it is why a person can take a part as confirmed.
- A restart in the middle of a send costs the person a click. We prefer that
  to telling a worker twice or filing a ticket twice.
- The owner has to name the tickets. One it forgets is told nothing; okena
  does not guess.
- okena can hold only merges it or GitHub's auto-merge would make. A person
  can still merge a held pull request by hand; the part then becomes a
  follow-up.

## Alternatives considered

- **The builder relays it.** No new machinery, but no proof either, and a
  skipped worker is silent. This is the failure we set out to remove.
- **Broadcast every revision to every worker.** Nothing can be forgotten, but
  a dozen agents stop to read what does not concern them, and each may decide
  that it does.
- **Restart the affected workers on the new spec.** Sure to arrive, and throws
  away their work for what is often one line.
- **Retry a cut-off send by itself.** Needs the agent to recognise a repeat;
  a terminal offers no such receipt.
