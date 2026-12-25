/** Small React helpers shared across pages. No external dependencies. */
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";

import { eventSourceUrl, probeConnection, resetServerUrl } from "./api";
import { connectionStore, type ConnectionState } from "./connection";

export type { ConnectionState, ConnectionStatus } from "./connection";

/**
 * Live reachability of the rally server (see lib/connection.ts). Pages can
 * use this to render an error state instead of their empty state when
 * `status === "offline"`; the root layout already shows a global banner.
 */
export function useConnection(): ConnectionState {
  return useSyncExternalStore(
    connectionStore.subscribe,
    connectionStore.getSnapshot,
    connectionStore.getSnapshot,
  );
}

interface RemoteState<T> {
  data: T;
  loading: boolean;
  /** Message of the last failed load, or null. `data` holds the fallback then. */
  error: string | null;
  reload: () => void;
}

/**
 * Load once per dependency change; ignores stale responses. Never polls.
 * When the connection comes back after being offline, reloads once so a
 * page that rendered its empty fallback during the outage repopulates
 * without a manual refresh.
 */
export function useRemote<T>(
  loader: () => Promise<T>,
  fallback: T,
  deps: readonly unknown[] = [],
): RemoteState<T> {
  const [data, setData] = useState<T>(fallback);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [nonce, setNonce] = useState(0);
  const generation = useRef(0);
  /** Deps of the last successful load; a reload with the same deps that
   *  fails keeps the data already on screen instead of wiping it. */
  const loadedDeps = useRef<readonly unknown[] | null>(null);

  const reload = useCallback(() => setNonce((value) => value + 1), []);

  useEffect(() => {
    let previous = connectionStore.getSnapshot().status;
    return connectionStore.subscribe(() => {
      const status = connectionStore.getSnapshot().status;
      const was = previous;
      previous = status;
      if (was === "offline" && status === "online") reload();
    });
  }, [reload]);

  useEffect(() => {
    const id = ++generation.current;
    const sameDeps =
      loadedDeps.current !== null &&
      loadedDeps.current.length === deps.length &&
      loadedDeps.current.every((dep, index) => Object.is(dep, deps[index]));
    // Switching subject (deps changed): the old data no longer belongs on
    // screen. Reloading the same subject: keep it until fresh data lands.
    if (!sameDeps) setData(fallback);
    setLoading(true);
    void loader()
      .then((value) => {
        if (id === generation.current) {
          loadedDeps.current = deps;
          setData(value);
          setError(null);
        }
      })
      .catch((cause: unknown) => {
        if (id === generation.current) {
          if (!sameDeps) setData(fallback);
          setError(cause instanceof Error ? cause.message : String(cause));
        }
      })
      .finally(() => {
        if (id === generation.current) setLoading(false);
      });
    // The loader is intentionally keyed by `deps`, not by identity.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...deps, nonce]);

  return { data, loading, error, reload };
}

// ---------------------------------------------------------------------------
// Shared Server-Sent Events connection
//
// One EventSource for the whole app, reference-counted by subscribers.
// Previously every hook opened its own connection (a thread page held 3+)
// and `onerror` closed it permanently, so one network blip silently killed
// live updates until reload. Now: subscribers share the socket, errors
// schedule a reconnect with exponential backoff + jitter (re-resolving the
// server URL, in case the server restarted on a new port), and the socket
// closes only when the last subscriber leaves.
// ---------------------------------------------------------------------------

/** One server-sent event, parsed: its `type` and the full payload. */
export interface ServerEvent {
  type: string;
  data: Record<string, unknown>;
}

/** Parse one SSE payload; null when it is not a typed JSON event. */
export function parseServerEvent(raw: string): ServerEvent | null {
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if (parsed === null || typeof parsed !== "object") return null;
    const type = typeof parsed.type === "string" ? parsed.type : "";
    return type ? { type, data: parsed } : null;
  } catch {
    return null;
  }
}

/**
 * The event's payload object. The wire envelope is
 * `{ id, created, type, data: { sessionID, ... } }` and `parseServerEvent`
 * keeps the whole envelope in `data`, so the payload is one level down.
 * Falls back to the envelope itself for flatter payloads.
 */
export function eventPayload(event: ServerEvent): Record<string, unknown> {
  const inner = event.data.data;
  return inner !== null && typeof inner === "object" && !Array.isArray(inner)
    ? (inner as Record<string, unknown>)
    : event.data;
}

/**
 * True when an event concerns `sessionID` (or a child spawned from it).
 * Events with no session id are treated as relevant — filtering must never
 * silently drop a refresh we cannot attribute.
 */
export function isEventForSession(event: ServerEvent, sessionID: string): boolean {
  const payload = eventPayload(event);
  const owner = typeof payload.sessionID === "string" ? payload.sessionID : undefined;
  const parent = typeof payload.parentID === "string" ? payload.parentID : undefined;
  if (owner === undefined && parent === undefined) return true;
  return owner === sessionID || parent === sessionID;
}

const RECONNECT_BASE_MS = 1_000;
const RECONNECT_MAX_MS = 30_000;

/**
 * Equal-jitter exponential backoff: half the (capped) exponential delay is
 * fixed, half is random, so reconnects spread out without ever collapsing
 * to a hot loop. `random` is injectable for tests.
 */
export function reconnectDelayMs(attempt: number, random: () => number = Math.random): number {
  const exponential = Math.min(RECONNECT_MAX_MS, RECONNECT_BASE_MS * 2 ** Math.max(0, attempt));
  const roll = Math.min(1, Math.max(0, random()));
  return Math.round(exponential / 2 + roll * (exponential / 2));
}

type RawEventHandler = (raw: string) => void;

const subscribers = new Set<RawEventHandler>();
const reconnectListeners = new Set<() => void>();
/** False until the stream has opened once; only *re*opens are reconnects. */
let everOpened = false;
let source: EventSource | null = null;
let connecting = false;
let reconnectTimer: number | undefined;
let reconnectAttempt = 0;
/** Bumped on teardown so a late URL resolution cannot resurrect the socket. */
let generation = 0;

function scheduleReconnect(): void {
  if (subscribers.size === 0 || reconnectTimer !== undefined) return;
  const delay = reconnectDelayMs(reconnectAttempt);
  reconnectAttempt += 1;
  reconnectTimer = window.setTimeout(() => {
    reconnectTimer = undefined;
    ensureConnection();
  }, delay);
}

function ensureConnection(): void {
  if (source !== null || connecting || reconnectTimer !== undefined) return;
  if (subscribers.size === 0) return;
  connecting = true;
  const ticket = generation;
  void eventSourceUrl()
    .then((url) => {
      connecting = false;
      if (ticket !== generation || subscribers.size === 0) {
        // Torn down and resubscribed while the URL resolved (StrictMode
        // double effects, fast route switches): the resubscribe saw
        // `connecting` and returned, so retry now or the stream stays
        // dead until the next subscribe cycle.
        if (subscribers.size > 0) ensureConnection();
        return;
      }
      let next: EventSource;
      try {
        next = new EventSource(url);
      } catch {
        scheduleReconnect();
        return;
      }
      source = next;
      next.onopen = () => {
        reconnectAttempt = 0;
        // An open event stream proves the server is reachable.
        connectionStore.markOnline();
        // Events emitted while the socket was down are gone; tell listeners
        // to reload so nothing stays stale until the next event happens.
        if (everOpened) {
          for (const listener of [...reconnectListeners]) {
            try {
              listener();
            } catch {
              // One bad listener must not starve the others.
            }
          }
        }
        everOpened = true;
      };
      next.onmessage = (message) => {
        for (const handler of [...subscribers]) {
          try {
            handler(message.data as string);
          } catch {
            // One bad subscriber must not starve the others.
          }
        }
      };
      next.onerror = () => {
        // Ignore errors from a socket already torn down or replaced.
        if (source !== next) return;
        // Never close permanently: drop this socket (its URL/token may be
        // stale after a server restart) and reconnect with backoff.
        source = null;
        next.close();
        resetServerUrl();
        // Surface a dead server in the banner promptly instead of waiting
        // for the next API call; the probe is deduplicated and skipped
        // while already known-offline.
        if (connectionStore.getSnapshot().status !== "offline") {
          void probeConnection();
        }
        scheduleReconnect();
      };
    })
    .catch(() => {
      connecting = false;
      if (ticket === generation) scheduleReconnect();
      else if (subscribers.size > 0) ensureConnection();
    });
}

function subscribeToEvents(handler: RawEventHandler): () => void {
  subscribers.add(handler);
  ensureConnection();
  return () => {
    subscribers.delete(handler);
    if (subscribers.size > 0) return;
    // Last subscriber left: tear the shared socket down completely.
    generation += 1;
    reconnectAttempt = 0;
    if (reconnectTimer !== undefined) {
      window.clearTimeout(reconnectTimer);
      reconnectTimer = undefined;
    }
    const closing = source;
    source = null;
    closing?.close();
  };
}

export interface MaxWaitDebouncer {
  trigger: () => void;
  dispose: () => void;
}

/**
 * Trailing debounce with a max wait. A plain trailing debounce starves
 * under a continuous event stream (a busy session emits text deltas faster
 * than the debounce window, so the reload never fires); here a burst still
 * coalesces, but the callback runs at most `maxWaitMs` after the first
 * event of the burst.
 */
export function createMaxWaitDebouncer(
  invoke: () => void,
  delayMs = 180,
  maxWaitMs = 1_000,
): MaxWaitDebouncer {
  let trailing: ReturnType<typeof setTimeout> | undefined;
  let deadline: ReturnType<typeof setTimeout> | undefined;
  const clear = () => {
    if (trailing !== undefined) clearTimeout(trailing);
    if (deadline !== undefined) clearTimeout(deadline);
    trailing = undefined;
    deadline = undefined;
  };
  const fire = () => {
    clear();
    invoke();
  };
  return {
    trigger: () => {
      if (deadline === undefined) deadline = setTimeout(fire, maxWaitMs);
      if (trailing !== undefined) clearTimeout(trailing);
      trailing = setTimeout(fire, delayMs);
    },
    dispose: clear,
  };
}

export interface LiveRefreshOptions {
  /** Only refresh for events this accepts (e.g. this thread's session). */
  filter?: (event: ServerEvent) => boolean;
  delayMs?: number;
  maxWaitMs?: number;
}

/**
 * Optional live updates over Server-Sent Events. Refreshes are debounced
 * (with a max wait, so a continuous stream cannot starve them), can be
 * filtered to relevant events, and also fire when the stream reconnects —
 * events missed while it was down would otherwise leave the page stale.
 * There is no polling fallback. Shares the app-wide event stream.
 */
export function useLiveRefresh(
  onEvent: () => void,
  enabled = true,
  options: LiveRefreshOptions = {},
): void {
  const handler = useRef(onEvent);
  handler.current = onEvent;
  const filter = useRef(options.filter);
  filter.current = options.filter;
  const { delayMs = 180, maxWaitMs = 1_000 } = options;

  useEffect(() => {
    if (!enabled) return;
    const debouncer = createMaxWaitDebouncer(() => handler.current(), delayMs, maxWaitMs);
    const unsubscribe = subscribeToEvents((raw) => {
      if (filter.current) {
        const event = parseServerEvent(raw);
        if (!event || !filter.current(event)) return;
      }
      debouncer.trigger();
    });
    const onReconnect = () => debouncer.trigger();
    reconnectListeners.add(onReconnect);
    return () => {
      debouncer.dispose();
      reconnectListeners.delete(onReconnect);
      unsubscribe();
    };
  }, [enabled, delayMs, maxWaitMs]);
}

/**
 * Run `onReconnect` whenever the shared event stream reopens after a drop.
 * For state seeded over REST + patched by SSE (e.g. subagent children):
 * the seed must be refetched because events were missed while down.
 */
export function useServerReconnect(onReconnect: () => void, enabled = true): void {
  const handler = useRef(onReconnect);
  handler.current = onReconnect;
  useEffect(() => {
    if (!enabled) return;
    const listener = () => handler.current();
    reconnectListeners.add(listener);
    // Keep the shared socket alive even with no event subscriber.
    const unsubscribe = subscribeToEvents(() => undefined);
    return () => {
      reconnectListeners.delete(listener);
      unsubscribe();
    };
  }, [enabled]);
}

/**
 * Subscribe to the server's event stream and hand each parsed event to the
 * callback. The refresh hook above only needs "something changed"; features
 * that react to a specific event (notifications) need its type and payload.
 * Shares the app-wide event stream; reconnects with backoff on error.
 */
export function useServerEvents(
  onEvent: (event: ServerEvent) => void,
  enabled = true,
): void {
  const handler = useRef(onEvent);
  handler.current = onEvent;

  useEffect(() => {
    if (!enabled) return;
    return subscribeToEvents((raw) => {
      const event = parseServerEvent(raw);
      if (event) handler.current(event);
    });
  }, [enabled]);
}

/** Close a popover / dialog on outside pointer down or Escape. */
export function useDismiss(active: boolean, dismiss: () => void): void {
  useEffect(() => {
    if (!active) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") dismiss();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, dismiss]);
}
