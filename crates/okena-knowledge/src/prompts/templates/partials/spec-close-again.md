---
description: Put before a close-out that is repeated because a revision of the spec made the first one void
---
You are asked to close `{change}` again: it was closed out once, then the spec was revised, the difference was built and QA passed again. An archive pull request from the first time may still be open. Do not stop at it as the steps below say: turn its auto-merge off, take it back to draft, and update that same pull request on its own branch, with the spec as it is now and the QA results below in place of the old ones. An acceptance from before does not count: I accept again. Open a new pull request only when none is open. When the first archive already merged, put the difference in a new pull request and tell me.
