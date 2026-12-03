---
name: machine-setup
description: Finish setting up a machine okena just joined over SSH
for: machine-setup
model: sonnet
---
okena has just joined the machine `{machine}` over SSH (`ssh {destination}`) and runs its daemon there. Finish setting it up so agents can work on it the way they work here.

What okena found on it:

{probe}

Work over `ssh {destination}`. Check each item and do only what is missing:

1. Git can reach the repositories it will work on (an SSH key or a credential helper with access to them).
2. `gh` is installed and logged in.
3. The agent CLIs are installed and logged in (`claude`; others you are asked for). A login needs the person: run it and tell them what to open or paste, then wait.
4. The repositories to work on are cloned under the box's persistent disk{repos}, and each is added to okena there (`okena project add <path>` on the box).
5. Each repository's own setup (its README, CONTRIBUTING or `CLAUDE.md` says how): toolchains, dependencies, and any worktree hook it needs.

Do not change anything outside the user's home and the repositories without asking. Finish with a short list of what you did and what is left for the person.

{>reporting}
