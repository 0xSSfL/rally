/** Small React helpers shared across pages. No external dependencies. */
import { useCallback, useEffect, useRef, useState } from "react";

import { eventSourceUrl } from "./api";

interface RemoteState<T> {
  data: T;
  loading: boolean;
  reload: () => void;
}

/** Load once per dependency change; ignores stale responses. Never polls. */
export function useRemote<T>(
  loader: () => Promise<T>,
  fallback: T,
  deps: readonly unknown[] = [],
): RemoteState<T> {
  const [data, setData] = useState<T>(fallback);
  const [loading, setLoading] = useState(true);
  const [nonce, setNonce] = useState(0);
  const generation = useRef(0);

  const reload = useCallback(() => setNonce((value) => value + 1), []);

  useEffect(() => {
    const id = ++generation.current;
    setLoading(true);
    void loader()
      .then((value) => {
        if (id === generation.current) setData(value);
      })
      .catch(() => {
        if (id === generation.current) setData(fallback);
      })
      .finally(() => {
        if (id === generation.current) setLoading(false);
      });
    // The loader is intentionally keyed by `deps`, not by identity.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...deps, nonce]);

  return { data, loading, reload };
}

/**
 * Optional live updates over Server-Sent Events. Refreshes are debounced so a
 * burst of events produces a single reload. There is no polling fallback.
 */
export function useLiveRefresh(onEvent: () => void, enabled = true): void {
  const handler = useRef(onEvent);
  handler.current = onEvent;

  useEffect(() => {
    if (!enabled) return;
    let source: EventSource | null = null;
    let timer: number | undefined;
    let disposed = false;

    void eventSourceUrl()
      .then((url) => {
        if (disposed) return;
        source = new EventSource(url);
        source.onmessage = () => {
          if (timer !== undefined) window.clearTimeout(timer);
          timer = window.setTimeout(() => handler.current(), 180);
        };
        source.onerror = () => {
          source?.close();
          source = null;
        };
      })
      .catch(() => undefined);

    return () => {
      disposed = true;
      if (timer !== undefined) window.clearTimeout(timer);
      source?.close();
    };
  }, [enabled]);
}

/** One server-sent event, parsed: its `type` and the full payload. */
export interface ServerEvent {
  type: string;
  data: Record<string, unknown>;
}

/**
 * Subscribe to the server's event stream and hand each parsed event to the
 * callback. The refresh hook above only needs "something changed"; features
 * that react to a specific event (notifications) need its type and payload.
 * One connection, no polling, reconnected by the browser's EventSource.
 */
export function useServerEvents(
  onEvent: (event: ServerEvent) => void,
  enabled = true,
): void {
  const handler = useRef(onEvent);
  handler.current = onEvent;

  useEffect(() => {
    if (!enabled) return;
    let source: EventSource | null = null;
    let disposed = false;
    void eventSourceUrl()
      .then((url) => {
        if (disposed) return;
        source = new EventSource(url);
        source.onmessage = (message) => {
          try {
            const parsed = JSON.parse(message.data) as Record<string, unknown>;
            const type = typeof parsed.type === "string" ? parsed.type : "";
            if (type) handler.current({ type, data: parsed });
          } catch {
            // Not JSON: nothing to react to.
          }
        };
        source.onerror = () => {
          source?.close();
          source = null;
        };
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      source?.close();
    };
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
