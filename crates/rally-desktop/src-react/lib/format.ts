/**
 * Human-facing formatting for catalog/sidebar data: context-window sizes,
 * provider display names, relative times and the session running check.
 * Pure and dependency-free so it can be unit-tested without the DOM.
 */

// ---------------------------------------------------------------------------
// Provider display names
// ---------------------------------------------------------------------------

/**
 * Known provider ids whose display name is not a naive capitalisation of the
 * id (`openai` → "OpenAI", not "Openai"). Keys are lowercase ids.
 */
export const PROVIDER_DISPLAY_NAMES: Readonly<Record<string, string>> = {
  openai: "OpenAI",
  anthropic: "Anthropic",
  opencode: "OpenCode Zen",
  "opencode-go": "OpenCode Go",
  google: "Google",
  gemini: "Gemini",
  "google-vertex": "Vertex AI",
  vertex: "Vertex AI",
  azure: "Azure OpenAI",
  bedrock: "Amazon Bedrock",
  "amazon-bedrock": "Amazon Bedrock",
  xai: "xAI",
  deepseek: "DeepSeek",
  openrouter: "OpenRouter",
  ollama: "Ollama",
  lmstudio: "LM Studio",
  "lm-studio": "LM Studio",
  "github-copilot": "GitHub Copilot",
  mistral: "Mistral",
  groq: "Groq",
  together: "Together AI",
  fireworks: "Fireworks AI",
  perplexity: "Perplexity",
  cohere: "Cohere",
  huggingface: "Hugging Face",
  "openai-compatible": "OpenAI-compatible",
  local: "Local",
};

/**
 * Display name for a provider id. A server-supplied name wins when present;
 * otherwise known ids use their proper brand spelling and unknown ids are
 * title-cased per `-`/`_` segment, preserving segments that already carry
 * capitals or digits (e.g. `my-v2API` → "My v2API").
 */
export function providerDisplayName(id: string, serverName?: string | null): string {
  const supplied = serverName?.trim();
  if (supplied) return supplied;
  const trimmed = id.trim();
  if (trimmed.length === 0) return "Unknown";
  const known = PROVIDER_DISPLAY_NAMES[trimmed.toLowerCase()];
  if (known) return known;
  return trimmed
    .split(/[-_\s]+/)
    .filter((segment) => segment.length > 0)
    .map((segment) =>
      /^[a-z]+$/.test(segment) ? segment.charAt(0).toUpperCase() + segment.slice(1) : segment,
    )
    .join(" ");
}

// ---------------------------------------------------------------------------
// Token / context sizes
// ---------------------------------------------------------------------------

/**
 * Compact context-window size: `262144` → "262K", `200000` → "200K",
 * `1048576` → "1M", `1500000` → "1.5M". Decimal scaling, matching how model
 * catalogs quote context sizes. Missing/invalid values render as "—".
 */
export function formatContextTokens(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value) || value <= 0) {
    return "—";
  }
  if (value < 1_000) return String(Math.round(value));
  if (value < 999_500) return `${Math.round(value / 1_000)}K`;
  const millions = value / 1_000_000;
  const text = millions >= 100 ? String(Math.round(millions)) : millions.toFixed(1);
  return `${text.replace(/\.0$/, "")}M`;
}

// ---------------------------------------------------------------------------
// Relative time
// ---------------------------------------------------------------------------

/**
 * Short relative timestamp for sidebar rows: "now", "5m", "3h", "2d", "4w",
 * then a short date ("12 Jan", with year when it is not the current year).
 * Invalid timestamps render as "" so callers can omit the label.
 */
export function formatRelativeTime(timestampMs: number, nowMs: number = Date.now()): string {
  if (!Number.isFinite(timestampMs) || timestampMs <= 0) return "";
  const diffMs = nowMs - timestampMs;
  if (diffMs < 60_000) return "now";
  const minutes = Math.floor(diffMs / 60_000);
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.floor(hours / 24);
  if (days < 7) return `${days}d`;
  if (days < 35) return `${Math.floor(days / 7)}w`;
  const date = new Date(timestampMs);
  const dayMonth = date.toLocaleDateString("en-GB", { day: "numeric", month: "short" });
  return date.getFullYear() === new Date(nowMs).getFullYear()
    ? dayMonth
    : `${dayMonth} ${date.getFullYear()}`;
}

/**
 * Absolute timestamp for tooltips next to a relative label:
 * "12 Jan 2026, 14:03". Invalid timestamps render as "".
 */
export function formatAbsoluteTime(timestampMs: number): string {
  if (!Number.isFinite(timestampMs) || timestampMs <= 0) return "";
  return new Date(timestampMs).toLocaleString("en-GB", {
    day: "numeric",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

// ---------------------------------------------------------------------------
// Session running state
// ---------------------------------------------------------------------------

/**
 * Whether a session turn is currently running. The server stamps
 * `time.busy` at the start of the most recent execution and `time.idle` when
 * it finishes (same rule the TUI uses), so a turn runs while busy is newer
 * than idle.
 */
export function isTurnRunning(
  time: { busy?: number; idle?: number } | null | undefined,
): boolean {
  if (!time || typeof time.busy !== "number" || time.busy <= 0) return false;
  return time.busy > (typeof time.idle === "number" ? time.idle : 0);
}

/** Server-time baselines captured at send, for replySettled. */
export interface ReplyBaseline {
  /** Latest assistant `time.completed` seen before the send (0 = none). */
  completed: number;
  /** Session `time.idle` seen before the send (0 = none). */
  idle: number;
}

export function replyBaseline(
  messages: readonly { type: string; time?: { completed?: number } }[],
  sessionTime?: { idle?: number } | null,
): ReplyBaseline {
  let completed = 0;
  for (const message of messages) {
    if (message.type === "assistant" && typeof message.time?.completed === "number") {
      completed = Math.max(completed, message.time.completed);
    }
  }
  return {
    completed,
    idle: typeof sessionTime?.idle === "number" ? sessionTime.idle : 0,
  };
}

/**
 * Whether the reply awaited since `baseline` (captured at send) has
 * settled, so the composer's optimistic busy flag — and its Stop
 * button — can clear. Change-based in server time only, never
 * message-count-based (a capped transcript keeps its length across a
 * turn, which left Stop visible after a completed reply) and never
 * client-clock-based (remote environments may skew). An intermediate
 * `tool-calls` step completing is not settled; the server stamping a
 * newer `idle` is.
 */
export function replySettled(
  messages: readonly {
    type: string;
    finish?: string;
    time?: { completed?: number };
  }[],
  baseline: ReplyBaseline,
  sessionTime?: { busy?: number; idle?: number } | null,
): boolean {
  if (
    sessionTime &&
    typeof sessionTime.idle === "number" &&
    sessionTime.idle > baseline.idle &&
    !isTurnRunning(sessionTime)
  ) {
    return true;
  }
  for (let index = messages.length - 1; index >= 0; index -= 1) {
    const message = messages[index]!;
    if (message.type === "user") return false;
    if (message.type !== "assistant") continue;
    const completed = message.time?.completed;
    if (typeof completed !== "number") return false;
    if (completed <= baseline.completed) return false;
    return message.finish !== "tool-calls";
  }
  return false;
}
