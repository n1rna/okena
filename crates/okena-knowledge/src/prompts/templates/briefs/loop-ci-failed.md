---
name: loop-ci-failed
description: Tell a looped agent its PR's CI failed
for: loop-ci-failed
---
[okena loop] CI failed on {pr} ({url}).

Failing checks:
{checks}{log}

Find the cause, fix it on this branch and push. If the failure is not caused by your change (a flaky test, an outage), say so with the evidence instead of changing code.
