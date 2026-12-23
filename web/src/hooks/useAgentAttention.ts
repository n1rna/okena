import { useEffect, useMemo, useRef } from "react";
import type { AgentActivity, ApiProject } from "../api/types";
import { useApp } from "../state/store";
import { ACTIVITY_LABEL, buildAgentsModel, sessionTitle, wantsAttention } from "../utils/agents";
import { snippet } from "../utils/format";
import { dockResidents } from "../utils/residents";

/** A session to watch: a list row, or a resident's (whose name is its own). */
interface Watched {
  project: ApiProject;
  title: string;
  activity: AgentActivity;
  children: Watched[];
}

const BASE_TITLE = "Okena";

/**
 * Say so when an agent starts waiting on you: a toast that opens it, and a
 * count in the tab title for when this page is in the background.
 *
 * Only a change seen while connected counts. What happened before the page
 * loaded, or while the connection was down, is on the cards already; announcing
 * all of it on every reconnect would be noise.
 */
export function useAgentAttention(): void {
  const { state, dispatch } = useApp();
  const model = useMemo(() => buildAgentsModel(state.workspace), [state.workspace]);
  // Residents are faces, not rows, but one waiting on you is news all the same.
  const residents = useMemo(
    () =>
      dockResidents(state.workspace).flatMap((r): Watched[] =>
        r.session && r.activity
          ? [{ project: r.session, title: r.resident.name, activity: r.activity, children: [] }]
          : [],
      ),
    [state.workspace],
  );
  const previous = useRef<Map<string, AgentActivity> | null>(null);
  const connected = state.wsStatus === "connected";
  const selectedId = state.selectedProjectId;

  useEffect(() => {
    if (!connected) previous.current = null;
  }, [connected]);

  useEffect(() => {
    if (!state.workspace || !connected) return;
    const asWatched = (row: (typeof model.buckets)[number]["rows"][number]): Watched => ({
      project: row.project,
      title: sessionTitle(row.project),
      activity: row.activity,
      children: row.children.map(asWatched),
    });
    const rows: Watched[] = [...residents, ...model.buckets.flatMap((bucket) => bucket.rows).map(asWatched)];
    const current = new Map<string, AgentActivity>();
    const visit = (row: Watched) => {
      current.set(row.project.id, row.activity);
      const before = previous.current?.get(row.project.id);
      // The first snapshot after connecting is the baseline, not news.
      const becameWaiting =
        previous.current !== null && wantsAttention(row.activity) && (before === undefined || !wantsAttention(before));
      const watching = row.project.id === selectedId && document.visibilityState === "visible";
      if (becameWaiting && !watching) {
        const detail = row.project.agent?.question?.trim() || row.project.agent?.status?.trim();
        dispatch({
          type: "push_toast",
          toast: {
            id: `agent-waiting-${row.project.id}`,
            level: row.activity === "blocked" ? "error" : "warning",
            message: `${row.title} · ${ACTIVITY_LABEL[row.activity]}`,
            detail: detail ? snippet(detail, 240) : null,
            ttl_ms: 20000,
            projectId: row.project.id,
          },
        });
      }
      row.children.forEach(visit);
    };
    rows.forEach(visit);
    previous.current = current;
    // `selectedId` is read, not watched: selecting a session is not a change to announce.
  }, [model, residents, connected, dispatch]);

  const waiting = model.attention.length + residents.filter((r) => wantsAttention(r.activity)).length;
  useEffect(() => {
    document.title = waiting > 0 ? `(${waiting}) ${BASE_TITLE}` : BASE_TITLE;
  }, [waiting]);
}
