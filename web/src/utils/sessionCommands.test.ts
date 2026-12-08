import { describe, expect, test } from "bun:test";
import type { ApiProject } from "../api/types";
import { resolveSessionCommand, sessionCommandFor, shortcutLabel } from "./sessionCommands";

const CLAUDE = { type: "Custom" as const, path: "claude", args: ["--session-id", "abc"] };

function session(extra: Partial<ApiProject> = {}): ApiProject {
  return {
    id: "s",
    name: "s",
    path: "/p/s",
    show_in_overview: true,
    terminal_names: {},
    custom_session: true,
    default_shell: CLAUDE,
    layout: { type: "terminal", terminal_id: "t1", minimized: false, detached: false, agent: true },
    ...extra,
  } as ApiProject;
}

const key = (code: string, extra = {}) => ({
  code,
  altKey: true,
  shiftKey: true,
  ctrlKey: false,
  metaKey: false,
  ...extra,
});

describe("sessionCommandFor", () => {
  test("reads the physical key, with Alt+Shift only", () => {
    expect(sessionCommandFor(key("KeyR"))).toBe("start");
    expect(sessionCommandFor(key("Backspace"))).toBe("delete");
    expect(sessionCommandFor(key("KeyR", { shiftKey: false }))).toBeNull();
    expect(sessionCommandFor(key("KeyR", { metaKey: true }))).toBeNull();
    expect(sessionCommandFor(key("KeyQ"))).toBeNull();
  });

  test("labels follow the platform", () => {
    expect(shortcutLabel("start", true)).toBe("⌥⇧R");
    expect(shortcutLabel("delete", false)).toBe("Alt+Shift+Backspace");
  });
});

describe("resolveSessionCommand", () => {
  const live = new Set(["t1"]);
  const dead = new Set<string>();
  const send = (command: Parameters<typeof resolveSessionCommand>[0], s: ApiProject, l: Set<string>) => {
    const effect = resolveSessionCommand(command, s, [s], l);
    return effect.type === "action" ? effect.action : effect.type;
  };

  test("start on a closed session reopens it, resuming when it can", () => {
    const closed = session({ closed_at: 1 });
    expect(send("start", closed, dead)).toEqual({ action: "agent_reopen", project_id: "s" });
    const plain = session({ closed_at: 1, default_shell: { type: "Custom", path: "codex", args: [] } });
    expect(send("start", plain, dead)).toEqual({ action: "agent_reopen", project_id: "s", fresh: true });
    expect(send("start", session({ closed_at: 1, cwd_missing: true }), dead)).toBe("unavailable");
  });

  test("start restarts a running agent and starts a stopped one", () => {
    expect(send("start", session(), live)).toEqual({ action: "agent_restart", project_id: "s" });
    expect(send("start", session(), dead)).toEqual({ action: "agent_restart", project_id: "s" });
    const plain = session({ default_shell: { type: "Custom", path: "codex", args: [] } });
    expect(send("start", plain, dead)).toEqual({ action: "agent_start", project_id: "s" });
    expect(send("start", plain, live)).toBe("unavailable");
  });

  test("fresh never replaces a running agent", () => {
    expect(send("fresh", session(), live)).toBe("unavailable");
    expect(send("fresh", session(), dead)).toEqual({ action: "agent_start", project_id: "s" });
    expect(send("fresh", session({ closed_at: 1 }), dead)).toEqual({
      action: "agent_reopen",
      project_id: "s",
      fresh: true,
    });
  });

  test("stop and close apply only where they mean something", () => {
    expect(send("stop", session(), live)).toEqual({ action: "agent_stop", project_id: "s" });
    expect(send("stop", session(), dead)).toBe("unavailable");
    expect(send("close", session(), dead)).toEqual({ action: "agent_close", project_id: "s" });
    expect(send("close", session({ closed_at: 1 }), dead)).toBe("unavailable");
  });

  test("delete only asks", () => {
    expect(send("delete", session(), live)).toBe("confirm_delete");
  });
});
