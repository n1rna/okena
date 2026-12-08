// What a session's keyboard shortcuts do. Each command resolves against the
// session's state to the action its button in the info panel would send, so a
// key means "the obvious thing here": on a closed session `start` reopens it,
// on a stopped one it starts the agent, on a running one it restarts it.

import type { ActionRequest, ApiProject } from "../api/types";
import { resumable, sessionActivity } from "./agents";

export type SessionCommand = "start" | "fresh" | "stop" | "close" | "delete";

/** A command's key, pressed with Alt+Shift (Option+Shift on a Mac). */
export const SESSION_SHORTCUTS: Record<SessionCommand, { code: string; key: string }> = {
  start: { code: "KeyR", key: "R" },
  fresh: { code: "KeyN", key: "N" },
  stop: { code: "KeyS", key: "S" },
  close: { code: "KeyW", key: "W" },
  delete: { code: "Backspace", key: "⌫" },
};

export type SessionCommandEffect =
  /** Send this action; `what` names it for the toast. */
  | { type: "action"; action: ActionRequest; what: string }
  /** Ask before deleting: nothing is sent yet. */
  | { type: "confirm_delete" }
  /** The command does not apply to the session as it is now. */
  | { type: "unavailable"; why: string };

export function sessionCommandFor(event: {
  code: string;
  altKey: boolean;
  shiftKey: boolean;
  ctrlKey: boolean;
  metaKey: boolean;
}): SessionCommand | null {
  if (!event.altKey || !event.shiftKey || event.ctrlKey || event.metaKey) return null;
  for (const command of Object.keys(SESSION_SHORTCUTS) as SessionCommand[]) {
    // `code`, not `key`: with Option held a Mac reports the character it types.
    if (SESSION_SHORTCUTS[command].code === event.code) return command;
  }
  return null;
}

/** How a shortcut is written on this machine: `⌥⇧R` on a Mac, `Alt+Shift+R` elsewhere. */
export function shortcutLabel(command: SessionCommand, mac = isMac()): string {
  const key = SESSION_SHORTCUTS[command].key;
  if (mac) return `⌥⇧${key}`;
  return `Alt+Shift+${command === "delete" ? "Backspace" : key}`;
}

function isMac(): boolean {
  return typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);
}

export function resolveSessionCommand(
  command: SessionCommand,
  session: ApiProject,
  projects: readonly ApiProject[],
  live: Set<string> | null,
): SessionCommandEffect {
  const id = session.id;
  const closed = session.closed_at != null;
  const running = !closed && sessionActivity(session, live) !== "stopped";
  const canResume = resumable(session, projects);
  const gone: SessionCommandEffect = { type: "unavailable", why: "Its working directory is gone" };

  switch (command) {
    case "start":
      if (closed) {
        if (session.cwd_missing) return gone;
        return canResume
          ? { type: "action", action: { action: "agent_reopen", project_id: id }, what: "Resuming the session" }
          : {
              type: "action",
              action: { action: "agent_reopen", project_id: id, fresh: true },
              what: "Starting the session",
            };
      }
      if (running) {
        return canResume
          ? { type: "action", action: { action: "agent_restart", project_id: id }, what: "Restarting the agent" }
          : { type: "unavailable", why: "This agent's conversation cannot be resumed. Stop it first to start again." };
      }
      return canResume
        ? { type: "action", action: { action: "agent_restart", project_id: id }, what: "Resuming the agent" }
        : { type: "action", action: { action: "agent_start", project_id: id }, what: "Starting the agent" };
    case "fresh":
      if (closed) {
        if (session.cwd_missing) return gone;
        return {
          type: "action",
          action: { action: "agent_reopen", project_id: id, fresh: true },
          what: "Starting the session",
        };
      }
      if (running) return { type: "unavailable", why: "The agent is running. Stop it first to start again." };
      return { type: "action", action: { action: "agent_start", project_id: id }, what: "Starting the agent" };
    case "stop":
      if (!running) return { type: "unavailable", why: "The agent is not running" };
      return { type: "action", action: { action: "agent_stop", project_id: id }, what: "Stopping the agent" };
    case "close":
      if (closed) return { type: "unavailable", why: "The session is already closed" };
      return { type: "action", action: { action: "agent_close", project_id: id }, what: "Closing the session" };
    case "delete":
      return { type: "confirm_delete" };
  }
}
