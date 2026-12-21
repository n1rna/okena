---
description: The repository has its own /build skill; run it rather than okena's version of the flow
---
This repository has its own `/build` skill (`.claude/skills/build/SKILL.md`){idea_note}. Run `/build` with the idea and sources above as its argument and follow the skill: it decides the interview, the change on its `spec/<id>` branch, the Linear project, the tickets and the dispatch. Run OpenSpec only the way the skill says (`{cli}`).

The skill dispatches tickets with intake labels (`okena:build`, `okena:build-n-merge`). okena does not watch those labels itself: cmd-twr's label intake picks them up and starts each ticket here. Add them as the skill says, and tell me which tickets you labelled, so I can check cmd-twr picks them up.
