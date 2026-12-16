/**
 * A small toast stack fed by the server's event stream.
 *
 * Two events are worth interrupting a person for: a permission request (work
 * is blocked until they answer) and a session going idle (a turn finished).
 * Repeats of the same event for the same session within a few seconds are
 * dropped, since a busy session emits several transitions in a row. When the
 * window is not focused, the same message also goes to the desktop's
 * notification daemon.
 */
import { invoke } from "@tauri-apps/api/core";
import { useCallback, useRef, useState } from "react";

import type { SessionInfo } from "../lib/api";
import { useServerEvents } from "../lib/hooks";

interface Toast {
  id: number;
  title: string;
  body: string;
  tone: "info" | "warning";
}

const TOAST_MS = 6000;
const DEDUPE_MS = 4000;
const MAX_TOASTS = 3;

/** Best-effort OS notification; only used when the window is in the background. */
function notifyDesktop(title: string, body: string): void {
  if (document.hasFocus()) return;
  void invoke("notify_desktop", { title, body }).catch(() => undefined);
}

export function Notifications({ sessions }: { sessions: SessionInfo[] }) {
  const [toasts, setToasts] = useState<Toast[]>([]);
  const nextId = useRef(1);
  const recent = useRef(new Map<string, number>());
  const sessionsRef = useRef(sessions);
  sessionsRef.current = sessions;

  const dismiss = useCallback((id: number) => {
    setToasts((current) => current.filter((toast) => toast.id !== id));
  }, []);

  const push = useCallback(
    (key: string, title: string, body: string, tone: Toast["tone"]) => {
      const now = Date.now();
      const last = recent.current.get(key) ?? 0;
      if (now - last < DEDUPE_MS) return;
      recent.current.set(key, now);
      // The map only needs recent keys; drop stale ones as it grows.
      if (recent.current.size > 64) {
        for (const [entry, at] of recent.current) {
          if (now - at > DEDUPE_MS) recent.current.delete(entry);
        }
      }
      const id = nextId.current++;
      setToasts((current) => [...current, { id, title, body, tone }].slice(-MAX_TOASTS));
      window.setTimeout(() => dismiss(id), TOAST_MS);
      notifyDesktop(title, body);
    },
    [dismiss],
  );

  useServerEvents(({ type, data }) => {
    const payload = (data.data ?? {}) as Record<string, unknown>;
    const sessionID = typeof payload.sessionID === "string" ? payload.sessionID : undefined;
    const session = sessionID
      ? sessionsRef.current.find((candidate) => candidate.id === sessionID)
      : undefined;
    const where = session?.title?.trim() || (sessionID ? sessionID.slice(0, 12) : "session");

    if (type === "permission.asked") {
      const action = typeof payload.action === "string" ? payload.action : "A tool";
      const resources = Array.isArray(payload.resources)
        ? payload.resources.filter((value): value is string => typeof value === "string")
        : [];
      push(
        `${type}:${sessionID}:${action}`,
        "Permission needed",
        `${where}: ${action}${resources.length > 0 ? ` (${resources.slice(0, 2).join(", ")})` : ""}`,
        "warning",
      );
    } else if (type === "session.idle") {
      push(`${type}:${sessionID}`, "Turn finished", where, "info");
    }
  });

  if (toasts.length === 0) return null;
  return (
    <div
      aria-live="polite"
      className="pointer-events-none fixed bottom-4 right-4 z-[60] flex w-80 flex-col gap-2"
    >
      {toasts.map((toast) => (
        <div
          key={toast.id}
          role="status"
          className="pointer-events-auto flex items-start gap-2 rounded-lg border border-border bg-raised/95 p-3 shadow-xl backdrop-blur-md"
        >
          <span
            aria-hidden="true"
            className={`mt-1 size-1.5 shrink-0 rounded-full ${
              toast.tone === "warning" ? "bg-warning" : "bg-accent"
            }`}
          />
          <div className="min-w-0 flex-1">
            <p className="text-xs font-medium text-foreground">{toast.title}</p>
            <p className="mt-0.5 truncate text-11 text-muted">{toast.body}</p>
          </div>
          <button
            type="button"
            aria-label="Dismiss notification"
            onClick={() => dismiss(toast.id)}
            className="grid size-5 shrink-0 place-items-center rounded text-muted outline-none hover:bg-surface hover:text-foreground"
          >
            ×
          </button>
        </div>
      ))}
    </div>
  );
}
