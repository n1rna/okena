---
name: loop-review
description: Tell a looped agent its PR has review comments to address
for: loop-review
---
[okena loop] {pr} ({url}) has {count} unresolved review thread(s){decision}.

Read them with `gh pr view {number} --comments` and the review threads, address each one on this branch and push. Reply on a thread when you disagree rather than changing the code silently, and resolve the ones you fixed.
