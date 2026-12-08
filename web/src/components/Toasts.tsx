import { useEffect } from "react";
import { useApp, type Toast } from "../state/store";

const LEVEL_COLOR: Record<string, string> = {
  error: "var(--ok-red)",
  warning: "var(--ok-yellow)",
  success: "var(--ok-green)",
  info: "var(--ok-blue)",
};

/**
 * Toasts from the daemon (hook failures, an orchestrator's `okena_notify`),
 * from actions that failed here, and for agents that started waiting on you.
 */
export function Toasts() {
  const { state } = useApp();
  if (state.toasts.length === 0) return null;
  return (
    <div className="pointer-events-none fixed bottom-8 right-3 z-[80] flex w-[min(360px,calc(100vw-24px))] flex-col gap-2">
      {state.toasts.map((toast) => (
        <ToastCard key={toast.id} toast={toast} />
      ))}
    </div>
  );
}

function ToastCard({ toast }: { toast: Toast }) {
  const { dispatch } = useApp();

  useEffect(() => {
    if (toast.ttl_ms <= 0) return;
    const timer = setTimeout(() => dispatch({ type: "dismiss_toast", id: toast.id }), toast.ttl_ms);
    return () => clearTimeout(timer);
  }, [toast, dispatch]);

  const open = () => {
    if (!toast.projectId) return;
    dispatch({ type: "set_sidebar_tab", tab: "agents" });
    dispatch({ type: "open_session", projectId: toast.projectId });
    dispatch({ type: "dismiss_toast", id: toast.id });
  };

  return (
    <div
      role="status"
      className="pointer-events-auto flex items-start gap-2 rounded-[var(--ok-radius)] border border-[var(--ok-border)] bg-[var(--ok-panel-raised)] px-3 py-2 text-[12px] shadow-2xl"
      style={{ borderLeft: `3px solid ${LEVEL_COLOR[toast.level] ?? LEVEL_COLOR.info}` }}
    >
      <button
        className={`min-w-0 flex-1 text-left ${toast.projectId ? "cursor-pointer" : "cursor-default"}`}
        onClick={open}
        title={toast.projectId ? "Open this agent" : undefined}
      >
        <div className="break-words leading-5 text-[var(--ok-text)]">{toast.message}</div>
        {toast.detail && (
          <div className="mt-0.5 line-clamp-4 break-words text-[11px] leading-4 text-[var(--ok-text-secondary)]">
            {toast.detail}
          </div>
        )}
      </button>
      <button
        className="icon-button flex-shrink-0"
        aria-label="Dismiss"
        onClick={() => dispatch({ type: "dismiss_toast", id: toast.id })}
      >
        &#x2715;
      </button>
    </div>
  );
}
