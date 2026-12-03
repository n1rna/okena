# Automations

The daemon starts agents on its own: on a schedule, when a GitHub workflow run
finishes, or when a Linear ticket gets a label. It also approves trusted
authors' PRs and posts to Slack. Everything is configured under `automations`
in `settings.json` and runs in the daemon, so it keeps going with no client
connected. On a devbox that is the point: the laptop sleeps, the devbox does
not.

Code: the pure part (config, cron, run matching, decisions, state) is
`crates/okena-automations`; the loop doing the I/O is
`crates/okena-daemon-core/src/automations/`.

## How it runs

One loop wakes a second past every minute boundary. It reads
`settings.automations`; with `enabled: false` it does nothing. It starts and
tells agents through the same actions a client sends (`agent_start_session`,
`task_start_work`, `agent_send_instruction`, `agent_close`), over the daemon's
own bridge, so a session it starts is like one you started: it shows in the
sidebar and the Agents list, with hooks, resume and status.

What it remembers between minutes and restarts is
`<profile>/automations_state.json`: each job's open sessions, recent runs,
held firing and the GitHub runs it has seen, and the intake's ledger. Minutes
that pass while the daemon is down are not replayed.

## Jobs

```jsonc
"automations": {
  "jobs": [
    {
      "name": "Staging QA",
      "project": "nance",            // id, name or path of a project on this daemon
      "trigger": {
        "kind": "github_runs",
        "repo": "",                  // owner/name; empty reads the project's origin
        "poll_minutes": 2,
        "watches": [
          { "workflow": "main.yml", "branch": "main", "conclusions": ["success"],
            "require_jobs": ["release"], "report_jobs": ["e2e-tests"],
            "label": "staging release" }
        ]
      },
      "run": { "kind": "skill", "name": "staging-qa" },
      "on_conflict": "append",
      "append_limit": 8,
      "model": "opus",
      "notify": true
    },
    {
      "name": "Morning triage",
      "project": "nance",
      "trigger": { "kind": "schedule", "cron": "0 9 * * mon-fri", "timezone": "Europe/Amsterdam" },
      "run": { "kind": "prompt", "prompt": "Go through yesterday's Sentry issues and …" }
    }
  ]
}
```

- **`trigger`**
  - `schedule`: a five-field cron expression (`*`, `a-b`, `*/n`, `a-b/n`, lists, month and weekday names, `@daily` and friends; both day fields restricted means either matches). It runs in `timezone` (IANA), else the host's.
  - `github_runs`: polls each watch's newest completed runs through `gh` (ETags, so an unchanged list costs no quota). The first poll only remembers what is there, so adding a job never fires on history. A run fires when its conclusion is listed (empty list: any) and every `require_jobs` job succeeded (`build` also covers matrix children `build / …`). Every new matching run of one poll goes to one firing.
  - `manual`: only `okena automations run`.
- **`run`**: `prompt` (the text), `skill` (`/<name>`), or `command` (the body of the project's `.claude/commands/<name>.md`). A GitHub firing adds a `[github]` block per run: workflow, run number, conclusion, sha, title, branch, the named jobs' outcomes and the run's URL.
- **The session**: a free-form agent session rooted at the project, named after the job, tagged `{"kind": "automation", "job": <id>}`. `agent_command` and `model` override the harness defaults.
- **`on_conflict`**, when a session the job started is still open:
  - `skip` (default): do nothing.
  - `restart`: close it and start afresh.
  - `stack`: start another beside it.
  - `append`: send the firing into the newest session once its agent is idle at its prompt. Until then it is held, and later firings merge into it. After `append_limit` appends (0: no limit) the next firing restarts instead. `append_prompt` replaces the default "continue with the same instructions" text.
- **`notify`**: post to Slack when a run starts.

### Prompts from knowledge

A job's `prompt` and `append_prompt`, and an intake trigger's `note`, are
rendered like a [launch brief](knowledge.md#template-syntax) on the machine the
automation runs on: `{>name}` is the partial `templates/partials/<name>.md`
from the first knowledge root that has it, so a team keeps the prompt in its
knowledge store and the job only names it (`"prompt": "{>morning-brief}"`).
A job's prompt can also use `{job}` and `{project}`; an intake note `{key}`,
`{title}`, `{url}` and `{trigger}`. An empty `append_prompt` sends the
`automation-append` partial. A placeholder or partial that names nothing is
left as written and logged. Write `{{` and `}}` for literal braces.

## Linear label intake

```jsonc
"automations": {
  "intake": {
    "enabled": true,
    "label_prefix": "okena",
    "projects": { "NAN": "nance", "*": "okena" },   // team key → project on this daemon
    "teams": [],                                     // empty: every team
    "require_assigned_to_me": true,
    "interval_seconds": 60,
    "max_concurrent": 3,
    "triggers": [ { "name": "build", "note": "", "model": null } ]
  }
}
```

1. **Pick-up.** Each round polls the task connection (`connection`, else the first Linear one) for open tickets with a trigger label (`okena:build`). With `require_assigned_to_me` it only takes tickets assigned to the connection's own user.
2. **Skipped tickets.** A ticket is skipped when it carries `okena:running`, `okena:done` or `okena:failed`, when the ledger is already working on it, or when its team is not listed. A ticket with two trigger labels gets one comment asking for one.
3. **Starting work.** Oldest change first, while fewer than `max_concurrent` are working, the round does the following:
   - It writes the ledger row.
   - It starts work as the Tasks pane does (`task_start_work`: branch, worktree, agent with the task brief). The trigger's `note` is added to the brief, and a `model:<name>` label on the ticket picks the model. `<name>` goes through `intake.model_aliases` first (`{"fable-5.1": "claude-fable-5-1"}`); a name that is a family and a version (`opus-5`, `sonnet-5`) otherwise runs the family alias (`opus`, `sonnet`), as cmd-twr did.
   - It moves the ticket to In Progress, adds `okena:running` and comments with the branch and machine.
4. **Following the agent.** Later rounds check each agent session and the branch's PR through `gh`.
   - **Done:** the PR merged, the agent reported `done`, the agent reported `ready_for_review` with its PR open, or the session was closed with an open PR. This writes `okena:done` and a comment with the PR.
   - **Failed:** the session was closed without a PR, or the PR was closed unmerged. This writes `okena:failed`.
   - **Deleted session:** the ticket is left as it is.
   - Remove `okena:failed` (or `done`) from a ticket to run it again.

`okena automations intake --dry-run` lists what a round would start without
writing anything.

The intake does not supervise the agent beyond that. There are no nudges and no
check of a "done" claim against review state. The agent reports its own state
through okena's MCP (`docs/reference/agent-status.md`).

## PR auto-approve

```jsonc
"automations": { "auto_approve": { "enabled": true, "authors": ["alice", "bob"] } }
```

About once a minute it looks at the open PRs `gh`'s user is asked to review,
across every repository. It approves, with no comment, those whose author is
listed, that are not drafts, not already approved by that user, and whose
checks rolled up to success. It is off by default, and with no authors it
approves nothing.

## Unattended-box chores

Two settings for a machine nobody watches, both checked each minute:

- **`fable_fallback`** (on by default): when an agent's screen ends on
  Claude's "You've reached your Fable limit" dialog, okena picks its
  "Switch to … and continue" row, so the turn carries on on the other model
  in the same conversation.
- **`main_pull`** (`enabled`, `interval_minutes` 30, `projects`, empty for
  every project that is not a worktree): fetch each project's default branch
  and fast-forward it. A checkout on that branch moves only when its tracked
  files are clean; on another branch, the local default branch is updated in
  place. Nothing is ever merged or rebased.

## Settings → Automations

The Settings page configures one machine at a time: this one, or any
connected remote, picked at the top. It edits that machine's
`settings.automations` (a remote's over its connection), sets the Slack bot
token into that machine's `automations_secrets.json` (write-only: the page
only learns whether it is set), and shows whether GitHub (`gh`), Linear (the
intake's task connection) and Slack (`auth.test`) answer there. Jobs can be
added, edited, run now and deleted; intake and auto-approve have a Dry run.

## Slack

```jsonc
"automations": {
  "slack": {
    "channel": "",               // channel id; empty DMs dm_user
    "dm_user": "you@example.com",// member id or email
    "events": { "job_started": true, "intake_started": true, "intake_finished": true,
                "approved": false, "errors": true }
  }
}
```

The bot token lives in `<profile>/automations_secrets.json` (mode 0600), never
in settings, which every client is sent:

```json
{ "slack_bot_token": "xoxb-…" }
```

The token needs `chat:write`. It also needs `users:read.email` to DM by email,
and `im:write` to open the DM. Posting is outbound only; replies in Slack do
not reach agents yet.

## CLI

- `okena automations status [--json]`: each job with its next run, last outcome and any config problem, then the intake's tickets, auto-approve and Slack.
- `okena automations run <job>`: fire a job now.
- `okena automations intake [--dry-run]`: run an intake round now.
- `okena automations approve [--dry-run]`: run an auto-approve pass now. With `--dry-run` each PR says `would_approve` or why not, and nothing is approved.

Configuration is `okena settings set automations.<key> <json>`. Arrays are
replaced whole, so set `automations.jobs` as the full list.
