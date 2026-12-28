---
description: What a worker is told when an agreed revision of the spec changes the ticket it is building
---
[okena] The spec changed while you build {ticket}: revision {number} of OpenSpec change `{change}`, agreed by the person. {summary}

What changed in the spec:
{diff}

What you do differently: {instruction}

Read the change again before you go on. Then answer with `okena_ack_revision`, `revision` set to `{id}`: confirm (leave `objection` out) only after the change is committed and pushed. When your work follows it already and no code change is needed, set `no_change` to true. When it cannot follow, say why in `objection`. Your pull request is held until then. If you have no `okena_ack_revision` tool, report `needs_input` with `okena_report_status` and say that your agent has to be restarted.
