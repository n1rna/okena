# Handover: moving an agent to another machine

A running agent session can move to another machine that runs okena, for
example a devbox, and carry on there. The same agent keeps the same
conversation, branch and uncommitted changes. You can leave the laptop and
the work keeps going.

- **Desktop:** an agent session's panel shows the machine it runs on (This
  machine, or the remote's name) beside its directory. Click it to list the
  machines it can move to, and pick one. The ⋯ menu has the same **Move to
  `<machine>`** entries. Any session can move, from any machine to any other
  connected machine, including back to this one.
- **CLI:** `okena project handover <session> --to <connection>`, for a
  session on this machine.
- **API:** `{"action":"agent_handover","project_id":…,"to_machine":…}`, sent
  to the daemon the session runs on. `to_machine` is the target's machine id;
  or `to` names one of that daemon's own `remote_connections`.

## Machines

Every okena names a machine the same way: by its `machine_id`, the SHA-256 of
its TLS certificate (`remote_cert.pem`, made if missing), which its state and
health replies carry and which a connection to it pins. Connection names
differ from machine to machine (your laptop calls the devbox `devbox`, the
devbox calls your laptop `relay-laptop`), so a move names its target by
machine id. The daemon carrying the session finds its own connection to that
machine: the one that pins its certificate, else the first whose health
check gives that id. When it has none, it says so; a laptop shared through
the devbox ([calling back](remote.md#calling-back)) gives the devbox one.

## What moves

| | How |
|---|---|
| **Commits on the branch** | Pushed to a hidden ref `refs/okena/handover/<transfer>` on the repository's own `origin`. The ref is deleted as soon as the other machine has fetched it, whether or not the move succeeds. The branch itself is never pushed. |
| **Uncommitted and untracked changes** | Committed into a throwaway commit on top of HEAD, using a temporary index. Your checkout and index are not touched. On the other machine they are laid over the new worktree as uncommitted changes again (`git restore --source`). Ignored files (`.env`, `node_modules`) do not move: the worktree's creation hook makes its own. |
| **The conversation** | Claude's transcript `~/.claude/projects/<dir>/<id>.jsonl`, plus the sub-agent files under `<id>/`. It is uploaded in pieces over the remote API and placed under the receiving user's `~/.claude` (or `$CLAUDE_CONFIG_DIR`). Paths under the old checkout are rewritten to the new one. |
| **The session record** | Its name, task link, goal, purpose and reported status and assets, and the agent that started it (see below). |

The other machine then:

1. finds its own clone of the repository by `origin` URL (`git@host:a/b` and `https://host/a/b` count as one);
2. points the branch at the commit. It reuses the branch name when the branch is new there, or only behind and not checked out. Otherwise it creates `<branch>-handover-<id>`, so the other machine's own work on that branch is never moved;
3. cuts a worktree of it, running the usual creation hooks (ports, env files);
4. starts the session with `claude --resume <id>` and a note saying what moved, which directory and branch it now has, and that dev servers and ports did not come along. It then continues the task, or keeps waiting if it was waiting on you.

A work session's tickets are [claimed](automations.md#ticket-claims) on the
other machine (label and a comment naming it), over this machine's claim;
this machine then deletes only its own claim comment and stops following
the ticket, so closing the session here does not free it.

When that succeeds, the session here is **closed**. Its worktree and branch stay, as Close always leaves them. If any step fails after the agent was stopped, the agent is resumed here and nothing changes.

## Sub-agents stay under their parent

A session's `started_by` (the agent that started it) moves with it, with the
parent's machine (`started_by_machine`). On the receiving machine the field is
dropped when the parent runs there too, so a sub-agent moved back home is a
plain sub-agent again. A client shows a session whose parent is on another
machine under that parent, when it is connected to both: it finds the parent's
connection by the `machine_id` each connection's state sends.

## Requirements and limits

- The receiving okena must have this feature. The sender checks that before stopping anything.
- **Claude Code only**, and only sessions okena named a conversation for (`--session-id`, every session started since conversations were named). The agent has to have answered at least once, so its transcript exists.
- The session's directory must be inside a git checkout with an `origin` that both machines can push to and fetch from.
- One repository per session. A session that spans several worktrees is not supported yet.
- The machine the session runs on needs a connection to the target. Your desktop reaches both, but they may not reach each other: to bring a session back from a devbox, share this machine through it (`okena machine share <devbox>`, see [calling back](remote.md#calling-back)).
- Both machines need an okena that sends `machine_id` for moves to any machine and for sub-agents to stay under a parent on another machine. With an older daemon, only moves from this machine to its own remote connections are offered.
- A parent moved away from its sub-agents leaves them loose: each one still names the parent's old place.

## Code

- `okena-core/src/handover.rs`: the bundle, URL matching, Claude's directory naming and the agent's arrival note.
- `okena-daemon-core/src/handover.rs`: both ends' git and HTTP work, which runs on the blocking pool:
  - `agent_handover` (send)
  - `agent_handover_upload`
  - `agent_handover_receive`
- `okena-app-core/.../execute/handover.rs`: `agent_handover_attach`, the receiver's workspace step: the worktree, the changes, the conversation and the session.
- Desktop button: `views/agent_session` (`move_to`).
