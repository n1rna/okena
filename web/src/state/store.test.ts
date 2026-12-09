import { describe, expect, test } from "bun:test";
import type { ApiGitStatus, ApiProject, StateResponse } from "../api/types";
import { appReducer, initialState, type AppState } from "./store";

function project(id: string): ApiProject {
  return { id, name: id, path: `/p/${id}`, show_in_overview: true, layout: null, terminal_names: {} };
}

function git(branch: string, lines_added = 0): ApiGitStatus {
  return { branch, lines_added, lines_removed: 0 };
}

function workspace(ids: string[]): StateResponse {
  return {
    state_version: 1,
    projects: ids.map(project),
    focused_project_id: null,
    fullscreen_terminal: null,
  };
}

function branches(state: AppState): Record<string, string | null> {
  return Object.fromEntries(
    (state.workspace?.projects ?? []).map((p) => [p.id, p.git_status?.branch ?? null]),
  );
}

describe("git status over the stream", () => {
  const loaded = appReducer(initialState, { type: "set_workspace", workspace: workspace(["a", "b", "c"]) });

  test("a whole map replaces every project's status", () => {
    let state = appReducer(loaded, {
      type: "set_git_statuses",
      statuses: { a: git("main"), b: git("feat") },
    });
    expect(branches(state)).toEqual({ a: "main", b: "feat", c: null });

    // A daemon without deltas sends whole maps only: each replaces the last.
    state = appReducer(state, { type: "set_git_statuses", statuses: { c: git("fix") } });
    expect(branches(state)).toEqual({ a: null, b: null, c: "fix" });
  });

  test("a delta changes the projects it names and leaves the rest", () => {
    let state = appReducer(loaded, {
      type: "set_git_statuses",
      statuses: { a: git("main"), b: git("feat"), c: git("fix") },
    });
    state = appReducer(state, {
      type: "apply_git_status_delta",
      changed: { b: git("feat-2", 7) },
      removed: ["c"],
    });
    expect(branches(state)).toEqual({ a: "main", b: "feat-2", c: null });
    expect(state.workspace?.projects[1].git_status?.lines_added).toBe(7);
    expect(Object.keys(state.gitStatuses ?? {}).sort()).toEqual(["a", "b"]);

    // A state fetched while deltas arrive keeps what the deltas said.
    state = appReducer(state, { type: "set_workspace", workspace: workspace(["a", "b", "c", "d"]) });
    expect(branches(state)).toEqual({ a: "main", b: "feat-2", c: null, d: null });

    // A project the daemon starts reporting arrives as a change.
    state = appReducer(state, {
      type: "apply_git_status_delta",
      changed: { d: git("new") },
      removed: [],
    });
    expect(branches(state)).toEqual({ a: "main", b: "feat-2", c: null, d: "new" });
  });

  test("a delta with no whole map before it changes nothing", () => {
    const state = appReducer(loaded, {
      type: "apply_git_status_delta",
      changed: { a: git("main") },
      removed: ["b"],
    });
    expect(state).toBe(loaded);
  });

  test("a new connection starts from a whole map again", () => {
    let state = appReducer(loaded, { type: "set_git_statuses", statuses: { a: git("main") } });
    state = appReducer(state, { type: "set_ws_status", status: "connected" });
    expect(state.gitStatuses).toBeNull();
    const dropped = appReducer(state, {
      type: "apply_git_status_delta",
      changed: { a: git("stale") },
      removed: [],
    });
    expect(dropped).toBe(state);
  });
});
