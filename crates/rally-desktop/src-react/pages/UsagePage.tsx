/**
 * Usage, styled as a floating panel over the conversation. The route stays a
 * normal page (see `routes/usage.tsx`) but paints the same modal shell as
 * Settings so the layout matches the rebranded desktop app.
 */
import { useRouter } from "@tanstack/react-router";
import { useCallback, useEffect, useMemo, useState } from "react";

import { Icon } from "../components/icons";
import { ErrorState, Skeleton } from "../components/ui";
import { api, type UsageRecordInfo } from "../lib/api";
import { useRemote } from "../lib/hooks";
import { useFocusTrap } from "../lib/useFocusTrap";
import {
  buildUsageSummary,
  formatCount,
  formatPercent,
  formatPeriodLabel,
  formatResetClock,
  formatTokens,
  formatUsd,
  ledgerRows,
  makeWindow,
  METRIC_OPTIONS,
  nextQuotaReset,
  niceScale,
  parseUsageLimits,
  quotaWindows,
  WINDOW_OPTIONS,
  type UsageLimits,
  type UsageMetric,
  type UsageSummary,
  type UsageWindowDays,
} from "../lib/usage";

function useCloseUsage() {
  const router = useRouter();
  return useCallback(() => {
    if (window.history.length > 1) {
      router.history.back();
    } else {
      void router.navigate({ to: "/" });
    }
  }, [router]);
}

export default function UsagePage() {
  const close = useCloseUsage();
  const [windowDays, setWindowDays] = useState<UsageWindowDays>(7);
  const [metric, setMetric] = useState<UsageMetric>("tokens");
  // Per-step records for the widest window (90 days), aggregated locally per
  // selected window — never session lifetime totals by creation date.
  // getUsageRecords/getUsageLimits degrade to []/{} on failure, which
  // rendered as $0 / "no threads" / "no limits reported". Load through
  // api() so failure is an error state with Retry, distinct from empty.
  const {
    data: records,
    loading: loadingSessions,
    error: recordsError,
    reload: reloadSessions,
  } = useRemote<UsageRecordInfo[]>(
    async () => {
      const start = new Date();
      start.setHours(0, 0, 0, 0);
      const from = start.getTime() - 89 * 86_400_000;
      const to = Date.now() + 60_000;
      const value = await api<unknown>(
        `/rally/usage/records?from=${Math.floor(from)}&to=${Math.floor(to)}`,
      );
      const rows =
        value !== null && typeof value === "object" && !Array.isArray(value)
          ? (value as Record<string, unknown>).records
          : value;
      return Array.isArray(rows) ? (rows as UsageRecordInfo[]) : [];
    },
    [],
    [],
  );
  const {
    data: limits,
    loading: loadingLimits,
    error: limitsError,
    reload: reloadLimits,
  } = useRemote<Record<string, unknown>>(
    async () => {
      const value = await api<unknown>("/experimental/usage/limits");
      return value !== null && typeof value === "object" && !Array.isArray(value)
        ? (value as Record<string, unknown>)
        : {};
    },
    {},
    [],
  );
  const dialogRef = useFocusTrap<HTMLDivElement>();

  const isRefreshing = loadingSessions || loadingLimits;
  // First load (nothing has landed yet) gets skeletons; a refresh keeps
  // the numbers on screen instead of flashing placeholders over them.
  const [hasLoaded, setHasLoaded] = useState(false);
  useEffect(() => {
    if (!loadingSessions && !loadingLimits) setHasLoaded(true);
  }, [loadingSessions, loadingLimits]);
  const initialLoading = !hasLoaded && isRefreshing;
  const parsedLimits = useMemo(() => parseUsageLimits(limits), [limits]);
  const usageWindow = useMemo(() => makeWindow(windowDays), [windowDays]);
  const summary = useMemo(() => buildUsageSummary(records, usageWindow), [records, usageWindow]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        close();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [close]);

  const refresh = () => {
    reloadSessions();
    reloadLimits();
  };

  return (
    <div className="fixed inset-0 z-modal">
      <div
        aria-hidden="true"
        className="absolute inset-0 bg-black/60 backdrop-blur-sm"
        onMouseDown={(event) => {
          if (event.target === event.currentTarget) close();
        }}
      />
      <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-3 sm:p-6">
        <div
          ref={dialogRef}
          role="dialog"
          aria-modal="true"
          aria-labelledby="usage-title"
          tabIndex={-1}
          className="pointer-events-auto flex h-[88vh] max-h-[88vh] w-full max-w-[1100px] flex-col overflow-hidden rounded-2xl border border-border bg-canvas shadow-2xl outline-none"
        >
          <header className="flex min-h-12 shrink-0 flex-wrap items-center gap-x-3 gap-y-2 border-b border-border ps-5 pe-2 py-2">
            <div className="flex min-w-0 flex-wrap items-baseline gap-x-2">
              <h1
                id="usage-title"
                data-focus-first
                tabIndex={-1}
                className="shrink-0 text-base font-semibold text-foreground outline-none"
              >
                Usage
              </h1>
              <p className="shrink-0 text-xs text-muted">All environments · all providers</p>
            </div>

            <div className="ms-auto flex shrink-0 items-center gap-2">
              {metric === "limits" ? null : (
                <SegmentGroup
                  label="Usage period"
                  value={String(windowDays)}
                  options={WINDOW_OPTIONS.map((option) => ({
                    value: String(option.days),
                    label: option.label,
                  }))}
                  onChange={(value) => setWindowDays(Number(value) as UsageWindowDays)}
                />
              )}
              <SegmentGroup
                label="Usage metric"
                value={metric}
                options={METRIC_OPTIONS.map((option) => ({
                  value: option.value,
                  label: option.label,
                }))}
                onChange={(value) => setMetric(value as UsageMetric)}
              />
              <button
                type="button"
                aria-label="Refresh usage"
                title="Refresh usage"
                onClick={refresh}
                className="grid size-8 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
              >
                <Icon name="refresh" className={`size-4 ${isRefreshing ? "animate-spin motion-reduce:animate-none" : ""}`} />
              </button>
              <button
                type="button"
                aria-label="Close usage"
                title="Close usage"
                onClick={close}
                className="grid size-8 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
              >
                <Icon name="x" className="size-4" />
              </button>
            </div>
          </header>

          <div className="min-h-0 flex-1 overflow-y-auto p-5 sm:p-6">
            {metric === "limits" ? (
              loadingLimits && !hasLoaded ? (
                <LimitsSkeleton />
              ) : limitsError ? (
                <ErrorState
                  title="Could not load usage limits"
                  description="The server did not answer, so quota windows are unknown — not absent."
                  onRetry={reloadLimits}
                />
              ) : (
                <LimitsView limits={parsedLimits} />
              )
            ) : initialLoading ? (
              <UsageSkeleton />
            ) : recordsError && records.length === 0 ? (
              <ErrorState
                title="Could not load usage"
                description="The server did not answer, so usage in this window is unknown — not zero."
                onRetry={refresh}
              />
            ) : (
              <>
                {recordsError && (
                  <div className="mb-4">
                    <ErrorState
                      compact
                      title="Could not refresh usage — showing the last loaded records."
                      onRetry={refresh}
                    />
                  </div>
                )}
                <UsageOverview
                  summary={summary}
                  metric={metric}
                  windowDays={windowDays}
                  loading={isRefreshing}
                  limits={parsedLimits}
                  limitsState={
                    limitsError ? "error" : loadingLimits && !hasLoaded ? "loading" : "ready"
                  }
                  onRetryLimits={reloadLimits}
                />
              </>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

function SegmentGroup({
  label,
  value,
  options,
  onChange,
}: {
  readonly label: string;
  readonly value: string;
  readonly options: readonly { readonly value: string; readonly label: string }[];
  readonly onChange: (value: string) => void;
}) {
  return (
    <div role="group" aria-label={label} className="inline-flex rounded-md border border-border bg-canvas p-0.5">
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          aria-pressed={value === option.value}
          onClick={() => onChange(option.value)}
          className={`rounded px-2.5 py-1 text-xs outline-none transition-colors focus-visible:ring-2 focus-visible:ring-accent ${
            value === option.value
              ? "bg-raised text-foreground"
              : "text-muted hover:text-foreground"
          }`}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

function UsageSkeleton() {
  return (
    <div aria-busy="true" className="flex flex-col gap-6">
      <span role="status" className="sr-only">Loading usage…</span>
      <Skeleton className="h-4 w-64 max-w-full" />
      <section className="grid gap-6 lg:grid-cols-[minmax(0,18rem)_minmax(0,1fr)]">
        <div className="flex flex-col gap-5">
          <div className="flex flex-col gap-2">
            <Skeleton className="h-9 w-36" />
            <Skeleton className="h-3.5 w-24" />
          </div>
          {[0, 1, 2].map((row) => (
            <div key={row} className="flex flex-col gap-1.5">
              <Skeleton className="h-3.5 w-full" />
              <Skeleton className="h-3 w-2/3" />
            </div>
          ))}
        </div>
        <div className="flex flex-col gap-3">
          <Skeleton className="h-4 w-40" />
          <Skeleton className="h-56 w-full" />
        </div>
      </section>
      <Skeleton className="h-24 w-full" />
    </div>
  );
}

function LimitsSkeleton() {
  return (
    <div aria-busy="true" className="flex flex-col gap-4">
      <span role="status" className="sr-only">Loading usage limits…</span>
      <Skeleton className="h-4 w-48" />
      <Skeleton className="h-4 w-96 max-w-full" />
      <div className="grid gap-3 md:grid-cols-2">
        {[0, 1].map((card) => (
          <div key={card} className="flex flex-col gap-3 rounded-lg border border-border bg-surface p-4">
            <Skeleton className="h-4 w-40" />
            <Skeleton className="h-2 w-full" />
            <Skeleton className="h-3.5 w-56 max-w-full" />
          </div>
        ))}
      </div>
    </div>
  );
}

function LimitsView({ limits }: { readonly limits: UsageLimits | null }) {
  const windows = quotaWindows(limits);
  return (
    <div className="flex flex-col gap-4">
      <div>
        <h2 className="text-sm font-medium text-foreground">Quota windows &amp; resets</h2>
        <p className="mt-1 text-sm text-muted">
          Reset times below are exactly what the server reports for your own
          allowances. When a provider does not report a limit, rally says so
          instead of estimating one.
        </p>
      </div>
      {windows.length === 0 ? (
        <p className="rounded-lg border border-border bg-surface p-4 text-sm text-muted">
          This server does not report usage limits, so no quota or reset time
          is known. Free models say “Free · limit unknown” in the model
          picker tooltip instead of inventing a number.
        </p>
      ) : (
        <ul className="grid gap-3 md:grid-cols-2">
          {windows.map((window) => (
            <li key={window.id} className="rounded-lg border border-border bg-surface p-4">
              <div className="flex items-baseline justify-between gap-3">
                <h3 className="min-w-0 truncate text-sm font-medium text-foreground" title={window.label}>
                  {window.label}
                </h3>
                <span
                  className={`shrink-0 text-sm font-semibold tabular-nums ${
                    window.limited ? "text-danger" : "text-foreground"
                  }`}
                >
                  {window.percentUsed === null ? "—" : `${Math.round(window.percentUsed)}%`}
                </span>
              </div>
              <div
                aria-hidden="true"
                className="mt-2.5 h-2 overflow-hidden rounded-full bg-canvas"
              >
                <div
                  className={`h-full rounded-full ${window.limited ? "bg-danger" : "bg-accent"}`}
                  style={{ width: `${window.percentUsed ?? 0}%` }}
                />
              </div>
              <p className="mt-2 text-xs text-muted">{window.detail}</p>
              <p className="mt-1 flex items-center gap-1.5 text-xs text-foreground">
                <Icon name="clock" className="size-3.5 shrink-0 text-accent" />
                {formatResetClock(window.resetsAt)}
              </p>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function UsageOverview({
  summary,
  metric,
  windowDays,
  loading,
  limits,
  limitsState,
  onRetryLimits,
}: {
  readonly summary: UsageSummary;
  readonly metric: "cost" | "tokens";
  readonly windowDays: UsageWindowDays;
  readonly loading: boolean;
  readonly limits: UsageLimits | null;
  readonly limitsState: "loading" | "error" | "ready";
  readonly onRetryLimits: () => void;
}) {
  const nextReset = nextQuotaReset(limits);
  const ledger = ledgerRows(summary, windowDays === 1 ? "hour" : "day");
  const ledgerPeak = ledger.reduce(
    (max, row) => Math.max(max, metric === "cost" ? row.costUsd : row.tokens),
    0,
  );
  const total = metric === "cost" ? summary.costUsd : summary.tokens.totalTokens;
  const totalLabel = metric === "cost" ? formatUsd(total) : formatTokens(total);
  const valueOf = (value: { costUsd: number; totalTokens: number }) =>
    metric === "cost" ? value.costUsd : value.totalTokens;
  const rankedProviders = [...summary.providers].sort(
    (left, right) => valueOf(right) - valueOf(left),
  );
  const chartValues = summary.periods.map((period) =>
    metric === "cost" ? period.costUsd : period.tokens,
  );
  const chartLabels = summary.periods.map((period) =>
    formatPeriodLabel(period.key, windowDays === 1 ? "hour" : "day"),
  );
  const modelPeak = summary.models.reduce(
    (max, model) => Math.max(max, valueOf(model)),
    0,
  );
  const chartTitle =
    windowDays === 1
      ? metric === "tokens"
        ? "Hourly processed tokens"
        : "Hourly cost"
      : metric === "tokens"
        ? "Daily processed tokens"
        : "Daily cost";

  return (
    <div className="flex flex-col gap-6">
      {limitsState === "error" ? (
        <ErrorState
          compact
          title="Could not load quota limits — reset time unknown."
          onRetry={onRetryLimits}
        />
      ) : limitsState === "loading" ? (
        <p role="status" className="flex flex-wrap items-center gap-1.5 text-sm text-muted">
          <Icon name="clock" className="size-4 shrink-0 text-muted" />
          Checking quota reset…
        </p>
      ) : nextReset ? (
        <p className="flex flex-wrap items-center gap-1.5 text-sm text-muted">
          <Icon name="clock" className="size-4 shrink-0 text-accent" />
          Next quota reset: {nextReset.label} — {formatResetClock(nextReset.resetsAt)}
          <span className="text-xs">(see Limits)</span>
        </p>
      ) : (
        <p className="flex flex-wrap items-center gap-1.5 text-sm text-muted">
          <Icon name="clock" className="size-4 shrink-0 text-muted" />
          No quota reset reported by this server — reset time unknown.
        </p>
      )}
      {summary.costUsd > 0 && summary.tokens.totalTokens === 0 ? (
        <p className="text-sm text-muted">
          This server reports cost but no token counts for its threads.
        </p>
      ) : null}

      <section className="grid gap-6 lg:grid-cols-[minmax(0,18rem)_minmax(0,1fr)]">
        <div className="flex min-w-0 flex-col gap-5">
          <div className="flex flex-col gap-1">
            <p
              className={`text-4xl font-semibold text-foreground tabular-nums transition-opacity ${
                loading ? "opacity-50" : ""
              }`}
            >
              {totalLabel}
            </p>
            <p className="text-xs text-muted">
              {formatCount(summary.sessions)} {summary.sessions === 1 ? "thread" : "threads"}
              {metric === "cost" ? " · API estimate" : ""}
            </p>
          </div>

          {rankedProviders.length === 0 ? (
            <p className="text-sm text-muted">No threads in this window.</p>
          ) : (
            rankedProviders.map((provider) => {
              const value = valueOf(provider);
              const share = total > 0 ? value / total : 0;
              return (
                <div key={provider.provider} className="flex flex-col gap-1">
                  <dl className="flex items-baseline justify-between gap-4">
                    <dt className="flex min-w-0 items-center gap-2 text-sm text-foreground">
                      <span
                        aria-hidden="true"
                        className="size-2 shrink-0 rounded-full"
                        style={{ backgroundColor: provider.color }}
                      />
                      <span className="truncate" title={provider.label}>{provider.label}</span>
                      <span className="shrink-0 whitespace-nowrap text-2xs text-muted tabular-nums">
                        {formatCount(provider.sessions)}{" "}
                        {provider.sessions === 1 ? "thread" : "threads"}
                      </span>
                    </dt>
                    <dd className="shrink-0 text-sm font-medium text-foreground tabular-nums">
                      {metric === "cost" ? formatUsd(value) : formatTokens(value)}
                    </dd>
                  </dl>
                  <p className="text-xs text-muted">
                    {metric === "cost"
                      ? `${formatPercent(share)} of cost · ${formatTokens(provider.totalTokens)} tokens`
                      : `${formatPercent(share)} of tokens · ${formatUsd(provider.costUsd)}`}
                  </p>
                </div>
              );
            })
          )}
        </div>

        <div className="flex min-w-0 flex-col gap-3">
          <h2 className="text-sm font-medium text-foreground">{chartTitle}</h2>
          <AreaChart
            values={chartValues}
            labels={chartLabels}
            format={metric === "cost" ? formatUsd : formatTokens}
          />
        </div>
      </section>

      {summary.tokens.totalTokens > 0 ? (
        <section className="flex flex-col gap-2">
          <h2 className="text-sm font-medium text-foreground">Tokens by type</h2>
          <dl className="grid grid-cols-3 gap-x-6 gap-y-4 py-1">
            <Metric label="Cached input" value={formatTokens(summary.tokens.cachedInputTokens)} />
            <Metric label="Uncached input" value={formatTokens(summary.tokens.uncachedInputTokens)} />
            <Metric label="Output" value={formatTokens(summary.tokens.outputTokens)} />
          </dl>
        </section>
      ) : null}

      <section className="flex flex-col gap-3">
        <h2 className="text-sm font-medium text-foreground">
          Usage ledger · {windowDays === 1 ? "hourly" : "daily"}
        </h2>
        <div aria-hidden="true" className="flex h-24 items-end gap-1">
          {ledger.map((row) => {
            const value = metric === "cost" ? row.costUsd : row.tokens;
            return (
              <div
                key={row.key}
                title={`${row.label}: ${metric === "cost" ? formatUsd(value) : `${formatTokens(value)} tokens`} · ${row.sessions} thread(s)`}
                className="min-w-1 flex-1 rounded-t bg-accent/70"
                style={{ height: `${ledgerPeak > 0 ? Math.max(2, (value / ledgerPeak) * 100) : 2}%` }}
              />
            );
          })}
        </div>
        <div className="max-h-64 overflow-y-auto rounded-lg border border-border">
          <table className="w-full text-sm">
            <caption className="sr-only">Usage ledger by period with cumulative totals</caption>
            <thead className="sticky top-0 bg-surface">
              <tr className="border-b border-border text-end text-xs text-muted">
                <th className="py-2 ps-3 pe-3 text-start font-normal">Period</th>
                <th className="py-2 ps-4 font-normal">Threads</th>
                <th className="py-2 ps-4 font-normal">Tokens</th>
                <th className="py-2 ps-4 font-normal">Cost</th>
                <th className="py-2 ps-4 pe-3 font-normal">Cumulative {metric === "cost" ? "cost" : "tokens"}</th>
              </tr>
            </thead>
            <tbody>
              {[...ledger].reverse().map((row) => (
                <tr
                  key={row.key}
                  className="border-b border-border/50 text-end text-muted tabular-nums last:border-0"
                >
                  <td className="py-1.5 ps-3 pe-3 text-start text-foreground">{row.label}</td>
                  <td className="py-1.5 ps-4">{formatCount(row.sessions)}</td>
                  <td className="py-1.5 ps-4">{formatTokens(row.tokens)}</td>
                  <td className="py-1.5 ps-4">{formatUsd(row.costUsd)}</td>
                  <td className="py-1.5 ps-4 pe-3 text-foreground">
                    {metric === "cost" ? formatUsd(row.cumulativeCostUsd) : formatTokens(row.cumulativeTokens)}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>

      <section className="flex flex-col gap-3">
        <h2 className="text-sm font-medium text-foreground">Breakdown</h2>
        <table className="w-full text-sm">
          <caption className="sr-only">Usage breakdown by model</caption>
          <thead>
            <tr className="border-b border-border text-end text-xs text-muted">
              <th className="py-2 ps-2 pe-3 text-start font-normal">#</th>
              <th className="w-full py-2 text-start font-normal">Model</th>
              <th className="py-2 ps-6 font-normal">Cost</th>
              <th className="hidden py-2 ps-6 font-normal sm:table-cell">Share</th>
              <th className="py-2 ps-6 pe-2 font-normal">Tokens</th>
            </tr>
          </thead>
          <tbody>
            {summary.models.length === 0 ? (
              <tr>
                <td colSpan={5} className="py-6 text-center text-muted">
                  No activity in this window.
                </td>
              </tr>
            ) : (
              summary.models.map((model, index) => {
                const value = valueOf(model);
                const share = total > 0 ? value / total : 0;
                return (
                  <tr
                    key={model.key}
                    className="relative border-b border-border/50 text-end whitespace-nowrap text-muted tabular-nums"
                  >
                    <td className="py-2.5 ps-2 pe-3 text-start text-xs">{index + 1}</td>
                    <td className="py-2.5 text-start whitespace-normal">
                      <div className="flex items-center gap-2 text-start text-foreground">
                        <span
                          aria-hidden="true"
                          className="size-2 shrink-0 rounded-full"
                          style={{ backgroundColor: model.color }}
                        />
                        <span className="min-w-0 break-all">{model.label}</span>
                      </div>
                      {value > 0 && modelPeak > 0 ? (
                        <div aria-hidden="true" className="mt-1.5 h-0.5 max-w-48">
                          <div
                            className="h-full rounded-full"
                            style={{
                              width: `max(0.5rem, ${(value / modelPeak) * 100}%)`,
                              backgroundColor: model.color,
                            }}
                          />
                        </div>
                      ) : null}
                    </td>
                    <td className="py-2.5 ps-6 text-foreground">{formatUsd(model.costUsd)}</td>
                    <td className="hidden py-2.5 ps-6 sm:table-cell">{formatPercent(share)}</td>
                    <td className="py-2.5 ps-6 pe-2">{formatTokens(model.totalTokens)}</td>
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </section>
    </div>
  );
}

function Metric({
  label,
  value,
}: {
  readonly label: string;
  readonly value: string;
}) {
  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <dt className="text-xs text-muted">{label}</dt>
      <dd className="text-base font-medium text-foreground tabular-nums">
        {value}
      </dd>
    </div>
  );
}

interface Point {
  readonly x: number;
  readonly y: number;
}

function smoothPath(points: readonly Point[]): string {
  const first = points[0];
  if (first === undefined) return "";
  let path = `M${first.x.toFixed(2)},${first.y.toFixed(2)}`;
  for (let index = 0; index < points.length - 1; index += 1) {
    const from = points[index];
    const to = points[index + 1];
    if (from === undefined || to === undefined) continue;
    const middle = (from.x + to.x) / 2;
    path += ` C${middle.toFixed(2)},${from.y.toFixed(2)} ${middle.toFixed(2)},${to.y.toFixed(2)} ${to.x.toFixed(2)},${to.y.toFixed(2)}`;
  }
  return path;
}

function AreaChart({
  values,
  labels,
  format,
}: {
  readonly values: readonly number[];
  readonly labels: readonly string[];
  readonly format: (value: number) => string;
}) {
  const width = 960;
  const height = 224;
  const plotTop = 8;
  const peak = values.reduce((max, value) => Math.max(max, value), 0);
  const { max, ticks } = niceScale(peak, 4);
  const count = values.length;
  const xAt = (index: number) => (count <= 1 ? width / 2 : (index / (count - 1)) * width);
  const yAt = (value: number) => height - (max > 0 ? (value / max) * (height - plotTop) : 0);
  const points = values.map((value, index) => ({ x: xAt(index), y: yAt(value) }));
  const line = smoothPath(points);
  const area =
    line === ""
      ? ""
      : `${line} L${xAt(Math.max(count - 1, 0)).toFixed(2)},${height} L${xAt(0).toFixed(2)},${height} Z`;
  const labelIndexes =
    count <= 3 ? values.map((_, index) => index) : [0, Math.floor((count - 1) / 2), count - 1];

  return (
    <div className="flex flex-col gap-1">
      <div className="flex gap-2">
        <div aria-hidden="true" className="relative h-56 w-14 shrink-0">
          {ticks.map((tick) => (
            <span
              key={tick}
              className="absolute end-0 -translate-y-1/2 text-11 text-muted tabular-nums"
              style={{ top: `${(yAt(tick) / height) * 100}%` }}
            >
              {tick === 0 ? "0" : format(tick)}
            </span>
          ))}
        </div>
        <div
          className="relative h-56 flex-1"
          role="img"
          aria-label={
            peak === 0
              ? "Chart: no activity in this window. The ledger table below has the per-period values."
              : `Chart: peak ${format(peak)} per period across ${count} periods. The ledger table below has the per-period values.`
          }
        >
          <svg
            className="h-full w-full"
            viewBox={`0 0 ${width} ${height}`}
            preserveAspectRatio="none"
            aria-hidden="true"
          >
            <defs>
              <linearGradient id="rally-usage-area" x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" stopColor="var(--color-accent)" stopOpacity="0.35" />
                <stop offset="100%" stopColor="var(--color-accent)" stopOpacity="0" />
              </linearGradient>
            </defs>
            {ticks.map((tick) => (
              <line
                key={tick}
                x1={0}
                x2={width}
                y1={yAt(tick)}
                y2={yAt(tick)}
                stroke="currentColor"
                strokeWidth={1}
                className="text-border"
                vectorEffect="non-scaling-stroke"
              />
            ))}
            {area ? <path d={area} fill="url(#rally-usage-area)" /> : null}
            {line ? (
              <path
                d={line}
                fill="none"
                stroke="var(--color-accent)"
                strokeWidth={2}
                vectorEffect="non-scaling-stroke"
              />
            ) : null}
          </svg>
          {peak === 0 ? (
            <div className="pointer-events-none absolute inset-0 grid place-items-center text-xs text-muted">
              No activity in this window.
            </div>
          ) : null}
        </div>
      </div>
      <div className="flex justify-between ps-14 text-11 text-muted">
        {labelIndexes.map((index) => (
          <span key={index}>{labels[index] ?? ""}</span>
        ))}
      </div>
    </div>
  );
}
