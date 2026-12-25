/**
 * Server-backed queue of prompts waiting behind the running turn.
 *
 * The inbox is the source of truth: it is read once per session, refreshed by
 * live SSE events (never polled), and a cancel asks the server to drop one row.
 */
import { useCallback } from "react";

import {
  cancelSessionInbox,
  listSessionInbox,
  type SessionInboxItem,
} from "../lib/api";
import { useLiveRefresh, useRemote } from "../lib/hooks";

export interface SessionQueue {
  items: SessionInboxItem[];
  loading: boolean;
  reload: () => void;
  cancel: (inboxID: string) => void;
}

export function useSessionQueue(sessionID: string | null | undefined): SessionQueue {
  const { data, loading, reload } = useRemote<SessionInboxItem[]>(
    () => (sessionID ? listSessionInbox(sessionID) : Promise.resolve([])),
    [],
    [sessionID ?? ""],
  );

  // Enqueue/cancel/delivery events keep the strip in sync; no polling.
  useLiveRefresh(reload, Boolean(sessionID));

  const cancel = useCallback(
    (inboxID: string) => {
      if (!sessionID) return;
      void cancelSessionInbox(sessionID, inboxID).finally(reload);
    },
    [sessionID, reload],
  );

  return { items: data, loading, reload, cancel };
}
