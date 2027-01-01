/**
 * Legitimate quota wait visibility: the backend queues a turn until a
 * provider-declared reset (`session.retry.scheduled`, published by
 * `rally-core/src/retry.rs::wait`) instead of evading the limit. This module
 * parses that event and formats the live countdown the composer banner shows.
 * Approved free failover happens server-side; the GUI only narrates it.
 */

import { api } from "./api";

export interface QuotaWait {
  sessionId: string;
  assistantMessageId?: string;
  attempt: number;
  /** Epoch ms when the turn auto-continues (provider-declared reset). */
  at: number;
  errorKind: string;
  message: string;
  /** True for quota/rate-limit kinds; false for a plain retry backoff. */
  limit: boolean;
}

/** Error kinds that mean "a legitimate limit was hit", not a transient fault. */
const LIMIT_KINDS = new Set([
  "provider.quota",
  "provider.free-limit",
  "provider.rate-limit",
  "provider.budget-limit",
  "provider.model-budget-limit",
  "provider.chatgpt-limit",
  "provider.go-limit",
]);

export function isLimitKind(kind: string): boolean {
  return LIMIT_KINDS.has(kind);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Parse a `session.retry.scheduled` payload (`{sessionID, assistantMessageID,
 * attempt, at, error:{type,message}}`). Returns null for anything malformed —
 * the banner never invents a wait the server did not schedule.
 */
export function parseRetryScheduled(payload: Record<string, unknown>): QuotaWait | null {
  const sessionId = typeof payload.sessionID === "string" ? payload.sessionID : "";
  const at = typeof payload.at === "number" && Number.isFinite(payload.at) ? payload.at : 0;
  if (!sessionId || at <= 0) return null;
  const error = isRecord(payload.error) ? payload.error : {};
  const errorKind = typeof error.type === "string" ? error.type : "";
  return {
    sessionId,
    assistantMessageId:
      typeof payload.assistantMessageID === "string" ? payload.assistantMessageID : undefined,
    attempt: typeof payload.attempt === "number" ? payload.attempt : 1,
    at,
    errorKind,
    message: typeof error.message === "string" ? error.message : "",
    limit: isLimitKind(errorKind),
  };
}

/** Events that prove the wait ended (resumed, finished, or was cancelled). */
const WAIT_ENDING = new Set([
  "session.step.started",
  "session.reasoning.started",
  "session.text.started",
  "session.tool.input.started",
  "session.tool.called",
  "session.compaction.started",
  "session.compaction.ended",
  "session.compaction.failed",
  "session.execution.succeeded",
  "session.execution.failed",
  "session.execution.interrupted",
  "session.idle",
]);

export function waitEndedBy(eventType: string): boolean {
  return WAIT_ENDING.has(eventType);
}

/** `42:17`, `1:02:03`, `0:07`; `now` once the reset instant has passed. */
export function countdownLabel(at: number, now: number): string {
  const seconds = Math.ceil((at - now) / 1000);
  if (seconds <= 0) return "now";
  const pad = (n: number) => String(n).padStart(2, "0");
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  const s = seconds % 60;
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

/** Local clock time of the reset, e.g. `14:32`. */
export function clockLabel(at: number): string {
  return new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

/**
 * The banner (and its Cancel queue, wired to that composer's `onStop`)
 * belongs only to the composer writing to the session the wait is for.
 * `sessionId` comes from the global active session, so every other
 * composer on screen (home, another thread) must not render it — its
 * stop button would interrupt the wrong session.
 */
export function composerOwnsSession(
  contextKey: string | undefined,
  sessionId: string | undefined,
): boolean {
  return contextKey !== undefined && sessionId !== undefined && contextKey === sessionId;
}

/** Health states that mean a legitimate limit, not a transient fault. */
export function isLimitHealthState(state: string): boolean {
  return state === "quota_exhausted" || state === "rate_limited";
}

export interface HealthRowLike {
  state: string;
  available: boolean;
  retryAt?: number;
  errorKind?: string;
}

/**
 * May the wait banner name this health row's provider/model as the one
 * that hit the limit? Only when the row is itself in a limit state and
 * demonstrably describes the same wait: its cooldown ends at (about)
 * the wait's auto-continue instant, and the error kinds agree when both
 * are known. The row is for the *selected* model, which the user may
 * have changed mid-wait — naming it on state alone misattributes.
 */
export function healthRowMatchesWait(row: HealthRowLike | undefined, wait: QuotaWait): boolean {
  if (!row || row.available || !isLimitHealthState(row.state)) return false;
  if (row.retryAt === undefined || Math.abs(row.retryAt - wait.at) > 120_000) return false;
  if (row.errorKind && wait.errorKind && row.errorKind !== wait.errorKind) return false;
  return true;
}

/**
 * A failover line belongs in the banner only while it is fresh news
 * about this wait, not as a permanent caption from an old switch.
 */
export function failoverIsRecent(failover: { at: number } | undefined, now: number): boolean {
  return (
    failover !== undefined &&
    failover.at > 0 &&
    failover.at <= now + 5_000 &&
    now - failover.at <= 15 * 60_000
  );
}

/**
 * Health-only limit banner (no scheduled wait): only while a turn is
 * actually running. Idle, it is a stale nag about a model the user may
 * not even send to; the health chip already carries the state.
 */
export function shouldShowHealthLimit(
  busy: boolean,
  row: HealthRowLike | undefined,
  now: number,
): boolean {
  return Boolean(
    busy &&
      row &&
      !row.available &&
      isLimitHealthState(row.state) &&
      row.retryAt !== undefined &&
      row.retryAt > now,
  );
}

/** Once the reset instant passes the turn is resuming; cancel is over. */
export function cancelQueueVisible(wait: QuotaWait, now: number): boolean {
  return wait.at > now;
}

/**
 * Why the turn is waiting, in plain words. Distinguishes a legitimate limit
 * (quota/rate) from a transient connection fault (reconnecting) so the
 * banner never calls a network drop a limit or vice versa.
 */
export function waitReasonLabel(errorKind: string): string {
  switch (errorKind) {
    case "provider.quota":
    case "provider.free-limit":
    case "provider.budget-limit":
    case "provider.model-budget-limit":
    case "provider.chatgpt-limit":
    case "provider.go-limit":
      return "Usage limit reached";
    case "provider.rate-limit":
      return "Rate limited";
    case "provider.transport":
    case "provider.no-route":
      return "Connection lost — reconnecting";
    case "provider.timeout":
      return "Provider timed out — retrying";
    case "provider.internal":
      return "Provider overloaded — retrying";
    case "provider.auth":
      return "Authentication failed";
    default:
      return "Waiting to retry";
  }
}

/**
 * Retry now: resume this session's parked retry/quota wait immediately
 * (one manual attempt; if the limit still holds, the backend queues or
 * fails honestly again). Throws with the server's message on refusal.
 */
export async function resumeWait(sessionId: string): Promise<void> {
  const raw = await api<unknown>("/rally/provider-health/action", {
    method: "POST",
    body: { action: "resume_wait", sessionID: sessionId },
  });
  const record =
    typeof raw === "object" && raw !== null && !Array.isArray(raw)
      ? (raw as Record<string, unknown>)
      : {};
  if (record.ok !== true) {
    throw new Error(
      typeof record.message === "string" && record.message
        ? record.message
        : "Nothing to resume",
    );
  }
}
