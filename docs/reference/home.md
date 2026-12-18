# Home

The first entry of the sidebar's HARNESS nav: one page of what is going on,
across this machine and every connected remote. Read-only apart from
**Run now** on a job; a row opens what it names (an agent's session, a pull
request in the browser).

For the same agents grouped by what they work on, in the active space only,
see [Fleet](fleet.md).

Code: `crates/okena-app/src/views/harness/home_view.rs`; the pull requests
come from `crates/okena-daemon-core/src/automations/my_prs.rs`.

## What it shows

- **Tiles**: agents working, needing you, idle or done; background items;
  jobs; pull requests waiting on your review; your own open pull requests.
- **Needs you**: every live agent session whose state wants attention
  (a question, a permission prompt, ready for review, blocked), on any
  machine and in any space. The state is the daemon's, as in the Agents list.
- **Machines**: per machine (this one, then each connected remote): whether
  its daemon answered, its agents by state with the working ones listed, and
  its orchestrator when one runs. A **Web UI** button on each machine with a
  connection opens that daemon's web client in the browser. It first asks the
  daemon for a pairing code and puts it in the link (`#pair=<code>`), so the
  page signs itself in. A daemon gives a code only to a caller on its own
  machine: the local daemon, and a box reached through an SSH tunnel. Any
  other machine's page opens on its pairing screen unless the browser is
  already paired with it.
- **In the background**, from each machine's `automations_status`: loops in
  flight (goal, phase, who they wait on), sessions a job started that are
  still open, firings held for an idle session, a job's last GitHub poll
  error, and the Linear intake when it is on.
- **Pull requests**, from the local daemon's `gh` (`pull_requests_mine`, one
  GraphQL call): open PRs requesting your review and your own, with checks,
  review decision and draft state. A review request carries what PR
  auto-approve made of it on its last pass (would approve, waiting on
  checks, …), when a machine runs auto-approve.
- **Schedules and jobs**: every automation job on every machine, scheduled
  ones first by next run, with the last run and **Run now**
  (`automations_run` on that machine).

## Freshness

Read when the page is shown, then every 30 s while it is the view on screen;
the pull requests every two minutes. **Refresh** reads everything now.
