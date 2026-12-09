import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { postAction } from "../../api/client";
import { useAction } from "../../hooks/useAction";
import { useApp } from "../../state/store";
import {
  fetchSetupSettings,
  openSetupTerminal,
  runInSetupTerminal,
  repositoryProjects,
  setSetupDismissed,
  setupDismissed,
  terminalInLayout,
  terminalProject,
  type SetupSettings,
  type SetupTerminal,
} from "../../utils/setup";
import { SMALL_BUTTON_CLASS } from "../agents/agentStyles";
import { TerminalPane } from "../TerminalPane";
import { SetupView } from "./SetupView";

interface OpenTerminal extends SetupTerminal {
  rowId: string;
  /** Seen in the project's layout: from then on, gone from it means closed. */
  seen: boolean;
  /** What to run in it once the page has attached to it; null once sent. */
  command: string | null;
}

/** After the terminal is attached, how long its shell gets to reach its prompt. */
const ATTACH_SETTLE_MS = 600;
/** How long to wait for the attach before running the command anyway. */
const ATTACH_TIMEOUT_MS = 5000;

/**
 * The Setup page (`docs/reference/devbox.md` § Setup checklist): the data
 * behind `SetupView`. The checklist itself is kept by `useSetupStatus`; this
 * reads the few settings the rows show and owns the terminal a row opened.
 */
export function SetupPage() {
  const { state, dispatch } = useApp();
  const run = useAction();
  const [settings, setSettings] = useState<SetupSettings | null>(null);
  const [terminal, setTerminal] = useState<OpenTerminal | null>(null);
  const [dismissed, setDismissed] = useState(() => setupDismissed(window.localStorage));
  const [refreshing, setRefreshing] = useState(false);

  const readSettings = useCallback(() => {
    // Only the fields the rows show are kept (`readSetupSettings`).
    fetchSetupSettings(postAction)
      .then(setSettings)
      .catch(() => {});
  }, []);
  useEffect(readSettings, [readSettings]);

  const changed = useCallback(() => {
    dispatch({ type: "refresh_setup" });
    readSettings();
  }, [dispatch, readSettings]);

  // "Checking…" on the Refresh button until the rows are replaced or the read fails.
  const { setupReads } = state;
  useEffect(() => setRefreshing(false), [setupReads]);
  const refresh = () => {
    setRefreshing(true);
    changed();
  };

  // A command that finishes at once (git config) has no moment to wait for.
  const settle = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(
    () => () => {
      if (settle.current) clearTimeout(settle.current);
    },
    [],
  );

  const project = useMemo(() => terminalProject(state.workspace), [state.workspace]);
  const projects = useMemo(() => repositoryProjects(state.workspace), [state.workspace]);

  const runInTerminal = async (rowId: string, command: string) => {
    if (!project) return;
    try {
      const opened = await openSetupTerminal(postAction, project.id);
      setTerminal({ ...opened, rowId, seen: false, command });
    } catch (e) {
      dispatch({
        type: "push_toast",
        toast: {
          id: "setup-terminal-failed",
          level: "error",
          message: "Opening a terminal failed",
          detail: e instanceof Error ? e.message : String(e),
          ttl_ms: 8000,
        },
      });
    }
  };

  // Run the command once the terminal shown under the row is attached to its
  // stream, so what the command asks the terminal is answered in time.
  const pendingId = terminal?.command != null ? terminal.terminalId : null;
  const pendingCommand = terminal?.command ?? null;
  const attached = pendingId !== null && state.streamMappings[pendingId] != null;
  useEffect(() => {
    if (pendingId === null || pendingCommand === null) return;
    const timer = setTimeout(
      () => {
        setTerminal((current) =>
          current && current.terminalId === pendingId ? { ...current, command: null } : current,
        );
        runInSetupTerminal(postAction, pendingId, pendingCommand)
          .then(() => {
            if (settle.current) clearTimeout(settle.current);
            settle.current = setTimeout(changed, 2500);
          })
          .catch(() => {});
      },
      attached ? ATTACH_SETTLE_MS : ATTACH_TIMEOUT_MS,
    );
    return () => clearTimeout(timer);
  }, [pendingId, pendingCommand, attached, changed]);

  // The terminal closing (its command ended, or it was closed) is when to look again.
  useEffect(() => {
    if (!terminal) return;
    const there = terminalInLayout(state.workspace, terminal);
    if (there && !terminal.seen) setTerminal({ ...terminal, seen: true });
    if (!there && terminal.seen) {
      setTerminal(null);
      changed();
    }
  }, [state.workspace, terminal, changed]);

  const closeTerminal = async () => {
    if (!terminal) return;
    const { projectId, terminalId } = terminal;
    setTerminal(null);
    await run({ action: "close_terminal", project_id: projectId, terminal_id: terminalId }, "Closing the terminal");
    changed();
  };

  return (
    <SetupView
      status={state.setupStatus}
      error={state.setupError}
      refreshing={refreshing}
      dismissed={dismissed}
      settings={settings}
      projects={projects}
      allProjects={state.workspace?.projects ?? []}
      terminalProject={project}
      post={postAction}
      onChanged={changed}
      onRunInTerminal={runInTerminal}
      onRefresh={refresh}
      onClose={() => dispatch({ type: "set_setup_open", open: false })}
      onSetDismissed={(value) => {
        setSetupDismissed(window.localStorage, value);
        setDismissed(value);
        if (value) dispatch({ type: "set_setup_open", open: false });
      }}
      terminalRowId={terminal?.rowId ?? null}
      terminal={
        terminal && (
          <div className="border-t border-[var(--ok-border)]">
            <div className="flex items-center gap-2 px-3 py-1.5 text-[11px] text-[var(--ok-text-muted)]">
              <span className="min-w-0 flex-1">
                Finish it in this terminal. It stays in {project?.name ?? "its project"} if you leave this page.
              </span>
              <button className={SMALL_BUTTON_CLASS} onClick={closeTerminal}>
                Done, close it
              </button>
            </div>
            <div className="h-[340px]">
              <TerminalPane
                terminalId={terminal.terminalId}
                projectId={terminal.projectId}
                path={[]}
                hideSplitActions
              />
            </div>
          </div>
        )
      }
    />
  );
}
