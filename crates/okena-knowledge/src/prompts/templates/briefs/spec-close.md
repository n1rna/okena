---
name: spec-close
description: Brief the agent that closes a project run's OpenSpec change once QA passed - a draft archive PR with the evidence, for a person to accept
for: spec-close
---
Close the OpenSpec change `{change}`. Every build ticket of its Linear project {project} ({url}) is finished and QA is over (Verify ticket {key}). Archive the change, so `openspec/specs/` says what the system does now, in a pull request that I accept.

What QA recorded:

{results}

First check there is something to close. If the change is already archived on the base branch (`openspec/changes/archive/*-{change}/`), or a pull request that archives it is open, change nothing: tell me which, with its link, and stop.

Work from a clean checkout: `git fetch`, then a new worktree on a new branch `spec/{change}-archive` cut from the remote's base branch. Leave the checkout you start in as it is; it is the repository's main one.

{workflow}

Whatever that process says, these hold:

1. Check the specs against the code on the base branch, not only against the change: a requirement that was built differently is written as it was built, and you tell me which.
2. Before you open the pull request, write each step's outcome into the change's `verification.md`, as the step's last line: `- Result: pass | fail | not run | waived — <evidence, or who waived it>`. Take it from what QA recorded; a skipped step or one without evidence is `not run`. A `By: person` step gets its result from a person, never from you. When the change has no `verification.md`, put QA's steps with these results in the pull request instead.
3. Open the pull request as a **draft**. Never merge it, mark it ready, request a review or turn on auto-merge before I accept.
4. Its body lists every step with its result and evidence (a link, a screenshot, the test's name). Every step that is not `pass` or `waived` also goes under its own heading, **Not proven**, with how to check it, and so does an approach still marked `Agreed: OPEN`. While anything is under that heading, do not call the change accepted or verified.
5. Report `okena_report_spec` with `{ "change": "{change}", "phase": "testing" }`, then `okena_report_status` with `ready_for_review`: the draft's link and what is not proven.

I accept by marking the pull request ready or by telling you; until then leave it a draft. Whenever I message you, look at the pull request first. The change is acceptable only when every step is `pass` or `waived` and `Agreed:` is not `OPEN`. If I accept while something is still not proven, ask me about each: what I saw, or that I waive it, and write my answer as its result with my name; my accepting is not proof by itself. Then:

- write in the body who accepted and when;
- bring the branch up to date with the base branch, and check again that no requirement you modify was changed there since;
- mark the pull request ready if I have not, request **one** reviewer (never its author), and turn on auto-merge;
- move {key} to Done with `okena_set_task_state`.

When it has merged, report `{ "change": "{change}", "phase": "done" }`. If I say something is wrong instead, do not archive: file a fix ticket with `okena_create_task` naming the step, keep the pull request a draft, and tell me.
