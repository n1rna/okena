import { useApp } from "../state/store";
import { buildAgentsModel } from "../utils/agents";

const STATUS_COLORS: Record<string, string> = {
  connected: "bg-[var(--ok-green)]",
  connecting: "bg-[var(--ok-yellow)]",
  disconnected: "bg-[var(--ok-red)]",
};

export function StatusBar() {
  const { state, dispatch } = useApp();
  const waiting = buildAgentsModel(state.workspace).attention;

  // Each click goes to the next agent that wants you, starting over after the last.
  const openNextWaiting = () => {
    const at = waiting.findIndex((row) => row.project.id === state.selectedProjectId);
    const next = waiting[(at + 1) % waiting.length];
    dispatch({ type: "set_sidebar_tab", tab: "agents" });
    dispatch({ type: "open_session", projectId: next.project.id });
  };

  return (
    <div className="panel-rule flex items-center gap-2 border-t bg-[var(--ok-header)] px-3 py-1 text-[11px] text-[var(--ok-text-secondary)]">
      <span
        className={`inline-block w-2 h-2 rounded-full ${STATUS_COLORS[state.wsStatus]}`}
      />
      <span className="capitalize">{state.wsStatus}</span>
      {waiting.length > 0 && (
        <button
          className="rounded-[3px] px-1.5 text-[var(--ok-yellow)] hover:bg-[var(--ok-hover)]"
          title="Open the next agent that is waiting on you"
          onClick={openNextWaiting}
        >
          {waiting.length} agent{waiting.length === 1 ? "" : "s"} waiting on you
        </button>
      )}
      {state.workspace && (
        <span className="ml-auto">
          {state.workspace.projects.length} project{state.workspace.projects.length !== 1 ? "s" : ""}
        </span>
      )}
    </div>
  );
}
