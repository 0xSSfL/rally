/**
 * A small toast stack fed by the server's event stream.
 *
 * Two events are worth interrupting a person for: a permission request (work
 * is blocked until they answer) and a session going idle (a turn finished).
 * Subagent children going idle do not count, and a parent that idles while
 * its children still work is deferred until the last child idles
 * (lib/turnFinished.ts), so one finished piece of work toasts once.
 * Repeats of the same event for the same session within a few seconds are
 * dropped, since a busy session emits several transitions in a row. When the
 * window is not focused, the same message also goes to the desktop's
 * notification daemon (the `notify_desktop` Tauri command — notify-send /
 * osascript; there is no notification plugin and no OS click callback, so
 * click-to-open lives on the in-app toast's Open button).
 *
 * The same events also play a short generated sound (lib/sounds.ts):
 * `session.idle` → done, `permission.asked` and `form.created` (a
 * structured question parking on the session) → approval, and
 * `session.execution.failed` → error (sound only; the failure itself is
 * already shown in the thread, so no extra toast; likewise a question
 * already renders as a card in the thread). A done sound within a few
 * seconds of an error sound for the same session is suppressed — a
 * failed turn also goes idle. Sounds are gated by their own prefs, not
 * by `notifications`, so a sound-only setup (no toasts) works. The
 * `soundWhen` pref (default background: done only while unfocused or
 * in another thread — a thread visible in a tile counts as watched —
 * error/approval always) and one arbiter in lib/sounds.ts decide
 * whether an event dings. playSound's tri-state outcome decides the
 * OS notification's silence: silent when the Rally tone sounded and
 * when it was deliberately suppressed (never/off/volume-0, coalesced,
 * deduped, burst-capped, done-after-error), unsilent only when
 * rendering genuinely failed, so the OS ding is the fallback and
 * never overrides the user's sound settings.
 *
 * A completion notification carries a preview of the reply (first ~120
 * chars) so it is obvious whether switching back is worth it — unless the
 * notification-privacy preference is on, in which case the body is a
 * generic "Reply ready" and no reply text leaves the app, in-app or OS.
 */
import { invoke } from "@tauri-apps/api/core";
import { useLocation, useNavigate } from "@tanstack/react-router";
import { useCallback, useEffect, useRef, useState } from "react";

import { listMessages, type SessionInfo } from "../lib/api";
import { lastAssistantPreview } from "../lib/exportSession";
import { useServerEvents } from "../lib/hooks";
import { getNotificationPrivacy, getPrefs } from "../lib/prefs";
import {
  installAudioUnlock,
  osNotificationSilent,
  playSound,
  suppressDoneAfterError,
  type SoundContext,
  type SoundOutcome,
} from "../lib/sounds";
import { renderedTileSessionIds, sessionIsWatched } from "../lib/threadTiles";
import { PendingExpiryScheduler, TurnFinishedGate } from "../lib/turnFinished";
import { Icon } from "./icons";

interface Toast {
  id: number;
  title: string;
  body: string;
  tone: "info" | "warning";
  actionLabel?: string;
  actionPath?: string;
}

/** Detail for a toast raised locally (not by the server event stream). */
export interface LocalToastDetail {
  title: string;
  body?: string;
  tone?: "info" | "warning";
  actionLabel?: string;
  /** App-internal path, e.g. `/settings/voice`. */
  actionPath?: string;
}

/** Window event local code dispatches to raise a toast with an action. */
export const LOCAL_TOAST_EVENT = "rally:toast";

/** Raise a local toast, optionally with a navigation action button. */
export function showLocalToast(detail: LocalToastDetail): void {
  window.dispatchEvent(new CustomEvent<LocalToastDetail>(LOCAL_TOAST_EVENT, { detail }));
}

const TOAST_MS = 6000;
/** Action toasts stay longer: the person needs time to decide and click. */
const ACTION_TOAST_MS = 12000;
const DEDUPE_MS = 4000;
const MAX_TOASTS = 3;

/**
 * Best-effort OS notification; only used when the window is in the
 * background. `silent` follows the event's sound outcome (see
 * osNotificationSilent): only a genuine render failure lets the OS
 * add its ding.
 */
function notifyDesktop(title: string, body: string, silent: boolean): void {
  if (document.hasFocus()) return;
  void invoke("notify_desktop", { title, body, silent }).catch(() => undefined);
}

/**
 * Notification-privacy preference (`rally.notificationPrivacy` = "1" hides
 * reply previews), read through prefs.ts so the settings toggle applies
 * live to the next completion notification.
 */
function notificationPrivacyOn(): boolean {
  return getNotificationPrivacy();
}

export function Notifications({ sessions }: { sessions: SessionInfo[] }) {
  const navigate = useNavigate();
  const pathname = useLocation({ select: (location) => location.pathname });
  const [toasts, setToasts] = useState<Toast[]>([]);
  const nextId = useRef(1);
  const recent = useRef(new Map<string, number>());
  /** Last error-sound time per session, for done-after-error suppression. */
  const lastErrorSound = useRef(new Map<string, number>());
  const sessionsRef = useRef(sessions);
  sessionsRef.current = sessions;
  /** Suppresses child idles, defers a parent until its children finish. */
  const turnGate = useRef(new TurnFinishedGate());
  /**
   * Expiry timers for deferred parents, synced with the gate after
   * every gate event (see PendingExpiryScheduler): re-deferral gets a
   * fresh deadline, release/supersede clears the timer. Created
   * lazily so its callback can reach the latest notifyTurnFinished
   * through a ref instead of capturing a stale render's.
   */
  const pendingExpiry = useRef<PendingExpiryScheduler | null>(null);
  const notifyTurnFinishedRef = useRef<(sessionID: string) => void>(() => undefined);
  if (pendingExpiry.current === null) {
    pendingExpiry.current = new PendingExpiryScheduler(turnGate.current, (sessionID) =>
      notifyTurnFinishedRef.current(sessionID),
    );
  }

  const dismiss = useCallback((id: number) => {
    setToasts((current) => current.filter((toast) => toast.id !== id));
  }, []);

  const addToast = useCallback(
    (toast: Omit<Toast, "id">) => {
      const id = nextId.current++;
      setToasts((current) =>
        [
          // A repeat of the same local toast replaces the old one instead
          // of stacking copies of it.
          ...current.filter(
            (candidate) =>
              !toast.actionPath ||
              candidate.title !== toast.title ||
              candidate.actionPath !== toast.actionPath,
          ),
          { ...toast, id },
        ].slice(-MAX_TOASTS),
      );
      window.setTimeout(() => dismiss(id), toast.actionPath ? ACTION_TOAST_MS : TOAST_MS);
    },
    [dismiss],
  );

  /**
   * Claim a dedupe slot for `key`; false when the same event fired within
   * the window. Claimed up front (before any async preview fetch) so a
   * burst of idle events cannot stack duplicate fetches/toasts.
   */
  const claim = useCallback((key: string): boolean => {
    const now = Date.now();
    const last = recent.current.get(key) ?? 0;
    if (now - last < DEDUPE_MS) return false;
    recent.current.set(key, now);
    // The map only needs recent keys; drop stale ones as it grows.
    if (recent.current.size > 64) {
      for (const [entry, at] of recent.current) {
        if (now - at > DEDUPE_MS) recent.current.delete(entry);
      }
    }
    return true;
  }, []);

  // Unlock the AudioContext on the first click/key anywhere, so the
  // first event tone is not dropped by autoplay policy. This
  // component is mounted app-wide (routes/__root.tsx).
  useEffect(() => installAudioUnlock(), []);

  /**
   * Where the person is relative to `sessionID`, for the `soundWhen`
   * rule: window focus/visibility, and whether that session's thread
   * is on screen — the route thread (`/thread/<id>`) or a thread
   * visible in a tile beside it (renderedTileSessionIds reads the
   * live tile DOM, so width-hidden overflow tiles do not count).
   * Watching a tile finish must not ding under the background rule
   * any more than watching the main thread does.
   */
  const soundContext = useCallback(
    (sessionID?: string): SoundContext => {
      const thread = /^\/thread\/(.+)$/.exec(pathname);
      let openSessionID: string | undefined;
      if (thread) {
        try {
          openSessionID = decodeURIComponent(thread[1]!);
        } catch {
          openSessionID = thread[1]; // malformed escape: compare raw
        }
      }
      return {
        windowFocused:
          document.hasFocus() && document.visibilityState === "visible",
        isActiveSession: sessionIsWatched(
          sessionID,
          openSessionID,
          renderedTileSessionIds(),
        ),
        sessionID,
      };
    },
    [pathname],
  );

  const deliver = useCallback(
    (
      title: string,
      body: string,
      tone: Toast["tone"],
      sessionID?: string,
      // The event's tri-state sound outcome; the OS notification
      // waits for it (arbitration is a few hundred ms) and stays
      // silent for sounded/suppressed, speaking only on a genuine
      // render failure. The in-app toast never waits.
      outcome?: Promise<SoundOutcome>,
    ) => {
      addToast({
        title,
        body,
        tone,
        // Clicking (the Open button) navigates to the session.
        ...(sessionID
          ? { actionLabel: "Open", actionPath: `/thread/${encodeURIComponent(sessionID)}` }
          : {}),
      });
      if (outcome) {
        void outcome.then(
          (result) => notifyDesktop(title, body, osNotificationSilent(result)),
          // playSound never rejects; if it somehow did, that is a
          // genuine failure, so the OS ding is the fallback.
          () => notifyDesktop(title, body, false),
        );
      } else {
        notifyDesktop(title, body, false);
      }
    },
    [addToast],
  );

  /**
   * Fire the "Turn finished" sound + toast for a session the gate has
   * released (its own idle, its last busy child's idle, or the pending
   * cap). Dedupe is claimed here, at delivery time, so a deferred
   * parent is not deduped against its own earlier idle.
   */
  const notifyTurnFinished = useCallback(
    (sessionID: string, suppressSound = false) => {
      const prefs = getPrefs();
      if (!claim(`session.idle:${sessionID}`)) return;
      const session = sessionsRef.current.find((candidate) => candidate.id === sessionID);
      const where = session?.title?.trim() || sessionID.slice(0, 12);
      // Done-after-error is a deliberate suppression, not a render
      // failure: the OS notification stays silent behind the error.
      const outcome: Promise<SoundOutcome> =
        suppressSound ||
        suppressDoneAfterError(lastErrorSound.current.get(sessionID), Date.now())
          ? Promise.resolve("suppressed")
          : playSound("done", prefs, soundContext(sessionID));
      if (!prefs.notifications || !prefs.completionAlerts) return;
      const privacy = notificationPrivacyOn();
      if (privacy) {
        // Privacy on: generic body, no reply text — and no fetch either.
        deliver("Turn finished", "Reply ready", "info", sessionID, outcome);
        return;
      }
      // The idle event carries no reply text, so fetch the tail of the
      // session and preview the latest assistant message. Any failure
      // (server gone, tool-only turn) falls back to the session title —
      // the notification itself must never be lost to the preview.
      void listMessages(sessionID)
        .then((messages) => lastAssistantPreview(messages) ?? where)
        .catch(() => where)
        .then((body) => deliver("Turn finished", body, "info", sessionID, outcome));
    },
    [claim, deliver, soundContext],
  );

  notifyTurnFinishedRef.current = notifyTurnFinished;

  // A deferred parent must not wait forever on a child that never
  // ends: the scheduler releases it at the gate's cap. Timers die
  // with the component.
  useEffect(() => {
    const scheduler = pendingExpiry.current;
    return () => scheduler?.clearAll();
  }, []);

  // Local toasts (e.g. "no voice model installed" from the composer mic)
  // are direct feedback for something the person just did, so they are not
  // gated by the notification preferences and never go to the OS daemon.
  useEffect(() => {
    const onLocalToast = (event: Event) => {
      const detail = (event as CustomEvent<LocalToastDetail>).detail;
      if (!detail || typeof detail.title !== "string" || detail.title.length === 0) return;
      const actionLabel =
        typeof detail.actionLabel === "string" && detail.actionLabel.length > 0
          ? detail.actionLabel
          : undefined;
      const actionPath =
        typeof detail.actionPath === "string" && detail.actionPath.startsWith("/")
          ? detail.actionPath
          : undefined;
      addToast({
        title: detail.title,
        body: typeof detail.body === "string" ? detail.body : "",
        tone: detail.tone === "warning" ? "warning" : "info",
        ...(actionLabel && actionPath ? { actionLabel, actionPath } : {}),
      });
    };
    window.addEventListener(LOCAL_TOAST_EVENT, onLocalToast);
    return () => window.removeEventListener(LOCAL_TOAST_EVENT, onLocalToast);
  }, [addToast]);

  const runAction = useCallback(
    (toast: Toast) => {
      dismiss(toast.id);
      if (!toast.actionPath) return;
      // Settings sections are a param route: `/settings/voice` is
      // `/settings/$section` with section `voice`. Threads likewise:
      // `/thread/<id>` is `/thread/$id`.
      const settings = /^\/settings\/(.+)$/.exec(toast.actionPath);
      const thread = /^\/thread\/(.+)$/.exec(toast.actionPath);
      if (settings) {
        void navigate({ to: "/settings/$section", params: { section: settings[1] } });
      } else if (thread) {
        void navigate({
          to: "/thread/$id",
          params: { id: decodeURIComponent(thread[1]!) },
        });
      } else {
        void navigate({ to: toast.actionPath as "/" });
      }
    },
    [dismiss, navigate],
  );

  useServerEvents(({ type, data }) => {
    const prefs = getPrefs();
    const payload = (data.data ?? {}) as Record<string, unknown>;
    const sessionID = typeof payload.sessionID === "string" ? payload.sessionID : undefined;
    const session = sessionID
      ? sessionsRef.current.find((candidate) => candidate.id === sessionID)
      : undefined;
    const where = session?.title?.trim() || (sessionID ? sessionID.slice(0, 12) : "thread");

    if (type === "permission.asked") {
      const action = typeof payload.action === "string" ? payload.action : "A tool";
      const resources = Array.isArray(payload.resources)
        ? payload.resources.filter((value): value is string => typeof value === "string")
        : [];
      if (!claim(`${type}:${sessionID}:${action}`)) return;
      const outcome = playSound("approval", prefs, soundContext(sessionID));
      if (!prefs.notifications) return;
      deliver(
        "Permission needed",
        `${where}: ${action}${resources.length > 0 ? ` (${resources.slice(0, 2).join(", ")})` : ""}`,
        "warning",
        sessionID,
        outcome,
      );
    } else if (type === "form.created") {
      // A structured question parked on a session: work blocks on the
      // answer, same as a permission request. Sound only — the question
      // card itself renders in the thread. Payload: `{ form: {...} }`.
      const form =
        payload.form !== null && typeof payload.form === "object"
          ? (payload.form as Record<string, unknown>)
          : {};
      const formID = typeof form.id === "string" ? form.id : undefined;
      if (!claim(`${type}:${formID ?? sessionID}`)) return;
      void playSound("approval", prefs, soundContext(sessionID));
    } else if (
      type === "session.created" ||
      type === "session.execution.started" ||
      type === "session.execution.succeeded" ||
      type === "session.execution.failed" ||
      type === "session.execution.interrupted" ||
      type === "session.deleted" ||
      type === "session.idle"
    ) {
      // The gate tracks busy children: a child ending (idle, succeeded,
      // failed, interrupted, deleted) never toasts for itself but may
      // release a deferred parent; a parent idle defers until its last
      // busy child ends (capped by the pending-expiry scheduler). A
      // root's succeeded/interrupted/deleted never toasts by itself —
      // idle stays the toast trigger. The gate returns who to notify
      // now, if anyone.
      const parentIDHint =
        typeof payload.parentID === "string" ? payload.parentID : undefined;
      const gateSessionID =
        sessionID ??
        (type === "session.created" && typeof payload.id === "string"
          ? payload.id
          : undefined);
      const notify = turnGate.current.handle(
        type,
        gateSessionID,
        sessionsRef.current,
        Date.now(),
        parentIDHint,
      );
      // Keep expiry timers in step with the gate: a deferral (or
      // re-deferral) gets a timer for its own deadline; a release or
      // a superseding new turn clears the old one, so a later
      // deferral is never left without a cap.
      if (gateSessionID) pendingExpiry.current?.sync(gateSessionID);
      if (notify && notify !== gateSessionID) pendingExpiry.current?.sync(notify);
      if (type === "session.execution.failed") {
        if (claim(`${type}:${sessionID}`)) {
          lastErrorSound.current.set(sessionID ?? "", Date.now());
          void playSound("error", prefs, soundContext(sessionID));
        }
        // A failed last child releases its deferred parent; the error
        // sound just played, so the done sound stays suppressed.
        if (notify) notifyTurnFinished(notify, true);
      } else if (notify) {
        // Idle root, or a deferred parent released by its last busy
        // child ending (idle / succeeded / interrupted / deleted).
        notifyTurnFinished(notify);
      }
    }
  });

  if (toasts.length === 0) return null;
  return (
    <div
      aria-live="polite"
      className="pointer-events-none fixed bottom-4 end-4 z-toast flex w-[min(20rem,calc(100vw-2rem))] flex-col gap-2"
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
            {toast.body && (
              <p
                dir="auto"
                className="mt-0.5 line-clamp-3 break-words text-11 text-muted"
                title={toast.body}
              >
                {toast.body}
              </p>
            )}
            {toast.actionLabel && toast.actionPath && (
              <button
                type="button"
                onClick={() => runAction(toast)}
                className="mt-1.5 rounded-md border border-border bg-canvas px-2 py-1 text-11 font-medium text-accent outline-none hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary"
              >
                {toast.actionLabel}
              </button>
            )}
          </div>
          <button
            type="button"
            aria-label="Dismiss notification"
            onClick={() => dismiss(toast.id)}
            className="grid size-5 shrink-0 place-items-center rounded text-muted outline-none hover:bg-surface hover:text-foreground"
          >
            <Icon name="x" className="size-3.5" />
          </button>
        </div>
      ))}
    </div>
  );
}
