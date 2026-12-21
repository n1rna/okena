# Home

The first entry of the sidebar's HARNESS nav: one page of what is going on,
across this machine and every connected remote. Read-only apart from
**Run now** on a job; a row opens what it names (an agent's session, a pull
request in the browser).

For the same agents grouped by what they work on, in the active space only,
see [Fleet](fleet.md).

Code: `crates/okena-app/src/views/harness/home_view.rs`; the pull requests
come from `crates/okena-daemon-core/src/my_prs.rs`.

## What it shows

- **Tiles**: agents working, needing you, idle or done; background items;
  pull requests waiting on your review; your own open pull requests.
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
- **In the background**, from each machine's `supervisor_status`: loops in
  flight (goal, phase, who they wait on).
- **Pull requests**, from the local daemon's `gh` (`pull_requests_mine`, one
  GraphQL call): open PRs requesting your review and your own, with checks,
  review decision and draft state. Schedules and jobs are cmd-twr's
  dashboard ([ADR-0014](../decisions/0014-schedules-and-triggers-live-in-cmd-twr.md)).

## Freshness

Read when the page is shown, then every 30 s while it is the view on screen;
the pull requests every two minutes. **Refresh** reads everything now.
