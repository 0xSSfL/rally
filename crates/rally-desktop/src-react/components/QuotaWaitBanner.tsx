import { useEffect, useState } from "react";

import {
  cancelQueueVisible,
  clockLabel,
  countdownLabel,
  failoverIsRecent,
  healthRowMatchesWait,
  resumeWait,
  shouldShowHealthLimit,
  waitReasonLabel,
  type QuotaWait,
} from "../lib/quotaWait";
import {
  failoverLine,
  healthStateLabel,
  type ProviderFailover,
  type ProviderHealthRow,
} from "../lib/providerHealth";
import { Icon } from "./icons";

/**
 * Clean, non-alarming quota banner above the composer. Two states, both fed
 * by real backend signals only:
 *  - an active queued-until-reset wait (`session.retry.scheduled`): limit
 *    hit, live countdown to the provider-declared reset, auto-continue time,
 *    and a Cancel queue button wired to the real session interrupt. A
 *    non-limit retry backoff renders neutral with a plain Stop instead.
 *  - the selected model is cooling down (Provider Health), only while a
 *    turn is running: limit hit, countdown to retry, and what happens next
 *    (a named approved fallback when one is actually known / queue).
 * Nothing here evades a limit; it narrates detect → countdown → approved
 * free failover → queue until reset. The caller gates rendering on this
 * composer owning the session, so Cancel can never stop another thread.
 */
export function QuotaWaitBanner({
  wait,
  healthRow,
  failover,
  busy = false,
  waitForReset,
  onCancelQueue,
  onDismissLimit,
}: {
  wait: QuotaWait | null;
  healthRow?: ProviderHealthRow;
  /** Last failover, only when it belongs to this session. */
  failover?: ProviderFailover;
  /** A turn is running in this composer; gates the health-only branch. */
  busy?: boolean;
  waitForReset?: boolean;
  /** Real cancel: interrupts the session execution sleeping in the wait. */
  onCancelQueue?: () => void | Promise<void>;
  onDismissLimit?: () => void;
}) {
  const [now, setNow] = useState(() => Date.now());
  const [cancelling, setCancelling] = useState(false);
  const [cancelError, setCancelError] = useState<string | null>(null);
  const [resuming, setResuming] = useState(false);
  const target = wait?.at ?? healthRow?.retryAt;
  const ticking = target !== undefined && target > now;

  useEffect(() => {
    if (!ticking) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [ticking, target]);

  useEffect(() => {
    setCancelling(false);
    setResuming(false);
    setCancelError(null);
    setNow(Date.now());
  }, [wait?.at, wait?.sessionId]);

  if (wait) {
    const resumed = !cancelQueueVisible(wait, now);
    // Name the provider/model only when the health row is in a limit
    // state and demonstrably describes this same wait; the row follows
    // the selected model, which may have changed since the limit hit.
    const named = wait.limit && healthRowMatchesWait(healthRow, wait) ? healthRow : undefined;
    const recentFailover = failoverIsRecent(failover, now) ? failover : undefined;
    const cancel = async () => {
      if (!onCancelQueue || cancelling) return;
      setCancelling(true);
      setCancelError(null);
      try {
        // Reset on resolve as well as failure: if the interrupt lands
        // but no end event clears the banner, the button must not sit
        // on "Cancelling…" forever. A timeout surfaces instead of
        // hanging the same way.
        await Promise.race([
          Promise.resolve(onCancelQueue()),
          new Promise((_, reject) =>
            window.setTimeout(() => reject(new Error("cancel was not confirmed")), 10_000),
          ),
        ]);
      } catch (cause) {
        setCancelError(
          cause instanceof Error && cause.message
            ? `Couldn't cancel: ${cause.message}`
            : "Couldn't cancel the queue.",
        );
      } finally {
        setCancelling(false);
      }
    };
    const retryNow = async () => {
      if (resuming) return;
      setResuming(true);
      setCancelError(null);
      try {
        await resumeWait(wait.sessionId);
        // The turn resuming ends the wait via its events; if none arrive,
        // the stale-wait timeout in the composer clears the banner.
      } catch (cause) {
        setCancelError(
          cause instanceof Error && cause.message
            ? `Couldn't retry now: ${cause.message}`
            : "Couldn't retry now.",
        );
      } finally {
        setResuming(false);
      }
    };
    return (
      <div
        role="status"
        aria-label={wait.limit ? "Queued until limit reset" : "Waiting to retry"}
        className={
          wait.limit
            ? "flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1 rounded-xl border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-xs text-foreground"
            : "flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1 rounded-xl border border-border bg-surface/60 px-3 py-2 text-xs text-foreground"
        }
      >
        <span
          aria-hidden="true"
          className={`size-2 shrink-0 animate-pulse rounded-full ${
            wait.limit ? "bg-amber-500" : "bg-muted"
          }`}
        />
        <span className="min-w-0 flex-1">
          <span className="font-medium">
            {wait.limit
              ? `${waitReasonLabel(wait.errorKind)}${named ? ` on ${named.providerID} / ${named.modelID}` : ""} — queued until reset`
              : `${waitReasonLabel(wait.errorKind)}${wait.attempt > 1 ? ` · attempt ${wait.attempt}` : ""}`}
          </span>
          <span className="block break-words text-muted">
            {resumed
              ? "Reset reached — resuming…"
              : `Auto-continues at ${clockLabel(wait.at)} · in ${countdownLabel(wait.at, now)}`}
            {recentFailover ? ` · ${failoverLine(recentFailover, now)}` : ""}
          </span>
          {cancelError && (
            <span role="alert" className="block break-words text-danger">
              {cancelError}
            </span>
          )}
        </span>
        <span
          aria-hidden="true"
          className="shrink-0 rounded-md border border-border bg-canvas px-2 py-1 font-mono text-11 tabular-nums text-muted"
        >
          {countdownLabel(wait.at, now)}
        </span>
        {!resumed && (
          <button
            type="button"
            disabled={resuming}
            onClick={() => void retryNow()}
            className="shrink-0 rounded-md border border-border bg-canvas px-2 py-1 font-medium outline-none hover:bg-raised focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50"
          >
            {resuming ? "Retrying…" : "Retry now"}
          </button>
        )}
        {onCancelQueue && !resumed && (
          <button
            type="button"
            disabled={cancelling}
            onClick={() => void cancel()}
            className="shrink-0 rounded-md border border-border bg-canvas px-2 py-1 font-medium outline-none hover:bg-raised focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50"
          >
            {cancelling ? "Cancelling…" : wait.limit ? "Cancel queue" : "Stop"}
          </button>
        )}
      </div>
    );
  }

  if (!shouldShowHealthLimit(busy, healthRow, now) || !healthRow?.retryAt) {
    return null;
  }

  // Claim an approved failover only when a concrete next fallback is
  // known; "failover is enabled" alone does not prove one exists.
  const next = healthRow.nextFallback
    ? `approved fallback ${healthRow.nextFallback} on send`
    : waitForReset
      ? "sending queues until reset"
      : "try again after the cooldown";
  return (
    <div
      role="status"
      aria-label="Usage limit"
      className="flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1 rounded-xl border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-xs text-foreground"
    >
      <span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-amber-500" />
      <span className="min-w-0 flex-1">
        <span className="font-medium">
          {healthStateLabel(healthRow.state)} on {healthRow.providerID} / {healthRow.modelID}
        </span>
        <span className="block break-words text-muted">
          Cooldown ends at {clockLabel(healthRow.retryAt)} · retry after{" "}
          {countdownLabel(healthRow.retryAt, now)} · {next}
        </span>
      </span>
      <span
        aria-hidden="true"
        className="shrink-0 rounded-md border border-border bg-canvas px-2 py-1 font-mono text-11 tabular-nums text-muted"
      >
        {countdownLabel(healthRow.retryAt, now)}
      </span>
      {onDismissLimit && (
        <button
          type="button"
          aria-label="Dismiss limit banner"
          onClick={onDismissLimit}
          className="grid size-7 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-raised hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
        >
          <Icon name="x" className="size-4" />
        </button>
      )}
    </div>
  );
}
