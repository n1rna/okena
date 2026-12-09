import { useCallback, useEffect, useRef } from "react";
import { postAction } from "../api/client";
import { useApp } from "../state/store";
import {
  POLL_INTERVAL_MS,
  blockingCount,
  fetchSetupStatus,
  mayPoll,
  setupDismissed,
  shouldAutoOpen,
} from "../utils/setup";

/**
 * Keeps the daemon's setup checklist in the store, for the Setup page and the
 * sidebar's count.
 *
 * Read once on load, which is also when the page opens by itself; again
 * whenever something asks (`refresh_setup`: after a row's action, the Refresh
 * button); and by itself every 30 s while the page is open, or when the tab
 * comes back while something is left. The action shells out to `gh`, so the
 * reads nobody asked for are held to one per 15 s and never happen in a hidden
 * tab (`mayPoll`).
 */
export function useSetupStatus(): void {
  const { state, dispatch } = useApp();
  const lastFetch = useRef<number | null>(null);
  const fetching = useRef(false);
  const again = useRef(false);
  const loaded = useRef(false);

  const read = useCallback(async (): Promise<void> => {
    // A read asked for during one (an action just finished) is answered by
    // one more after it, since the one in flight may predate the change.
    if (fetching.current) {
      again.current = true;
      return;
    }
    fetching.current = true;
    try {
      let status;
      do {
        again.current = false;
        lastFetch.current = Date.now();
        status = await fetchSetupStatus(postAction);
      } while (again.current);
      dispatch({ type: "set_setup_status", status, error: null });
      // The first read of a visit is when the page opens by itself.
      if (!loaded.current) {
        loaded.current = true;
        if (shouldAutoOpen(status, setupDismissed(window.localStorage))) {
          dispatch({ type: "set_setup_open", open: true });
        }
      }
    } catch (e) {
      dispatch({
        type: "set_setup_status",
        status: null,
        error: e instanceof Error ? e.message : String(e),
      });
    } finally {
      fetching.current = false;
    }
  }, [dispatch]);

  // On load, and whenever asked.
  const seq = state.setupRefreshSeq;
  useEffect(() => {
    void read();
  }, [seq, read]);

  // By itself: while the page is open, or while the sidebar counts something left.
  const open = state.setupOpen;
  const watching = open || blockingCount(state.setupStatus) > 0;
  useEffect(() => {
    if (!watching) return;
    const poll = () => {
      if (mayPoll(Date.now(), lastFetch.current, document.hidden)) void read();
    };
    document.addEventListener("visibilitychange", poll);
    window.addEventListener("focus", poll);
    const timer = open ? setInterval(poll, POLL_INTERVAL_MS) : null;
    return () => {
      document.removeEventListener("visibilitychange", poll);
      window.removeEventListener("focus", poll);
      if (timer) clearInterval(timer);
    };
  }, [watching, open, read]);
}
