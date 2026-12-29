---
id: 0019
title: The software factory is opt-in
status: accepted
date: 2026-12-29
---

# 0019 — The software factory is opt-in

## Context

The software factory (ADR-0016, 0017, 0018) replaces the Fleet page, the first
page of a project's studio and the way a project is built. People who use okena
today have running projects and habits that rest on what it replaces.

## Decision

We will ship it off by default, behind one setting on each machine:
`automations.factory.enabled`.

- While it is off, okena keeps the pages and the project run it had.
  `ActionRequest::ProjectRunStart`, which ADR-0018 removed, stays for that.
- The daemon owns the answer. It keeps no factory state while off, so nothing
  that reads the state needs to know about the setting; clients take "this
  machine sent a state" as "it is on".
- What the factory knew is put aside, not deleted.
- A run records which kind it is (`ProjectRun::led`), so the setting never
  changes how a run already started behaves.

## Consequences

- Two ways to build a project live side by side: the planner has one branch
  for each, and both are tested.
- One setting for all of it. There is no lines without builders, or revisions
  without lines.
- When the factory becomes the default, the project run and its form can go.

## Alternatives considered

- **Hide only the views.** The daemon would still run builders and owners that
  nobody could see.
- **A setting for each part.** The parts lean on each other: a revision needs
  an owner and a build.
