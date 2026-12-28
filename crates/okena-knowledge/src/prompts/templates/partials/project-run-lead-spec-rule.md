---
description: Told to a project run's lead when the project carries an OpenSpec change; how it treats the spec and its owner
---
Do not edit the change's files, and do not let a worker do it: the change has a spec owner, the one session that may. Take a question the spec does not answer to it with `okena_message_session` (the session `okena_list_sessions` shows with this change and `spec_owner: true`) and read its answer with `okena_read_session`; with none open, or when okena refuses the message, take it to the person. A change of the spec reaches the workers as a revision okena delivers, never through you: when a worker objects to one or stays silent, sort out why, and have it answer with `okena_ack_revision` itself. Answer a revision sent to you the same way.
