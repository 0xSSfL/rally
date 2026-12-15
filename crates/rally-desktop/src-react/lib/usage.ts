/**
 * Usage aggregation for the standalone desktop client.
 *
 * The rally server exposes sessions (with cost and, when the provider reports
 * them, token counters) but no dedicated usage-summary endpoint. This module
 * turns those sessions into the same shape the rebranded app's Usage page
 * renders, without pulling in any of the monorepo's contracts/Effect stack.
 */
import type { SessionInfo } from "./api";

export type UsageMetric = "cost" | "tokens" | "limits";
export type UsageWindowDays = 1 | 7 | 30 | 90;
export type UsageResolution = "hour" | "day";

export const WINDOW_OPTIONS: ReadonlyArray<{ days: UsageWindowDays; label: string }> = [
  { days: 1, label: "Past 24h" },
  { days: 7, label: "7 days" },
  { days: 30, label: "30 days" },
  { days: 90, label: "90 days" },
];

export const METRIC_OPTIONS: ReadonlyArray<{ value: UsageMetric; label: string }> = [
  { value: "cost", label: "Cost" },
  { value: "tokens", label: "Tokens" },
  { value: "limits", label: "Limits" },
];

export interface ProviderPresentation {
  readonly label: string;
  readonly color: string;
}

/** Colours mirror the reference app's provider palette. */
export const PROVIDER_PRESENTATION: Readonly<Record<string, ProviderPresentation>> = {
  codex: { label: "Codex", color: "#e5e5e5" },
  claude: { label: "Claude Code", color: "#d97757" },
  grok: { label: "Grok Build", color: "#a3a3a3" },
  cursor: { label: "Cursor", color: "#8b8b8b" },
  opencode: { label: "OpenCode", color: "#5b9bbd" },
  antigravity: { label: "Antigravity", color: "#8c7bd1" },
  pi: { label: "Pi", color: "#4d9f8a" },
  muse: { label: "Muse Code", color: "#0866ff" },
  kiro: { label: "Kiro", color: "#c084fc" },
  gemini: { label: "Gemini", color: "#60a5fa" },
};

export function providerPresentation(id: string): ProviderPresentation {
  const known = PROVIDER_PRESENTATION[id.toLowerCase()];
  if (known) return known;
  const label = id.length === 0 ? "Unknown" : id.charAt(0).toUpperCase() + id.slice(1);
  return { label, color: "#818181" };
}

// ---------------------------------------------------------------------------
// Formatting (kept identical to the reference app's usageFormat helpers)
// ---------------------------------------------------------------------------

const CURRENCY = new Intl.NumberFormat("en-US", {
  style: "currency",
  currency: "USD",
  minimumFractionDigits: 2,
  maximumFractionDigits: 2,
});
const INTEGER = new Intl.NumberFormat("en-US");

export function formatUsd(value: number): string {
  return CURRENCY.format(value);
}

export function formatCount(value: number): string {
  return INTEGER.format(Math.round(value));
}

const TOKEN_SUFFIXES = ["K", "M", "B", "T"] as const;

function trim(value: number): string {
  const abs = Math.abs(value);
  const digits = abs >= 100 ? 0 : abs >= 10 ? 1 : 2;
  return value.toFixed(digits).replace(/\.0+$/, "");
}

export function formatTokens(value: number): string {
  if (Math.abs(Math.round(value)) < 1e3) return INTEGER.format(Math.round(value));
  let scaled = value / 1e3;
  let unit = 0;
  while (Math.abs(Number(trim(scaled))) >= 1e3 && unit < TOKEN_SUFFIXES.length - 1) {
    scaled /= 1e3;
    unit += 1;
  }
  return `${trim(scaled)}${TOKEN_SUFFIXES[unit]}`;
}

export function formatPercent(share: number, digits = 1): string {
  const percent = share * 100;
  const smallest = 10 ** -digits;
  if (percent > 0 && percent < smallest) return `<${smallest.toFixed(digits)}%`;
  return `${percent.toFixed(digits)}%`;
}

const MONTHS = [
  "Jan",
  "Feb",
  "Mar",
  "Apr",
  "May",
  "Jun",
  "Jul",
  "Aug",
  "Sep",
  "Oct",
  "Nov",
  "Dec",
] as const;

export function formatDayShort(day: string): string {
  const [year, month, dayOfMonth] = day.split("-").map((part) => Number(part));
  if (year === undefined || month === undefined || dayOfMonth === undefined) return day;
  return `${MONTHS[month - 1] ?? ""} ${dayOfMonth}`;
}

// ---------------------------------------------------------------------------
// Windows
// ---------------------------------------------------------------------------

export interface UsageWindow {
  readonly days: UsageWindowDays;
  readonly resolution: UsageResolution;
  readonly keys: readonly string[];
}

function dayKey(ms: number): string {
  const date = new Date(ms);
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

function hourKey(ms: number): string {
  const date = new Date(ms);
  date.setMinutes(0, 0, 0);
  return date.toISOString();
}

export function makeWindow(days: UsageWindowDays, now = new Date()): UsageWindow {
  if (days === 1) {
    const end = new Date(now);
    end.setMinutes(0, 0, 0);
    const keys: string[] = [];
    for (let offset = 23; offset >= 0; offset -= 1) {
      keys.push(new Date(end.getTime() - offset * 3_600_000).toISOString());
    }
    return { days, resolution: "hour", keys };
  }
  const keys: string[] = [];
  for (let offset = days - 1; offset >= 0; offset -= 1) {
    keys.push(dayKey(now.getTime() - offset * 86_400_000));
  }
  return { days, resolution: "day", keys };
}

function periodKey(ms: number, resolution: UsageResolution): string {
  return resolution === "hour" ? hourKey(ms) : dayKey(ms);
}

export function formatPeriodLabel(key: string, resolution: UsageResolution): string {
  if (resolution === "day") return formatDayShort(key);
  const date = new Date(key);
  if (Number.isNaN(date.getTime())) return key;
  return `${String(date.getHours()).padStart(2, "0")}:00`;
}

// ---------------------------------------------------------------------------
// Aggregation
// ---------------------------------------------------------------------------

export interface TokenTotals {
  readonly cachedInputTokens: number;
  readonly uncachedInputTokens: number;
  readonly cacheCreationTokens: number;
  readonly outputTokens: number;
  readonly reasoningTokens: number;
  readonly totalTokens: number;
}

export interface PeriodTotals {
  readonly key: string;
  costUsd: number;
  tokens: number;
}

export interface ProviderTotals {
  readonly provider: string;
  readonly label: string;
  readonly color: string;
  sessions: number;
  costUsd: number;
  totalTokens: number;
}

export interface ModelTotals {
  readonly key: string;
  readonly provider: string;
  readonly label: string;
  readonly color: string;
  sessions: number;
  costUsd: number;
  totalTokens: number;
}

type Mutable<T> = { -readonly [K in keyof T]: T[K] };

export interface UsageSummary {
  readonly sessions: number;
  readonly costUsd: number;
  readonly tokens: TokenTotals;
  readonly periods: readonly PeriodTotals[];
  readonly providers: readonly ProviderTotals[];
  readonly models: readonly ModelTotals[];
}

function num(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}

function readTokens(session: SessionInfo): TokenTotals {
  const raw = (session as Record<string, unknown>).tokens;
  let input = 0;
  let output = 0;
  let reasoning = 0;
  let cacheRead = 0;
  let cacheWrite = 0;
  if (raw !== null && typeof raw === "object") {
    const tokens = raw as Record<string, unknown>;
    input = num(tokens.input);
    output = num(tokens.output);
    reasoning = num(tokens.reasoning);
    const cache = tokens.cache;
    if (cache !== null && typeof cache === "object") {
      const cacheRecord = cache as Record<string, unknown>;
      cacheRead = num(cacheRecord.read);
      cacheWrite = num(cacheRecord.write);
    }
  }
  return {
    cachedInputTokens: cacheRead,
    uncachedInputTokens: input,
    cacheCreationTokens: cacheWrite,
    outputTokens: output,
    reasoningTokens: reasoning,
    totalTokens: input + output + reasoning + cacheRead + cacheWrite,
  };
}

export function buildUsageSummary(
  sessions: readonly SessionInfo[],
  window: UsageWindow,
): UsageSummary {
  const keySet = new Set(window.keys);
  const indexByKey = new Map(window.keys.map((key, index) => [key, index]));
  const periods: PeriodTotals[] = window.keys.map((key) => ({ key, costUsd: 0, tokens: 0 }));
  const providers = new Map<string, ProviderTotals>();
  const models = new Map<string, ModelTotals>();
  const tokens: Mutable<TokenTotals> = {
    cachedInputTokens: 0,
    uncachedInputTokens: 0,
    cacheCreationTokens: 0,
    outputTokens: 0,
    reasoningTokens: 0,
    totalTokens: 0,
  };
  let sessionsCount = 0;
  let costUsd = 0;

  for (const session of sessions) {
    const created = num(session.time?.created);
    if (created <= 0) continue;
    const key = periodKey(created, window.resolution);
    if (!keySet.has(key)) continue;

    sessionsCount += 1;
    const sessionTokens = readTokens(session);
    const sessionCost = num(session.cost);
    costUsd += sessionCost;
    tokens.cachedInputTokens += sessionTokens.cachedInputTokens;
    tokens.uncachedInputTokens += sessionTokens.uncachedInputTokens;
    tokens.cacheCreationTokens += sessionTokens.cacheCreationTokens;
    tokens.outputTokens += sessionTokens.outputTokens;
    tokens.reasoningTokens += sessionTokens.reasoningTokens;
    tokens.totalTokens += sessionTokens.totalTokens;

    const periodIndex = indexByKey.get(key);
    if (periodIndex !== undefined) {
      const period = periods[periodIndex];
      if (period) {
        period.costUsd += sessionCost;
        period.tokens += sessionTokens.totalTokens;
      }
    }

    const rawProvider = session.model?.providerID ?? session.agent ?? "unknown";
    const providerId = rawProvider.toLowerCase();
    const presentation = providerPresentation(rawProvider);
    let provider = providers.get(providerId);
    if (!provider) {
      provider = {
        provider: providerId,
        label: presentation.label,
        color: presentation.color,
        sessions: 0,
        costUsd: 0,
        totalTokens: 0,
      };
      providers.set(providerId, provider);
    }
    provider.sessions += 1;
    provider.costUsd += sessionCost;
    provider.totalTokens += sessionTokens.totalTokens;

    const modelId = session.model?.id ?? "unknown";
    const modelKey = `${providerId}:${modelId}`;
    let model = models.get(modelKey);
    if (!model) {
      model = {
        key: modelKey,
        provider: providerId,
        label: modelId,
        color: presentation.color,
        sessions: 0,
        costUsd: 0,
        totalTokens: 0,
      };
      models.set(modelKey, model);
    }
    model.sessions += 1;
    model.costUsd += sessionCost;
    model.totalTokens += sessionTokens.totalTokens;
  }

  const byMetric = (left: { costUsd: number; totalTokens: number }, right: {
    costUsd: number;
    totalTokens: number;
  }) => right.totalTokens - left.totalTokens || right.costUsd - left.costUsd;

  return {
    sessions: sessionsCount,
    costUsd,
    tokens,
    periods,
    providers: [...providers.values()].sort(byMetric),
    models: [...models.values()].sort(byMetric),
  };
}

export interface ShareSegment {
  readonly label: string;
  readonly value: number;
  readonly color: string;
}

const ink = (percent: number) =>
  `color-mix(in oklab, var(--color-foreground) ${percent}%, var(--color-background))`;

export function tokenTypeSegments(tokens: TokenTotals): readonly ShareSegment[] {
  return [
    { label: "Input", value: tokens.uncachedInputTokens, color: ink(60) },
    { label: "Cache read", value: tokens.cachedInputTokens, color: ink(30) },
    { label: "Cache write", value: tokens.cacheCreationTokens, color: ink(72) },
    { label: "Output", value: tokens.outputTokens, color: ink(100) },
  ];
}

export function niceScale(peak: number, count: number): {
  max: number;
  ticks: readonly number[];
} {
  if (peak <= 0) return { max: 0, ticks: [0] };
  const rawStep = peak / count;
  const magnitude = 10 ** Math.floor(Math.log10(rawStep));
  const normalized = rawStep / magnitude;
  const step = (normalized > 5 ? 10 : normalized > 2 ? 5 : normalized > 1 ? 2 : 1) * magnitude;
  const max = Math.ceil(peak / step) * step;
  const ticks: number[] = [];
  for (let value = 0; value <= max + step * 1e-6; value += step) ticks.push(value);
  return { max, ticks };
}
