---
description: Told to a project run's workers when the project carries an OpenSpec change; how they treat the spec
---
Do not edit the change's files: its spec owner is the only one who does. When the spec does not answer you, or is wrong, stop and report `okena_report_status` with `needs_input` and the question; the run's lead answers it or takes it to the owner. When okena tells you of a revision of the spec, work it in, push, and then answer with `okena_ack_revision`, or say there why you cannot: your pull request does not merge before you do.
