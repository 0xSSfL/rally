/**
 * Per-turn metrics for the transcript: elapsed time, decode throughput,
 * token totals, cost and the model(s) that ran — the GUI counterpart of
 * the TUI turn footer (`crates/rally-tui/src/ui/transcript.rs`:
 * `turn_bounds` / `turn_duration_at` / `turn_tps_at`).
 *
 * Semantics match the TUI exactly:
 * - A turn runs from the first user/synthetic input since the session
 *   last went idle (legacy transcripts without `idle` markers: from the
 *   user message that opened the turn) to the terminal assistant step's
 *   `time.completed`. Compaction messages never count as steps or inputs.
 * - tok/s is sum(output + reasoning) over sum(streamed − (firstToken ??
 *   created)) across every assistant step of the turn. If any step lacks
 *   `streamed`, or the totals are not positive, tok/s is unknown and
 *   hidden — never estimated. A running turn has no exact tok/s either.
 * - Token/cost totals sum the steps that reported them and are flagged
 *   partial when some step did not, instead of silently understating.
 */
import type { MessageInfo } from "./api";

export interface TurnModel {
  providerID?: string;
  id: string;
  variant?: string;
  agent?: string;
}

export interface TurnMetrics {
  /** Assistant steps aggregated into this turn. */
  steps: number;
  /** Turn start (epoch ms): first input since idle, else first step. */
  startedAt?: number;
  /** Terminal step completion (epoch ms); absent while running. */
  completedAt?: number;
  /** True for the still-running last turn (live elapsed, no tok/s). */
  running: boolean;
  /** completedAt − startedAt; absent when either end is unknown. */
  elapsedMs?: number;
  /** Decode throughput; absent when not exactly computable (see header). */
  tokensPerSecond?: number;
  tokens: {
    input: number;
    output: number;
    reasoning: number;
    cacheRead: number;
    cacheWrite: number;
    /** Some step reported no token usage, so totals are a floor. */
    partial: boolean;
    /** No step reported token usage at all. */
    unknown: boolean;
  };
  /** Summed USD cost; absent when no step reported one. */
  costUsd?: number;
  /** Some step reported no cost, so the sum is a floor. */
  costPartial: boolean;
  /** Distinct models that ran steps of this turn, in first-use order. */
  models: TurnModel[];
}

interface OpenTurn {
  startedAt?: number;
  steps: MessageInfo[];
  closed: boolean;
}

function num(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

function modelOf(step: MessageInfo): TurnModel | undefined {
  const agent = typeof step.agent === "string" && step.agent ? step.agent : undefined;
  if (typeof step.model === "string" && step.model) return { id: step.model, agent };
  if (step.model && typeof step.model === "object" && typeof step.model.id === "string") {
    return {
      id: step.model.id,
      providerID: step.model.providerID || undefined,
      variant: step.model.variant || undefined,
      agent,
    };
  }
  return agent ? { id: "", agent } : undefined;
}

function summarize(turn: OpenTurn, running: boolean): TurnMetrics {
  const steps = turn.steps;
  const terminal = steps[steps.length - 1];
  const startedAt = turn.startedAt ?? num(terminal?.time?.created) ?? num(steps[0]?.time?.created);
  const completedAt = running ? undefined : num(terminal?.time?.completed);
  const elapsedMs =
    startedAt !== undefined && completedAt !== undefined
      ? Math.max(0, completedAt - startedAt)
      : undefined;

  // TUI `turn_tps_at`: every step must have streamed; each step counts
  // from its first token (older steps from request dispatch).
  let tokensPerSecond: number | undefined;
  if (!running && steps.length > 0) {
    let streamedMs = 0;
    let decoded = 0;
    let exact = true;
    for (const step of steps) {
      const streamed = num(step.time?.streamed);
      if (streamed === undefined) {
        exact = false;
        break;
      }
      const from = num(step.time?.firstToken) ?? num(step.time?.created) ?? streamed;
      streamedMs += Math.max(0, streamed - from);
      decoded += (num(step.tokens?.output) ?? 0) + (num(step.tokens?.reasoning) ?? 0);
    }
    if (exact && streamedMs > 0 && decoded > 0) {
      tokensPerSecond = decoded / (streamedMs / 1000);
    }
  }

  const tokens = {
    input: 0,
    output: 0,
    reasoning: 0,
    cacheRead: 0,
    cacheWrite: 0,
    partial: false,
    unknown: steps.length > 0,
  };
  let costUsd: number | undefined;
  let costPartial = false;
  const models: TurnModel[] = [];
  for (const step of steps) {
    if (step.tokens && typeof step.tokens === "object") {
      tokens.unknown = false;
      tokens.input += num(step.tokens.input) ?? 0;
      tokens.output += num(step.tokens.output) ?? 0;
      tokens.reasoning += num(step.tokens.reasoning) ?? 0;
      tokens.cacheRead += num(step.tokens.cache?.read) ?? 0;
      tokens.cacheWrite += num(step.tokens.cache?.write) ?? 0;
    } else {
      tokens.partial = true;
    }
    const cost = num(step.cost);
    if (cost === undefined) {
      costPartial = true;
    } else {
      costUsd = (costUsd ?? 0) + cost;
    }
    const model = modelOf(step);
    if (
      model &&
      !models.some(
        (seen) =>
          seen.id === model.id &&
          seen.providerID === model.providerID &&
          seen.variant === model.variant &&
          seen.agent === model.agent,
      )
    ) {
      models.push(model);
    }
  }
  if (tokens.unknown) tokens.partial = false;
  if (costUsd === undefined) costPartial = false;

  return {
    steps: steps.length,
    startedAt,
    completedAt,
    running,
    elapsedMs,
    tokensPerSecond,
    tokens,
    costUsd,
    costPartial,
    models,
  };
}

export interface DerivedTurnMetrics {
  /** Metrics per assistant step id (every step maps to its whole turn). */
  byMessageId: Map<string, TurnMetrics>;
  /** The still-running last turn, when `busy` says one is running. */
  live?: TurnMetrics;
}

/**
 * Segment a transcript into turns and aggregate each one. `busy` is the
 * session-level running signal (composer state); without it a trailing
 * turn with no `idle` marker is treated as finished history, so a stale
 * transcript never shows a ticking clock.
 */
export function deriveTurnMetrics(
  messages: readonly MessageInfo[],
  options: { busy?: boolean } = {},
): DerivedTurnMetrics {
  // TUI `is_legacy`: no idle marker anywhere means pre-idle transcripts,
  // where each user message opens its own turn.
  const legacy = !messages.some((message) => message.type === "idle");
  const turns: OpenTurn[] = [];
  let current: OpenTurn | undefined;
  const open = (startedAt?: number): OpenTurn => {
    current = { startedAt, steps: [], closed: false };
    turns.push(current);
    return current;
  };

  for (const message of messages) {
    if (message.type === "idle") {
      if (current) current.closed = true;
      current = undefined;
      continue;
    }
    if (message.type === "compaction") continue;
    if (message.type === "user" || message.type === "synthetic") {
      const created = num(message.time?.created);
      if (legacy && message.type === "user" && current && current.steps.length > 0) {
        current.closed = true;
        current = undefined;
      }
      if (!current) {
        open(created);
      } else if (current.startedAt === undefined) {
        current.startedAt = created;
      }
      // Non-legacy: further inputs since idle (steers, subagent results)
      // belong to the same turn; the earliest input starts the clock.
      continue;
    }
    if (message.type !== "assistant") continue;
    const turn = current ?? open(num(message.time?.created));
    turn.steps.push(message);
  }

  const byMessageId = new Map<string, TurnMetrics>();
  let live: TurnMetrics | undefined;
  turns.forEach((turn, index) => {
    const isLast = index === turns.length - 1;
    const running = Boolean(options.busy) && isLast && !turn.closed;
    const metrics = summarize(turn, running);
    for (const step of turn.steps) byMessageId.set(step.id, metrics);
    if (running) live = metrics;
  });
  return { byMessageId, live };
}

// ---------------------------------------------------------------------------
// Formatting (TUI `locale::duration` shape: `500ms`, `9.5s`, `1m 39s`, …)
// ---------------------------------------------------------------------------

export function formatTurnDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return "";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`;
  if (ms < 3_600_000) return `${Math.floor(ms / 60_000)}m ${Math.floor((ms % 60_000) / 1000)}s`;
  if (ms < 86_400_000) return `${Math.floor(ms / 3_600_000)}h ${Math.floor((ms % 3_600_000) / 60_000)}m`;
  return `${Math.floor(ms / 86_400_000)}d ${Math.floor((ms % 86_400_000) / 3_600_000)}h`;
}

export function formatTokensPerSecond(value: number): string {
  return `${value.toFixed(1)} tok/s`;
}

/** Exact count with thousands separators, for the details tooltip. */
export function formatTokenCount(value: number): string {
  return Math.round(value).toLocaleString("en-US");
}

export function formatCostUsd(value: number): string {
  if (value === 0) return "$0";
  if (value < 0.01) return `$${value.toFixed(4)}`;
  if (value < 1) return `$${value.toFixed(3)}`;
  return `$${value.toFixed(2)}`;
}

/**
 * One-line summary for the actions row: `1m 39s · 176.8 tok/s`.
 * `hideElapsed` drops the duration when the turn's `Worked for …` header
 * already shows the same elapsed time — one number, one place.
 */
export function turnMetricsSummary(
  metrics: TurnMetrics,
  options: { hideElapsed?: boolean } = {},
): string {
  const parts: string[] = [];
  if (!options.hideElapsed && metrics.elapsedMs !== undefined)
    parts.push(formatTurnDuration(metrics.elapsedMs));
  if (metrics.tokensPerSecond !== undefined) {
    parts.push(formatTokensPerSecond(metrics.tokensPerSecond));
  }
  if (parts.length > 0 && (metrics.tokens.partial || metrics.costPartial)) {
    parts.push("partial");
  }
  return parts.join(" · ");
}

/** Multi-line details for the tooltip / expanded panel. Honest about gaps. */
export function turnMetricsDetails(metrics: TurnMetrics): string[] {
  const lines: string[] = [];
  if (metrics.elapsedMs !== undefined) {
    lines.push(`Elapsed: ${formatTurnDuration(metrics.elapsedMs)} (${metrics.steps} step${metrics.steps === 1 ? "" : "s"})`);
  } else if (metrics.running) {
    lines.push("Still running — final time and tok/s land when the turn completes.");
  }
  if (metrics.tokensPerSecond !== undefined) {
    lines.push(
      `Throughput: ${formatTokensPerSecond(metrics.tokensPerSecond)} (output + reasoning while streaming)`,
    );
  } else if (!metrics.running && metrics.steps > 0) {
    lines.push("Throughput: unknown (a step did not report streaming timing)");
  }
  if (metrics.tokens.unknown) {
    lines.push("Tokens: unknown (provider did not report usage)");
  } else {
    const t = metrics.tokens;
    lines.push(
      `Tokens${t.partial ? " (partial — some steps unreported)" : ""}: ` +
        `${formatTokenCount(t.input)} in · ${formatTokenCount(t.output)} out · ` +
        `${formatTokenCount(t.reasoning)} reasoning · ` +
        `${formatTokenCount(t.cacheRead)} cache read · ${formatTokenCount(t.cacheWrite)} cache write`,
    );
  }
  lines.push(
    metrics.costUsd === undefined
      ? "Cost: unknown (provider did not report cost)"
      : `Cost: ${formatCostUsd(metrics.costUsd)}${metrics.costPartial ? " (partial — some steps unreported)" : ""}`,
  );
  for (const model of metrics.models) {
    const name = model.id
      ? `${model.providerID ? `${model.providerID}/` : ""}${model.id}${model.variant ? ` (${model.variant})` : ""}`
      : "unknown model";
    lines.push(`Model: ${name}${model.agent ? ` · agent ${model.agent}` : ""}`);
  }
  return lines;
}
