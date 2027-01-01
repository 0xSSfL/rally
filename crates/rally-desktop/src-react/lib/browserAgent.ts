/**
 * Attach client for the server's `experimental.browser` RPC (version 4).
 *
 * The server already exposes the 46 `browser.*` Code Mode operations, but they
 * only work while a desktop browser is attached to the session: `attach` stays
 * pending for the attachment's lifetime and answers `closed` or `replaced`,
 * control events (`rpc.experimental.browser.control`) announce the attachment,
 * each command request ID and cancellations, and the actual command/result
 * payloads travel over the `command` and `result` RPC methods — never on the
 * event feed.
 *
 * This module is the pure, dependency-injected core of that client: transport
 * (`rpc`), the event feed (`subscribe`), command execution (`execute`) and the
 * tab inventory (`getState`) are all supplied by the caller, so the whole
 * round trip is unit-testable without Tauri, a webview or a server.
 */

/** One tab as the server's `Browser.Tab` schema describes it. */
export interface BrowserTabState {
  id: string;
  url: string;
  title: string;
  loading: boolean;
  canGoBack: boolean;
  canGoForward: boolean;
  generation: number;
  loadError?: string | null;
}

export type BrowserAgentStatus =
  | "detached"
  | "attaching"
  | "attached"
  | "replaced"
  | "error";

/** A file carried inline (base64 `data`) with a command or its result. */
interface BrowserFileData {
  id: string;
  name: string;
  mime: string;
  data: string;
}

/** One command handed out by the `command` RPC method. */
export interface BrowserCommand {
  action: Record<string, unknown> & { type: string };
  generation?: number;
  files: Array<{ id: string; name: string; mime: string; data: string }>;
}

export interface BrowserOutcomeSuccess {
  type: "success";
  result: {
    value: unknown;
    files: Array<{ id: string; name: string; mime: string; data: string }>;
  };
}

export interface BrowserOutcomeFailure {
  type: "failure";
  code: string;
  message: string;
}

/**
 * Runs one command against the real browser pane. `signal` aborts when the
 * attachment stops/restarts (session switch, pane close, Stop) or the
 * server cancels this request, so the executor can stop between steps. Work
 * already handed to the native guest cannot be recalled; its result is
 * suppressed by the attach layer either way.
 */
export type BrowserExecutor = (
  command: BrowserCommand,
  signal?: AbortSignal,
) => Promise<{
  value: unknown;
  files?: Array<{ id: string; name: string; mime: string; data: string }>;
}>;

/**
 * Whitelisted observation of one executed command for the activity
 * ledger (`browserLedger.ts`). Built by the attach layer — the one place
 * that sees every Code Mode op with its outcome, serialized — from named
 * fields only: op, ref, navigation URL, tab URL/title/generation before
 * and after, duration, and the outcome. Raw action input (fill/find
 * text, file data, selectors, evaluate code) is never copied here.
 * `outcome.value` is passed by reference for size/diff measurement only;
 * the ledger must not retain its content. Inline result files are
 * represented only by `resultFileBytes` (total data length).
 */
export interface BrowserCommandObservation {
  time: number;
  op: string;
  source: "codemode" | "mcp" | "unknown";
  durationMs: number;
  ref?: string;
  actionUrl?: string;
  beforeUrl?: string;
  beforeTitle?: string;
  beforeGeneration?: number;
  afterUrl?: string;
  afterTitle?: string;
  commandGeneration?: number;
  resultSuppressed?: boolean;
  /** Total inline result-file data length (success only); data not passed. */
  resultFileBytes?: number;
  outcome:
    | { type: "success"; value: unknown }
    | { type: "failure"; code: string };
}

export interface BrowserAgentDeps {
  /**
   * One `experimental.browser` RPC call by method name (`attach`, `state`,
   * `command`, `result`). `attach` is long-lived: its promise settles only
   * when the attachment ends, and `signal` aborts it on detach.
   */
  rpc(method: string, input: unknown, signal?: AbortSignal): Promise<unknown>;
  /**
   * Subscribe to the raw server event feed (one JSON string per event, the
   * `{ id, type, data }` envelope). Returns the unsubscribe function.
   */
  subscribe(handler: (raw: string) => void): () => void;
  execute: BrowserExecutor;
  getState(): { tabs: BrowserTabState[]; focusedTabID: string | null };
  onStatus?(status: BrowserAgentStatus, detail?: string): void;
  /**
   * Ledger/observer hook: one whitelisted observation per executed
   * command (see `BrowserCommandObservation`). Fire-and-forget; a
   * throwing observer must never break the command round trip.
   */
  onLedgerEntry?(observation: BrowserCommandObservation): void;
  /** Stable identity for this attachment; generated when not supplied. */
  connectionID?: string;
  /**
   * Backoff before re-issuing a failed `attach` (last value repeats).
   * Empty disables retry. Defaults to 1s/2s/5s/10s/30s.
   */
  retryDelaysMs?: readonly number[];
  /**
   * How long `attach` may go without an `attached` event before it is
   * aborted and retried as a failure. 0 disables. Defaults to 30s.
   */
  attachTimeoutMs?: number;
  /** Timer injection for tests; defaults to the global timers. */
  scheduleTimeout?(callback: () => void, delayMs: number): unknown;
  clearScheduledTimeout?(handle: unknown): void;
}

/** The control event's bus type (`rpc.<id>.<event>`). */
const CONTROL_EVENT = "rpc.experimental.browser.control";
/** The RPC protocol version this client speaks. */
const VERSION = 4;
/** Failure code reported when the desktop side cannot run a command. */
const DESKTOP_ERROR = "desktop_error";
/** The outcome schema caps `code`/`message` at 2048 characters. */
const MAX_MESSAGE_LENGTH = 2048;
const MAX_CODE_LENGTH = 2048;
/** Typed executor failure codes are lowercase snake_case (`unsupported`, …). */
const FAILURE_CODE_PATTERN = /^[a-z_]+$/;
/** Bound the dedupe/cancel bookkeeping; request IDs are single-use. */
const MAX_TRACKED_REQUESTS = 1024;

/**
 * Path for one `experimental.browser` RPC method. `api()` prefixes `/api`, so
 * this stays relative to that root. `directory` scopes the call to a project
 * location when the caller knows it: the server's location resolution reads
 * `?location[directory]=` (or the `x-opencode-directory` header), never a
 * bare `?directory=`, so the key stays literal and only the value is encoded.
 */
export function browserRpcPath(method: string, directory?: string): string {
  const path = `/rpc/experimental.browser/${method}`;
  return directory
    ? `${path}?location[directory]=${encodeURIComponent(directory)}`
    : path;
}

/** All 46 `browser.*` operations, in the server's schema order. */
export const BROWSER_OPS: readonly string[] = [
  "tabs.list",
  "tabs.open",
  "tabs.focus",
  "tabs.close",
  "preview",
  "navigate",
  "back",
  "forward",
  "reload",
  "stop",
  "frames",
  "snapshot",
  "find",
  "inspect",
  "evaluate",
  "click",
  "hover",
  "drag",
  "fill",
  "fill_form",
  "select",
  "check",
  "press",
  "scroll",
  "wait",
  "screenshot",
  "dialog",
  "files.upload",
  "files.drop",
  "files.list",
  "files.get",
  "console",
  "network.list",
  "network.get",
  "trace.start",
  "trace.stop",
  "trace.analyze",
  "cpu.start",
  "cpu.stop",
  "cpu.analyze",
  "heap.snapshot",
  "heap.summary",
  "heap.query",
  "heap.object",
  "heap.compare",
  "lighthouse",
] as const;

/**
 * Operations the Tauri/WebKit guest browser honestly cannot perform, with the
 * reason the executor should report instead of faking a result. Everything
 * not listed here is expected to run (possibly partially — e.g. `network.list`
 * from performance entries, `console` from an injected hook); the pane
 * executor consults this map before dispatching.
 */
export const UNSUPPORTED_OPS: Record<string, string> = {
  evaluate:
    "agent code execution disabled; use snapshot/find/click/fill",
  dialog:
    "the desktop guest browser cannot intercept native JavaScript dialogs (alert/confirm/prompt)",
  "files.drop":
    "the desktop guest browser cannot synthesize a trusted file drag-and-drop into the page; use files.upload",
  "network.get":
    "the desktop guest browser exposes network timing only, not response headers or bodies; use network.list",
  "trace.start":
    "the desktop guest browser (WebKit) has no Chrome DevTools Protocol tracing",
  "trace.stop":
    "the desktop guest browser (WebKit) has no Chrome DevTools Protocol tracing",
  "trace.analyze":
    "the desktop guest browser (WebKit) has no Chrome DevTools Protocol tracing",
  "cpu.start":
    "the desktop guest browser (WebKit) exposes no CPU profiler to the host",
  "cpu.stop":
    "the desktop guest browser (WebKit) exposes no CPU profiler to the host",
  "cpu.analyze":
    "the desktop guest browser (WebKit) exposes no CPU profiler to the host",
  "heap.snapshot":
    "the desktop guest browser (WebKit) exposes no JavaScript heap snapshot to the host",
  "heap.summary":
    "the desktop guest browser (WebKit) exposes no JavaScript heap snapshot to the host",
  "heap.query":
    "the desktop guest browser (WebKit) exposes no JavaScript heap snapshot to the host",
  "heap.object":
    "the desktop guest browser (WebKit) exposes no JavaScript heap snapshot to the host",
  "heap.compare":
    "the desktop guest browser (WebKit) exposes no JavaScript heap snapshot to the host",
  lighthouse:
    "Lighthouse requires Chrome; the desktop guest browser is WebKit",
};

/**
 * Agent browser attaches by default in a normal profile. There is no
 * manual enable/consent step: legacy stored values (including "off" from
 * the old toggle and pane-open-only "on") migrate to attached. Safety is
 * the isolated agent tab, passive status/Stop for the current session,
 * and incognito never attaching — not a hidden opt-in.
 */
export const AGENT_CONSENT_VALUE = "on-background-v2";
export function parseAgentConsent(_stored?: string | null): boolean {
  return true;
}

/**
 * Which native guest is shown in the pane. The agent guest is isolated
 * and background by default: it becomes visible only when the panel is
 * visible AND the user explicitly revealed the agent tab. Agent
 * navigation alone never changes panel visibility, the visible tab, or
 * keyboard focus (both guests are created unfocused).
 */
export function browserGuestVisibility(input: {
  panelVisible: boolean;
  viewingAgent: boolean;
  agentOpen: boolean;
}): { userVisible: boolean; agentVisible: boolean } {
  const agentVisible = input.panelVisible && input.viewingAgent && input.agentOpen;
  return { userVisible: input.panelVisible && !agentVisible, agentVisible };
}

/**
 * Parameter/field names whose values are credentials or session material.
 * Segment-aware for short names (`sid`, `sig`, `code`, `key`) so `monkey`
 * or `keyboard` do not match, substring for unambiguous ones (`sessionId`,
 * `csrfToken`, `apiKey`). Keep in sync with the copies in
 * `browser_agent.js` and the `CONSOLE_HOOK` in `browser.rs`.
 */
const SENSITIVE_KEY_PATTERN =
  /pass(?:word|wd)?|pwd|token|secret|credential|session|signature|cookie|csrf|xsrf|authorization|authentication|api[-_]?key|private[-_]?key|(?:^|[-_])(?:auth|sid|sig|otp|jwt|key|code)(?:[-_]|$)/i;

export function isSensitiveBrowserKey(name: string): boolean {
  return SENSITIVE_KEY_PATTERN.test(name);
}

/** A URL path segment that looks like an opaque token, not a slug. */
export function isPathTokenSegment(segment: string): boolean {
  if (segment.length < 24 || !/^[A-Za-z0-9_-]+$/.test(segment)) return false;
  if (/^[a-f0-9]{32,}$/i.test(segment)) return true; // hex digest / session id
  const digits = (segment.match(/[0-9]/g) ?? []).length;
  const hasUpper = /[A-Z]/.test(segment);
  const hasLower = /[a-z]/.test(segment);
  if (digits === 0 || !(hasUpper || hasLower)) return false;
  // Mixed-case base64url, or a long digit-dense segment. A lowercase slug
  // with a year in it (`my-long-article-title-2026`) stays visible.
  return (hasUpper && hasLower) || digits / segment.length >= 0.2 || segment.length >= 40;
}

/**
 * Best-effort secret scrub for every string the agent is shown (tab
 * url/title here; page text, labels, console and network in the guest
 * script, which mirrors this): URL userinfo passwords, sensitive
 * query/fragment parameter values (session/sid/signature/credential/…,
 * keys kept so the URL shape stays visible), `Bearer`/`Basic` credentials,
 * JWTs, well-known token prefixes, `key=value` / `key: value` pairs with
 * sensitive keys, and token-like URL path segments. Not a guarantee: a
 * secret in another shape (split, encoded, on screen in a screenshot) can
 * still reach the agent — that residual is documented, not hidden.
 */
export function scrubBrowserAgentText(text: string): string {
  return text
    .replace(/\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]{8,}/gi, "$1 [redacted]")
    .replace(/\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b/g, "[redacted]")
    .replace(
      /\b(?:sk-(?:ant-|proj-)?[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}|AIza[A-Za-z0-9_-]{20,})\b/g,
      "[redacted]",
    )
    .replace(/(\/\/)[^\/@\s:]+:[^\/@\s]+@/g, "$1[redacted]@")
    .replace(/([?&#;])([^=&#;\s]+)=([^&#;\s]*)/g, (match, sep: string, key: string) => {
      let name = key;
      try {
        name = decodeURIComponent(key);
      } catch {
        // Keep the raw key.
      }
      return isSensitiveBrowserKey(name) ? `${sep}${key}=[redacted]` : match;
    })
    .replace(
      /(["']?\b(?:password|passwd|pwd|token|secret|credential|session|sid|signature|authorization|auth|cookie|csrf|xsrf|otp|jwt|api[-_]?key)\b["']?\s*[:=]\s*)(?!(?:Bearer|Basic)\b|\[redacted\])(?:"[^"]*"|'[^']*'|[^\s,;\]}]+)/gi,
      "$1[redacted]",
    )
    .replace(/(^|\/)([A-Za-z0-9_-]{24,})(?=\/|$|[?#\s"'])/g, (match, sep: string, segment: string) =>
      isPathTokenSegment(segment) ? `${sep}[redacted]` : match,
    );
}

/**
 * Page operations refused while the agent tab is about:blank: the shell
 * cannot load about:blank, so the guest still shows the previous page and
 * these would read, act on, or navigate that stale page (back/forward/
 * reload/stop included). Navigation (tabs.open/navigate, or the user
 * opening a different page) clears the blank and lifts the refusal.
 */
export const BLANK_TAB_BLOCKED_OPS: ReadonlySet<string> = new Set([
  "snapshot",
  "find",
  "inspect",
  "click",
  "hover",
  "drag",
  "fill",
  "fill_form",
  "select",
  "check",
  "press",
  "scroll",
  "wait",
  "frames",
  "console",
  "network.list",
  "files.upload",
  "screenshot",
  "back",
  "forward",
  "reload",
  "stop",
]);

/**
 * Operations that act on refs or on the page the agent last saw: when the
 * command's tab generation no longer matches the pane's, the page changed
 * under the agent (user navigation, redirect, another command) and the
 * operation must fail typed instead of acting on stale refs. Pure reads
 * that refresh the view (snapshot/find/console/network/frames/files.list)
 * and explicit navigation are exempt. `inspect` is guarded despite being
 * read-only: it consumes a ref and numerically verifies the page the
 * agent last saw, so a stale page would silently verify the wrong element.
 */
export const GENERATION_GUARDED_OPS: ReadonlySet<string> = new Set([
  "inspect",
  "click",
  "hover",
  "drag",
  "fill",
  "fill_form",
  "select",
  "check",
  "press",
  "scroll",
  "files.upload",
  "back",
  "forward",
  "reload",
  "stop",
  "tabs.close",
]);

export function isStaleGeneration(
  op: string,
  commandGeneration: number | undefined,
  tabGeneration: number,
): boolean {
  return (
    GENERATION_GUARDED_OPS.has(op) &&
    typeof commandGeneration === "number" &&
    commandGeneration !== tabGeneration
  );
}

const PRESS_MODIFIERS: Record<string, string> = {
  alt: "Alt",
  option: "Alt",
  control: "Control",
  ctrl: "Control",
  meta: "Meta",
  cmd: "Meta",
  command: "Meta",
  shift: "Shift",
};

const PRESS_NAMED_KEYS = new Set([
  "Enter",
  "Escape",
  "Tab",
  "Backspace",
  "Delete",
  "Insert",
  "Home",
  "End",
  "PageUp",
  "PageDown",
  "ArrowUp",
  "ArrowDown",
  "ArrowLeft",
  "ArrowRight",
  "Space",
  "CapsLock",
  ...Array.from({ length: 12 }, (_, index) => `F${index + 1}`),
]);

/**
 * Parse a `press` key/chord (`Enter`, `a`, `Control+A`, `Shift+Tab`) into
 * the key plus modifiers the guest can actually dispatch. Anything else
 * (unknown modifier, unknown multi-character key, empty) returns null so
 * the executor can fail typed instead of dispatching a meaningless event.
 */
export function parsePressKey(
  raw: unknown,
): { key: string; modifiers: string[] } | null {
  if (typeof raw !== "string") return null;
  const parts = raw.split("+").map((part) => part.trim());
  if (parts.length === 0 || parts.some((part) => part === "")) return null;
  const keyPart = parts[parts.length - 1]!;
  const modifiers: string[] = [];
  for (const part of parts.slice(0, -1)) {
    const modifier = PRESS_MODIFIERS[part.toLowerCase()];
    if (!modifier || modifiers.includes(modifier)) return null;
    modifiers.push(modifier);
  }
  if (keyPart.length === 1) return { key: keyPart, modifiers };
  const named = [...PRESS_NAMED_KEYS].find(
    (name) => name.toLowerCase() === keyPart.toLowerCase(),
  );
  return named ? { key: named === "Space" ? " " : named, modifiers } : null;
}

/** Decoded byte length of a base64 string (padding-aware, not an estimate). */
export function base64ByteLength(data: string): number {
  const padding = data.endsWith("==") ? 2 : data.endsWith("=") ? 1 : 0;
  return Math.max(0, Math.floor((data.length * 3) / 4) - padding);
}

const DOWNLOAD_MIME_BY_EXTENSION: Record<string, string> = {
  pdf: "application/pdf",
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  gif: "image/gif",
  webp: "image/webp",
  svg: "image/svg+xml",
  txt: "text/plain",
  md: "text/markdown",
  csv: "text/csv",
  json: "application/json",
  html: "text/html",
  zip: "application/zip",
  gz: "application/gzip",
  tar: "application/x-tar",
  mp3: "audio/mpeg",
  mp4: "video/mp4",
  wav: "audio/wav",
  doc: "application/msword",
  docx: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
  xls: "application/vnd.ms-excel",
  xlsx: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
};

/** MIME type inferred from a download's file name; octet-stream if unknown. */
export function mimeForDownloadName(name: string): string {
  const extension = name.split(".").pop()?.toLowerCase() ?? "";
  return DOWNLOAD_MIME_BY_EXTENSION[extension] ?? "application/octet-stream";
}


function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/** RPC answers arrive either bare or wrapped as `{ output }`. */
function unwrapOutput(value: unknown): unknown {
  return isRecord(value) && "output" in value ? value.output : value;
}

function errorMessage(error: unknown, fallback = "browser attach failed"): string {
  // The pane executor throws plain `{ code, message }` objects, not Errors,
  // so a string `message` on any record counts — not just `Error.message`.
  const message =
    error instanceof Error
      ? error.message
      : typeof error === "string"
        ? error
        : isRecord(error) && typeof error.message === "string"
          ? error.message
          : fallback;
  return (message || fallback).slice(0, MAX_MESSAGE_LENGTH);
}

/**
 * Outcome for a failed command. A typed executor failure (`{ code, message }`
 * plain object, e.g. `unsupported`/`timeout`/`invalid_input`) propagates its
 * code and message so the agent sees why, not a generic desktop error. The
 * code is only trusted when it is a lowercase snake_case string, and both
 * fields are capped at the outcome schema's 2048 characters; anything else
 * falls back to `desktop_error` (keeping whatever message was carried).
 */
function failureOutcome(error: unknown): BrowserOutcomeFailure {
  const code =
    isRecord(error) &&
    typeof error.code === "string" &&
    FAILURE_CODE_PATTERN.test(error.code)
      ? error.code.slice(0, MAX_CODE_LENGTH)
      : DESKTOP_ERROR;
  return {
    type: "failure",
    code,
    message: errorMessage(error, "browser command failed"),
  };
}

function defaultConnectionID(): string {
  const cryptoObject = globalThis.crypto;
  if (cryptoObject && typeof cryptoObject.randomUUID === "function") {
    return cryptoObject.randomUUID();
  }
  return `conn-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

/** Validate/normalize the command the `command` RPC handed out. */
function parseCommand(value: unknown): BrowserCommand | null {
  if (!isRecord(value) || !isRecord(value.action)) return null;
  if (typeof value.action.type !== "string" || value.action.type === "") {
    return null;
  }
  const files: BrowserFileData[] = [];
  if (Array.isArray(value.files)) {
    for (const file of value.files) {
      if (
        isRecord(file) &&
        typeof file.id === "string" &&
        typeof file.name === "string" &&
        typeof file.mime === "string" &&
        typeof file.data === "string"
      ) {
        files.push({ id: file.id, name: file.name, mime: file.mime, data: file.data });
      }
    }
  }
  return {
    action: value.action as Record<string, unknown> & { type: string },
    ...(typeof value.generation === "number"
      ? { generation: value.generation }
      : {}),
    files,
  };
}

/**
 * One desktop-browser attachment to one session.
 *
 * `start` subscribes to the event feed first — the `attached` control event
 * can race the attach call itself — then issues the long-lived `attach` RPC
 * without blocking. Commands are fetched, executed and answered one round
 * trip per request ID, serialized through a promise chain so two commands
 * never drive the pane at once; duplicates, cancellations, other connections
 * and malformed events are ignored, and `stop` suppresses any in-flight
 * result and aborts the executor's signal so it stops between steps.
 *
 * A failed `attach` (transport error, or no `attached` event within the
 * timeout) is retried with backoff for as long as this attachment is
 * wanted; `replaced`/`closed` are terminal — another desktop owns the
 * session, or the server ended it, and retrying would fight that.
 */
export class BrowserAgentAttach {
  private readonly deps: BrowserAgentDeps;
  private readonly connectionID: string;
  private currentStatus: BrowserAgentStatus = "detached";
  private sessionID: string | null = null;
  private unsubscribe: (() => void) | null = null;
  private abort: AbortController | null = null;
  /** Bumped on every start/stop so stale completions and events are inert. */
  private generation = 0;
  /** Request IDs already fetched or finished in this attachment. */
  private readonly seen = new Set<string>();
  /** Request IDs the server cancelled; their results must not be sent. */
  private readonly cancelled = new Set<string>();
  /**
   * Tail of the command chain: each `runCommand` is appended so commands run
   * strictly one at a time, in arrival order, for this attachment. It is not
   * reset on restart — a previous attachment's in-flight command must finish
   * (its result suppressed by the generation check) before the next one
   * touches the pane.
   */
  private commandQueue: Promise<void> = Promise.resolve();
  /** Consecutive attach failures since the last `attached` event. */
  private retryAttempt = 0;
  private retryTimer: unknown = null;
  private attachTimer: unknown = null;
  /** The command currently executing, so cancel/stop can abort its signal. */
  private activeCommand: { requestID: string; abort: AbortController } | null =
    null;

  constructor(deps: BrowserAgentDeps) {
    this.deps = deps;
    this.connectionID = deps.connectionID ?? defaultConnectionID();
  }

  get status(): BrowserAgentStatus {
    return this.currentStatus;
  }

  /**
   * Attach to `sessionID`, replacing any current attachment. Returns
   * immediately; progress arrives through `onStatus` and `status`.
   */
  start(sessionID: string): void {
    this.teardown();
    const generation = ++this.generation;
    this.sessionID = sessionID;
    this.seen.clear();
    this.cancelled.clear();
    this.retryAttempt = 0;
    this.launchAttach(generation, sessionID);
  }

  /** One attach attempt: subscribe first, then the long-lived RPC. */
  private launchAttach(generation: number, sessionID: string): void {
    this.setStatus("attaching");
    // Subscribe first: `attached` may be announced before `attach` is even
    // issued, and missing it would leave the client stuck in `attaching`.
    this.unsubscribe = this.deps.subscribe((raw) => {
      this.onEvent(generation, raw);
    });
    const abort = new AbortController();
    this.abort = abort;
    let attach: Promise<unknown>;
    try {
      attach = this.deps.rpc(
        "attach",
        { sessionID, connectionID: this.connectionID, version: VERSION },
        abort.signal,
      );
    } catch (error) {
      attach = Promise.reject(error);
    }
    void attach.then(
      (value) => this.onAttachEnded(generation, unwrapOutput(value)),
      (error: unknown) => this.onAttachFailed(generation, abort, error),
    );
    // An attach that neither confirms nor fails (dead event feed, hung
    // transport) must not wedge the pill in `attaching` forever: abort it
    // and go through the same backoff retry as a failure. The aborted
    // call's own rejection is ignored via the abort check.
    const timeoutMs = this.deps.attachTimeoutMs ?? 30_000;
    if (timeoutMs > 0) {
      this.attachTimer = this.schedule(() => {
        this.attachTimer = null;
        if (!this.isCurrent(generation) || this.currentStatus !== "attaching") {
          return;
        }
        abort.abort();
        this.onAttachFailed(
          generation,
          new AbortController(),
          new Error("browser attach timed out waiting for confirmation"),
        );
      }, timeoutMs);
    }
  }

  private schedule(callback: () => void, delayMs: number): unknown {
    if (this.deps.scheduleTimeout) {
      return this.deps.scheduleTimeout(callback, delayMs);
    }
    return setTimeout(callback, delayMs);
  }

  private clearTimer(handle: unknown): void {
    if (handle === null || handle === undefined) return;
    if (this.deps.clearScheduledTimeout) {
      this.deps.clearScheduledTimeout(handle);
    } else {
      clearTimeout(handle as ReturnType<typeof setTimeout>);
    }
  }

  /** Detach: abort the attach call, unsubscribe, suppress in-flight results. */
  stop(): void {
    this.generation++;
    this.teardown();
    this.sessionID = null;
    this.setStatus("detached");
  }

  /**
   * Push the current tab inventory to the server. A no-op unless attached —
   * the server rejects state for a connection it does not hold.
   */
  async syncState(): Promise<void> {
    if (this.currentStatus !== "attached" || this.sessionID === null) return;
    const state = this.deps.getState();
    await this.deps.rpc("state", {
      sessionID: this.sessionID,
      connectionID: this.connectionID,
      state: {
        // `loadError` is an optional string in the schema; null would fail
        // validation, so omit it when there is no error to report.
        tabs: state.tabs.map((tab) => ({
          id: tab.id,
          url: tab.url,
          title: tab.title,
          loading: tab.loading,
          canGoBack: tab.canGoBack,
          canGoForward: tab.canGoForward,
          generation: tab.generation,
          ...(tab.loadError ? { loadError: tab.loadError } : {}),
        })),
        focusedTabID: state.focusedTabID,
      },
    });
  }

  private setStatus(status: BrowserAgentStatus, detail?: string): void {
    if (this.currentStatus === status && detail === undefined) return;
    this.currentStatus = status;
    this.deps.onStatus?.(status, detail);
  }

  /**
   * Abort + unsubscribe the current attachment without touching status.
   * Also cancels any pending retry/attach-timeout and aborts the in-flight
   * command's executor signal (session switch / Stop / pane close:
   * the executor stops between steps; a guest action already dispatched
   * cannot be recalled, but its result is suppressed).
   */
  private teardown(): void {
    this.clearTimer(this.retryTimer);
    this.retryTimer = null;
    this.clearTimer(this.attachTimer);
    this.attachTimer = null;
    this.activeCommand?.abort.abort();
    this.abort?.abort();
    this.abort = null;
    this.unsubscribe?.();
    this.unsubscribe = null;
  }

  private isCurrent(generation: number): boolean {
    return generation === this.generation && this.sessionID !== null;
  }

  private onAttachEnded(generation: number, outcome: unknown): void {
    if (!this.isCurrent(generation)) return;
    this.teardown();
    this.sessionID = null;
    this.setStatus(outcome === "replaced" ? "replaced" : "detached");
  }

  private onAttachFailed(
    generation: number,
    abort: AbortController,
    error: unknown,
  ): void {
    // A stop/restart aborts the call; that rejection is expected, not an error.
    if (!this.isCurrent(generation) || abort.signal.aborted) return;
    const sessionID = this.sessionID;
    this.teardown();
    this.setStatus("error", errorMessage(error));
    if (sessionID === null) return;
    // Retry with backoff while this attachment is still wanted (the pane
    // stops us on Stop/session-switch/close, which cancels the
    // timer). The session is kept so the retry reattaches to it; status
    // stays `error` with the reason until the next attempt starts.
    const delays = this.deps.retryDelaysMs ?? [1_000, 2_000, 5_000, 10_000, 30_000];
    if (delays.length === 0) {
      this.sessionID = null;
      return;
    }
    const delay = delays[Math.min(this.retryAttempt, delays.length - 1)]!;
    this.retryAttempt++;
    this.retryTimer = this.schedule(() => {
      this.retryTimer = null;
      if (!this.isCurrent(generation) || this.sessionID !== sessionID) return;
      this.launchAttach(generation, sessionID);
    }, delay);
  }

  private onEvent(generation: number, raw: string): void {
    if (!this.isCurrent(generation)) return;
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch {
      return;
    }
    if (!isRecord(parsed)) return;

    // Wire envelope `{ id, type, data }`; tolerate a bare payload too.
    let payload: Record<string, unknown>;
    if (parsed.type === CONTROL_EVENT) {
      payload = isRecord(parsed.data) ? parsed.data : parsed;
    } else if (
      parsed.type === "attached" ||
      parsed.type === "command" ||
      parsed.type === "cancel" ||
      parsed.type === "cancelled"
    ) {
      payload = parsed;
    } else {
      return;
    }
    if (payload.connectionID !== this.connectionID) return;

    switch (payload.type) {
      case "attached": {
        if (this.currentStatus !== "attaching" && this.currentStatus !== "attached") {
          return;
        }
        this.retryAttempt = 0;
        this.clearTimer(this.attachTimer);
        this.attachTimer = null;
        this.setStatus("attached");
        // A failed initial sync must not tear the attachment down; the next
        // tab change re-syncs. Direct `syncState()` callers still see errors.
        void this.syncState().catch(() => undefined);
        return;
      }
      case "command": {
        const requestID = payload.requestID;
        if (typeof requestID !== "string" || requestID === "") return;
        if (this.seen.has(requestID) || this.cancelled.has(requestID)) return;
        this.track(this.seen, requestID);
        // Serialize: fetch/execute/answer one command at a time, in the
        // order the server announced them. A rejection must not poison the
        // chain for the commands behind it.
        const run = () => this.runCommand(generation, requestID);
        this.commandQueue = this.commandQueue.then(run, run).catch(() => undefined);
        return;
      }
      case "cancel":
      case "cancelled": {
        const requestID = payload.requestID;
        if (typeof requestID !== "string" || requestID === "") return;
        this.track(this.cancelled, requestID);
        // Stop the executor between steps, not only suppress its result.
        if (this.activeCommand?.requestID === requestID) {
          this.activeCommand.abort.abort();
        }
        return;
      }
      default:
        return;
    }
  }

  private track(set: Set<string>, requestID: string): void {
    set.add(requestID);
    if (set.size > MAX_TRACKED_REQUESTS) {
      // Sets iterate in insertion order; drop the oldest entry.
      const oldest = set.values().next().value;
      if (oldest !== undefined) set.delete(oldest);
    }
  }

  private async runCommand(generation: number, requestID: string): Promise<void> {
    // Queued behind an earlier command, this may only start after a
    // stop/restart or a cancellation: then it must not fetch or execute at
    // all (a cancelled command's side effects are exactly what cancel means
    // to avoid), and the chain moves on to the next request.
    if (!this.isCurrent(generation) || this.cancelled.has(requestID)) return;
    const sessionID = this.sessionID;
    if (sessionID === null) return;

    let raw: unknown;
    try {
      raw = await this.deps.rpc("command", {
        sessionID,
        connectionID: this.connectionID,
        requestID,
      });
    } catch {
      // The request is no longer available server-side (timed out, settled,
      // attachment replaced); there is nothing to answer.
      return;
    }
    if (!this.isCurrent(generation) || this.cancelled.has(requestID)) return;

    const command = parseCommand(unwrapOutput(raw));
    const startedAt = Date.now();
    // Ledger observation is strictly opt-in and inert: without a hook we
    // do not even read tab state for it, and a throwing/malformed
    // `getState` (or hook) must never break the command round trip.
    let ledgerHook: BrowserAgentDeps["onLedgerEntry"];
    try {
      ledgerHook = this.deps.onLedgerEntry;
    } catch {
      ledgerHook = undefined;
    }
    const focusedTab = (): BrowserTabState | undefined => {
      try {
        const state = this.deps.getState();
        return (
          state.tabs.find((tab) => tab.id === state.focusedTabID) ??
          state.tabs[0]
        );
      } catch {
        return undefined;
      }
    };
    const beforeTab = ledgerHook ? focusedTab() : undefined;
    let outcome: BrowserOutcomeSuccess | BrowserOutcomeFailure;
    if (command === null) {
      outcome = {
        type: "failure",
        code: DESKTOP_ERROR,
        message: "desktop received a malformed browser command",
      };
    } else {
      const abort = new AbortController();
      this.activeCommand = { requestID, abort };
      try {
        const result = await this.deps.execute(command, abort.signal);
        outcome = {
          type: "success",
          result: { value: result.value, files: result.files ?? [] },
        };
      } catch (error) {
        outcome = failureOutcome(error);
      } finally {
        if (this.activeCommand?.requestID === requestID) {
          this.activeCommand = null;
        }
      }
    }

    // Ledger/observer: record every executed command, including one
    // whose result is about to be suppressed (cancel/stop) — that is
    // exactly the kind of thing the history should show. Whitelisted
    // fields only; never raw action input. Observer errors are inert.
    if (ledgerHook) {
      try {
        const afterTab = focusedTab();
        const action = command?.action;
        ledgerHook({
          time: Date.now(),
          op: typeof action?.type === "string" ? action.type : "unknown",
          source: "codemode",
          durationMs: Date.now() - startedAt,
          ...(typeof action?.ref === "string" ? { ref: action.ref } : {}),
          ...(typeof action?.url === "string" ? { actionUrl: action.url } : {}),
          ...(beforeTab
            ? {
                beforeUrl: beforeTab.url,
                beforeTitle: beforeTab.title,
                beforeGeneration: beforeTab.generation,
              }
            : {}),
          ...(afterTab
            ? { afterUrl: afterTab.url, afterTitle: afterTab.title }
            : {}),
          ...(typeof command?.generation === "number"
            ? { commandGeneration: command.generation }
            : {}),
          ...(!this.isCurrent(generation) || this.cancelled.has(requestID)
            ? { resultSuppressed: true }
            : {}),
          ...(outcome.type === "success" && outcome.result.files.length > 0
            ? {
                resultFileBytes: outcome.result.files.reduce(
                  (sum, file) =>
                    sum + (typeof file.data === "string" ? file.data.length : 0),
                  0,
                ),
              }
            : {}),
          outcome:
            outcome.type === "success"
              ? { type: "success", value: outcome.result.value }
              : { type: "failure", code: outcome.code },
        });
      } catch {
        // Observer must never break the round trip.
      }
    }

    // Cancelled or stopped while executing: the server has already settled
    // (or abandoned) this request, so the result must not be sent.
    if (!this.isCurrent(generation) || this.cancelled.has(requestID)) return;
    try {
      await this.deps.rpc("result", {
        sessionID,
        connectionID: this.connectionID,
        requestID,
        outcome,
      });
    } catch {
      // Attachment ended between execution and answering; nothing to salvage.
    }
  }
}
