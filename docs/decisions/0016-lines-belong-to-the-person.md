---
id: 0016
title: Lines belong to the person, the curator proposes
status: accepted
date: 2026-12-25
---

# 0016 — Lines belong to the person, the curator proposes

## Context

The software factory shows all work by product area. Until now the areas came
from the fleet curator, an agent that made them anew on every sort. Only its
brief asked it to keep ids and names stable, so an area could be renamed,
merged or gone after any sort, and a person could correct it only by talking
to it. An area that a page, a sidebar heading and a habit hang on has to last.

Sorting itself is still work a person does not want to do by hand: most
sessions, tickets and changes arrive without anyone saying where they belong.

## Decision

We will make the areas **lines**, which the person owns: name, order, and rules
for what belongs in each. The daemon keeps them and enforces it: whatever map
the curator publishes, its areas are overwritten with the lines, and a topic in
an area that is not a line is refused.

Work is placed by the first that applies: the person's pin, a rule, the line of
the session that started it, the curator's proposal; else it is unsorted. The
curator's own judgement is only ever a proposal. A yes becomes a pin, and a no
is remembered and enforced by the daemon, not left to the curator's memory.

The first lines are made once from the curator's areas, so nobody starts with
an empty page.

## Consequences

- A line's id can be linked to, and its page stays where it was.
- A wrong sort costs one answer, and the same mistake does not come back.
- Rules place work with no model, also with the curator turned off.
- The person has to keep the lines: a new product area appears only when they
  add it, and until then its work is unsorted.
- After the first lines are made, everything the curator placed is a proposal
  to answer, or to cover with a rule.
- Rejections and pins are kept by the work's id (change, project, ticket). A
  topic with none of these is kept by the curator's topic id, and is asked
  about again if the curator gives it a new one.

## Alternatives considered

- **Leave the areas to the curator and ask it, in its brief, to keep them.**
  That is what we had. A model that is asked to keep something keeps it most
  of the time.
- **Let the curator edit lines, with the person's approval.** Approving a
  rename or a merge needs the same page as making it, and asks about something
  the person did not bring up.
- **Rules only, no curator.** Work that no rule covers would pile up unsorted,
  and the rules would have to be complete before the page is of use.
