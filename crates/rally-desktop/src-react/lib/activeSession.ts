/**
 * The thread the dock is looking at, shared between the route tree and the
 * terminal drawer.
 *
 * `__root.tsx` knows which session the current route shows, but the terminal
 * drawer lives in `PersistentActionDock`, which is mounted once at the app root
 * and deliberately reads no route state. `SessionBridge` copies the route's
 * session into this tiny module store and the drawer subscribes with
 * `useActiveSession()`, so the drawer can create and adopt the terminals that
 * belong to the open session.
 *
 * This is a separate store from the one inside `details.tsx` on purpose: the
 * Details panel keeps its own state private and that store unmounts with the
 * tab, while the terminal drawer needs the session for as long as the app runs.
 */
import { useEffect, useSyncExternalStore } from "react";

import type { SessionInfo } from "./api";

let current: SessionInfo | undefined;
const subscribers = new Set<() => void>();

const subscribe = (listener: () => void) => {
  subscribers.add(listener);
  return () => {
    subscribers.delete(listener);
  };
};
const read = () => current;

/** Publish the route's active session (`undefined` when the route has none). */
export function setActiveSession(session: SessionInfo | undefined): void {
  if (session === current) return;
  current = session;
  for (const listener of subscribers) listener();
}

/** Current active session without subscribing; for event handlers. */
export function getActiveSession(): SessionInfo | undefined {
  return current;
}

/** Subscribe to the active session. */
export function useActiveSession(): SessionInfo | undefined {
  return useSyncExternalStore(subscribe, read, () => undefined);
}

/**
 * Keeps the store in sync with the route. Rendered once by `__root.tsx` next to
 * the dock; it paints nothing.
 */
export function SessionBridge({ session }: { session?: SessionInfo }) {
  useEffect(() => {
    setActiveSession(session);
    return () => {
      setActiveSession(undefined);
    };
  }, [session]);
  return null;
}
