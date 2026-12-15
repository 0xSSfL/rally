/**
 * Usage, styled as a floating panel over the conversation. The route stays a
 * normal page (see `routes/usage.tsx`) but paints the same modal shell as
 * Settings so the layout matches the rebranded desktop app.
 */
import { useRouter } from "@tanstack/react-router";
import { useCallback, useEffect, useMemo, useState } from "react";

import { Icon } from "../components/icons";
import { getUsageLimits, listSessions } from "../lib/api";
import { useRemote } from "../lib/hooks";
import {
  buildUsageSummary,
  formatCount,
  formatPercent,
  formatPeriodLabel,
  formatTokens,
  formatUsd,
  makeWindow,
  METRIC_OPTIONS,
  niceScale,
  tokenTypeSegments,
  WINDOW_OPTIONS,
  type ShareSegment,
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
  const {
    data: sessions,
    loading: loadingSessions,
    reload: reloadSessions,
  } = useRemote(listSessions, [], []);
  const {
    data: limits,
    loading: loadingLimits,
    reload: reloadLimits,
  } = useRemote(getUsageLimits, {}, []);

  const isRefreshing = loadingSessions || loadingLimits;
  const usageWindow = useMemo(() => makeWindow(windowDays), [windowDays]);
  const summary = useMemo(() => buildUsageSummary(sessions, usageWindow), [sessions, usageWindow]);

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
    <div className="fixed inset-0 z-40">
      <div
        aria-hidden="true"
        className="absolute inset-0 bg-black/60 backdrop-blur-sm"
        onMouseDown={(event) => {
          if (event.target === event.currentTarget) close();
        }}
      />
      <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-3 sm:p-6">
        <div
          role="dialog"
          aria-modal="true"
          aria-label="Usage"
          className="pointer-events-auto flex h-[88vh] max-h-[88vh] w-full max-w-[1100px] flex-col overflow-hidden rounded-2xl border border-border bg-canvas shadow-2xl outline-none"
        >
          <header className="flex min-h-12 shrink-0 flex-wrap items-center gap-x-3 gap-y-2 border-b border-border ps-5 pe-2 py-2">
            <nav aria-label="Breadcrumb" className="flex min-w-0 items-center gap-1.5 text-sm">
              <span className="shrink-0 font-medium text-foreground">Usage</span>
              <Icon name="chevronRight" className="size-3.5 shrink-0 text-muted" />
              <span className="shrink-0 text-muted">All environments</span>
              <Icon name="chevronRight" className="size-3.5 shrink-0 text-muted" />
              <span className="shrink-0 text-foreground">All providers</span>
            </nav>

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
                className="grid size-7 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground"
              >
                <Icon name="refresh" className={`size-4 ${isRefreshing ? "animate-spin" : ""}`} />
              </button>
              <button
                type="button"
                aria-label="Close usage"
                title="Close usage"
                onClick={close}
                className="grid size-7 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground"
              >
                <Icon name="x" className="size-4" />
              </button>
            </div>
          </header>

          <div className="min-h-0 flex-1 overflow-y-auto p-5 sm:p-6">
            {metric === "limits" ? (
              <LimitsView limits={limits} />
            ) : (
              <UsageOverview summary={summary} metric={metric} windowDays={windowDays} loading={isRefreshing} />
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
          className={`rounded px-2.5 py-1 text-xs outline-none transition-colors ${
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

function LimitsView({ limits }: { readonly limits: Record<string, unknown> | null }) {
  // The server sends null when no provider reports limits; the route must not
  // crash on it (Object.keys(null) throws and takes the whole window down).
  const entries = Object.keys(limits ?? {});
  return (
    <div className="flex flex-col gap-3">
      <h2 className="text-sm font-medium text-foreground">Limits</h2>
      {entries.length === 0 ? (
        <p className="text-sm text-muted">This server does not report usage limits.</p>
      ) : (
        <pre className="overflow-x-auto rounded-lg border border-border bg-surface p-3 text-11 text-muted">
          {JSON.stringify(limits, null, 2)}
        </pre>
      )}
    </div>
  );
}

function UsageOverview({
  summary,
  metric,
  windowDays,
  loading,
}: {
  readonly summary: UsageSummary;
  readonly metric: "cost" | "tokens";
  readonly windowDays: UsageWindowDays;
  readonly loading: boolean;
}) {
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
      {summary.costUsd > 0 && summary.tokens.totalTokens === 0 ? (
        <p className="text-sm text-muted">
          This server reports cost but no token counts for its sessions.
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
              {formatCount(summary.sessions)} {summary.sessions === 1 ? "session" : "sessions"}
              {metric === "cost" ? " · API estimate" : ""}
            </p>
          </div>

          {rankedProviders.length === 0 ? (
            <p className="text-sm text-muted">No sessions in this window.</p>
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
                      <span className="truncate">{provider.label}</span>
                      <span className="shrink-0 whitespace-nowrap text-2xs text-muted tabular-nums">
                        {formatCount(provider.sessions)}{" "}
                        {provider.sessions === 1 ? "session" : "sessions"}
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

      <section className="flex flex-col gap-2">
        <h2 className="text-sm font-medium text-foreground">Totals</h2>
        <dl className="grid grid-cols-2 gap-x-6 gap-y-4 py-1 md:grid-cols-5">
          <Metric label="Processed tokens" value={formatTokens(summary.tokens.totalTokens)} />
          <Metric label="Cached input" value={formatTokens(summary.tokens.cachedInputTokens)} />
          <Metric label="Uncached input" value={formatTokens(summary.tokens.uncachedInputTokens)} />
          <Metric label="Output" value={formatTokens(summary.tokens.outputTokens)} />
          <Metric label="Cache savings" value="—" title="Not reported by the server" />
        </dl>
      </section>

      {summary.tokens.totalTokens > 0 ? (
        <section className="grid gap-x-12 gap-y-8 lg:grid-cols-2">
          <ShareBar
            label="Tokens by type"
            segments={tokenTypeSegments(summary.tokens)}
            format={formatTokens}
          />
        </section>
      ) : null}

      <section className="flex flex-col gap-3">
        <h2 className="text-sm font-medium text-foreground">Breakdown</h2>
        <table className="w-full text-sm">
          <caption className="sr-only">Usage breakdown by model</caption>
          <thead>
            <tr className="border-b border-border text-right text-xs text-muted">
              <th className="py-2 pl-2 pr-3 text-left font-normal">#</th>
              <th className="w-full py-2 text-left font-normal">Model</th>
              <th className="py-2 pl-6 font-normal">Cost</th>
              <th className="hidden py-2 pl-6 font-normal sm:table-cell">Share</th>
              <th className="py-2 pl-6 pr-2 font-normal">Tokens</th>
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
                    className="relative border-b border-border/50 text-right whitespace-nowrap text-muted tabular-nums"
                  >
                    <td className="py-2.5 pl-2 pr-3 text-left text-xs">{index + 1}</td>
                    <td className="py-2.5 text-left whitespace-normal">
                      <div className="flex items-center gap-2 text-left text-foreground">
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
                    <td className="py-2.5 pl-6 text-foreground">{formatUsd(model.costUsd)}</td>
                    <td className="hidden py-2.5 pl-6 sm:table-cell">{formatPercent(share)}</td>
                    <td className="py-2.5 pl-6 pr-2">{formatTokens(model.totalTokens)}</td>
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
  title,
}: {
  readonly label: string;
  readonly value: string;
  readonly title?: string;
}) {
  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <dt className="text-xs text-muted">{label}</dt>
      <dd className="text-base font-medium text-foreground tabular-nums" title={title}>
        {value}
      </dd>
    </div>
  );
}

function ShareBar({
  label,
  segments,
  format,
}: {
  readonly label: string;
  readonly segments: readonly ShareSegment[];
  readonly format: (value: number) => string;
}) {
  const visible = segments.filter((segment) => segment.value > 0);
  const total = visible.reduce((sum, segment) => sum + segment.value, 0);
  if (total <= 0) return null;
  return (
    <div className="flex min-w-0 flex-col gap-2.5">
      <h3 className="text-sm font-medium text-foreground">{label}</h3>
      <div aria-hidden="true" className="flex h-2 gap-0.5">
        {visible.map((segment) => (
          <div
            key={segment.label}
            className="h-full min-w-1 rounded-xs first:rounded-l-full last:rounded-r-full"
            style={{ flex: `${segment.value} 1 0`, backgroundColor: segment.color }}
          />
        ))}
      </div>
      <ul aria-label={label} className="flex flex-wrap gap-x-4 gap-y-1 text-xs">
        {visible.map((segment) => (
          <li key={segment.label} className="flex items-center gap-1.5">
            <span
              aria-hidden="true"
              className="size-2 rounded-xs"
              style={{ backgroundColor: segment.color }}
            />
            <span className="text-muted">{segment.label}</span>{" "}
            <span className="text-foreground tabular-nums">{format(segment.value)}</span>
            <span className="sr-only">, {formatPercent(segment.value / total)}</span>
          </li>
        ))}
      </ul>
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
              className="absolute right-0 -translate-y-1/2 text-3xs text-muted tabular-nums"
              style={{ top: `${(yAt(tick) / height) * 100}%` }}
            >
              {tick === 0 ? "0" : format(tick)}
            </span>
          ))}
        </div>
        <div className="relative h-56 flex-1">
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
      <div className="flex justify-between pl-14 text-3xs text-muted">
        {labelIndexes.map((index) => (
          <span key={index}>{labels[index] ?? ""}</span>
        ))}
      </div>
    </div>
  );
}
