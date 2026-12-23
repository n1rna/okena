// Residents: the few long-lived agents a daemon keeps one of each, known by
// a name. Drawn as a row of faces above the sidebar's tabs; their sessions
// are left out of the Agents list. Mirrors `okena_core::residents` (the face
// is the same SVG as `blob_svg`); change both together.
// See docs/reference/residents.md.

import type { AgentActivity, ApiProject, ApiResident, StateResponse } from "../api/types";
import { isClosed, liveTerminals, sessionActivity, wantsAttention } from "./agents";

export const ORCHESTRATOR_ID = "orchestrator";
const ORCHESTRATOR_COLOR = "#c678dd";

export type Mood = "idle" | "working" | "attention" | "stopped";

export const MOOD_LABEL: Record<Mood, string> = {
  idle: "idle",
  working: "working",
  attention: "needs you",
  stopped: "not running",
};

/** The resident a session is, by id: the orchestrator's or a configured one's. */
export function residentId(p: ApiProject): string | null {
  const purpose = p.agent_purpose;
  if (purpose?.kind === "orchestrator") return ORCHESTRATOR_ID;
  if (purpose?.kind === "resident") return purpose.id;
  return null;
}

export function isResident(p: ApiProject): boolean {
  return residentId(p) !== null;
}

/**
 * The daemon's residents. A daemon from before residents sends none: its
 * orchestrator stands in while enabled, so that session keeps a face.
 */
export function residentsOf(workspace: StateResponse | null): ApiResident[] {
  if (!workspace) return [];
  if (workspace.residents) return workspace.residents;
  if (workspace.orchestrator_enabled === false) return [];
  return [{ id: ORCHESTRATOR_ID, name: "Orchestrator", role: "Orchestrator", color: ORCHESTRATOR_COLOR }];
}

export function moodOf(activity: AgentActivity | null): Mood {
  if (activity === null || activity === "stopped") return "stopped";
  if (activity === "working") return "working";
  return wantsAttention(activity) ? "attention" : "idle";
}

export interface DockResident {
  resident: ApiResident;
  /** Its open session, when it has one. */
  session: ApiProject | null;
  /** What that session's agent is doing; `null` without a session. */
  activity: AgentActivity | null;
  mood: Mood;
}

/** Every resident with its open session, in the daemon's order. */
export function dockResidents(workspace: StateResponse | null): DockResident[] {
  const residents = residentsOf(workspace);
  if (!workspace || residents.length === 0) return [];
  const live = liveTerminals(workspace);
  return residents.map((resident) => {
    const session =
      workspace.projects.find((p) => !isClosed(p) && residentId(p) === resident.id) ?? null;
    const activity = session ? sessionActivity(session, live) : null;
    return { resident, session, activity, mood: moodOf(activity) };
  });
}

const HEX = /^#[0-9a-fA-F]{6}$/;

function grey(color: string): string {
  const rgb = HEX.test(color) ? parseInt(color.slice(1), 16) : 0x8b8e98;
  const [r, g, b] = [(rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff];
  const l = Math.min(Math.floor((Math.floor((r * 299 + g * 587 + b * 114) / 1000) * 6) / 10) + 30, 255);
  const h = l.toString(16).padStart(2, "0");
  return `#${h}${h}${h}`;
}

/** The resident's face as SVG text: the same drawing as `okena_core::residents::blob_svg`. */
export function blobSvg(color: string, mood: Mood): string {
  const body = mood === "stopped" ? grey(color) : HEX.test(color) ? color : "#8b8e98";
  const ink = "#1b1b1f";
  const ey = 19;
  const my = 26;
  let s = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40" width="40" height="40">`;
  s += `<path d="M20 3 C30.5 3 37 9.5 37 20.5 C37 31 30.5 37 20 37 C9 37 3 31.5 3 21 C3 10 9.5 3 20 3 Z" fill="${body}"/>`;
  if (mood !== "stopped") {
    s += `<ellipse cx="10.5" cy="25.5" rx="2.4" ry="1.5" fill="#ffffff" fill-opacity="0.28"/><ellipse cx="29.5" cy="25.5" rx="2.4" ry="1.5" fill="#ffffff" fill-opacity="0.28"/>`;
  }
  if (mood === "stopped") {
    for (const x of [15, 25]) {
      s += `<path d="M${x - 2.5} ${ey} Q${x} ${ey + 2} ${x + 2.5} ${ey}" fill="none" stroke="${ink}" stroke-width="1.6" stroke-linecap="round"/>`;
    }
  } else {
    const [white, pupil] = mood === "attention" ? [5, 1.7] : [4.2, 2];
    const d = mood === "working" ? 1.3 : 0;
    for (const x of [15, 25]) {
      s += `<circle cx="${x}" cy="${ey}" r="${white}" fill="#ffffff"/><circle cx="${x + d}" cy="${ey + d}" r="${pupil}" fill="${ink}"/>`;
    }
  }
  const mouth = {
    idle: `M16 ${my} Q20 ${my + 3.5} 24 ${my}`,
    working: `M17 ${my + 1} L23 ${my + 1}`,
    attention: `M18.4 ${my + 0.8} a1.6 1.9 0 1 0 3.2 0 a1.6 1.9 0 1 0 -3.2 0`,
    stopped: `M17.5 ${my + 1} Q20 ${my + 2} 22.5 ${my + 1}`,
  }[mood];
  s += `<path d="${mouth}" fill="none" stroke="${ink}" stroke-width="1.6" stroke-linecap="round"/>`;
  return s + "</svg>";
}

/** The face as an `<img src>`. */
export function blobDataUri(color: string, mood: Mood): string {
  return `data:image/svg+xml;utf8,${encodeURIComponent(blobSvg(color, mood))}`;
}
