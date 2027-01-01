/**
 * Usage aggregation for the standalone desktop client.
 *
 * Aggregates the per-step records of `GET /api/rally/usage/records` (the same
 * rows the TUI and `rally usage` read) into the shape the Usage page renders.
 * Session lifetime totals must not be bucketed by session creation: that
 * drops an old thread's recent spend, attributes every step to the session's
 * current model, and the session list itself is capped.
 */
import type { UsageRecordInfo } from "./api";
import { providerDisplayName } from "./format";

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

/**
 * Colours mirror the reference app's provider palette. Labels use the proper
 * brand spelling (`openai` → "OpenAI", `opencode` → "OpenCode Zen"); ids not
 * listed here fall back to `providerDisplayName` rather than a naive
 * capitalisation of the raw id.
 */
export const PROVIDER_PRESENTATION: Readonly<Record<string, ProviderPresentation>> = {
  openai: { label: "OpenAI", color: "#10a37f" },
  anthropic: { label: "Anthropic", color: "#cc785c" },
  opencode: { label: "OpenCode Zen", color: "#5b9bbd" },
  "opencode-go": { label: "OpenCode Go", color: "#7fb3d5" },
  google: { label: "Google", color: "#4285f4" },
  deepseek: { label: "DeepSeek", color: "#4d6bfe" },
  openrouter: { label: "OpenRouter", color: "#6467f2" },
  xai: { label: "xAI", color: "#a3a3a3" },
  ollama: { label: "Ollama", color: "#9ca3af" },
  codex: { label: "Codex", color: "#e5e5e5" },
  claude: { label: "Claude Code", color: "#d97757" },
  grok: { label: "Grok Build", color: "#a3a3a3" },
  cursor: { label: "Cursor", color: "#8b8b8b" },
  antigravity: { label: "Antigravity", color: "#8c7bd1" },
  pi: { label: "Pi", color: "#4d9f8a" },
  muse: { label: "Muse Code", color: "#0866ff" },
  kiro: { label: "Kiro", color: "#c084fc" },
  gemini: { label: "Gemini", color: "#60a5fa" },
};

export function providerPresentation(id: string): ProviderPresentation {
  const known = PROVIDER_PRESENTATION[id.toLowerCase()];
  if (known) return known;
  return { label: providerDisplayName(id), color: "#818181" };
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
  // A real sub-cent cost must not render as $0.00 (free): keep 4 decimals
  // below one cent, like the turn-metrics formatter.
  if (value !== 0 && Math.abs(value) < 0.01) {
    return `${value < 0 ? "-" : ""}$${Math.abs(value).toFixed(4)}`;
  }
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
  sessions: number;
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

function readTokens(record: UsageRecordInfo): TokenTotals {
  const raw = (record as unknown as Record<string, unknown>).tokens;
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

/**
 * Aggregate per-step records into the Usage page summary. Each record is
 * bucketed by when the step ran and attributed to the provider/model that
 * actually ran it; `sessions` counts distinct threads with recorded usage
 * in the window. Auxiliary records (compaction/title/generate) carry no
 * provider/model: they join the totals and periods but no breakdown row,
 * rather than being misattributed to a session's current model. Breakdown
 * rows with neither tokens nor cost are noise and are dropped.
 */
export function buildUsageSummary(
  records: readonly UsageRecordInfo[],
  window: UsageWindow,
): UsageSummary {
  const keySet = new Set(window.keys);
  const indexByKey = new Map(window.keys.map((key, index) => [key, index]));
  const periods: PeriodTotals[] = window.keys.map((key) => ({ key, costUsd: 0, tokens: 0, sessions: 0 }));
  const periodSessions = window.keys.map(() => new Set<string>());
  const providers = new Map<string, ProviderTotals>();
  const providerSessions = new Map<string, Set<string>>();
  const models = new Map<string, ModelTotals>();
  const modelSessions = new Map<string, Set<string>>();
  const allSessions = new Set<string>();
  const tokens: Mutable<TokenTotals> = {
    cachedInputTokens: 0,
    uncachedInputTokens: 0,
    cacheCreationTokens: 0,
    outputTokens: 0,
    reasoningTokens: 0,
    totalTokens: 0,
  };
  let costUsd = 0;

  for (const record of records) {
    const created = num(record.timeCreated);
    if (created <= 0) continue;
    const key = periodKey(created, window.resolution);
    if (!keySet.has(key)) continue;

    const recordTokens = readTokens(record);
    const recordCost = num(record.cost);
    const sessionId = typeof record.sessionID === "string" ? record.sessionID : "";
    if (sessionId) allSessions.add(sessionId);
    costUsd += recordCost;
    tokens.cachedInputTokens += recordTokens.cachedInputTokens;
    tokens.uncachedInputTokens += recordTokens.uncachedInputTokens;
    tokens.cacheCreationTokens += recordTokens.cacheCreationTokens;
    tokens.outputTokens += recordTokens.outputTokens;
    tokens.reasoningTokens += recordTokens.reasoningTokens;
    tokens.totalTokens += recordTokens.totalTokens;

    const periodIndex = indexByKey.get(key);
    if (periodIndex !== undefined) {
      const period = periods[periodIndex];
      if (period) {
        period.costUsd += recordCost;
        period.tokens += recordTokens.totalTokens;
        if (sessionId) periodSessions[periodIndex]?.add(sessionId);
      }
    }

    const rawProvider = typeof record.providerID === "string" ? record.providerID : "";
    const modelId = typeof record.modelID === "string" ? record.modelID : "";
    if (!rawProvider || !modelId) continue;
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
      providerSessions.set(providerId, new Set());
    }
    if (sessionId) providerSessions.get(providerId)?.add(sessionId);
    provider.costUsd += recordCost;
    provider.totalTokens += recordTokens.totalTokens;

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
      modelSessions.set(modelKey, new Set());
    }
    if (sessionId) modelSessions.get(modelKey)?.add(sessionId);
    model.costUsd += recordCost;
    model.totalTokens += recordTokens.totalTokens;
  }

  periods.forEach((period, index) => {
    period.sessions = periodSessions[index]?.size ?? 0;
  });
  for (const provider of providers.values()) {
    provider.sessions = providerSessions.get(provider.provider)?.size ?? 0;
  }
  for (const model of models.values()) {
    model.sessions = modelSessions.get(model.key)?.size ?? 0;
  }

  const byMetric = (left: { costUsd: number; totalTokens: number }, right: {
    costUsd: number;
    totalTokens: number;
  }) => right.totalTokens - left.totalTokens || right.costUsd - left.costUsd;
  const hasUsage = (row: { costUsd: number; totalTokens: number }) =>
    row.costUsd > 0 || row.totalTokens > 0;

  return {
    sessions: allSessions.size,
    costUsd,
    tokens,
    periods,
    providers: [...providers.values()].filter(hasUsage).sort(byMetric),
    models: [...models.values()].filter(hasUsage).sort(byMetric),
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

// ---------------------------------------------------------------------------
// Model-picker quota badges
//
// What the server actually exposes (verified against the Rust sources):
//  - `GET /api/model` rows carry `cost: [{input, output, cache:{read,write}}]`
//    in USD per 1M tokens (rally-server generated `ModelInfo`/`ModelCost`).
//    A model whose every cost tier is 0 is free; gateways also name free
//    variants with a `free` token in the id/name (e.g. `…:free`, `…-free`).
//  - `GET /api/experimental/usage/limits` answers `null` (→ `{}` here) unless
//    an OpenCode Console connection reports limits, in which case it carries
//    Go meters `{rolling,weekly,monthly:{percent,limited,resetsAt}}` and
//    workspace budgets `[{limit,spent,per,coverage,models:[{providerID,
//    modelID,name,spent?}],resetsAt,…}]` (rally-core `usage_limits`).
//  - There is NO per-model free-tier quota/remaining endpoint. A 429
//    `provider.free-limit` error carries `retryAfterMs`, but only inside the
//    failed turn — nothing queryable ahead of picking a model. So free
//    models carry "Free · limit unknown" as tooltip/detail text only
//    (never a visible chip in the composer) and no number is invented.
// ---------------------------------------------------------------------------

/** One `cost` tier of a model row, USD per 1M tokens. */
export interface ModelCostTier {
  readonly input?: number;
  readonly output?: number;
  readonly cache?: { readonly read?: number; readonly write?: number };
}

/** The slice of a model row the quota logic reads. */
export interface QuotaModel {
  readonly id: string;
  readonly modelID?: string;
  readonly providerID?: string;
  readonly name?: string;
  readonly cost?: readonly ModelCostTier[];
}

const FREE_TOKEN = /(?:^|[-_/ :(\[])free(?:$|[-_/ :)\]])/i;

/**
 * Free-model detection, evidence-based, in order:
 *  1. the server sent cost tiers and every tier prices input and output at
 *     exactly 0 with no known positive cache price (a negative cache price
 *     is the unknown-pricing sentinel, matching the catalog's
 *     `catalog_free`; a positive cache price is a real charge, so the model
 *     is paid even with zero input/output). A tier missing input or output
 *     proves nothing — unknown is not free;
 *  2. otherwise a standalone `free` token in the id or display name
 *     (`model:free`, `model-free`, "Model (Free)") — not a substring, so
 *     "Freedom" or "freeze" never counts.
 * A model with a non-zero tier is paid even if its name says free.
 */
export function isFreeModel(model: QuotaModel): boolean {
  const tiers = model.cost ?? [];
  if (tiers.length > 0) {
    return tiers.every(
      (tier) =>
        tier.input === 0 &&
        tier.output === 0 &&
        (tier.cache?.read ?? 0) <= 0 &&
        (tier.cache?.write ?? 0) <= 0,
    );
  }
  return FREE_TOKEN.test(model.id) || FREE_TOKEN.test(model.name ?? "");
}

export interface UsageMeter {
  /** Percent of the window used, as the provider reports it. */
  readonly percent: number;
  readonly limited: boolean;
  /** Epoch ms when the window resets. */
  readonly resetsAt: number;
}

export interface UsageBudgetModel {
  readonly providerID: string;
  readonly modelID: string;
  readonly name: string;
  readonly spent?: number;
}

export interface UsageBudget {
  readonly limit: number;
  readonly spent: number;
  readonly per: "set" | "model";
  readonly coverage: "all" | "models";
  readonly models: readonly UsageBudgetModel[];
  readonly resetsAt: number;
}

export interface UsageLimits {
  readonly go?: {
    readonly rolling: UsageMeter;
    readonly weekly: UsageMeter;
    readonly monthly: UsageMeter;
  };
  readonly budgets: readonly UsageBudget[];
}

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function finiteNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function parseMeter(value: unknown): UsageMeter | null {
  const meter = record(value);
  if (!meter) return null;
  const percent = finiteNumber(meter.percent);
  const resetsAt = finiteNumber(meter.resetsAt);
  if (percent === null || resetsAt === null) return null;
  return { percent, limited: meter.limited === true, resetsAt };
}

function parseBudget(value: unknown): UsageBudget | null {
  const budget = record(value);
  if (!budget) return null;
  const limit = finiteNumber(budget.limit);
  const spent = finiteNumber(budget.spent);
  const resetsAt = finiteNumber(budget.resetsAt);
  if (limit === null || spent === null || resetsAt === null) return null;
  const models: UsageBudgetModel[] = [];
  if (Array.isArray(budget.models)) {
    for (const entry of budget.models) {
      const model = record(entry);
      if (!model) continue;
      if (
        typeof model.providerID !== "string" ||
        typeof model.modelID !== "string" ||
        typeof model.name !== "string"
      ) {
        continue;
      }
      const modelSpent = finiteNumber(model.spent);
      models.push({
        providerID: model.providerID,
        modelID: model.modelID,
        name: model.name,
        ...(modelSpent !== null ? { spent: modelSpent } : {}),
      });
    }
  }
  return {
    limit,
    spent,
    per: budget.per === "model" ? "model" : "set",
    coverage: budget.coverage === "models" ? "models" : "all",
    models,
    resetsAt,
  };
}

/**
 * Validate the `GET /api/experimental/usage/limits` payload. `null`/empty
 * (no Console connection reporting limits) and malformed shapes degrade to
 * `null` — the picker then shows only what it knows (free vs paid).
 */
export function parseUsageLimits(raw: unknown): UsageLimits | null {
  const root = record(raw);
  if (!root) return null;
  const goRecord = record(root.go);
  const rolling = goRecord ? parseMeter(goRecord.rolling) : null;
  const weekly = goRecord ? parseMeter(goRecord.weekly) : null;
  const monthly = goRecord ? parseMeter(goRecord.monthly) : null;
  const budgets = Array.isArray(root.budgets)
    ? root.budgets.flatMap((entry) => {
        const budget = parseBudget(entry);
        return budget ? [budget] : [];
      })
    : [];
  if (!rolling && !weekly && !monthly && budgets.length === 0) return null;
  return {
    ...(rolling && weekly && monthly ? { go: { rolling, weekly, monthly } } : {}),
    budgets,
  };
}

/** "resets in 3h" / "resets in 2d" / "reset due" from an epoch-ms instant. */
export function formatResetIn(resetsAt: number, now = Date.now()): string {
  const deltaMs = resetsAt - now;
  if (deltaMs <= 0) return "reset due";
  const minutes = Math.round(deltaMs / 60_000);
  if (minutes < 60) return `resets in ${Math.max(1, minutes)}m`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `resets in ${hours}h`;
  return `resets in ${Math.round(hours / 24)}d`;
}

export interface QuotaBadge {
  /** Short label; visible chip only for warning/danger (see below). */
  readonly label: string;
  /** Full sentence for the title tooltip. */
  readonly title: string;
  readonly tone: "free" | "ok" | "warning" | "danger";
}

/**
 * Whether the badge earns a visible chip next to the model name.
 * Free/healthy-quota info is detail, not clutter: it lives in the
 * trigger/row tooltip and aria-label. Only actionable states
 * (near/at a reported limit) stay visible.
 */
export function quotaBadgeVisible(badge: QuotaBadge | null): boolean {
  return badge?.tone === "warning" || badge?.tone === "danger";
}

/** Tooltip/aria detail for a model: name first, honest quota after. */
export function modelQuotaDetail(name: string, badge: QuotaBadge | null): string {
  return badge ? `${name} — ${badge.label}. ${badge.title}` : name;
}

const GO_WINDOWS = [
  ["rolling", "5-hour"],
  ["weekly", "weekly"],
  ["monthly", "monthly"],
] as const;

/**
 * The honest quota badge for one model, or null when nothing is known
 * (a paid model no budget covers). Numbers only ever come from the
 * provider-reported limits payload; free models without reported limits
 * say the limit is unknown instead of guessing one.
 */
export function modelQuotaBadge(
  model: QuotaModel,
  limits: UsageLimits | null,
  now = Date.now(),
): QuotaBadge | null {
  const providerID = model.providerID ?? "";
  const modelID = model.modelID ?? model.id;

  // A workspace budget that covers this model is the most specific truth.
  for (const budget of limits?.budgets ?? []) {
    const covered =
      budget.coverage === "all" ||
      budget.models.some(
        (entry) => entry.providerID === providerID && entry.modelID === modelID,
      );
    if (!covered) continue;
    const entry = budget.models.find(
      (candidate) => candidate.providerID === providerID && candidate.modelID === modelID,
    );
    const spent =
      budget.per === "model" && entry?.spent !== undefined ? entry.spent : budget.spent;
    const remaining = Math.max(0, budget.limit - spent);
    const exhausted = remaining <= 0;
    return {
      label: exhausted
        ? `Budget used up · ${formatResetIn(budget.resetsAt, now)}`
        : `${formatUsd(remaining)} left · ${formatResetIn(budget.resetsAt, now)}`,
      title:
        `Workspace budget: ${formatUsd(spent)} spent of ${formatUsd(budget.limit)}` +
        `${budget.per === "model" ? " for this model" : ""}, ${formatResetIn(budget.resetsAt, now)}.`,
      tone: exhausted ? "danger" : remaining / Math.max(budget.limit, 0.01) < 0.2 ? "warning" : "ok",
    };
  }

  // OpenCode Go models share the Go allowance meters; show the tightest one.
  if (providerID === "opencode-go" && limits?.go) {
    let worst: { window: string; meter: UsageMeter } | null = null;
    for (const [key, window] of GO_WINDOWS) {
      const meter = limits.go[key];
      if (!worst || meter.percent > worst.meter.percent) worst = { window, meter };
    }
    if (worst) {
      const percent = Math.round(worst.meter.percent);
      return {
        label: worst.meter.limited
          ? `Go limit reached · ${formatResetIn(worst.meter.resetsAt, now)}`
          : `Go ${percent}% used · ${formatResetIn(worst.meter.resetsAt, now)}`,
        title:
          `OpenCode Go ${worst.window} allowance: ${percent}% used, ` +
          `${formatResetIn(worst.meter.resetsAt, now)}.`,
        tone: worst.meter.limited ? "danger" : percent >= 80 ? "warning" : "ok",
      };
    }
  }

  if (isFreeModel(model)) {
    return {
      label: "Free · limit unknown",
      title:
        "This model is free. The provider does not report a remaining " +
        "free-tier allowance, so no quota number is shown.",
      tone: "free",
    };
  }
  return null;
}

// ---------------------------------------------------------------------------
// Quota windows + usage ledger (Usage page)
//
// Reset times are shown only where the server actually reports them (the
// limits payload above). When no provider reports limits the page says so
// plainly — no reset clock is ever estimated from usage history, and there
// is no account rotation: these are the user's own reported allowances.
// ---------------------------------------------------------------------------

export interface QuotaWindow {
  readonly id: string;
  /** e.g. "OpenCode Go · 5-hour window" or "Workspace budget". */
  readonly label: string;
  /** Percent used 0–100 when the provider reports it, else null. */
  readonly percentUsed: number | null;
  readonly limited: boolean;
  /** Epoch ms when this window resets, as reported by the server. */
  readonly resetsAt: number;
  /** Human detail: "$6.40 spent of $20.00" / "62% used". */
  readonly detail: string;
}

/** Every reset window the server knows about, soonest reset first. */
export function quotaWindows(limits: UsageLimits | null): readonly QuotaWindow[] {
  if (!limits) return [];
  const windows: QuotaWindow[] = [];
  if (limits.go) {
    for (const [key, window] of GO_WINDOWS) {
      const meter = limits.go[key];
      windows.push({
        id: `go-${key}`,
        label: `OpenCode Go · ${window} window`,
        percentUsed: Math.min(100, Math.max(0, meter.percent)),
        limited: meter.limited,
        resetsAt: meter.resetsAt,
        detail: meter.limited
          ? `Limit reached (${Math.round(meter.percent)}% used)`
          : `${Math.round(meter.percent)}% used`,
      });
    }
  }
  limits.budgets.forEach((budget, index) => {
    const percent =
      budget.limit > 0 ? Math.min(100, Math.max(0, (budget.spent / budget.limit) * 100)) : null;
    const scope =
      budget.coverage === "all"
        ? "all models"
        : budget.models.map((model) => model.name).join(", ") || "selected models";
    windows.push({
      id: `budget-${index}`,
      label: `Workspace budget · ${scope}${budget.per === "model" ? " (per model)" : ""}`,
      percentUsed: percent,
      limited: budget.limit > 0 && budget.spent >= budget.limit,
      resetsAt: budget.resetsAt,
      detail: `${formatUsd(budget.spent)} spent of ${formatUsd(budget.limit)} · ${formatUsd(Math.max(0, budget.limit - budget.spent))} left`,
    });
  });
  return windows.sort((left, right) => left.resetsAt - right.resetsAt);
}

/** The soonest upcoming reset, or null when the server reports none. */
export function nextQuotaReset(
  limits: UsageLimits | null,
  now = Date.now(),
): QuotaWindow | null {
  return quotaWindows(limits).find((window) => window.resetsAt > now) ?? null;
}

/** "resets in 2h · Wed Dec 23, 21:40" — relative plus the absolute clock. */
export function formatResetClock(resetsAt: number, now = Date.now()): string {
  const date = new Date(resetsAt);
  if (Number.isNaN(date.getTime())) return "reset time unknown";
  const clock = `${MONTHS[date.getMonth()] ?? ""} ${date.getDate()}, ${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
  return `${formatResetIn(resetsAt, now)} · ${clock}`;
}

export interface LedgerRow {
  readonly key: string;
  readonly label: string;
  readonly sessions: number;
  readonly costUsd: number;
  readonly tokens: number;
  readonly cumulativeCostUsd: number;
  readonly cumulativeTokens: number;
}

/**
 * The usage ledger: one row per period in the window (empty periods kept,
 * so gaps are visible rather than silently compressed), with running
 * cumulative totals. Derived only from recorded session usage.
 */
export function ledgerRows(summary: UsageSummary, resolution: UsageResolution): readonly LedgerRow[] {
  let cumulativeCostUsd = 0;
  let cumulativeTokens = 0;
  return summary.periods.map((period) => {
    cumulativeCostUsd += period.costUsd;
    cumulativeTokens += period.tokens;
    return {
      key: period.key,
      label: formatPeriodLabel(period.key, resolution),
      sessions: period.sessions,
      costUsd: period.costUsd,
      tokens: period.tokens,
      cumulativeCostUsd,
      cumulativeTokens,
    };
  });
}
