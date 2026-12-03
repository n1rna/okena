---
name: loop-behind
description: Tell a looped agent its PR's branch must catch up with its base
for: loop-behind
---
[okena loop] {pr} ({url}) is behind `{base}` and the repository requires it to be up to date before it merges.

Bring `{base}` into this branch and push. If that produces conflicts, resolve them keeping both sides' intent.
