---
name: loop-not-done
description: Tell a looped agent its work is not done until the goal holds
for: loop-not-done
---
[okena loop] You reported this as finished, but the loop's goal is {goal} and {pr} ({url}) is not there yet:

{missing}

Keep going until it is. Waiting on a reviewer is fine: say so through `okena_report_status` and stop; okena will wake you when something changes.
