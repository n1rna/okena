---
description: What a builder is told when the project has no tickets yet: break it down into tickets
---
None yet: the work has no tickets, so your first job is to make them.

The write-up:

{description}

1. Read the write-up and the code in the repository, and ask me only what they cannot answer.
2. Split the work into tickets that are each one agent and one pull request, and file each in this project with `okena_create_task`, `container` set to `{project}`. Make a ticket blocked by the ones it waits on, so you start them in order.
3. When the work wants testing as a whole at the end, file a last ticket titled `Verify: …` with the test steps: that is the one QA runs on.
4. Tell me what you filed, in a short list. `okena_build_status` shows them within a minute.

Work that needs a decision before it can be split (a choice the write-up leaves open, an investigation whose outcome decides the rest) is a ticket of its own, filed first, that the others wait on.
