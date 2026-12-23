---
description: Closing a change in a repository without a /build skill; archive it with the OpenSpec CLI
---
Archive it with `{cli}`, in your worktree:

1. Bring the change's requirements up to date. Another change may have been archived into the same spec since this one was written: re-read each `openspec/specs/<capability>/spec.md` it touches, and rewrite every MODIFIED requirement as the current text plus this change's edit. A MODIFIED block replaces the whole requirement, so a stale one would undo the other change.
2. Tick the boxes in `tasks.md` for the work that was done. Leave a box open for what was not, and tell me.
3. Write the results into `verification.md`, then run `{cli} archive {change} -y` and `{cli} validate --specs`, and fix what they report.
4. Commit, push the branch and open the pull request.
