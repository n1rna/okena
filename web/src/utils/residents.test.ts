import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import type { ApiProject, StateResponse } from "../api/types";
import { buildAgentsModel } from "./agents";
import { dockResidents, faceSvg, moodOf, residentId, residentsOf } from "./residents";

function project(id: string, extra: Partial<ApiProject> = {}): ApiProject {
  return {
    id,
    name: id,
    path: `/p/${id}`,
    is_visible: true,
    layout: { type: "terminal", terminal_id: `${id}-t`, minimized: false, detached: false },
    terminal_names: {},
    folder_color: "default",
    services: [],
    ...extra,
  } as unknown as ApiProject;
}

function workspace(projects: ApiProject[], extra: Partial<StateResponse> = {}): StateResponse {
  return { projects, live_terminal_ids: projects.map((p) => `${p.id}-t`), ...extra } as unknown as StateResponse;
}

const jeff = { id: "jeff", name: "Jeff", role: "Butler", color: "#56b6c2" };
const otto = { id: "orchestrator", name: "Otto", color: "#c678dd" };

describe("residents", () => {
  test("a session names its resident by its purpose", () => {
    expect(residentId(project("o", { agent_purpose: { kind: "orchestrator" } }))).toBe("orchestrator");
    expect(residentId(project("j", { agent_purpose: { kind: "resident", id: "jeff" } }))).toBe("jeff");
    expect(residentId(project("w", { agent_purpose: { kind: "work" } }))).toBeNull();
  });

  test("an older daemon's orchestrator still gets a face while enabled", () => {
    expect(residentsOf(workspace([])).map((r) => r.id)).toEqual(["orchestrator"]);
    expect(residentsOf(workspace([], { orchestrator_enabled: false }))).toEqual([]);
    expect(residentsOf(workspace([], { residents: [jeff] })).map((r) => r.id)).toEqual(["jeff"]);
  });

  test("each resident finds its open session and shows what it does", () => {
    const session = project("jeff-s", {
      custom_session: "Jeff",
      agent_purpose: { kind: "resident", id: "jeff" },
      agent_activity: { "jeff-s-t": "needs_input" },
    });
    const closed = project("otto-old", {
      custom_session: "Otto",
      agent_purpose: { kind: "orchestrator" },
      closed_at: 1,
    });
    const dock = dockResidents(workspace([session, closed], { residents: [otto, jeff] }));
    expect(dock.map((d) => [d.resident.name, d.session?.id ?? null, d.mood])).toEqual([
      ["Otto", null, "stopped"],
      ["Jeff", "jeff-s", "attention"],
    ]);
  });

  test("a resident's session is not in the Agents list", () => {
    const resident = project("jeff-s", { custom_session: "Jeff", agent_purpose: { kind: "resident", id: "jeff" } });
    const orchestrator = project("o", { custom_session: "o", agent_purpose: { kind: "orchestrator" } });
    const work = project("w", { custom_session: "fix it" });
    const model = buildAgentsModel(workspace([resident, orchestrator, work], { residents: [otto, jeff] }));
    const ids = model.buckets.flatMap((b) => b.rows.map((r) => r.project.id));
    expect(ids).toEqual(["w"]);
  });

  test("the mood follows the activity", () => {
    expect(moodOf(null)).toBe("stopped");
    expect(moodOf("stopped")).toBe("stopped");
    expect(moodOf("working")).toBe("working");
    expect(moodOf("blocked")).toBe("attention");
    expect(moodOf("waiting")).toBe("idle");
  });

  test("the face is the one the desktop draws (crates/okena-core/fixtures/resident_faces.txt)", () => {
    const fixture = readFileSync(new URL("../../../crates/okena-core/fixtures/resident_faces.txt", import.meta.url), "utf8");
    const moods = ["idle", "working", "attention", "stopped"] as const;
    expect(fixture.trimEnd().split("\n")).toEqual([
      ...moods.map((m) => faceSvg("blob", "#56b6c2", m)),
      ...["square", "hexagon", "drop", "cat", "ghost"].map((s) => faceSvg(s, "#56b6c2", "idle")),
    ]);
  });

  test("a shape not known here, or none, is a blob", () => {
    const blob = faceSvg("blob", "#56b6c2", "idle");
    for (const shape of [undefined, "dragon", "toString"]) {
      expect(faceSvg(shape, "#56b6c2", "idle")).toBe(blob);
    }
  });

  test("the face is drawn in the resident's colour", () => {
    expect(faceSvg("blob", "#56b6c2", "idle")).toContain('fill="#56b6c2"');
    expect(faceSvg("blob", "#56b6c2", "stopped")).not.toContain("#56b6c2");
    expect(faceSvg("blob", "#56b6c2", "stopped")).not.toContain("<circle");
    expect(faceSvg("blob", '"/><script>', "idle")).not.toContain("script");
  });
});
