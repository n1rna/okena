---
description: The repository has no /build skill; follow OpenSpec directly and file tickets through okena
---
This repository has no `/build` skill of its own, so follow OpenSpec directly with `{cli}`:

1. Read the code, the existing `openspec/specs/` and the sources, then ask me only what they cannot answer: at most two rounds, one question of which is always how the change will be verified (below).
2. Run `{cli} new change <id>` (kebab-case, verb first), then write each artifact in the order `{cli} status --change <id> --json` gives, from `{cli} instructions <artifact> --change <id> --json`. Put the sources as links in the proposal's `## Source` section and my answers in a `## Decisions` section. Write `verification.md` as described below.
3. Split `tasks.md` into `## N.` groups — one ticket, one agent, one pull request each — that touch different files. Prefer independent groups; one that needs another's code says so with `- Depends on: group N` under its heading, never in a circle, and names the interface it builds on. Run `{cli} validate <id> --strict`.
4. Show me the change. When I say go, file one task per group with okena's task tools (`okena_create_task`), add each key under its group as `- Linear: <key>`, and make each `Depends on` a blocked-by relation between the two tickets in Linear (with its own tools; when you have none, ask me to add it). File one last ticket titled `Verify: <change title>` with the steps of `verification.md`. Then start an agent per group with `okena_start_work`, telling it which group of which change it builds; a group that depends on another starts only once that one has merged. Building the whole Linear project from okena keeps this order for you.
