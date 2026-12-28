import { useEffect, useState } from "react";

import { Button, Card } from "../ui";
import { errorMessage } from "../../lib/api";
import {
  fetchProviderHealth,
  healthStateLabel,
  providerHealthAction,
  reasonLabel,
  retryLabel,
  rowLabel,
  type ProviderHealth,
  type ProviderHealthAction,
  type ProviderHealthRow,
} from "../../lib/providerHealth";

function stateDot(row: ProviderHealthRow): string {
  if (row.available) return "bg-emerald-500";
  if (row.state === "auth_failed") return "bg-danger";
  return "bg-amber-500";
}

function quotaText(row: ProviderHealthRow): string | null {
  if (!row.quota) return null;
  const parts: string[] = [];
  if (row.quota.remaining !== undefined) {
    parts.push(
      row.quota.limit !== undefined
        ? `quota ${Math.round(row.quota.remaining).toLocaleString()} / ${Math.round(row.quota.limit).toLocaleString()}`
        : `quota ${Math.round(row.quota.remaining).toLocaleString()} left`,
    );
  }
  parts.push(`source ${row.quota.source}${row.quota.stale ? " · stale" : ""}`);
  return parts.join(" · ");
}

/**
 * Settings → Providers health rows: passive observations only. Reading never
 * probes; Retry now / Clear cooldown / Test provider are explicit clicks.
 */
export function ProviderHealthSettings() {
  const [health, setHealth] = useState<ProviderHealth | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());

  const reload = async () => {
    try {
      setHealth(await fetchProviderHealth());
      setError(null);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  useEffect(() => {
    void reload();
  }, []);

  // 1s tick only while a retry countdown is actually pending: retry
  // labels count seconds under ten minutes, so the countdown visibly
  // moves instead of jumping every 30s — but an idle settings page
  // should not re-render every second forever.
  const pendingRetry =
    health?.records.some((row) => row.retryAt !== undefined && row.retryAt > now) ||
    (health?.lastFailover?.retryAt !== undefined && health.lastFailover.retryAt > now);
  useEffect(() => {
    if (!pendingRetry) return;
    const tick = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(tick);
  }, [pendingRetry]);

  const act = async (action: ProviderHealthAction, row: ProviderHealthRow) => {
    const key = `${action}:${rowLabel(row)}`;
    setBusy(key);
    setNotice(null);
    try {
      const outcome = await providerHealthAction(action, row);
      setHealth(outcome.health);
      setNotice(outcome.message);
      setError(null);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  return (
    <Card
      title="Provider health"
      description="Passive observations from this machine — cooldowns, quota readings already known, and the last failover. Reading never probes a provider."
      actions={
        <Button onClick={() => void reload()} disabled={busy !== null}>
          Refresh
        </Button>
      }
    >
      {error && (
        <p role="alert" className="py-2 text-sm text-danger">
          Couldn&apos;t load provider health: {error}
        </p>
      )}
      {notice && (
        <p role="status" className="py-2 text-sm text-muted">
          {notice}
        </p>
      )}
      {health && health.records.length === 0 && !error && (
        <p className="py-2 text-sm text-muted">
          No provider observations yet. Health appears after the first model request succeeds or fails.
        </p>
      )}
      {health?.records.map((row) => {
        const retry = retryLabel(row.retryAt, now);
        const quota = quotaText(row);
        return (
          <div
            key={rowLabel(row)}
            className="flex flex-wrap items-center gap-x-3 gap-y-2 border-b border-border py-3 last:border-b-0"
          >
            <span aria-hidden="true" className={`size-2 shrink-0 rounded-full ${stateDot(row)}`} />
            <div className="min-w-0 flex-1">
              <p className="truncate text-sm text-foreground">{rowLabel(row)}</p>
              <p className="text-xs text-muted">
                {row.available && row.state !== "ok"
                  ? `${healthStateLabel(row.state)} · available again`
                  : healthStateLabel(row.state)}
                {retry ? ` · ${retry}` : ""}
                {row.failures > 0 ? ` · ${row.failures} failure${row.failures === 1 ? "" : "s"}` : ""}
                {row.nextFallback ? ` · next fallback ${row.nextFallback}` : ""}
                {quota ? ` · ${quota}` : ""}
                {row.slots ? ` · slots ${row.slots.inUse}/${row.slots.limit}` : ""}
              </p>
            </div>
            <div className="flex shrink-0 gap-2">
              {!row.available && (
                <>
                  <Button
                    onClick={() => void act("retry_now", row)}
                    disabled={busy !== null}
                    aria-label={`Retry now ${rowLabel(row)}`}
                    title="Clear the cooldown and probe the provider now"
                  >
                    Retry now
                  </Button>
                  <Button
                    onClick={() => void act("clear_cooldown", row)}
                    disabled={busy !== null}
                    aria-label={`Clear cooldown ${rowLabel(row)}`}
                    title="Forget the cooldown; the next request tries this provider again"
                  >
                    Clear cooldown
                  </Button>
                </>
              )}
              <Button
                onClick={() => void act("test_provider", row)}
                disabled={busy !== null}
                aria-label={`Test provider ${rowLabel(row)}`}
                title="Manual models-list probe; costs no tokens"
              >
                Test provider
              </Button>
            </div>
          </div>
        );
      })}
      {health && (
        <p className="pt-3 text-xs text-muted">
          Boundary: {!health.failoverEnabled ? "failover disabled · " : ""}{health.chain.length && health.exclusiveChain ? "configured chain only" : "policy tier"}{health.allowedProviders.length ? ` · approved providers: ${health.allowedProviders.join(", ")}` : ""}
          {health.freeOnly ? " · known-free models only" : ""}
          {health.maxCostPerMillion !== undefined ? ` · max $${health.maxCostPerMillion}/M tokens` : ""}
          {health.waitForReset ? ` · queue until reset (max ${Math.round(health.maxWaitMs / 60000)}m)` : " · no reset wait"}
        </p>
      )}
      {health?.lastFailover && (
        <p className="pt-3 text-xs text-muted">
          Last failover: {health.lastFailover.fromProvider}/{health.lastFailover.fromModel} →{" "}
          {health.lastFailover.toProvider}/{health.lastFailover.toModel} · {reasonLabel(health.lastFailover.reason)}
          {retryLabel(health.lastFailover.retryAt, now)
            ? ` · ${retryLabel(health.lastFailover.retryAt, now)}`
            : ""}
        </p>
      )}
    </Card>
  );
}
