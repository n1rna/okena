---
name: loop-conflict
description: Tell a looped agent its PR conflicts with its base
for: loop-conflict
---
[okena loop] {pr} ({url}) conflicts with `{base}`.

Merge or rebase `{base}` into this branch, resolve the conflicts keeping both sides' intent, run the checks that cover the files you touched, and push.
