# sprints

Active thematic work-plans being executed **now**. One file per sprint:
`sprint-YYYY-MM-DD-<theme>.md` (copy [`_template.md`](_template.md)). Multiple may
be active at once.

A sprint is the unit of work. Running it unattended ("do everything autonomously")
is just a sprint with no human watching — same file, same rules.

Lifecycle (full detail in [`../CLAUDE.md`](../CLAUDE.md)):

1. **Create** — copy the template; re-verify load-bearing facts at HEAD before
   planning on them.
2. **Run** — work the WUs; append discoveries/blockers to `## Run log`; graduate
   entries to a `../decisions/` ADR or a `../backlog/` item.
3. **Close** — stamp the `OUTCOME` header, `git mv` to `../archive/`, delete/rescope
   consumed backlog items, refresh affected `../reference/`, update
   [`../INDEX.md`](../INDEX.md).

## Active

<!-- one line per active sprint; empty between sprints -->

- [Knowledge stores in the harness](sprint-2026-09-10-knowledge-stores.md) — git-backed knowledge stores: format, clone/sync, harness view, settings, agent authoring.
- [Native terminal view (iOS + Android)](sprint-2026-10-17-native-terminal-view.md) — replace the JS/Skia renderer with Swift/Kotlin views over a Rust C ABI
- [cmd-twr parity](sprint-2026-12-03-cmd-twr-parity.md) — join a machine over SSH, automations configured per machine in Settings, every automation prompt a flow, PR loops, unattended-box chores
- [Project runs and the project studio](sprint-2026-12-13-project-run-studio.md) — one click runs a swarm of agents over a Linear project / OpenSpec change, with QA last and a canvas to steer it
- [Devbox onboarding](sprint-2026-12-07-devbox-onboarding.md) — open okena from cmd-twr already paired, join a devbox by name, a Setup checklist in the web client, per-repo worktree setup, import from cmd-twr
