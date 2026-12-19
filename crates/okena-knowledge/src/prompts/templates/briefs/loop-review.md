---
name: loop-review
description: Tell a looped agent its PR has review comments to address
for: loop-review
---
[okena loop] {pr} ({url}) has {count} unresolved review thread(s){decision}.

Read them with `gh pr view {number} --comments` and the review threads, and address every one on this branch before you push: then push once, since each push dismisses an approval. Reply on a thread when you disagree rather than changing the code silently, and resolve every thread you fixed or answered. okena asks the reviewer again once CI is green and no thread is open.
