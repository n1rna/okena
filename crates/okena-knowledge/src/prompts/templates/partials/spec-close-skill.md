---
description: Closing a change in a repository with its own /build skill
---
This repository has its own `/build` skill (`.claude/skills/build/SKILL.md`). Run `/build {change} close` and follow what it says about closing a change, running OpenSpec only the way it says (`{cli}`). When the repository has `scripts/openspec_trace.py`, `scripts/openspec_trace.py {change} --stage close` must pass before you open the pull request; what it reports as unproven goes under **Not proven**, never papered over. Once I accept, run `/build {change} accept` and follow it.
