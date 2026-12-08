import { useCallback } from "react";
import { postAction } from "../api/client";
import type { ActionRequest } from "../api/types";
import { useApp } from "../state/store";

let failureSeq = 0;

/**
 * Post an action and say so when it fails. Resolves to the reply, or
 * `undefined` after a failure, which has already been shown as a toast.
 */
export function useAction(): (action: ActionRequest, what?: string) => Promise<unknown | undefined> {
  const { dispatch } = useApp();
  return useCallback(
    async (action, what) => {
      try {
        return await postAction(action);
      } catch (e) {
        dispatch({
          type: "push_toast",
          toast: {
            id: `action-failed-${failureSeq++}`,
            level: "error",
            message: what ? `${what} failed` : "Action failed",
            detail: e instanceof Error ? e.message : String(e),
            ttl_ms: 8000,
          },
        });
        return undefined;
      }
    },
    [dispatch],
  );
}
