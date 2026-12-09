import { createContext, useContext } from "react";
import type { ApiGitStatus, SetupStatus, StateResponse, WsOutbound } from "../api/types";
import { WsManager, type WsStatus } from "../api/websocket";

// ── Terminal Registry ───────────────────────────────────────────────────────

/**
 * Maps streamId → xterm.write callback, with buffering for data that
 * arrives before a handler is registered (e.g. snapshot frames).
 */
export class TerminalRegistry {
  private handlers = new Map<number, (data: Uint8Array) => void>();
  private pendingData = new Map<number, Uint8Array[]>();

  register(streamId: number, handler: (data: Uint8Array) => void): void {
    this.handlers.set(streamId, handler);
    // Flush any data that arrived before the handler was registered
    const pending = this.pendingData.get(streamId);
    if (pending) {
      for (const data of pending) {
        handler(data);
      }
      this.pendingData.delete(streamId);
    }
  }

  unregister(streamId: number): void {
    this.handlers.delete(streamId);
    this.pendingData.delete(streamId);
  }

  write(streamId: number, data: Uint8Array): void {
    const handler = this.handlers.get(streamId);
    if (handler) {
      handler(data);
    } else {
      // Buffer data until a handler is registered
      let pending = this.pendingData.get(streamId);
      if (!pending) {
        pending = [];
        this.pendingData.set(streamId, pending);
      }
      pending.push(data);
    }
  }
}

// ── App State ───────────────────────────────────────────────────────────────

export interface AppState {
  workspace: StateResponse | null;
  selectedProjectId: string | null;
  selectedTerminalId: string | null;
  /**
   * The one project shown alone in place of the overview's columns, if any.
   * Opening an agent session focuses it; selecting another project, or "all",
   * goes back to the columns.
   */
  focusedProjectId: string | null;
  sidebarOpen: boolean;
  wsStatus: WsStatus;
  /** terminalId → streamId mapping from WS subscribe */
  streamMappings: Record<string, number>;
  /** Terminal whose Claude chat panel is open, if any. */
  claudePanelTerminalId: string | null;
  /**
   * The last `git_status_changed` map of this WS connection. Git changes do
   * not trigger a state refetch, so a `/v1/state` response that was in flight
   * when the push arrived must not overwrite it. Cleared when the connection
   * status changes (no push is replayed on reconnect).
   */
  gitStatuses: Record<string, ApiGitStatus> | null;
  /** Which list the sidebar shows. */
  sidebarTab: SidebarTab;
  /** Whether agent session columns show their info panel beside the terminals. */
  sessionInfoOpen: boolean;
  /** On a phone a session is one view at a time: its info, or its terminal. */
  mobileSessionView: "info" | "terminal";
  newAgentDialogOpen: boolean;
  /** The session whose info panel is asking whether to delete it, if any. */
  deleteSessionPrompt: string | null;
  toasts: Toast[];
  /** The Setup page shows in place of the projects. */
  setupOpen: boolean;
  /** The daemon's setup checklist, once read (`hooks/useSetupStatus.ts`). */
  setupStatus: SetupStatus | null;
  /** Why the checklist could not be read, if it could not. */
  setupError: string | null;
  /** Bumped to ask for the checklist to be read again now. */
  setupRefreshSeq: number;
  /** How many reads have come back, whether they worked or not. */
  setupReads: number;
}

export type SidebarTab = "agents" | "projects";

export interface Toast {
  id: string;
  level: string;
  message: string;
  detail?: string | null;
  ttl_ms: number;
  /** A session the toast is about: clicking it opens that session. */
  projectId?: string;
}

const SIDEBAR_TAB_KEY = "okena_sidebar_tab";
const SESSION_INFO_KEY = "okena_session_info_open";

function readStored(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeStored(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // Private mode: the choice lasts for this page only.
  }
}

/**
 * Apply a pushed git status map. The push is the daemon's complete map, so a
 * project it lacks has no status, except in a state response that is newer
 * than the push (`keepMissing`): a project added since keeps its own status.
 */
function withGitStatuses(
  workspace: StateResponse,
  statuses: Record<string, ApiGitStatus>,
  keepMissing: boolean,
): StateResponse {
  return {
    ...workspace,
    projects: workspace.projects.map((p) => ({
      ...p,
      git_status: statuses[p.id] ?? (keepMissing ? p.git_status : null),
    })),
  };
}

export type AppAction =
  | { type: "set_workspace"; workspace: StateResponse }
  | { type: "set_git_statuses"; statuses: Record<string, ApiGitStatus> }
  | { type: "apply_git_status_delta"; changed: Record<string, ApiGitStatus>; removed: string[] }
  /** `auto`: the app picked it on load, nobody clicked; the Setup page stays open. */
  | { type: "select_project"; projectId: string; auto?: boolean }
  | { type: "select_terminal"; terminalId: string | null }
  | { type: "set_sidebar_open"; open: boolean }
  | { type: "set_ws_status"; status: WsStatus }
  | { type: "set_stream_mappings"; mappings: Record<string, number> }
  | { type: "clear_stream_mappings" }
  | { type: "open_claude_panel"; terminalId: string }
  | { type: "close_claude_panel" }
  | { type: "set_sidebar_tab"; tab: SidebarTab }
  | { type: "set_focused_project"; projectId: string | null }
  /** Select an agent session and show it alone, with its info. */
  | { type: "open_session"; projectId: string }
  | { type: "set_session_info_open"; open: boolean }
  | { type: "set_mobile_session_view"; view: "info" | "terminal" }
  | { type: "set_new_agent_dialog"; open: boolean }
  /** Ask in the session's info panel whether to delete it, or stop asking. */
  | { type: "set_delete_session_prompt"; projectId: string | null }
  | { type: "push_toast"; toast: Toast }
  | { type: "dismiss_toast"; id: string }
  | { type: "set_setup_open"; open: boolean }
  | { type: "set_setup_status"; status: SetupStatus | null; error: string | null }
  | { type: "refresh_setup" };

export function appReducer(state: AppState, action: AppAction): AppState {
  switch (action.type) {
    case "set_workspace":
      return {
        ...state,
        workspace: state.gitStatuses
          ? withGitStatuses(action.workspace, state.gitStatuses, true)
          : action.workspace,
      };
    case "set_git_statuses":
      // Git status changes arrive as their own message, not as a state change.
      return {
        ...state,
        gitStatuses: action.statuses,
        workspace: state.workspace
          ? withGitStatuses(state.workspace, action.statuses, false)
          : null,
      };
    case "apply_git_status_delta": {
      // What changed since the last git status message of this connection.
      // The daemon sends a whole map before any delta, so without one there
      // is nothing to build on and the delta is dropped: the next state
      // fetch or whole map brings the statuses.
      if (!state.gitStatuses) return state;
      const statuses = { ...state.gitStatuses, ...action.changed };
      for (const id of action.removed) delete statuses[id];
      return {
        ...state,
        gitStatuses: statuses,
        workspace: state.workspace
          ? withGitStatuses(state.workspace, statuses, false)
          : null,
      };
    }
    case "select_project":
      return {
        ...state,
        selectedProjectId: action.projectId,
        // Picking another project leaves the focused one for the overview.
        focusedProjectId:
          state.focusedProjectId === action.projectId ? state.focusedProjectId : null,
        // Picking a project is asking to see it.
        setupOpen: action.auto ? state.setupOpen : false,
      };
    case "set_focused_project":
      return {
        ...state,
        focusedProjectId: action.projectId,
        selectedProjectId: action.projectId ?? state.selectedProjectId,
        setupOpen: action.projectId == null ? state.setupOpen : false,
      };
    case "select_terminal":
      return { ...state, selectedTerminalId: action.terminalId };
    case "set_sidebar_open":
      return { ...state, sidebarOpen: action.open };
    case "set_ws_status":
      return {
        ...state,
        wsStatus: action.status,
        gitStatuses: action.status === state.wsStatus ? state.gitStatuses : null,
      };
    case "set_stream_mappings":
      return { ...state, streamMappings: { ...state.streamMappings, ...action.mappings } };
    case "clear_stream_mappings":
      return { ...state, streamMappings: {} };
    case "open_claude_panel":
      return { ...state, claudePanelTerminalId: action.terminalId };
    case "close_claude_panel":
      return { ...state, claudePanelTerminalId: null };
    case "set_sidebar_tab":
      writeStored(SIDEBAR_TAB_KEY, action.tab);
      return { ...state, sidebarTab: action.tab };
    case "open_session":
      return {
        ...state,
        selectedProjectId: action.projectId,
        focusedProjectId: action.projectId,
        selectedTerminalId: state.selectedProjectId === action.projectId ? state.selectedTerminalId : null,
        mobileSessionView: "info",
        setupOpen: false,
      };
    case "set_session_info_open":
      writeStored(SESSION_INFO_KEY, action.open ? "1" : "0");
      return { ...state, sessionInfoOpen: action.open };
    case "set_mobile_session_view":
      return { ...state, mobileSessionView: action.view };
    case "set_new_agent_dialog":
      return { ...state, newAgentDialogOpen: action.open };
    case "set_delete_session_prompt":
      if (action.projectId == null) return { ...state, deleteSessionPrompt: null };
      // The question is asked in the info panel, so the panel has to be showing.
      return {
        ...state,
        deleteSessionPrompt: action.projectId,
        sessionInfoOpen: true,
        mobileSessionView: "info",
      };
    case "push_toast":
      return {
        ...state,
        // A toast pushed again replaces itself instead of stacking.
        toasts: [...state.toasts.filter((t) => t.id !== action.toast.id), action.toast].slice(-5),
      };
    case "dismiss_toast":
      return { ...state, toasts: state.toasts.filter((t) => t.id !== action.id) };
    case "set_setup_open":
      return { ...state, setupOpen: action.open };
    case "set_setup_status":
      // A failed read keeps the rows last seen.
      return {
        ...state,
        setupStatus: action.status ?? state.setupStatus,
        setupError: action.error,
        setupReads: state.setupReads + 1,
      };
    case "refresh_setup":
      return { ...state, setupRefreshSeq: state.setupRefreshSeq + 1 };
  }
}

export const initialState: AppState = {
  workspace: null,
  selectedProjectId: null,
  selectedTerminalId: null,
  focusedProjectId: null,
  sidebarOpen: false,
  wsStatus: "disconnected",
  streamMappings: {},
  claudePanelTerminalId: null,
  gitStatuses: null,
  sidebarTab: readStored(SIDEBAR_TAB_KEY) === "projects" ? "projects" : "agents",
  sessionInfoOpen: readStored(SESSION_INFO_KEY) !== "0",
  mobileSessionView: "info",
  newAgentDialogOpen: false,
  deleteSessionPrompt: null,
  toasts: [],
  setupOpen: false,
  setupStatus: null,
  setupError: null,
  setupRefreshSeq: 0,
  setupReads: 0,
};

// ── Context ─────────────────────────────────────────────────────────────────

export interface AppContextValue {
  state: AppState;
  dispatch: React.Dispatch<AppAction>;
  ws: WsManager;
  registry: TerminalRegistry;
  /** Handle a WS JSON message (called from App after dispatch) */
  handleWsMessage: (msg: WsOutbound) => void;
}

export const AppContext = createContext<AppContextValue>(null!);

export function useApp(): AppContextValue {
  return useContext(AppContext);
}
