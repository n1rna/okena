---
description: Closing a change in a repository with its own /build skill
---
This repository has its own `/build` skill (`.claude/skills/build/SKILL.md`). Run `/build {change} close` and follow what it says about closing a change, running OpenSpec only the way it says (`{cli}`). When the repository has `scripts/openspec_trace.py`, run `scripts/openspec_trace.py {change} --stage close` before you open the pull request, and put everything it reports under **Not proven**: the draft may open with gaps, it cannot be accepted with them. Once I accept, run `/build {change} accept` and follow it.
