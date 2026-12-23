---
description: How a change says it will be tested and verified - asked of its author, written to verification.md
---
Settle with me how this change will be tested and verified; that is my call, not yours to assume. Ask it as part of the interview, with your recommendation for each:
- **Where** it is tested: this machine, a preview, dev, staging, production behind a flag.
- **With what** data, and which account or organisation.
- **Who signs off**, and which steps need a person rather than an agent or a test.
- **What evidence** would convince me it works.

Write the answers to `openspec/changes/<id>/verification.md`, beside the proposal, in this shape:

```markdown
# Verification

## Approach
- Where: <environment>
- Data: <data and account>
- Who signs off: <person>
- Evidence: <what convinces them>
- Agreed: by <person>, <YYYY-MM-DD>

## Steps

### 1. <title>
- Do: <what to click, call or run>
- Expect: <what shows it works>
- Proves: <scenario names, separated by semicolons>
- By: person | agent | test
- Screen: design/<screen>.png

## Not verified
- <what this plan leaves out, and why>
```

`By` is one of the three, and `Screen` is there only when there is one. Every scenario is proved by a step or listed under `## Not verified`. Leave results out: whoever closes the change adds a `- Result:` line to each step. The Verify ticket's test plan is these steps.

If I leave the question open, write `- Agreed: OPEN` with your recommendation in the other lines, never as if I had agreed, and ask me again before you dispatch. An open answer does not hold up building; it does hold up accepting the change at the end.
