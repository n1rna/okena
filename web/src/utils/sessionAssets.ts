// What a session produced, as okena shows it. Mirrors
// `okena_core::session_assets::derive_session_assets`: the PRs of the session's
// worktrees, the PRs of worktrees since removed, branches the agent pushed that
// neither covers, then whatever the agent registered that matched none. Derived
// on every read, never stored: a stored copy of a PR's state is stale the
// moment it changes.

import type {
  AgentAsset,
  AgentAssetKind,
  ApiProject,
  CiCheckSummary,
  PrInfo,
  TaskRef,
} from "../api/types";

export interface SessionAsset {
  kind: AgentAssetKind;
  title: string;
  url?: string;
  /** Repo it lives in. */
  project?: string;
  branch?: string;
  pr?: PrInfo;
  ci?: CiCheckSummary;
  uncommitted?: { added: number; removed: number };
  task?: TaskRef;
  /** Whether the agent registered it, alone or merged into a detected row. */
  registered: boolean;
}

/** A worktree linked to the session's task, with the repo it belongs to. */
export interface LinkedCheckout {
  /** Repo label: the worktree's parent project name. */
  project: string;
  worktree: ApiProject;
}

export function checkoutBranch(worktree: ApiProject): string | undefined {
  return worktree.git_status?.branch || worktree.worktree_info?.branch_name || undefined;
}

function tidyUrl(url: string): string {
  let tidy = url.trim().toLowerCase();
  while (tidy.endsWith("/")) tidy = tidy.slice(0, -1);
  return tidy;
}

function sameUrl(a: string | undefined, b: string | undefined): boolean {
  return Boolean(a && b) && tidyUrl(a!) === tidyUrl(b!);
}

function sameBranch(row: SessionAsset, project: string, branch: string | undefined): boolean {
  return (
    branch != null &&
    row.branch === branch &&
    (row.project ?? "").toLowerCase() === project.toLowerCase()
  );
}

/** Whether a registered asset and a row describe the same thing: the same URL, or the same task. */
function matches(asset: AgentAsset, row: SessionAsset): boolean {
  if (sameUrl(asset.url, row.url)) return true;
  if (asset.task && row.task) {
    return (
      asset.task.id.provider === row.task.id.provider &&
      asset.task.id.external_id === row.task.id.external_id
    );
  }
  // A hand-registered ticket link names the task okena recorded.
  if (!asset.task && !row.task) return false;
  return sameUrl(asset.task?.url ?? asset.url, row.task?.url ?? row.url);
}

export function deriveSessionAssets(
  session: ApiProject,
  checkouts: readonly LinkedCheckout[],
): SessionAsset[] {
  const registered = session.agent?.assets ?? [];
  const tracked = session.agent?.tracked_prs ?? [];
  const pushed = session.agent?.pushed_branches ?? [];

  const rows: SessionAsset[] = [];
  for (const checkout of checkouts) {
    const git = checkout.worktree.git_status;
    const pr = git?.pr_info;
    const branch = checkoutBranch(checkout.worktree);
    if (!git || !pr || !branch) continue;
    rows.push({
      kind: "pull_request",
      title: branch,
      url: pr.url,
      project: checkout.project,
      branch,
      pr,
      ci: git.ci_checks ?? undefined,
      uncommitted:
        git.lines_added > 0 || git.lines_removed > 0
          ? { added: git.lines_added, removed: git.lines_removed }
          : undefined,
      registered: false,
    });
  }

  for (const pr of tracked) {
    // One card per branch: a live checkout's row covers its own PR, and of
    // several tracked PRs from one branch only the newest is listed.
    const liveCovers = rows.some(
      (row) => sameUrl(row.url, pr.url) || (row.pr != null && sameBranch(row, pr.project, pr.branch)),
    );
    const newerTracked = tracked.some(
      (other) =>
        other.number > pr.number &&
        other.project === pr.project &&
        other.branch != null &&
        other.branch === pr.branch,
    );
    if (liveCovers || newerTracked) continue;
    rows.push({
      kind: "pull_request",
      title: pr.branch ?? `#${pr.number}`,
      url: pr.url,
      project: pr.project,
      branch: pr.branch,
      pr: {
        url: pr.url,
        state: pr.state,
        number: pr.number,
        readiness: pr.readiness,
        readiness_unavailable: pr.readiness_unavailable,
      },
      registered: false,
    });
  }

  for (const branch of pushed) {
    const linked = checkouts.some(
      (c) =>
        checkoutBranch(c.worktree) === branch.branch &&
        c.project.toLowerCase() === branch.project.toLowerCase(),
    );
    if (linked || rows.some((row) => sameBranch(row, branch.project, branch.branch))) continue;
    rows.push({
      kind: "branch",
      title: branch.branch,
      project: branch.project,
      branch: branch.branch,
      registered: false,
    });
  }

  const detected = rows.length;
  for (const asset of registered) {
    // Something okena detected: the registration only lends it the agent's title.
    const found = rows
      .slice(0, detected)
      .find(
        (row) =>
          sameUrl(asset.url, row.url) ||
          (asset.project != null && sameBranch(row, asset.project, asset.branch)),
      );
    if (found) {
      if (!found.registered) {
        found.title = asset.title;
        found.registered = true;
      }
      continue;
    }
    // Registered twice and detected by neither: still one row.
    const repeat = rows.slice(detected).find((row) => matches(asset, row));
    if (repeat) {
      if (!repeat.task && asset.task) {
        repeat.kind = asset.kind;
        repeat.task = asset.task;
      } else if (repeat.task && !asset.task && repeat.title === repeat.task.title) {
        repeat.title = asset.title;
      }
      continue;
    }
    rows.push({
      kind: asset.kind,
      title: asset.title,
      url: asset.url,
      project: asset.project,
      branch: asset.branch,
      task: asset.task,
      registered: true,
    });
  }
  return rows;
}
