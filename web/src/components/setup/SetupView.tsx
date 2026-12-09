import { useReducer, type ReactNode } from "react";
import type { ApiProject, SetupRow, SetupState, SetupStatus } from "../../api/types";
import type { Post, SetupSettings } from "../../utils/setup";
import { blockingCount, blocks } from "../../utils/setup";
import { CLOSED_FILE_PANEL, filePanelReducer } from "../../utils/setupFile";
import { SMALL_BUTTON_CLASS } from "../agents/agentStyles";
import { SetupFileButton, SetupFilePanel } from "./SetupFile";
import {
  AutomationsAction,
  CmdTwrAction,
  GitIdentityAction,
  LoginAction,
  ProjectsAction,
  SecretsAction,
  SlackAction,
  TasksAction,
} from "./SetupRowActions";

const STATE_LABEL: Record<SetupState, string> = {
  done: "done",
  todo: "to do",
  error: "error",
  optional: "optional",
};

const STATE_COLOR: Record<SetupState, string> = {
  done: "var(--ok-green)",
  todo: "var(--ok-yellow)",
  error: "var(--ok-red)",
  optional: "var(--ok-text-muted)",
};

/** What a row's controls need from the page. */
export interface SetupContext {
  /** Sends an action to the daemon. */
  post: Post;
  /** Something on the box changed: read the checklist and the settings again. */
  onChanged: () => void;
  /** Open a terminal on the box running `command`, shown under the row `rowId`. */
  onRunInTerminal: (rowId: string, command: string) => void;
  /** The project such a terminal opens in; null when the daemon has none. */
  terminalProject: ApiProject | null;
  /** Repositories the Linear intake can be pointed at. */
  projects: ApiProject[];
  /** Every project in the daemon's state, where a clone in progress is followed. */
  allProjects: readonly ApiProject[];
  /** What the page read from `get_settings`; null until it has. */
  settings: SetupSettings | null;
}

export interface SetupViewProps extends SetupContext {
  status: SetupStatus | null;
  /** Why the checklist could not be read. */
  error: string | null;
  refreshing: boolean;
  /** Whether the page has been told not to open by itself. */
  dismissed: boolean;
  onRefresh: () => void;
  onClose: () => void;
  onSetDismissed: (dismissed: boolean) => void;
  /** The row whose terminal is open, and the terminal to show under it. */
  terminalRowId: string | null;
  terminal: ReactNode;
}

/**
 * The Setup page: the daemon's checklist, each row with the controls that
 * finish it. Presentation only; `SetupPage` holds the data.
 */
export function SetupView(props: SetupViewProps) {
  const { status, error, refreshing, dismissed } = props;
  const left = blockingCount(status);
  // The setup file panel's text and plan live here and are dropped when it closes.
  const [file, dispatchFile] = useReducer(filePanelReducer, CLOSED_FILE_PANEL);
  return (
    <div className="flex h-full min-h-0 flex-1 flex-col bg-[var(--ok-panel)]" data-testid="setup-page">
      <header className="project-header flex flex-shrink-0 flex-wrap items-center gap-2 border-b px-3 py-2">
        <div className="min-w-0 flex-1">
          <h2 className="text-[13px] font-bold leading-4 text-[var(--ok-text)]">Setup</h2>
          <div className="mt-1 text-[10px] text-[var(--ok-text-muted)]">
            {status === null
              ? "reading what is set up on this machine"
              : left === 0
                ? "nothing left to do"
                : `${left} left to do`}
          </div>
        </div>
        <SetupFileButton open={file.open} onToggle={() => dispatchFile({ type: file.open ? "close" : "open" })} />
        <button className={SMALL_BUTTON_CLASS} disabled={refreshing} onClick={props.onRefresh}>
          {refreshing ? "Checking…" : "Refresh"}
        </button>
        <button
          className={SMALL_BUTTON_CLASS}
          title={
            dismissed
              ? "Open this page by itself again while something is left to do"
              : "Stop opening this page by itself on this machine"
          }
          onClick={() => props.onSetDismissed(!dismissed)}
        >
          {dismissed ? "Open by itself again" : "Don't open by itself"}
        </button>
        <button className={SMALL_BUTTON_CLASS} onClick={props.onClose}>
          Close
        </button>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto flex max-w-[820px] flex-col gap-2 p-3">
          <SetupFilePanel state={file} dispatch={dispatchFile} post={props.post} onChanged={props.onChanged} />
          {error && (
            <div className="rounded-[3px] border border-[var(--ok-red)]/60 px-3 py-2 text-[12px] text-[var(--ok-red)]">
              The checklist could not be read: {error}
            </div>
          )}
          {status === null && !error && (
            <div className="px-1 py-6 text-center text-[12px] text-[var(--ok-text-muted)]">Checking…</div>
          )}
          {status?.rows.map((row) => (
            <SetupRowCard key={row.id} row={row}>
              <RowAction row={row} context={props} />
              {props.terminalRowId === row.id && props.terminal}
            </SetupRowCard>
          ))}
        </div>
      </div>
    </div>
  );
}

/** One row: its state, what was found, what to do next, and its controls. */
export function SetupRowCard({ row, children }: { row: SetupRow; children?: ReactNode }) {
  const color = STATE_COLOR[row.state];
  return (
    <section
      className="rounded-[var(--ok-radius)] border border-[var(--ok-border)] bg-[var(--ok-canvas)]"
      data-row={row.id}
      data-state={row.state}
    >
      <div className="flex items-start gap-2 px-3 py-2">
        <span className="mt-1 h-2 w-2 flex-shrink-0 rounded-full" style={{ backgroundColor: color }} />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-baseline gap-x-2">
            <h3 className="text-[13px] font-bold text-[var(--ok-text)]">{row.title || row.id}</h3>
            <span className="text-[10px] font-bold uppercase tracking-wide" style={{ color }}>
              {STATE_LABEL[row.state]}
            </span>
          </div>
          {row.detail && (
            <div className="mt-0.5 break-words text-[12px] text-[var(--ok-text-secondary)]">{row.detail}</div>
          )}
          {row.hint && (
            <div className="mt-1 break-words text-[11px] text-[var(--ok-text-muted)]">
              {blocks(row) ? "Next: " : "To set it up: "}
              <code className="text-[var(--ok-text-secondary)]">{row.hint}</code>
            </div>
          )}
        </div>
      </div>
      {children}
    </section>
  );
}

/** A row's controls: open while there is something to do, behind "Change" once done. */
function Controls({ row, children }: { row: SetupRow; children: ReactNode }) {
  if (row.state !== "done") {
    return <div className="border-t border-[var(--ok-border)] px-3 py-2">{children}</div>;
  }
  return (
    <details className="border-t border-[var(--ok-border)] px-3 py-1.5">
      <summary className="cursor-pointer text-[11px] text-[var(--ok-text-muted)] hover:text-[var(--ok-text)]">
        Change
      </summary>
      <div className="py-2">{children}</div>
    </details>
  );
}

function RowAction({ row, context }: { row: SetupRow; context: SetupContext }) {
  switch (row.id) {
    case "github":
    case "agent":
      // Nothing to sign in to when the CLI is missing (`error`): the hint says what to install.
      if (row.state !== "todo") return null;
      return (
        <Controls row={row}>
          <LoginAction row={row} context={context} />
        </Controls>
      );
    case "git_identity":
      if (row.state === "error") return null;
      return (
        <Controls row={row}>
          <GitIdentityAction context={context} />
        </Controls>
      );
    case "projects":
      return (
        <Controls row={row}>
          <ProjectsAction context={context} />
        </Controls>
      );
    case "tasks":
      return (
        <Controls row={row}>
          <TasksAction context={context} />
        </Controls>
      );
    case "slack":
      return (
        <Controls row={row}>
          <SlackAction context={context} />
        </Controls>
      );
    case "automations":
      return (
        <Controls row={row}>
          <AutomationsAction context={context} />
        </Controls>
      );
    case "secrets":
      return (
        <Controls row={row}>
          <SecretsAction context={context} />
        </Controls>
      );
    case "cmd_twr":
      return (
        <Controls row={row}>
          <CmdTwrAction context={context} />
        </Controls>
      );
    default:
      // A row from a newer daemon: its detail and hint are all there is.
      return null;
  }
}
