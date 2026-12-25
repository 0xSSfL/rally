/**
 * Reachability of the local `rally serve` instance, as a tiny subscribable
 * store.
 *
 * Why this exists (audit W1): the API helpers degrade to empty values so a
 * missing server never crashes the UI, but that made "server is down"
 * indistinguishable from "you have no projects". Every request outcome is
 * recorded here instead of being silently swallowed, and the root layout
 * renders a persistent banner while the status is `offline`. Pages can read
 * the same state through `useConnection` (lib/hooks.ts) to tell an error
 * apart from a genuinely empty result.
 *
 * Reachability is deliberately narrow: only a transport failure (no HTTP
 * response at all) means `offline`. An HTTP error status proves the server
 * answered — an old server 404ing `/api/machine` is reachable, not down —
 * so it is recorded as `lastError` with status `online` and never raises
 * the banner.
 */

export type ConnectionStatus = "unknown" | "online" | "offline";

export interface ConnectionState {
  status: ConnectionStatus;
  /** Message of the most recent failure, or null after a clean success. */
  lastError: string | null;
  /** Epoch ms of the last recorded outcome, or null before any request. */
  lastCheckedAt: number | null;
  /** Epoch ms when the status last became `online`, or null if it never has. */
  lastOnlineAt: number | null;
  /** Transport failures in a row; reset by any HTTP response. */
  consecutiveFailures: number;
}

export const INITIAL_CONNECTION_STATE: ConnectionState = {
  status: "unknown",
  lastError: null,
  lastCheckedAt: null,
  lastOnlineAt: null,
  consecutiveFailures: 0,
};

/** Only "no response at all" (status 0) is a reachability failure. */
export function isUnreachableStatus(status: number | undefined): boolean {
  return status === 0;
}

/**
 * Banner copy for a state, or null when no banner should show. Kept pure so
 * the wording — especially "your data is not gone" — is unit-testable.
 */
export function connectionBannerMessage(state: ConnectionState): string | null {
  if (state.status !== "offline") return null;
  return "Can't reach the rally server. Your projects and threads are not gone — this view just can't load them right now.";
}

export interface ConnectionStore {
  getSnapshot: () => ConnectionState;
  subscribe: (listener: () => void) => () => void;
  /** A request succeeded (or the event stream opened): we are reachable. */
  markOnline: (at?: number) => void;
  /** No HTTP response at all: the server is unreachable. */
  markOffline: (message: string, at?: number) => void;
  /** The server answered with an error status: reachable, but record it. */
  markRequestError: (message: string, at?: number) => void;
  /** Back to `unknown` (tests, and a hard reconnect reset). */
  reset: () => void;
}

export function createConnectionStore(): ConnectionStore {
  let state: ConnectionState = { ...INITIAL_CONNECTION_STATE };
  const listeners = new Set<() => void>();

  const emit = (next: ConnectionState) => {
    state = next;
    for (const listener of [...listeners]) listener();
  };

  return {
    getSnapshot: () => state,

    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },

    markOnline: (at = Date.now()) => {
      if (state.status === "online" && state.lastError === null) {
        // Steady state: refresh the timestamp silently instead of notifying
        // every subscriber on every successful request.
        state.lastCheckedAt = at;
        return;
      }
      emit({
        status: "online",
        lastError: null,
        lastCheckedAt: at,
        lastOnlineAt: at,
        consecutiveFailures: 0,
      });
    },

    markOffline: (message, at = Date.now()) => {
      if (state.status === "offline" && state.lastError === message) {
        // A burst of parallel requests failing the same way is one outage,
        // not N banner re-renders.
        state.lastCheckedAt = at;
        state.consecutiveFailures += 1;
        return;
      }
      emit({
        status: "offline",
        lastError: message,
        lastCheckedAt: at,
        lastOnlineAt: state.lastOnlineAt,
        consecutiveFailures: state.consecutiveFailures + 1,
      });
    },

    markRequestError: (message, at = Date.now()) => {
      if (state.status === "online" && state.lastError === message) {
        state.lastCheckedAt = at;
        return;
      }
      emit({
        status: "online",
        lastError: message,
        lastCheckedAt: at,
        lastOnlineAt: state.status === "online" ? state.lastOnlineAt : at,
        consecutiveFailures: 0,
      });
    },

    reset: () => emit({ ...INITIAL_CONNECTION_STATE }),
  };
}

/** The app-wide store `lib/api.ts` records into and the UI subscribes to. */
export const connectionStore: ConnectionStore = createConnectionStore();
