/**
 * Browser activity ledger + observer (desktop pane, in-memory only).
 *
 * Every Code Mode `browser.*` command the attach layer runs is recorded
 * here as one capped, scrubbed entry: when, which op, scrubbed URL/title,
 * ref, duration, status/error code, page-diff size (`changed`/`removed`),
 * result size, and observer flags with retry guidance. It is a history
 * for the user (and a debugging aid), NOT authority state: nothing reads
 * it back to decide whether an action may run.
 *
 * Privacy boundary (fail-closed, whitelist-only): an entry is built from
 * named fields only. Raw fill/find text, file data, snapshot/page-body
 * content, evaluate code, selectors, passwords and tokens are never
 * copied in — the attach layer already whitelists what it hands over,
 * and this module whitelists again: op must be a known `BROWSER_OPS`
 * entry (anything else records as `unknown`), ref must be `e<digits>`,
 * the recorded URL is origin+path only (query and fragment stripped,
 * then scrubbed with `scrubBrowserAgentText` and capped), and the page
 * title is recorded scrubbed and capped. Result size is a bounded byte
 * estimate (value + inline file data lengths); content is never
 * retained. Entries live in memory only (never persisted), are capped,
 * are cleared by the pane on profile/session switch, and export is the
 * same scrubbed entries as JSON.
 *
 * Coverage: the Code Mode attach path (`source: "codemode"`). The
 * loopback MCP path runs in the Rust shell and bypasses this hook, so
 * MCP actions are not recorded yet — the UI says so rather than implying
 * full coverage. `source` exists so that path can tag itself later.
 *
 * No snapshot/find result caching: a page can mutate (SPA DOM changes)
 * without a generation bump, so serving a cached snapshot could hand the
 * agent stale refs. Instead the observer flags a repeated identical
 * read-only action (`snapshot`/`tabs.list` only, after a successful
 * previous one) and tells the agent/user to reuse the previous result.
 * Mutating or text-carrying ops (click/fill/find/…) are never flagged
 * as repeats: re-issuing them can be legitimate, and their identity
 * cannot be compared without recording the text they carry.
 */
import {
  BROWSER_OPS,
  scrubBrowserAgentText,
  type BrowserCommandObservation,
} from "./browserAgent";

export type BrowserLedgerFlag =
  | "failed"
  | "stale_generation"
  | "page_changed"
  | "repeated_action"
  | "result_suppressed";

export interface BrowserLedgerEntry {
  id: number;
  /** Epoch milliseconds when the command finished. */
  time: number;
  op: string;
  source: "codemode" | "mcp" | "unknown";
  status: "success" | "failure";
  errorCode?: string;
  durationMs: number;
  /** Origin+path only (query/fragment stripped), scrubbed + capped. */
  url?: string;
  /** Page title, scrubbed + capped. */
  title?: string;
  ref?: string;
  /** Page-diff shape when the result carried one. */
  changedCount?: number;
  removedCount?: number;
  diffBytes?: number;
  /** Bounded estimate of the result payload size (content not kept). */
  resultBytes: number;
  resultBytesCapped?: boolean;
  flags: BrowserLedgerFlag[];
  /** Retry/next-step guidance for flagged entries. */
  guidance?: string;
}

export const BROWSER_LEDGER_CAP = 200;
/** Identical consecutive read-only actions inside this window are flagged. */
export const REPEATED_ACTION_WINDOW_MS = 5_000;
/**
 * Ops eligible for `repeated_action`: pure reads whose result can be
 * reused verbatim. Everything else (click/fill/find/navigate/…) is
 * excluded — a repeat may be intentional, and comparing find/fill
 * identity would require recording their text.
 */
export const REPEATED_ACTION_OPS: ReadonlySet<string> = new Set([
  "snapshot",
  "tabs.list",
]);
const MAX_URL_LENGTH = 300;
const MAX_TITLE_LENGTH = 120;
/** Known ops only; an unrecognised op string is never recorded verbatim. */
const KNOWN_OPS: ReadonlySet<string> = new Set(BROWSER_OPS);
/** Snapshot refs are `e<digits>`; anything else is not a ref. */
const REF_PATTERN = /^e\d+$/;
const ERROR_CODE_PATTERN = /^[a-z_]{1,64}$/;
/** Stop counting result bytes past this; mark the entry capped. */
const RESULT_BYTES_CAP = 262_144;

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function scrubbed(value: unknown, cap: number): string | undefined {
  if (typeof value !== "string" || value === "") return undefined;
  return scrubBrowserAgentText(value).slice(0, cap);
}

function safeRef(value: unknown): string | undefined {
  return typeof value === "string" && REF_PATTERN.test(value)
    ? value
    : undefined;
}

function safeOp(value: unknown): string {
  return typeof value === "string" && KNOWN_OPS.has(value) ? value : "unknown";
}

/**
 * Ledger form of a URL: origin+path only. Query and fragment are
 * stripped wholesale (they routinely carry tokens, search terms and
 * other typed text, and scrubbing only known-sensitive keys misses
 * the rest), userinfo never survives `origin`, and the path is still
 * scrubbed for token-like segments. Non-http(s)/ws(s) URLs are dropped
 * except `about:blank` — a `data:`/`file:` URL is content or a local
 * path, not a page identity worth recording.
 */
export function ledgerUrl(value: unknown): string | undefined {
  if (typeof value !== "string" || value === "") return undefined;
  if (value === "about:blank") return value;
  let parsed: URL;
  try {
    parsed = new URL(value);
  } catch {
    return undefined;
  }
  if (!["http:", "https:", "ws:", "wss:"].includes(parsed.protocol)) {
    return undefined;
  }
  return scrubBrowserAgentText(`${parsed.origin}${parsed.pathname}`).slice(
    0,
    MAX_URL_LENGTH,
  );
}

/**
 * Bounded JSON byte estimate without retaining or fully serializing the
 * value (a screenshot result carries megabytes of base64). Walks strings/
 * arrays/records counting lengths, stops at the cap. Approximate by
 * design — it answers "how big was that result", nothing more.
 */
export function estimateResultBytes(value: unknown): {
  bytes: number;
  capped: boolean;
} {
  let bytes = 0;
  const stack: unknown[] = [value];
  while (stack.length > 0) {
    const current = stack.pop();
    if (typeof current === "string") {
      bytes += current.length + 2;
    } else if (typeof current === "number" || typeof current === "boolean") {
      bytes += 8;
    } else if (Array.isArray(current)) {
      bytes += 2;
      for (const item of current) stack.push(item);
    } else if (isRecord(current)) {
      bytes += 2;
      for (const [key, item] of Object.entries(current)) {
        bytes += key.length + 3;
        stack.push(item);
      }
    }
    if (bytes > RESULT_BYTES_CAP)
      return { bytes: RESULT_BYTES_CAP, capped: true };
  }
  return { bytes, capped: false };
}

const GUIDANCE: Record<string, string> = {
  stale_generation:
    "Page changed since the refs were issued. Take a fresh snapshot, then retry with the new refs.",
  tab_unavailable:
    "Tab is closed or not in this session. List tabs, open the page again, then retry.",
  unsupported:
    "This operation is not supported by the desktop guest browser. Use snapshot/find/click/fill instead.",
  timeout:
    "Timed out waiting. Snapshot the page to see its current state before retrying.",
  cancelled:
    "Command was cancelled before its result was used; no retry needed unless still wanted.",
  invalid_input:
    "Input was rejected. Check the tab is open and the ref comes from the latest snapshot.",
};

function guidanceFor(entry: {
  status: string;
  errorCode?: string;
  flags: BrowserLedgerFlag[];
}): string | undefined {
  // Failure/stale guidance outranks the repeat hint: telling the agent
  // to reuse a previous result is wrong when this attempt just failed.
  if (entry.errorCode && GUIDANCE[entry.errorCode])
    return GUIDANCE[entry.errorCode];
  if (entry.flags.includes("stale_generation"))
    return GUIDANCE.stale_generation;
  if (entry.status === "failure") {
    return "Action failed. Snapshot the page to see its current state before retrying.";
  }
  if (entry.flags.includes("repeated_action")) {
    return "Same read-only action as the previous one moments ago. Reuse the previous result instead of re-issuing; snapshot again only if the page may have changed.";
  }
  return undefined;
}

/** Identity for repeat detection: op + ref + scrubbed URL, never text. */
function signature(entry: BrowserLedgerEntry): string {
  return `${entry.op}|${entry.ref ?? ""}|${entry.url ?? ""}`;
}

/**
 * Build one scrubbed entry from an attach-layer observation. Pure apart
 * from `previous` (repeat detection) so it is unit-testable.
 */
export function buildLedgerEntry(
  observation: BrowserCommandObservation,
  id: number,
  previous?: BrowserLedgerEntry,
): BrowserLedgerEntry {
  const flags: BrowserLedgerFlag[] = [];
  const status = observation.outcome.type === "success" ? "success" : "failure";
  const errorCode =
    observation.outcome.type === "failure" &&
    ERROR_CODE_PATTERN.test(observation.outcome.code)
      ? observation.outcome.code
      : observation.outcome.type === "failure"
        ? "desktop_error"
        : undefined;
  if (status === "failure") flags.push("failed");
  if (
    errorCode === "stale_generation" ||
    (typeof observation.commandGeneration === "number" &&
      typeof observation.beforeGeneration === "number" &&
      observation.commandGeneration !== observation.beforeGeneration &&
      status === "failure")
  ) {
    flags.push("stale_generation");
  }
  if (observation.resultSuppressed) flags.push("result_suppressed");

  // URL/title: prefer the tab state after the command, fall back to the
  // navigation target the agent asked for. URL is origin+path only
  // (query/fragment stripped); title is scrubbed + capped.
  const url =
    ledgerUrl(observation.afterUrl) ??
    ledgerUrl(observation.actionUrl) ??
    ledgerUrl(observation.beforeUrl);
  const title = scrubbed(observation.afterTitle, MAX_TITLE_LENGTH);
  if (
    observation.beforeUrl &&
    observation.afterUrl &&
    scrubBrowserAgentText(observation.beforeUrl) !==
      scrubBrowserAgentText(observation.afterUrl)
  ) {
    flags.push("page_changed");
  } else if (
    observation.beforeTitle &&
    observation.afterTitle &&
    observation.beforeTitle !== observation.afterTitle &&
    observation.beforeUrl === observation.afterUrl
  ) {
    flags.push("page_changed");
  }

  // Diff shape + result size from the success value, content discarded.
  let changedCount: number | undefined;
  let removedCount: number | undefined;
  let diffBytes: number | undefined;
  let resultBytes = 0;
  let resultBytesCapped = false;
  if (observation.outcome.type === "success") {
    const value = observation.outcome.value;
    const estimate = estimateResultBytes(value);
    // Inline result files (screenshots/downloads) are part of the
    // payload the agent receives; the attach layer passes only their
    // total data length, never the data itself.
    const fileBytes =
      typeof observation.resultFileBytes === "number" &&
      Number.isFinite(observation.resultFileBytes)
        ? Math.max(0, Math.round(observation.resultFileBytes))
        : 0;
    resultBytes = estimate.bytes + fileBytes;
    resultBytesCapped = estimate.capped || resultBytes > RESULT_BYTES_CAP;
    if (resultBytesCapped) resultBytes = RESULT_BYTES_CAP;
    if (isRecord(value) && Array.isArray(value.changed)) {
      const lines = value.changed.filter(
        (line): line is string => typeof line === "string",
      );
      changedCount = lines.length;
      removedCount = typeof value.removed === "number" ? value.removed : 0;
      diffBytes = lines.reduce((sum, line) => sum + line.length, 0);
    }
  }

  const entry: BrowserLedgerEntry = {
    id,
    time: observation.time,
    op: safeOp(observation.op),
    source: observation.source,
    status,
    ...(errorCode ? { errorCode } : {}),
    durationMs: Math.max(0, Math.round(observation.durationMs)),
    ...(url ? { url } : {}),
    ...(title ? { title } : {}),
    ...(safeRef(observation.ref) ? { ref: safeRef(observation.ref) } : {}),
    ...(changedCount !== undefined ? { changedCount } : {}),
    ...(removedCount !== undefined ? { removedCount } : {}),
    ...(diffBytes !== undefined ? { diffBytes } : {}),
    resultBytes,
    ...(resultBytesCapped ? { resultBytesCapped: true } : {}),
    flags,
  };

  if (
    previous &&
    REPEATED_ACTION_OPS.has(entry.op) &&
    // Only a successful, actually-delivered previous result is reusable;
    // a failed or suppressed one must not attract "reuse it" guidance.
    previous.status === "success" &&
    !previous.flags.includes("result_suppressed") &&
    entry.status === "success" &&
    signature(previous) === signature(entry) &&
    entry.time - previous.time <= REPEATED_ACTION_WINDOW_MS &&
    entry.time >= previous.time
  ) {
    entry.flags.push("repeated_action");
  }
  const guidance = guidanceFor(entry);
  if (guidance) entry.guidance = guidance;
  return entry;
}

/**
 * Capped in-memory ledger. Oldest entries drop past the cap; listeners
 * are notified on record/clear so the pane can re-render.
 */
export class BrowserLedger {
  private readonly cap: number;
  private list: BrowserLedgerEntry[] = [];
  private nextId = 1;
  private readonly listeners = new Set<() => void>();

  constructor(cap: number = BROWSER_LEDGER_CAP) {
    this.cap = Math.max(1, cap);
  }

  record(observation: BrowserCommandObservation): BrowserLedgerEntry {
    const entry = buildLedgerEntry(
      observation,
      this.nextId++,
      this.list[this.list.length - 1],
    );
    this.list.push(entry);
    if (this.list.length > this.cap) {
      this.list.splice(0, this.list.length - this.cap);
    }
    this.notify();
    return entry;
  }

  /** Oldest → newest, as recorded. */
  entries(): readonly BrowserLedgerEntry[] {
    return this.list;
  }

  clear(): void {
    if (this.list.length === 0) return;
    this.list = [];
    this.notify();
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private notify(): void {
    for (const listener of [...this.listeners]) listener();
  }

  /** Scrubbed export: entries are already whitelist-built + scrubbed. */
  exportJson(exportedAt: Date = new Date()): string {
    return JSON.stringify(
      {
        kind: "rally-browser-ledger",
        exportedAt: exportedAt.toISOString(),
        coverage:
          "Code Mode browser actions for the current profile and session (cleared on profile/session switch); MCP actions are not recorded. URLs are origin+path only, titles scrubbed; typed text and page content are not stored.",
        count: this.list.length,
        entries: this.list,
      },
      null,
      2,
    );
  }
}
