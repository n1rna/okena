import { useEffect, useRef } from "react";
import { useApp } from "../state/store";
import { isAgentSession, liveTerminals } from "../utils/agents";
import { resolveSessionCommand, sessionCommandFor } from "../utils/sessionCommands";
import { useAction } from "./useAction";

/**
 * Alt+Shift shortcuts for the selected agent session: start or restart, start
 * from the brief, stop, close, delete (see `utils/sessionCommands.ts`).
 *
 * Listens in the capture phase so a focused terminal does not get the key
 * first. With no session selected the keys are left alone.
 */
export function useSessionShortcuts() {
  const { state, dispatch } = useApp();
  const run = useAction();
  const latest = useRef(state);
  latest.current = state;

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const command = sessionCommandFor(event);
      if (!command) return;
      const now = latest.current;
      if (now.newAgentDialogOpen) return;
      const projects = now.workspace?.projects ?? [];
      const session = projects.find((project) => project.id === now.selectedProjectId);
      if (!session || !isAgentSession(session)) return;

      event.preventDefault();
      event.stopPropagation();
      if (event.repeat) return;

      const effect = resolveSessionCommand(command, session, projects, liveTerminals(now.workspace));
      const toast = (level: string, message: string) =>
        dispatch({
          type: "push_toast",
          toast: { id: `session-shortcut-${session.id}`, level, message, ttl_ms: 2500 },
        });
      switch (effect.type) {
        case "action":
          toast("info", effect.what);
          void run(effect.action, effect.what);
          break;
        case "confirm_delete":
          dispatch({ type: "set_delete_session_prompt", projectId: session.id });
          break;
        case "unavailable":
          toast("warning", effect.why);
          break;
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [dispatch, run]);
}
