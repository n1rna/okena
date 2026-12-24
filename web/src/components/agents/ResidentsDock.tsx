import { useMemo } from "react";
import { useAction } from "../../hooks/useAction";
import { useApp } from "../../state/store";
import { MOOD_LABEL, ORCHESTRATOR_ID, dockResidents, faceDataUri, type DockResident } from "../../utils/residents";
import { ACTIVITY_COLOR } from "./agentStyles";

/**
 * The residents' row: one face per long-lived agent, above the sidebar's
 * tabs. A click opens its session, starting or resuming it when it is not
 * running (`resident_open`). See docs/reference/residents.md.
 */
export function ResidentsDock({ isMobile }: { isMobile: boolean }) {
  const { state, dispatch } = useApp();
  const run = useAction();
  const residents = useMemo(() => dockResidents(state.workspace), [state.workspace]);
  if (residents.length === 0) return null;

  const open = async (r: DockResident) => {
    const reply = (await run(
      // A daemon from before residents knows only the orchestrator's own action.
      r.resident.id === ORCHESTRATOR_ID
        ? { action: "orchestrator_open" }
        : { action: "resident_open", resident: r.resident.id },
      `Opening ${r.resident.name}`,
    )) as { project_id?: string } | undefined;
    const id = reply?.project_id ?? r.session?.id;
    if (!id) return;
    dispatch({ type: "open_session", projectId: id });
    if (isMobile) dispatch({ type: "set_sidebar_open", open: false });
  };

  return (
    <div className="flex items-start gap-0.5 overflow-x-auto border-b border-[var(--ok-border)] px-2 py-0.5">
      {residents.map((r) => (
        <Face
          key={r.resident.id}
          r={r}
          selected={r.session != null && r.session.id === state.selectedProjectId}
          onOpen={() => void open(r)}
        />
      ))}
    </div>
  );
}

function Face({ r, selected, onOpen }: { r: DockResident; selected: boolean; onOpen: () => void }) {
  const { resident, mood, activity } = r;
  const color = activity ? ACTIVITY_COLOR[activity] : "var(--ok-text-muted)";
  const ring =
    mood === "attention"
      ? `2px solid ${color}`
      : mood === "working"
        ? `2px dashed ${color}`
        : mood === "stopped"
          ? "2px dashed color-mix(in srgb, var(--ok-text-muted) 45%, transparent)"
          : selected
            ? "2px solid color-mix(in srgb, var(--ok-text) 50%, transparent)"
            : "2px solid transparent";
  const status = r.session?.agent?.status?.trim();
  const title = [
    resident.role ? `${resident.name} · ${resident.role}` : resident.name,
    `${MOOD_LABEL[mood]}${status ? ` — ${status}` : ""}`,
    ...(mood === "stopped" ? ["Click to start"] : []),
  ].join("\n");
  return (
    <button
      type="button"
      className="flex w-[52px] flex-shrink-0 flex-col items-center gap-[3px] rounded-[var(--ok-radius)] py-0.5 hover:bg-[var(--ok-hover)] pointer-coarse:min-h-11"
      title={title}
      aria-label={`${resident.name}, ${MOOD_LABEL[mood]}`}
      onClick={onOpen}
    >
      <span className="relative block h-[38px] w-[38px]">
        <span className="absolute inset-0 rounded-full" style={{ border: ring }} />
        <img
          src={faceDataUri(resident.shape, resident.color, mood)}
          alt=""
          className="absolute left-1 top-1 h-[30px] w-[30px]"
          draggable={false}
        />
        {mood === "attention" && (
          <span
            className="absolute -right-px -top-px h-2.5 w-2.5 rounded-full border-2 border-[var(--ok-panel)]"
            style={{ background: color }}
          />
        )}
      </span>
      <span
        className={`max-w-[52px] truncate text-[11px] leading-none ${mood === "attention" ? "font-semibold" : ""}`}
        style={{
          color: mood === "attention" ? color : selected ? "var(--ok-text)" : "var(--ok-text-secondary)",
        }}
      >
        {resident.name}
      </span>
    </button>
  );
}
