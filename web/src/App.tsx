import { useReducer, useEffect, useRef, useCallback, useState } from "react";
import { appReducer, initialState, AppContext, TerminalRegistry } from "./state/store";
import { WsManager, type WsStatus } from "./api/websocket";
import type { WsOutbound } from "./api/types";
import { getState, pair, refresh, AuthError } from "./api/client";
import { loadToken, clearToken, tokenTtlSecs } from "./auth/token";
import { takePairCodeFromLocation } from "./auth/pairLink";
import { PairingScreen } from "./components/PairingScreen";
import { WorkspaceLayout } from "./components/WorkspaceLayout";

export function App() {
  const [state, dispatch] = useReducer(appReducer, initialState);
  const [authed, setAuthed] = useState<boolean | null>(null); // null = checking
  const [pairError, setPairError] = useState<string | null>(null);
  const wsRef = useRef<WsManager>(null!);
  const registryRef = useRef<TerminalRegistry>(null!);

  if (!wsRef.current) wsRef.current = new WsManager();
  if (!registryRef.current) registryRef.current = new TerminalRegistry();

  // One fetch at a time. Agents change state many times a second and a
  // snapshot is large, so changes that arrive during a fetch are answered by
  // a single fetch after it instead of one each.
  const gitDeltasAsked = useRef(false);
  const fetching = useRef(false);
  const fetchAgain = useRef(false);
  const selectedProjectIdRef = useRef(state.selectedProjectId);
  selectedProjectIdRef.current = state.selectedProjectId;

  const fetchState = useCallback(async () => {
    if (fetching.current) {
      fetchAgain.current = true;
      return;
    }
    fetching.current = true;
    try {
      do {
        fetchAgain.current = false;
        const ws = await getState();
        dispatch({ type: "set_workspace", workspace: ws });
        // Once per connection, and only of a daemon that sends them.
        if (ws.supports_git_status_deltas && !gitDeltasAsked.current) {
          gitDeltasAsked.current = true;
          wsRef.current.requestGitStatusDeltas();
        }
        // Auto-select focused project or first project
        if (!selectedProjectIdRef.current) {
          const projectId = ws.focused_project_id ?? ws.projects[0]?.id ?? null;
          if (projectId) dispatch({ type: "select_project", projectId, auto: true });
        }
      } while (fetchAgain.current);
    } catch (e) {
      if (e instanceof AuthError) {
        clearToken();
        setAuthed(false);
      }
    } finally {
      fetching.current = false;
    }
  }, []);

  const handleWsMessage = useCallback(
    (msg: WsOutbound) => {
      switch (msg.type) {
        case "subscribed":
          dispatch({ type: "set_stream_mappings", mappings: msg.mappings });
          break;
        case "auth_ok":
          // A new connection: git status deltas have to be asked for again.
          gitDeltasAsked.current = false;
          fetchState();
          break;
        case "state_changed":
          // Nothing is replayed after a reconnect, so what changed meanwhile has to be fetched.
          fetchState();
          break;
        case "toast":
          dispatch({
            type: "push_toast",
            toast: { id: msg.id, level: msg.level, message: msg.message, detail: msg.detail, ttl_ms: msg.ttl_ms },
          });
          break;
        case "git_status_changed":
          dispatch({ type: "set_git_statuses", statuses: msg.projects });
          break;
        case "git_status_delta":
          dispatch({
            type: "apply_git_status_delta",
            changed: msg.changed ?? {},
            removed: msg.removed ?? [],
          });
          break;
        case "auth_failed":
          clearToken();
          setAuthed(false);
          break;
      }
    },
    [fetchState],
  );

  // Keep a ref to the latest handleWsMessage so the WS effect doesn't
  // need to re-run (and kill the connection) when the handler changes.
  const handleWsMessageRef = useRef(handleWsMessage);
  useEffect(() => { handleWsMessageRef.current = handleWsMessage; });

  // Check auth on mount: pair first when opened from a pairing link.
  useEffect(() => {
    const verify = () => {
      const token = loadToken();
      if (!token) {
        setAuthed(false);
        return;
      }
      // Verify token by fetching state
      getState()
        .then((ws) => {
          dispatch({ type: "set_workspace", workspace: ws });
          const projectId = ws.focused_project_id ?? ws.projects[0]?.id ?? null;
          if (projectId) dispatch({ type: "select_project", projectId, auto: true });
          setAuthed(true);
        })
        .catch((e) => {
          if (e instanceof AuthError) {
            clearToken();
          }
          setAuthed(false);
        });
    };

    const linkCode = takePairCodeFromLocation();
    if (!linkCode) {
      verify();
      return;
    }
    pair(linkCode)
      .catch((e) => {
        // A token held from before still gets in; otherwise the pairing
        // screen says why the link did not.
        const reason = e instanceof Error ? e.message : "pairing failed";
        setPairError(
          `This link's pairing code did not work (${reason}). A link lasts a minute and works once: open Okena again, or enter a code.`,
        );
      })
      .finally(verify);
  }, []);

  // Connect WS when authed — use ref for handler to avoid re-running on handler changes
  useEffect(() => {
    if (!authed) return;
    const ws = wsRef.current;
    const registry = registryRef.current;

    ws.onPtyData = (streamId, data) => registry.write(streamId, data);
    ws.onJson = (msg) => handleWsMessageRef.current(msg);
    ws.onStatus = (status: WsStatus) => dispatch({ type: "set_ws_status", status });
    ws.connect();

    return () => ws.dispose();
  }, [authed]);

  // Token refresh scheduler
  const [refreshCounter, setRefreshCounter] = useState(0);
  useEffect(() => {
    if (!authed) return;
    const ttl = tokenTtlSecs();
    if (ttl <= 0) return;

    // Refresh at 75% of TTL, or immediately if < 6h remaining
    const refreshIn = ttl < 6 * 3600 ? 1000 : ttl * 0.75 * 1000;
    const timer = setTimeout(async () => {
      try {
        await refresh();
      } catch {
        // Will try again on next cycle
      }
      setRefreshCounter((c) => c + 1);
    }, refreshIn);
    return () => clearTimeout(timer);
  }, [authed, refreshCounter]);

  const handlePaired = useCallback(() => {
    setAuthed(true);
    fetchState();
  }, [fetchState]);

  if (authed === null) {
    return (
      <div className="flex items-center justify-center h-screen">
        <div className="text-zinc-500">Connecting...</div>
      </div>
    );
  }

  if (!authed) {
    return <PairingScreen onPaired={handlePaired} initialError={pairError} />;
  }

  return (
    <AppContext.Provider
      value={{
        state,
        dispatch,
        ws: wsRef.current,
        registry: registryRef.current,
        handleWsMessage,
      }}
    >
      <WorkspaceLayout />
    </AppContext.Provider>
  );
}
