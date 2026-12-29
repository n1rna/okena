# Automations: what okena does on its own for agents

The daemon keeps coding agents moving with no client connected: it carries
a session's pull request through CI, review and merge ([loops](#loops)), runs
one [orchestrator](#orchestrator) per machine that sees and steers the other
sessions, keeps the [fleet map](#fleet-curator) sorted, runs every ticket of a
project ([builds](#builds)), follows every [ticket
claim](#ticket-claims) to its end, and answers Claude's
[Fable-limit dialog](#fable-limit-fallback). On a devbox that is the point:
the laptop sleeps, the devbox does not.

**Schedules and triggers are not okena's.** Cron and GitHub-run jobs, the
Linear label intake, PR auto-approve and Slack live in cmd-twr, the devbox's
dashboard, which drives okena from outside
([ADR-0014](../decisions/0014-schedules-and-triggers-live-in-cmd-twr.md)). See
[driving okena from outside](#driving-okena-from-outside).

Settings are under `automations` in `settings.json` (the key kept its name),
plus `tickets` for claims. Code: the pure part (config, decisions, state) is
`crates/okena-automations`; the loop doing the I/O is
`crates/okena-daemon-core/src/automations/`.

## How it runs

One loop, the supervisor, wakes a second past every minute boundary. It
follows the [ticket claims](#ticket-claims) this machine holds, asks the
fleet curator when a sort is due, answers the Fable-limit dialog, ticks every
loop and build, and sends due wakes. It starts and tells agents through
the same actions a client sends (`agent_start_session`, `task_start_work`,
`agent_send_instruction`, `agent_close`), over the daemon's own bridge, so a
session it starts is like one you started: it shows in the sidebar and the
Agents list, with hooks, resume and status. Each part has its own switch
(`loops.enabled`, `orchestrator.enabled`, `fleet_curator.enabled`,
`fable_fallback`).

What it remembers between minutes and restarts is
`<profile>/automations_state.json`: loops, the reviewer rotation, the
orchestrator's session and wakes, the fleet curator's map and builds.
Minutes that pass while the daemon is down are not replayed.

`supervisor_status` answers `{loops, orchestrator, runs}` at once, as
`loop_status`, `orchestrator_status` and `project_run_status` do one by one.

## Driving okena from outside

cmd-twr (or any client holding a token) schedules and triggers work, and
okena runs it. A Linear ticket that gets cmd-twr's label is started with one
action, and from then on okena owns the agent:

1. **Start.** `task_start_work` with the ticket, the project, the agent and
   model, and `claim: "automation"`: okena [claims](#ticket-claims) the
   ticket, cuts the branch and worktree and starts the agent with the task
   brief. The reply names the session (`agent_session.project_id`). A ticket
   claimed on another machine is refused. A free-form run (a scheduled
   prompt with no ticket) is `agent_start_session` instead.
2. **Carry it.** `loop_set {project_id, goal: "merged"}` (or `reviewed`)
   loops the session: CI failures and review threads go back to the agent,
   reviewers are asked, auto-merge is armed ([loops](#loops)).
3. **Watch.** `/v1/state` lists every session with its agent's state;
   `supervisor_status` (or `loop_status`) says where each PR is. The outcome
   is also on the ticket: the claim ends `<prefix>:done` with the PR, or is
   taken off when the session ended without one.

Nothing of this needs the desktop: the daemon runs it, and the agent shows
in every client like one started by hand.

### Launch options

Every agent okena starts gets the same flags: the harness settings
(`harness.agents.claude`: permission mode, extra arguments), okena's hook
settings and okena's MCP config. A start can give its agent options of its
own with `launch`, on `task_start_work` and `agent_start_session` alike:

```json
{
  "action": "task_start_work",
  "provider": "linear", "task_external_id": "ENG-123", "project_ids": ["p1"],
  "agent_command": "claude", "model": "opus", "claim": "automation",
  "launch": {
    "permission_mode": "acceptEdits",
    "allowed_tools": ["Bash(git:*)", "Edit"],
    "disallowed_tools": ["WebFetch"],
    "effort": "high",
    "append_system_prompt": "Open the PR as a draft.",
    "mcp_config": ["/home/me/.config/cmd-twr/mcp.json"]
  }
}
```

Every field is optional, and so is `launch`. What each becomes on the
`claude` command line (`okena_core::agent_launch`):

| Field | Claude flag |
|---|---|
| `permission_mode` | `--permission-mode <mode>` for `default`, `manual`, `acceptEdits`, `plan`, `auto`, `dontAsk`, `bypassPermissions`; `dangerously_skip_permissions` is `--dangerously-skip-permissions`. Replaces the harness's permission settings for this agent. Anything else is refused (`400`, `launch.permission_mode "…" is not one of …`) before the ticket is claimed. |
| `allowed_tools` / `disallowed_tools` | `--allowed-tools <tool>` / `--disallowed-tools <tool>`, one flag per value |
| `effort` | `--effort <level>`, as given |
| `append_system_prompt` | `--append-system-prompt <text>` |
| `mcp_config` | `--mcp-config <file or JSON>`, one per value, beside okena's own, which stays |

The flags that take a list go at the end of the command, after the brief: a
prompt after one would be read as one more tool. Unknown fields inside
`launch` are ignored, so a newer client's options do not break this daemon;
an older daemon refuses a start that has `launch` at all (actions refuse
unknown fields).

Only Claude reads them. Another agent starts without them, and the daemon log
names what it was not given (`[agents] codex cannot be launched with …`).

The options are kept on the session (`AgentSessionState::launch` in
`workspace.json`) and given again whenever okena launches its agent:
`agent_restart`, `agent_reopen`, a handover to another machine (they travel
with the session's state) and `agent_start`, which reruns the session's
original launch. A restart of the daemon leaves the agent's process running
in its pane, launched with them.

## Ticket claims

The ticket in the tracker is the one place every okena looks, so it is the
lock that keeps two agents off one ticket: a laptop and a devbox do not see
each other's sessions (the laptop sees the devbox's, not the other way
round), but both read the ticket. Every start of work on a ticket, on any
machine and whoever asks for it (a person, an agent, cmd-twr), claims it
first ([ADR-0013](../decisions/0013-ticket-claims.md)).

**The claim** is the label `<prefix>:running` and a comment. The prefix and
the task connection claims fall back to are `tickets` settings:

```jsonc
"tickets": {
  "label_prefix": "okena",          // <prefix>:running / :done / :failed
  "connection": "",                 // a task connection id; empty: the first Linear one
  "projects": { "NAN": "nance", "*": "okena" }  // team key → project, for builds
}
```

A settings file from before `tickets` existed has these three under
`automations.intake` (the Linear label intake, which moved to cmd-twr); they
are read from there into `tickets` when the file loads, and the old object is
dropped on the next save. The comment:

```text
🛠 okena is working on this on `devbox` (session `ENG-123`, branch `feat/eng-123-export`).
Picked up from `okena:build`, model **default**.

`okena-claim:3f9a1c2b7d`
```

The token tells this claim's comment from every other one. A label intake
(cmd-twr's, or an older okena's) skips a ticket carrying `okena:running`, so
a claim keeps it away too; an older okena intake's pickup comment (`okena
picked this up on `devbox``) reads as a claim by that machine.

**Starting.** `task_start_work` passes through the daemon's claim step before
anything is created (`crates/okena-daemon-core/src/claims.rs`, off the command
loop and the workspace lock). The step reads the ticket and its comments:

| `claim` on the start | A claimed ticket | A free ticket |
|---|---|---|
| `check` (default: Tasks pane, launcher, an agent's `okena_start_work`) | refused: `claimed elsewhere: ENG-123 is being worked on on `devbox` by session `ENG-123`` | claimed |
| `override` (a person's **Start anyway**) | claimed over the old claim | claimed |
| `automation` (builds; cmd-twr's starts) | refused | claimed |
| `keep` (a build's QA on its Verify ticket) | started, nothing claimed | started, nothing claimed |

A start claims its task and every task in `also`; a coordinator over picked
tasks claims none (each agent it starts claims its own). The start also
refuses, unless overridden, a task an open work session on the same daemon
already works on (`ProjectData::is_work_on`), which covers a provider or team
without the label. A provider that cannot carry a claim (Azure DevOps has no
label writes here; a Linear team without the label) starts unclaimed, with a
line in the log.

**Races.** Two machines that read a ticket in the same moment both find it
free and both claim it. After writing its comment, each reads the comments
again. Of the claim comments written since it read the ticket, the earliest
wins (equal times: the smaller token). The other takes its comment back,
leaves the label (the winner's too), and refuses the start before anything
is created.

**A start that fails** after its claim takes back what the claim wrote: its
comment, and the label when the claim added it.

**Releasing.** One rule decides when work on a claimed ticket ended
(`okena_automations::claims::end`), from the session and its branch's PR:

| Session | PR | Outcome |
|---|---|---|
| any | merged | done |
| agent reported `done` | none or open | done |
| waits for review, closed, or deleted | open | done |
| closed or deleted | none, or closed unmerged | freed |
| open (or waiting for review) | anything else | held |

A [looped](#loops) session follows its loop instead, for as long as it is
open: what the agent reports does not end the claim.

| Loop | PR | Outcome |
|---|---|---|
| running | anything but merged | held |
| reached its goal (`done`, `merged`) | open or merged | done |
| failed | none or open | held: a person has to look |
| stopped by hand, or loops turned off | any | the table above |

*Done* writes `<prefix>:done` in place of `<prefix>:running` and a comment
with the PR. *Freed* takes the label and the claim comment off, so the
ticket can be picked up again; a build writes `<prefix>:failed` instead.
Builds end their own claims; every other start's claim, cmd-twr's
included, is kept in `<profile>/ticket_claims.json` and followed each minute
by the supervisor loop. A machine only ever ends the claims it made; a ticket
claimed elsewhere is never released here. cmd-twr reads the outcome off the
ticket (the `done` label and comment, or the claim gone).

**Handover.** A session [moved to another machine](handover.md) is claimed
there (over the sender's claim, as an override); the sender then takes only
its comment back and stops following it. A receiver from before claims leaves
the sender's label behind.

**What does not claim.** Helpers on a task are not work on it: refine and
break-down agents, **New agent on this task** (`AgentStartInGroup`), a
free-form session started with `okena_start_session`, and `spec_build_start`
neither check nor claim. Work they lead to starts through `task_start_work`
(cmd-twr, a build or `okena_start_work`) and claims there.

**Clients.** The Tasks pane and the launcher check the sessions the desktop
shows, its own and every connected machine's, before sending a start: a task
an open work session is on shows **Open session** and **Start anyway** instead
of starting. A daemon's refusal shows where the ticket is claimed and **Start
anyway** (in the launcher: choose the task again). An older daemon ignores
`claim` and claims nothing.

## Fable-limit fallback

With `automations.fable_fallback` (on by default), each minute: when an
agent's screen ends on Claude's "You've reached your Fable limit" dialog,
okena picks its "Switch to … and continue" row, so the turn carries on on the
other model in the same conversation.

## Settings → Automations

The Settings page configures one machine at a time: this one, or any
connected remote, picked at the top. It edits that machine's
`settings.automations` (a remote's over its connection): the Fable-limit
fallback, [loops](#loops), the [orchestrator](#orchestrator) and the
[software factory](#software-factory), and shows
whether GitHub (`gh`) and Linear (`tickets.connection`) answer there
(`automations_integrations`). The secrets file
`<profile>/automations_secrets.json` (mode 0600) holds the
`onepassword_token` [secret files](worktrees.md#secret-files) are fetched
with, set with `automations_set_secret`.

## Loops

A loop carries an agent session's pull request to a goal without you
chasing it. The supervisor is code, not a model. Each minute it reads the
PR (one `gh api graphql` call: state, head commit, mergeability, review
decision, threads, checks, auto-merge, merge queue, requested reviewers), looks at the
agent, and wakes the agent with a nudge when there is something new for it.

- **Goals.**
  - `reviewed`: approved, CI green, no unresolved review threads.
  - `merged`: GitHub says MERGED, and nothing less.
- **Setting one.** Any of these sets the goal; `off` (or **Stop loop**) ends the loop:
  - the agent panel's **Loop until merged** button (it raises a loop running to `reviewed`, too);
  - `okena project loop <session> --goal reviewed|merged|on|off`, or the `loop_set` action (what cmd-twr sends after it starts work);
  - a [build](#builds), which loops every ticket it starts and knows the ticket's branch.
- **Finding the PR.** The supervisor takes the first it finds: a PR the agent registered or a removed worktree left (tracked), then the newest open PR of a branch the session works on (a build's branch, branches the agent pushed, worktrees of its tasks, its own checkout). Until one exists the phase is `implementing`.
- **Phases.** `implementing` → `pr_open` (CI not reported yet) → `ci_and_reviews` → `done` (reviewed) or `merged`. A loop also ends `failed` (budget spent, PR closed unmerged) or `cancelled` (stopped, session closed). The agent panel shows the phase, the nudges used and who the loop waits on.

### What wakes the agent

One nudge per new fact, the most blocking first, and only when the agent is
idle at its prompt. A working agent finishes its turn first, and the fact
waits. Each nudge is a flow from the knowledge store
([knowledge.md](knowledge.md#flows)), so a team can rewrite any of them.

| Fact | Flow | Told again when |
|---|---|---|
| The branch conflicts with its base | `loop-conflict` | on a new head commit |
| CI failed, with nothing still running: the failing checks and the last 60 lines of the first failing run's log | `loop-ci-failed` | on a new head commit, or another set of failing checks |
| Unresolved review threads, or changes requested | `loop-review` | the thread count rises; changes are requested on a new head |
| GitHub threw the PR out of its [merge queue](#the-merge-queue) (`merged` only): why, the checks that failed on the queue's own commit, and the last 60 lines of the first one's log | `loop-queue` | it is thrown out again |
| The branch is behind a base it must be up to date with | `loop-behind` | on a new head commit |
| The agent reported `done` or `ready_for_review` with work left for it | `loop-not-done` | it reports again |
| Idle `stall_minutes` with work left for it | `loop-stalled` | after it has worked and stopped again |

The same facts can be sent by hand, without a loop. In the agent panel a PR
card's obstacle chips are buttons while the agent runs: `N unresolved` and
`changes requested` send `loop-review`, `conflicts` sends `loop-conflict`,
`behind base` sends `loop-behind`, and the popover of a failing CI chip ends
with **Ask the agent to fix**, which sends `loop-ci-failed` with the failing
checks and no log. The tooltip says what will be asked. The daemon renders the
flow (`prompt_render`), so a knowledge store's override applies. The leading
`[okena loop]` becomes `[okena]`, so the agent does not take the message for a
running loop. While the agent is stopped, the chips only say so. Wherever the
same card is drawn without a session, such as a task's detail, the chips are
plain. On every PR card a click on the `PR #N` chip opens the pull request,
and the small copy button joined to its right copies its link.

The `review required` chip gets the PR reviewed and carried to merge. It is a
button wherever the card belongs to an open session, running or stopped,
since the daemon does the asking and the loop does the waiting; drawn without
a session it is plain. A click opens a picker that reads the PR once
(`pr_review_candidates`, one `gh api graphql` call) and lists people, best
first:

1. GitHub's suggested reviewers for the PR (`suggestedReviewers`);
2. `merge.reviewers`, starting from the login the rotation asks next;
3. up to five people who reviewed the repository's 15 most recently merged
   PRs, those with the most reviews first.

The PR's author is never offered, since GitHub refuses it, and each login
appears once, in the best place it ranks. Each line shows the login, the
name when GitHub has one, why the person is offered, and `requested` when
their review is already requested. **Next in rotation** heads the list: it
asks the reviewer already requested, else the rotation's next login, else
the first person listed.

A click (`pr_request_review`, on the daemon that owns the session):

- marks a draft ready for review (`gh pr ready`): asking for a review says
  the PR is ready, and a loop neither asks reviewers on a draft nor arms
  auto-merge on one. If that fails, nothing else happens and the error says why;
- requests the review (`gh pr edit --add-reviewer`), unless that person's
  review is already requested. Taking the rotation's next login moves the
  shared rotation on, as the loop would;
- loops the session to `merged`: a running loop keeps going with its goal
  raised, otherwise a new loop starts on this PR. The loop records the
  reviewer, so it asks nobody else, and reminds and escalates from now;
- tells the agent with the `loop-review-requested` partial: a review was
  requested from that person and okena carries the PR to merge, so it waits
  and addresses review threads rather than acting on its own. A stopped
  agent is not told; the loop wakes it once it runs again.

The chip then reads `review requested · <login>`, and the loop strip under the
card shows the phase. While loops are turned off on the machine, the
picker says so and offers nobody. A machine running an older
okena gets the usual "update it" message.

Waiting is free. CI running, a reviewer who has not reviewed, or GitHub not
having merged yet spends no nudge, and an agent that stops to wait for them is
not nudged. A loop can wait a weekend for a review and still have its whole
budget on Monday. After `max_nudges` nudges, the next fact ends the loop as
failed, and you are [asked](#questions).

### Reviewers and merging

These steps never spend the budget:

- **Asking a reviewer.** Once CI is green (or at once with `wait_for_ci_before_review: false`), the loop asks the next login from `merge.reviewers`. The list is shared across loops, so each loop takes the next login, and the PR's author is skipped. A PR that already has a review request keeps that reviewer. A reviewer picked from the `review required` chip is the loop's reviewer from then on.
- **Asking again.** A reviewer who drops off the request list without approving (they left comments, requested changes, or a push dismissed their approval) is asked again once CI is green, no thread is open and a newer commit is pushed than the one they were asked on: once per push. Requested changes count as answered only after a push. Reminders and escalation count from the new request.
- **Reminding.** After `remind_minutes` without a review, while nothing is left for the agent, the loop leaves a comment mentioning the reviewer (the `loop-remind-reviewer` partial).
- **Nobody to ask.** With `merge.reviewers` empty (or only the PR's author) and no person or team asked on the PR, you are [asked](#questions) to pick someone, five minutes after the PR is ready for review. Not for a `merged` loop on a repository that requires no review.
- **Escalating.** After `escalate_minutes` you are [asked](#questions).
- **Auto-merge** (`merged` only). The loop arms auto-merge with `gh pr merge --auto --<method>` on a non-draft PR. It is armed once per head commit; a PR in the [merge queue](#the-merge-queue) is left alone. **Stop loop**, `--goal off`, closing the session, and switching the goal to `reviewed` all disarm the auto-merge the loop armed (`gh pr merge --disable-auto`).

### The merge queue

A repository with a merge queue tests the branch merged with the base and
the pull requests ahead of it, so a PR can fail there with its own checks
green. GitHub then takes it out and leaves it, and nothing on the PR changes.
A `merged` loop reads the queue's last event:

- **Thrown out by GitHub.** The agent gets `loop-queue`. If it pushes a fix,
  auto-merge is armed on the new commit, which queues the PR again. If it
  leaves the branch as it was (a flaky test, another PR's fault), the PR is
  queued again after the agent has been idle for three minutes. An agent that
  waits on an answer from you keeps it out.
- **Thrown out three times on one commit.** It is not queued again; you are
  [asked](#questions).
- **GitHub refuses to take it back.** You are asked.
- **Taken out by a person.** It is not queued again; you are asked. A push
  also takes a PR out, in the pusher's name: that is no eviction.

Queueing it by hand, a push, or setting the loop's goal again lets the loop go on.

### Questions

What only a person can settle is kept on the loop (`question`, on the
session's `loop`) until it is settled, and not only sent as a notification,
which nobody sees with no client connected. The panel shows it on the loop,
and a session whose agent runs counts as one that needs you in every list.

| Question | Settled by |
|---|---|
| A reviewer has not reviewed for `escalate_minutes` | the review, or new work on the PR |
| Nobody is asked to review | someone (or a team) being asked, an approval |
| The PR stays out of the merge queue | it is back in, a push, or the goal set again |
| The loop spent its nudges | the PR merged or closed |
| The PR was closed without merging | it is reopened or merged |

The last two are on a loop that has ended. They are checked every five
minutes, and **Got it** (`loop_set` with no goal) takes them off too, as does
starting a new loop.

### Config

```jsonc
"automations": {
  "loops": {
    "enabled": true,
    "default_goal": "merged",         // what `--goal on` and a loop set without a goal mean
    "stall_minutes": 20,
    "max_nudges": 8,
    "merge": {
      "method": "squash",             // squash | merge | rebase
      "reviewers": ["alice", "bob"],  // asked in turn; empty asks nobody, and tells you
      "remind_minutes": 60,
      "escalate_minutes": 240,
      "wait_for_ci_before_review": true
    }
  }
}
```

Loops run inside the supervisor loop. Their state is kept in
`automations_state.json` (`loops`), along with the 30 most recent loops that
ended and any with a question open. The `loop_status` and `supervisor_status` actions list them.

## Orchestrator

One agent session per machine that sees every other session and, as far as
its autonomy allows, steers them: the place to ask what is going on and to
tell work to start or change, from the desk or the phone. It is the
built-in [resident](residents.md): a face in the row above the sidebar's
lists, which starts it when it is not running, never a card in them. Open it
there, from Settings → Automations → Orchestrator → **Open**, or with
`okena orchestrator`. The daemon remembers its session in
`automations_state.json`: opening it again hands back the open one (resuming
its agent if it was stopped), and a closed one is replaced by a new session.
It is a session like any other, so it shows on every client and survives a
restart.

When opened it first runs `okena setup status`. On a machine not set up it
says what is missing and offers the `setup-okena` skill, which the daemon
installs on every start ([devbox](devbox.md#the-short-way-setup-okena)); it
runs that skill too when asked to set okena up, add a repository or connect
the task tracker.

```jsonc
"automations": {
  "orchestrator": {
    "enabled": true,
    "mode": "act",              // observe | nudge | act
    "self_promote": true,       // an agent may take the orchestrator role itself
    "remote_access": "observe", // off | observe | nudge | act (what other machines' agents may do here)
    "model": "fable",           // optional; else the agent CLI's default
    "agent_command": null,      // optional; else harness.agent_command, else claude
    "project": ""               // where its session runs; empty: the first git checkout that is not a worktree or the home folder
  }
}
```

Its tools come from okena's MCP (`okena mcp`). Each call carries the
caller's terminal, and the daemon checks the caller before doing anything:
the orchestrator session gets the tools its mode allows, every other session
the read tools and `okena_start_session` (and see below for the sessions it started). A refused call does nothing and says which mode it
needs. The mode is the daemon's to enforce, not the prompt's.

| Mode | Tools |
|---|---|
| `observe` | `okena_list_sessions { include_closed?, mine?, finished?, machine? }` (id, name, project, machine, branch, task, activity, reported state and question, PRs, loop, who started it, whether it is `finished` and why, the [OpenSpec change](specs.md#spec-work) it is on; `mine` keeps the caller's own sessions; `machine` is a connected machine's name or `"all"`), `okena_read_session { session, lines?, machine? }` (the same, plus path, worktrees, suggestions, its pending wake and the last lines of its agent's screen) |
| `nudge` | the above, `okena_message_session { session, text, machine? }`, `okena_start_agent { session, machine? }` (resumes a stopped agent in its same pane and conversation via `AgentRestart`; no-op if already running), `okena_settle_session { session, settle? }` (out of the person's "Needs you", `AgentSettle`), `okena_wake_me { in_minutes \| at, reason }`, `okena_notify { title?, text }` |
| `act` | the above, `okena_answer_question { session, answer, machine? }` (only to a session waiting on a question), `okena_stop_session { close?, remove_worktrees? }` (with `close`, as `okena_close_sessions` closes one), `okena_close_sessions { sessions \| which: finished, remove_worktrees? }`, `okena_start_session { project, goal, branch?, name?, model? }` (with `branch`, on a new worktree of it); the new session is listed under the session that started it, `okena_loop_session { session, goal: reviewed \| merged \| off, machine? }` |

Any session, whatever the mode, may also use `okena_message_session`,
`okena_start_agent`, `okena_answer_question`, `okena_settle_session`,
`okena_loop_session`, `okena_stop_session` and `okena_close_sessions` on the
sessions it started, and on theirs (by `started_by`, as the agents list nests
them): a parent steers and cleans up the agents it started with
`okena_start_work` or `okena_start_session`. Any session may start one with
`okena_start_session`, for work that has no task; it is listed under its
starter. The orchestrator still needs `act` for that, and in a lower mode
keeps the same reach over its own.

### The orchestrator role

Any agent can be an orchestrator of its own agents
([ADR-0018](../decisions/0018-orchestrator-is-a-role.md)). The role is on its
session (`AgentSessionState::orchestrator`), shown by the network icon in the
sidebar and on a spec's page, and adds `okena_wake_me` and `okena_notify` to
the tools above. It reaches the agents under the session
and no others, in every mode.

- **A person** gives or takes it: **Make orchestrator** / **Make a plain
  agent** in the agent's menu (`AgentSetOrchestrator { project_id, on }`).
- **The agent** takes it with `okena_become_orchestrator`, or by starting an
  agent (`okena_start_session`, `okena_start_work`). It does not get it when a
  person made it a plain agent, or when `self_promote` is `false` (Settings →
  Automations → **Agents may become orchestrators**); it may still use
  `okena_start_session`, as any session may. One a person made plain may not
  start work on tickets.
- The **builder** of a spec or project is an orchestrator with
  `builds: "change:<id>"` or `"project:<id>"` ([builds](#builds)).

**Sessions on other machines.** The daemon talks directly to other daemons
through the saved remote connections (`remote_connections`, the same connections
[handover](handover.md) uses), so it works even with the desktop closed. A
machine shared through this one's relay (a laptop shared through a devbox) gets
such a connection by itself ([calling back](remote.md#calling-back)), so the
devbox's agents reach the laptop's sessions as the laptop's reach the devbox's.
A `machine` argument takes a machine's full host name or its short one.

- `okena_list_sessions { machine: "all" }` (or a machine's name) queries every
  connected machine in parallel with a short per-machine timeout. Unreachable or
  older daemons never fail the reply: `machines: [{ name, reachable, error? }]`
  reports every machine tried.
- `okena_read_session`, `okena_message_session`, `okena_start_agent`,
  `okena_answer_question` and `okena_loop_session` look up a session locally
  first and, when not found here, on every connected machine (or directly on
  `machine` when given). A match on more than one machine is refused listing
  every match; when nothing matches and the argument is a ticket claimed on an
  unconnected machine, the error says which machine holds the claim.
- The receiving machine decides what other machines' agents may do to it through
  `automations.orchestrator.remote_access` (Settings → Automations →
  Orchestrator → **From other machines**): `off`, `observe` (default: list and
  read only), `nudge` (plus message and `okena_start_agent`) or `act` (plus
  answer and loop). Starting new sessions, stopping and closing remain
  local-only.
- A builder may steer only sessions working on tickets of its own build — enforced on the receiving machine as well as locally. Messages and
  answers delivered from another machine are prefixed `[from <agent> on <machine>]`.

**Finished sessions and closing them.** A session is *finished*
(`okena_state::session_cleanup::finished`) when its agent reported `done`,
or when every pull request it opened (at least one) is merged or closed
while its agent is not working; one working, asking, blocked or in an
unknown state never is. `okena_close_sessions` closes the sessions named, or
with `which: finished` every finished one under the caller, each on its own:
the reply has one entry per session with `result` `closed`,
`already_closed` (not an error, so a cleanup can be repeated), `refused`
(not the caller's, and the caller is not the orchestrator in `act`) or
`failed`. Each closed session goes to the Agents history (`AgentClose`), and
unless `remove_worktrees: false` each worktree only the closing sessions
worked in (`session_cleanup::removable_checkouts`: the checkout it runs in,
its `worktree_ids` and its tasks' worktrees, none for a coordinator with
`repo_ids`, none another open session works in) is removed with
`remove_worktree_project` when that loses nothing
(`session_cleanup::safe_to_remove`): no uncommitted changes, and nothing
unpushed, or, with its remote branch gone, a merged pull request of its
branch. A checkout that would lose work is kept and listed in
`worktrees_kept` with the reason. The person's **Close** on a group's
Finished section in the sidebar sends `AgentCloseSessions`, which the
supervisor loop answers with the same close, without the ownership check.

A session is named by its id, its name, its task key or a branch it pushed.
No tool acts on the caller's own session.

**Wakes.** A session only runs during a turn, so `okena_wake_me` is how the
orchestrator watches anything. One wake per session: a new one replaces the
old. Each minute the supervisor loop sends every due wake whose session is
idle at its prompt, through the `orchestrator-wake` partial
(`[okena] Wake: <reason>`); a session still working gets it on a later
minute, and a closed one loses it. A wake is taken out before it is sent, so
a failed delivery is not repeated. Wakes are kept in
`automations_state.json` and survive a restart.

**Notifications.** `okena_notify` shows a notification on every connected
client.

**Its brief** is the `orchestrator` flow ([knowledge.md](knowledge.md#flows)),
overridable from a knowledge store like any other: answer first and briefly,
name sessions by ticket or branch and project, start real sessions rather than
subagents, say what a refused tool would have done, and watch with
`okena_wake_me`. It is told the mode when it starts; a mode changed later is
enforced at once but only learned by the agent when a tool is refused.

## Fleet curator

One agent session per machine that sorts every agent session of the active
space, on every machine, into the topics and areas the Fleet view draws
([fleet.md](fleet.md#the-fleet-curator)). The Fleet view asks for a sort
(`fleet_sort`, with a snapshot of the sessions) when what they are on
changed; the daemon starts the curator if it is not open, and tells it
through the `fleet-sort` partial once its agent is idle, checked each minute.
The session and
its last map are kept in `automations_state.json` (`fleet`), like the
orchestrator's.

```jsonc
"automations": {
  "fleet_curator": {
    "enabled": true,
    "model": null,            // optional; else the flow's (sonnet)
    "agent_command": null,    // optional; else harness.agent_command, else claude
    "project": "",            // where its session runs; empty: as the orchestrator's
    "min_minutes": 5          // the least time between two asks the view makes on its own
  }
}
```

Its tools, from `okena mcp`, answer only its own terminal:
`okena_fleet_snapshot` (the last snapshot, its last map, and why it was
asked) and `okena_fleet_publish { headline?, areas, topics }`. A map that
does not validate is refused whole and says why; a session no longer in the
snapshot is dropped from its topic (`dropped` in the reply). Its brief is the
`fleet-curator` flow ([knowledge.md](knowledge.md#flows)).

## Software factory

A way of working that is off until you turn it on, for each machine: **Settings
→ Automations → Software factory** (`automations.factory.enabled`, default
`false`). See [ADR-0019](../decisions/0019-software-factory-is-opt-in.md).

| | Off | On |
|---|---|---|
| The view under Home | [Fleet](fleet.md): the canvas of topics | [Factory](fleet.md#the-factory): lines with their specs, and threads |
| A project's studio | Its board and canvas | The [spec's page](agent-studio.md#spec-page) first |
| Building a project | A [project run](#project-runs): okena starts each ticket | A [build](#builds): its builder decides what starts |
| Orchestrators | The machine's own, and a run's lead | Any agent can have [the role](#the-orchestrator-role) |
| Spec owners, [revisions](#revisions), lines, notes between agents | None | Yes |
| Agent marks in the sidebar | None | Spec, builder, orchestrator, worker |
| Agents of one spec in the sidebar | Under the earliest of them | The spec agent and the builder (or the lead of an older run) side by side in one box, the spec agent first; the rest under the agent that started them, else under the builder when they have a ticket and the spec agent when not |

The daemon decides. While it is off `FactoryCall::Get` answers `null`, every
other factory call and tool is refused, and `okena mcp` does not list the
factory's tools (an agent sees a change after a restart). Clients show the
factory's views for a machine only when it answered with a state; the views
over every machine follow this one.

Turning it off loses nothing: the lines, owners and revisions move to
`factory_off` in `automations_state.json` and are back when it is on again. A
build that was running waits: its agents and pull requests are still followed,
but only the project page starts its tickets.

An okena from before the factory (0.33.0 and older) cannot read a
`workspace.json` that holds a spec owner's session. Going back to one, use the
backup of that file from before.

## Builds

A build is what okena follows for the **builder** of a spec or a Linear
project: the project's tickets, the agents on them, their pull requests, QA
and the closing of the spec. The builder is an [orchestrator](#the-orchestrator-role)
and decides what starts; okena says what can start, refuses what cannot, and
carries each pull request to its goal with a [loop](#loops). In code a build
is a `ProjectRun`.

**Opening the builder.** **Start** on the builder of a
[spec's page](agent-studio.md#spec-page), or **Start an orchestrator** on a
project in the Tasks view, sends `FactoryCall::BuilderOpen { ask }`:

| `ask` | Means |
|---|---|
| `change`, `root` | The OpenSpec change, and its spec origin when known |
| `project` | The Linear project (`provider`, `id`, `name`, `url`); left out, the one the agents on the change name |
| `repo` | Where to build; left out, the repository most agents on the work have or work in, else the spec's own, `tickets.projects` for `*`, or the only one there is |
| `session` | An open agent to make the builder, in place of any other |

It replies `{ project_id, started, note }`. There is one builder per change
or project: an open one is handed back (its agent resumed), and a second is
not started. A new one is a session `Builder: <project>` in the repository's
main checkout, with the `builder` flow as its brief. The other open agents on
the work are nested under it, each once, so one a person moves out stays out;
the spec's own agent is nested under nobody.

A builder opened before the work has a Linear project has no build yet: it
gets one when `okena_build_status` finds the project its change names. A
build needs `automations.loops.enabled`; when it cannot be opened the builder
is there all the same and `note` says why. Builds are kept in
`automations_state.json` (`runs`, the last ten finished ones too).

**The builder's tools** (refused to any other session):

| Tool | Does |
|---|---|
| `okena_build_status` | Reads the project now: each ticket with its phase, blockers and what can start, the agents, QA |
| `okena_build_start { ticket }` | Starts an agent on a ticket, or QA on the Verify ticket. Refused while the build is paused, the ticket is blocked, claimed elsewhere, waits on a wireframe or a revision, or `max_parallel` agents are at work |
| `okena_build_close` | Has the spec closed, once QA passed |

A person has the same on the spec's page (**Start**, **Run QA**, **Close the
spec**); their Start ignores blockers and the limit.

Each minute, and right after any control, an active run:

0. **Keeps its builder.** After any minute in which something happened the
   builder is told (`builder-update`), once per event: what can start
   ("Can start: …"), an agent that started, asked, failed or finished, that QA
   can start, that the spec can be closed. When it is asking the person
   something, the message waits. When the build is stopped, done or failed it
   is told to write a summary (`builder-end`) and stays open. A builder that
   was closed, or made a plain agent, is not replaced by itself: nothing new
   starts until one is opened.
1. **Reads the project** — its tickets (`task_group_detail`), their blocked-by
   relations (`group_blockers`: Linear's `inverseRelations` of type `blocks`,
   one request) and the Verify ticket's sub-issues.
   - A ticket new to the run is the **Verify** ticket (its title starts with
     "Verify", or it has a `verify` / `*:verify` label), a **fix** when QA has
     already failed, else a **build** ticket.
   - A ticket closed in Linear is done (or skipped when canceled), whatever
     the run thought.
   - An open session on this machine already working on a build or fix ticket
     nobody was started for **keeps it** (`decide::adopt`): the run follows it
     and starts no second agent, sets no loop on it, and nests it under the
     builder unless another session started it. When it closes before the ticket
     is done, the ticket waits for its turn again. The builder's brief lists the
     agents that were on the work before it (`builder-others`).
   - The builder is linked to the build's change and Linear project, so the agents
     it starts are [on the same work](fleet.md#agents-on-the-same-work).
2. **Follows each started ticket** through its session:
   - the loop's `merged`, or `done` for `reviewed`, makes it **done**;
   - a failed loop, a session closed before the goal, or a deleted session
     makes it **failed**;
   - with no loop, the agent reporting `done` is enough.

   The outcome is written to the ticket: `<prefix>:done` / `:failed` in
   place of the claim label, and a comment.
3. **Starts what was asked for**, while it is running, and says what else
   could start.
   - A build or fix ticket waits until every blocker in the run is done or
     skipped, and every blocker outside the run is closed.
   - What can start is told in key order, up to `max_parallel` working at
     once.
   - While the run's change wants a [wireframe](wireframes.md#spec-work-and-builds)
     nobody approved yet — a session on the change reported
     `wireframe: true`, or the run's spec sets `"wireframe": true` — no
     queued ticket starts but those marked **Start now**. The reason is on
     the run (`wireframe_gate`, "waiting on wireframe review: …") and in
     its events, checked each minute.
   - A ticket carrying `<prefix>:running` that the run did not start is
     [claimed](#ticket-claims) elsewhere (another machine, a session
     started by hand, or cmd-twr). It reads `elsewhere` with the reason `claimed
     elsewhere` and is followed by its state only; once the claim goes
     without the ticket being closed, it waits for its turn again.
   - A start is `task_start_work` in the run's repository, as an
     automation's start, with the run's agent and model and the
     `build-note` partial as the note (the project, its change, the
     goal, every note added so far). The start claims the ticket (label and
     a comment naming the run); a start refused for a claim leaves the
     ticket `elsewhere` rather than failed. An automation's start (the run's,
     or cmd-twr's, `claim: "automation"` or `"keep"`) is all or
     nothing: it always launches an agent (the one asked for, else the
     default; none refuses it before anything is cut), a start that cannot
     bring its agent up takes back the worktree and branch it made, and a
     reply with no agent session fails the ticket at once with the reason.
     It works in the worktree an earlier start of the same ticket left —
     okena's worktree of the repository on the ticket's branch, such as one a
     failed attempt or a person's agentless start cut — unless a session is
     open in it, which refuses the start; a branch kept from a removed
     worktree is checked out again. A person's start is unchanged: "no
     agent" cuts the worktree only, and a branch already checked out is an
     error. The ticket's loop is then set on
     the goal, and the ticket moves to In Progress.
   - Every worker, QA agent and fix is nested under the **builder**
     (`agent_set_started_by`), so the build is one group in the Agents list.
4. **Runs QA when asked**, once every build ticket is done or skipped: the
   Verify ticket's agent starts with the `project-verify` flow as its brief. The
   Verify ticket is the run's own: its start neither checks nor claims it
   (`claim: "keep"`). The run also starts a test environment for that
   session.
   - The agent tests the base branch with the test-plan tools, files a fix
     ticket under the Verify ticket for each failure, and records a verdict
     (`okena_test_run_finish`).
   - The steps come from the change's
     [`verification.md`](specs.md#how-a-change-is-verified) when it has one.
     The agent never passes a step marked `By: person`: it records it
     `skipped` ("left to a person").
   - **Passed** means every step passed except those left to a person. It
     lets the change be [closed](#closing-the-change) when there is one, and
     else ends the build as done. With no step left to a person the agent also moves the
     Verify ticket to Done; with one left it leaves the ticket open and lists
     those steps on it. A pass is therefore not an acceptance: the person
     accepts on the archive PR. Closing the Verify ticket by hand counts as a
     pass.
   - **Failed** waits for the agent's fix tickets, which the builder starts.
     When none comes within two minutes, the run files one itself with the
     failed steps. Once the fixes are done, the QA session is told to test
     again (`project-verify-again`), or a new one starts when it was closed.
   - After `max_qa_rounds` failed rounds the run fails. A QA session that
     ends with no verdict stops QA until **Retry QA**.
5. With no Verify ticket, the run is done when every build ticket is, and its
   change is left open.

### Closing the change

A build whose spec has a `change` has it closed once QA passed and the builder
or the person asked for it, before it ends.
When the change's [spec owner](specs.md#the-spec-owner) is open, the
`spec-close` brief is sent to it (`spec-owner-close`) and `session` below is
the owner's. While the owner asks you something the run waits with it. When
none is open, or its agent cannot be reached, the run starts one more agent: a session `Close <change>` on the `spec-close` flow, with the run's
agent and model, in the repository's main checkout. The brief has it cut its
own worktree from the base branch, so neither that checkout nor QA's leftovers
get into the pull request. It is told QA's steps with their outcomes and
evidence. It is not nested under the builder: the person answers it.

The agent works on the branch `spec/<change>-archive`. It runs
`/build <change> close` when the repository has a `/build` skill (and
`/build <change> accept` once the person accepts), else archives with the `openspec` CLI, and stops when the change is
already archived or has an open archive PR. It writes each step's result into
`verification.md`, opens the archive PR as a **draft** listing every step with
its evidence and what is not proven, and reports phase `testing` and
`ready_for_review`. The person accepts by marking the PR ready or telling the
agent; only then does it request one reviewer and turn on auto-merge. okena
does not watch the PR for that: an agent that is idle learns of a PR marked
ready the next time it is messaged.

After a [revision](#revisions) made a close-out void (`close.before` is the
session that did it) the brief starts with `spec-close-again`: update the
archive pull request that is open, back to draft, instead of stopping at it. It
goes to the owner, else to that session while it is open, else to a new agent.

It is tried once, kept on the run as `close` (`phase`, `session`, `reason`):

| `phase` | Means |
|---|---|
| `waiting` | QA has not passed, or the run has no change. Not written to the file. |
| `starting` | Saved before the start is sent. Found again after a restart it becomes `failed`, since that agent may be running: it is never started twice. |
| `started` | The agent was started, or the spec owner told (`session`). The run ends as done on its next tick and does not follow it further. |
| `failed` | It could not be started (`reason`). The run still ends as done; its last event, a warning toast and its attention line say the change was not closed. |

A paused run closes its change once resumed. A run that finished before this
existed is not reopened to close its change.

Controls (`ActionRequest::ProjectRunControl { run_id, control }`):

| Control | Effect |
|---|---|
| `pause` / `resume` | Stop or go on starting tickets. Running agents carry on. Resume also reopens a stopped or failed run. |
| `stop` | End the run. Its agents and loops are left as they are; its builder is told to summarise and stays open. |
| `set_parallel` | Change how many work at once (1–12). |
| `retry` / `skip` / `start_now` | Per ticket: start a failed one again with a new agent (no limit on attempts; it works in the worktree a failed attempt left), leave one out (it unblocks what it blocks), or start one now, past its blockers and the limit. `start_now` on the Verify ticket starts QA. |
| `close` | Close the spec, once QA passed. |
| `note` | A line every worker started from now on is told. |
| `message` | Send text to the agent on a ticket (`agent_send_instruction`). |
| `retry_qa` | Run QA again after it stopped or gave up, with one more round when the limit was reached. |

`ActionRequest::ProjectRunStatus { group_id }` lists the runs, active first,
from a snapshot the loop publishes on every save, so it answers at once even
while a minute is busy. `supervisor_status` shows them under `runs`.

## Project runs

While the [software factory](#software-factory) is off, a project is built by
a **project run** in place of a [build](#builds). Both are a `ProjectRun`; a
build has `led: true`. A run keeps the kind it was started as when the factory
is turned on or off.

A project run builds a whole Linear project with agents: each ticket in
blocked-by order, up to N at a time, each carried by a [loop](#loops) to its
PR goal, then QA on the Verify ticket. Code dispatches; agents only build,
test and file fixes. Start one from the **Run** tab of a project in the Tasks
view (`docs/reference/specs.md#a-linear-project-in-the-tasks-view`) and watch
or steer it there or in the project studio
(`docs/reference/agent-studio.md#project-studio`).

```jsonc
// ActionRequest::ProjectRunStart { spec }
{
  "provider": "linear",          // the task connection; a name this machine lacks falls back to its Linear one
  "group_id": "<project id>",
  "repo": "",                    // the repository's project; empty: tickets.projects by the tickets' team (refused when the project has no tickets yet)
  "max_parallel": 3,             // 1..12
  "goal": "merged",              // or "reviewed"
  "agent_command": "claude",     // null: this machine's default; neither refuses the start
  "model": null,
  "verify": null,                // the Verify ticket's key; null: told apart by title or label
  "max_qa_rounds": 3,
  "wireframe": false             // hold build tickets until a wireframe of the change is approved
}
```

A project with no tickets runs too: its lead is briefed to break the project
down (`project-run-lead-empty`, with the project's write-up) and files the
tickets in the project with `okena_create_task`; the run reads them the next
minute and builds them like any others. Until then the run has nothing to
start and does not end.

Starting needs `automations.loops.enabled`, no
other active run on the same project, and an agent: the spec's
`agent_command`, else `settings.harness.agent_command`. With neither the start
is refused ("pick an agent for the run, or set a default agent in Settings ›
Harness"); a run never starts workers with no agent. The agent it resolved is
kept on the run (`spec.agent_command`), so a later change to the default does
not change who builds it. A run kept from before this rule resolves its agent
the same way at its next start of anything, and fails that ticket with the
same message when there is none. A run is kept in
`automations_state.json` (`runs`, the last ten finished ones too) and goes on
after a restart.

Each minute, and right after any control, an active run:

0. **Keeps its lead.** A run opens one lead session of its own before it
   starts anything: an orchestrator scoped to this run, in the repository's
   main checkout (no worktree), named `Run: <project>`, with the run's agent
   and model, `AgentPurpose::Automation { job: "project-run:<run id>" }` (not
   the machine's orchestrator, which stays its own) and the
   `project-run-lead` flow as its brief. It is told the run, its tickets and
   their order, and that okena dispatches: its job is to watch the workers,
   answer and unblock them, steer them and keep the person told, and to start
   no worker itself. With `automations.orchestrator.enabled` its tool calls
   are held to the orchestrator's mode, as the orchestrator's are; otherwise
   it has the read tools and the parent's tools over the agents nested under
   it (above).
   After any minute in which events were logged it is sent them
   (`project-run-lead-update`); when the run is stopped, done or failed it is
   told to write the person a summary (`project-run-lead-end`) and is left
   open. Opening it nests the run's sessions still open under it, so a run
   kept from before leads gets one too (`ProjectRun::lead_opened`). A lead
   that cannot be opened is retried each minute (`last_error`), and workers
   meanwhile nest under the first of them, as before. A lead a person closed
   is not opened again: the run goes on, driven by the daemon, and agents it
   starts after that nest under nothing.
1. **Reads the project** — its tickets (`task_group_detail`), their blocked-by
   relations (`group_blockers`: Linear's `inverseRelations` of type `blocks`,
   one request) and the Verify ticket's sub-issues.
   - A ticket new to the run is the **Verify** ticket (its title starts with
     "Verify", or it has a `verify` / `*:verify` label), a **fix** when QA has
     already failed, else a **build** ticket.
   - A ticket closed in Linear is done (or skipped when canceled), whatever
     the run thought.
2. **Follows each started ticket** through its session:
   - the loop's `merged`, or `done` for `reviewed`, makes it **done**;
   - a failed loop, a session closed before the goal, or a deleted session
     makes it **failed**;
   - with no loop, the agent reporting `done` is enough.

   The outcome is written to the ticket: `<prefix>:done` / `:failed` in
   place of the claim label, and a comment.
3. **Starts what is ready**, while it is running.
   - A build or fix ticket waits until every blocker in the run is done or
     skipped, and every blocker outside the run is closed.
   - Tickets marked **Start now** go first and ignore both the blockers and
     the cap; the rest go in key order, up to `max_parallel` working at once.
   - While the run's change wants a [wireframe](wireframes.md#spec-work-and-project-runs)
     nobody approved yet — a session on the change reported
     `wireframe: true`, or the run's spec sets `"wireframe": true` — no
     queued ticket starts but those marked **Start now**. The reason is on
     the run (`wireframe_gate`, "waiting on wireframe review: …") and in
     its events, checked each minute.
   - A ticket carrying `<prefix>:running` that the run did not start is
     [claimed](#ticket-claims) elsewhere (another machine, a session
     started by hand, or cmd-twr). It reads `elsewhere` with the reason `claimed
     elsewhere` and is followed by its state only; once the claim goes
     without the ticket being closed, it waits for its turn again.
   - A start is `task_start_work` in the run's repository, as an
     automation's start, with the run's agent and model and the
     `project-run-note` partial as the note (the project, its change, the
     goal, every note added so far). The start claims the ticket (label and
     a comment naming the run); a start refused for a claim leaves the
     ticket `elsewhere` rather than failed. An automation's start (the run's,
     or cmd-twr's, `claim: "automation"` or `"keep"`) is all or
     nothing: it always launches an agent (the one asked for, else the
     default; none refuses it before anything is cut), a start that cannot
     bring its agent up takes back the worktree and branch it made, and a
     reply with no agent session fails the ticket at once with the reason.
     It works in the worktree an earlier start of the same ticket left —
     okena's worktree of the repository on the ticket's branch, such as one a
     failed attempt or a person's agentless start cut — unless a session is
     open in it, which refuses the start; a branch kept from a removed
     worktree is checked out again. A person's start is unchanged: "no
     agent" cuts the worktree only, and a branch already checked out is an
     error. The ticket's loop is then set on
     the goal, and the ticket moves to In Progress.
   - Every worker, QA agent and fix is nested under the run's **lead**
     (`agent_set_started_by`), so the run is one group in the Agents list:
     the lead with its workers.
4. **Runs QA last.** When every build ticket is done or skipped, the Verify
   ticket's agent starts with the `project-verify` flow as its brief. The
   Verify ticket is the run's own: its start neither checks nor claims it
   (`claim: "keep"`). The run also starts a test environment for that
   session.
   - The agent tests the base branch with the test-plan tools, files a fix
     ticket under the Verify ticket for each failure, and records a verdict
     (`okena_test_run_finish`).
   - The steps come from the change's
     [`verification.md`](specs.md#how-a-change-is-verified) when it has one.
     The agent never passes a step marked `By: person`: it records it
     `skipped` ("left to a person").
   - **Passed** means every step passed except those left to a person. It
     [closes the change](#closing-the-change) when the run has one, then ends
     the run as done. With no step left to a person the agent also moves the
     Verify ticket to Done; with one left it leaves the ticket open and lists
     those steps on it. A pass is therefore not an acceptance: the person
     accepts on the archive PR. Closing the Verify ticket by hand counts as a
     pass.
   - **Failed** waits for the agent's fix tickets, which the run dispatches.
     When none comes within two minutes, the run files one itself with the
     failed steps. Once the fixes are done, the QA session is told to test
     again (`project-verify-again`), or a new one starts when it was closed.
   - After `max_qa_rounds` failed rounds the run fails. A QA session that
     ends with no verdict stops QA until **Retry QA**.
5. With no Verify ticket, the run is done when every build ticket is, and its
   change is left open.

## Revisions

A revision is a numbered change of a spec that a person agreed to
(`okena_core::factory::Revision`). okena brings it to every ticket it affects
and keeps track of who confirmed
([ADR-0017](../decisions/0017-code-delivers-spec-revisions.md)). The decisions
are `okena_automations::revisions`; the I/O is the daemon's
`automations/revisions.rs`.

1. **Proposed.** The spec's owner calls `okena_propose_revision` with a
   summary, the lines that changed and one part per affected ticket. Only the
   session kept as the change's owner may, for the change it names now. Each
   ticket must be in the change's run, once, and not skipped or cancelled. The
   effect is corrected to where the ticket is, and the reply
   says so (`corrected`). A new proposal replaces the open one under a new
   number. You get a notification; no agent hears of it.
2. **Agreed or rejected** (`FactoryCall::RevisionDecide`). A rejection is told
   to the owner. Agreeing looks at the tickets again, since they may have
   moved, and delivery starts right after the answer.

| Where the ticket is | Effect | What okena does | Confirmed when |
|---|---|---|---|
| An agent is on it | `steer` | Holds its merge, then messages the agent (`revision-steer`) | It calls `okena_ack_revision` and its pull request has a new commit since it was told, or it passes `no_change` |
| Not started, failed, or QA's ticket | `rebrief` | Adds a "Revision N" section to the ticket. The ticket does not start before that | It is rewritten |
| Finished | `follow_up` | Files a ticket under it, in the run | It is filed (`note` is its key) |
| No longer needed (the owner says) | `drop` | Asks you. Yes stops its agent and loop, leaves it out of the run and cancels it; no keeps it | You answer |

A ticket skipped, cancelled or dropped before its part is through needs nothing
more: the part is confirmed ("its ticket was left out"), never filed again.

A spec is its origin and its change: two repositories may each have a change of
one name. A run keeps the origin its repository holds the change in
(`ProjectRun::spec_root`), looked up when it starts and at each proposal; one
without it goes by the change's name. Revision numbers count on across origins,
since an id names the change only.

A ticket worked on outside the run is rewritten and then shown to you, since
okena cannot reach that agent. An agent started on a ticket after the
agreement has the ticket's agreed revisions in its brief (`revision-brief`).

**Silence and trouble.** Each minute okena looks at every part that is not
through:

- An agent idle for 10 minutes without an answer is reminded
  (`revision-nudge`), at most twice. After that the part needs you. An agent
  started before okena had `okena_ack_revision` cannot answer until it is
  restarted; the messages ask it to say so, and the part's note names it.
- An agent that confirmed is held until its pull request's head differs from
  the one it had when it was told (`RevisionPart::told_head`). It is reminded
  the same way (`revision-nudge-push`). With no pull request then, its word
  counts.
- An agent that asks you something is never typed at: the part stays `waiting`
  with its merge held, and is sent once you answered. The same goes for a
  withdrawal, a rejection and what the lead is told; those are kept in
  `automations_state.json` (`held_messages`) until the session asks nothing.
- An objection holds the merge, and is shown to you and to the run's lead. It
  stays until you settle it. An agent briefed with the revision may object too.
- A worker that failed or was closed turns its part into a `rebrief`; one
  whose pull request merged anyway turns it into a `follow_up`.
- A message or a new ticket is saved as begun before it is sent. One that a
  restart cut off needs you ("may not have been delivered"); okena never
  sends it twice by itself.

For a part that needs you, `RevisionPartAnswer` with yes sends it again, by
where the ticket is then, and with no takes it as confirmed. An agent started
before you had it sent again is told, even when its brief had the revision.

**What waits meanwhile.**

- A part that is not through holds its ticket's merge, whatever it asks: a drop
  you have not answered and an objection too. Only the session that works on
  the ticket is held, not a coordinator or a helper linked to it.
- The worker's [loop](#loops) does not arm auto-merge, disarms one that is
  armed, whoever armed it, and does not end as reviewed. After the
  confirmation a `merged` loop arms it again on its next minute. A `reviewed`
  loop does not, so auto-merge you had turned on yourself stays off.
- Without a running loop (stopped, or loops turned off) okena reads the pull
  request itself each minute and turns its auto-merge off. Nothing turns it on
  again afterwards. When that fails the part needs you ("okena cannot hold its
  pull request"); sent again, it goes out all the same.
- The run starts no QA, no close-out and does not end while a part is not
  through or a follow-up is not built (`ProjectRun::revision_hold`). A QA
  round that was testing, or had passed, does not count, not against
  `max_qa_rounds` either: QA runs again afterwards, and a run that was done
  goes on. An archive pull request from before has its auto-merge turned off,
  and is [updated](#closing-the-change) after the next pass.

**The run's lead** is told of each revision once (`revision-builder`), and
again when a worker objects or stays silent (`revision-builder-part`).

**Taking it back** (`RevisionWithdraw`) lets the merges go, tells the workers
it reached and the lead, notes it in the tickets that were rewritten, and
cancels follow-ups nobody started. Tickets that were dropped stay dropped.

Revisions are in `automations_state.json` (`factory.revisions`), the newest 50
of each change.

## CLI

- `okena project loop <session> [--goal reviewed|merged|on|off]`: loop a session, change its goal or stop it. Without `--goal` it shows the session's loops.
- `okena orchestrator [open]`: start this machine's orchestrator, or find the open one; prints its session's id.
- `okena orchestrator status [--json]`: whether it is on, its mode, its session and the pending wakes.

Configuration is `okena settings set automations.<key> <json>` (and
`tickets.<key>`). Arrays are replaced whole.
