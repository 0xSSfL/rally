/**
 * Rally PTY terminal session.
 *
 * A session owns an xterm surface and one WebSocket to a PTY. Two transports
 * exist and they differ only in frame decoding and resize:
 *
 * - **persistent** (`sessionId` / `ptyId`): the PTY belongs to a rally session
 *   and outlives this surface. On attach the server replays its buffered output,
 *   so closing the drawer, reloading the page or restarting the app brings the
 *   same screen back. After the replay, binary frames are live output and text
 *   frames are JSON control events.
 * - **ephemeral** (no session): a throwaway `/api/pty` PTY whose text frames are
 *   output and whose binary frames are cursor metadata.
 *
 * The handshake runs in the background: a session handle is returned immediately
 * so the UI can paint an xterm surface and a "Connecting…" state without ever
 * blocking on the network. Failures are reported through `status` /
 * `onStatusChange`, never thrown.
 *
 * A session owns its own surface element. The element can be moved between DOM
 * containers (`attach` / `detach`) so a single session survives the drawer being
 * hidden and even being unmounted; it is only torn down by `dispose()`. Disposing
 * never deletes the server-side PTY: the hook that owns the tab decides that.
 */
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";

import { api } from "./api";
import { copyText } from "./clipboard";
import { log } from "./log";

export type TerminalStatus = "connecting" | "connected" | "error" | "closed";

export interface TerminalSession {
  /** Root element xterm renders into. Owned by the session; safe to move. */
  readonly element: HTMLElement;
  readonly status: TerminalStatus;
  readonly errorMessage?: string;
  /** Current server PTY id; changes if a lost terminal is recreated. */
  readonly ptyId: string | null;
  /** Resolves once the PTY + WebSocket are live; never rejects (check status). */
  readonly ready: Promise<void>;
  focus(): void;
  /** Re-fit to the current container. Safe when hidden / zero-sized. */
  fit(): void;
  /** Move the surface into a visible container and re-fit. */
  attach(container: HTMLElement): void;
  /** Park the surface in an offscreen host without tearing down the PTY. */
  detach(): void;
  dispose(): void;
  /** Subscribe to status changes; returns an unsubscribe function. */
  onStatusChange(listener: (status: TerminalStatus, message?: string) => void): () => void;
}

export interface TerminalSessionOptions {
  /** Full server URL (may contain `user:password@`), from `getServerUrl()`. */
  serverUrl: string;
  /** Session that owns a persistent terminal. Omit for a throwaway PTY. */
  sessionId?: string;
  /** Working directory for a terminal this session has to spawn itself. */
  directory?: string;
  /** Reattach to this existing persistent terminal instead of creating one. */
  ptyId?: string;
  /**
   * Take the terminal over from another attachment (an explicit Reconnect).
   * A plain attach must not: two windows on the same PTY would otherwise kick
   * each other in a loop.
   */
  takeover?: boolean;
}

/** One persistent terminal as the server reports it (`PersistentPty.Info`). */
export interface TerminalInfo {
  id: string;
  title: string;
  command: string;
  args: string[];
  cwd: string;
  status: "running" | "exited";
  pid: number;
  exitCode?: number;
  sessionID: string;
  userTitle?: string | null;
  foregroundProcess?: string | null;
  size: { cols: number; rows: number };
  output: { head: number; tail: number };
}

const RESIZE_DEBOUNCE_MS = 150;
/** Unexpected closes retried before the session reports `error`. */
// Enough budget to ride out a `rally serve` restart (several seconds), with
// the delay capped so a dead server still surfaces Error in ~13s.
const MAX_RETRIES = 8;
const RETRY_BASE_MS = 400;
const RETRY_MAX_MS = 2000;

type Transport = "persistent" | "ephemeral";

/** Offscreen host that keeps a detached session's xterm surface measurable. */
let sharedHost: HTMLDivElement | undefined;
function hiddenHost(): HTMLDivElement {
  if (!sharedHost) {
    sharedHost = document.createElement("div");
    sharedHost.setAttribute("aria-hidden", "true");
    Object.assign(sharedHost.style, {
      position: "fixed",
      left: "-10000px",
      top: "0",
      width: "80ch",
      height: "24rem",
      overflow: "hidden",
      opacity: "0",
      pointerEvents: "none",
    });
    document.body.appendChild(sharedHost);
  }
  return sharedHost;
}

/** Build the Basic auth header exactly like the reference implementation. */
function authHeader(url: string): Record<string, string> {
  const parsed = new URL(url);
  if (!parsed.username && !parsed.password) return {};
  const username = decodeURIComponent(parsed.username) || "opencode";
  const password = decodeURIComponent(parsed.password);
  return { Authorization: `Basic ${btoa(`${username}:${password}`)}` };
}

/** Strip credentials and query strings; browsers refuse URL credentials in fetch. */
function origin(url: string): string {
  const parsed = new URL(url);
  parsed.username = "";
  parsed.password = "";
  parsed.pathname = "";
  parsed.search = "";
  parsed.hash = "";
  return parsed.toString().replace(/\/+$/, "");
}

const describe = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** Unique id for one WebSocket attachment; the server uses it for takeover. */
function attachmentId(): string {
  try {
    return crypto.randomUUID();
  } catch {
    return `gui-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  }
}

/**
 * Framed persistent-PTY input (`input_protocol=1`, same wire format the TUI
 * uses): `[type:u8][cols:u16 BE][rows:u16 BE][payload…]`, type 1 = input,
 * type 0 = resize control. The size must ride along with every frame: with
 * raw (unframed) input the server reuses the size captured at attach time,
 * so the first keystroke after a window/panel resize silently snapped the
 * PTY back to its opening 80×24 and `stty size` never changed.
 */
export function encodeTerminalFrame(type: 0 | 1, cols: number, rows: number, data = ""): Uint8Array<ArrayBuffer> {
  const payload = new TextEncoder().encode(data);
  const frame = new Uint8Array(5 + payload.length);
  frame[0] = type;
  const view = new DataView(frame.buffer);
  view.setUint16(1, Math.min(Math.max(cols, 1), 0xffff));
  view.setUint16(3, Math.min(Math.max(rows, 1), 0xffff));
  frame.set(payload, 5);
  return frame;
}

/** WebSocket URL for a persistent terminal attach (framed input protocol). */
export function persistentConnectUrl(
  wsBase: string,
  ptyId: string,
  ticket: string,
  attachment: string,
  takeover: boolean,
): string {
  return (
    `${wsBase}/api/experimental/persistent-pty/${encodeURIComponent(ptyId)}/connect` +
    `?ticket=${encodeURIComponent(ticket)}` +
    `&attachment_id=${encodeURIComponent(attachment)}` +
    `&takeover=${takeover ? "true" : "false"}` +
    `&input_protocol=1`
  );
}

export interface TerminalKeyEventLike {
  key: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
  altKey?: boolean;
  type?: string;
}

/**
 * Chords the terminal surface itself must handle, because xterm swallows the
 * keydown before the app's window listeners see it: Ctrl/Cmd+J would never
 * reach the drawer's toggle (it typed a line-feed instead), and xterm has no
 * built-in copy/paste chord for its internal selection. Plain Ctrl+C stays
 * SIGINT and plain Ctrl+V stays the browser paste event.
 */
export type TerminalKeyAction =
  | "copy"
  | "copy-or-sigint"
  | "paste"
  | "toggle"
  | "close-drawer"
  | "new-tab"
  | "split-horizontal"
  | "split-vertical"
  | "close-pane"
  | "pane-next"
  | "pane-prev"
  | "tab-next"
  | "tab-prev"
  | `tab-${number}`;

export function terminalKeyAction(event: TerminalKeyEventLike): TerminalKeyAction | null {
  if (event.type !== undefined && event.type !== "keydown") return null;
  // Tab switching (T3-style): Ctrl+PageUp/Down cycles, Alt+1..9 jumps. xterm
  // would otherwise send these to the shell, so the surface intercepts them.
  if (event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey) {
    if (event.key === "PageDown") return "tab-next";
    if (event.key === "PageUp") return "tab-prev";
  }
  if (event.altKey && !event.ctrlKey && !event.metaKey && /^[1-9]$/.test(event.key)) {
    return `tab-${Number(event.key)}`;
  }
  // Split-pane cycling: Ctrl/Cmd+Alt+arrows (plain Alt+arrows stays shell
  // word navigation, Ctrl+arrows stays shell/readline movement).
  if (event.altKey && (Boolean(event.ctrlKey) !== Boolean(event.metaKey))) {
    if (event.key === "ArrowRight" || event.key === "ArrowDown") return "pane-next";
    if (event.key === "ArrowLeft" || event.key === "ArrowUp") return "pane-prev";
    return null;
  }
  if (event.altKey) return null;
  const mod = Boolean(event.ctrlKey) !== Boolean(event.metaKey);
  if (!mod) return null;
  const key = event.key.toLowerCase();
  // Focus determines copy: Ctrl+C copies a live terminal selection, and
  // only interrupts (SIGINT) when nothing is selected.
  if (key === "c" && !event.shiftKey) return "copy-or-sigint";
  if (key === "j") return event.shiftKey ? "close-drawer" : "toggle";
  if (!event.shiftKey) return null;
  if (key === "c") return "copy";
  if (key === "v") return "paste";
  if (key === "t") return "new-tab";
  if (key === "d") return "split-horizontal";
  if (key === "e") return "split-vertical";
  if (key === "w") return "close-pane";
  return null;
}

/**
 * Lifecycle state machine (pure, unit-tested): what a WebSocket close means.
 * - `exited`: the shell is gone (`exit`, Ctrl+D, PTY removed). The tab stays
 *   readable with Restart/Close; it is never a dead "connection closed" pane.
 * - `in-use`: a persistent attach was refused before `attached` — another
 *   window holds the live PTY, so keep it and offer takeover Reconnect.
 *   An ephemeral 4404 can only mean exited/gone (this surface created it),
 *   never "another window".
 * - `retry`: dropped socket / server restart (incl. 1012 location shutdown):
 *   reconnect to the same PTY and replay scrollback.
 */
export type TerminalCloseOutcome = "exited" | "in-use" | "retry";

export function terminalCloseOutcome(
  code: number,
  transport: Transport,
  attached: boolean,
): TerminalCloseOutcome {
  if (code === 4404) return attached || transport === "ephemeral" ? "exited" : "in-use";
  if (code === 1000) return "exited";
  return "retry";
}

/**
 * Lifecycle state machine (pure, unit-tested): what a failed (re)connect does.
 * A 404 from a responding server means the PTY id is definitively gone
 * (server restarted without adopting it): after a short handoff window,
 * recreate a fresh shell once instead of retrying a dead id forever.
 * Other 4xx (bad cwd, auth, ticket scope) will not heal by retrying, so
 * fail fast into the honest Error state with Reconnect/Close.
 */
export type TerminalRetryAction = "retry" | "recreate" | "fail";

export function terminalRetryAction(input: {
  httpStatus?: number;
  notFoundCount: number;
  retriesLeft: number;
  recreated: boolean;
}): TerminalRetryAction {
  const { httpStatus, notFoundCount, retriesLeft, recreated } = input;
  if (httpStatus === 404 && (notFoundCount >= 3 || retriesLeft <= 0)) {
    return recreated ? "fail" : "recreate";
  }
  if (
    httpStatus !== undefined &&
    httpStatus >= 400 &&
    httpStatus < 500 &&
    httpStatus !== 404 &&
    httpStatus !== 408 &&
    httpStatus !== 429
  ) {
    return "fail";
  }
  return retriesLeft <= 0 ? "fail" : "retry";
}

/** Terminals worth adopting on (re)open: exited ones never resurrect as dead tabs. */
export function adoptableTerminals<T extends { status: "running" | "exited" }>(infos: T[]): T[] {
  return infos.filter((info) => info.status === "running");
}

/** A pane in this state must be restarted/reconnected when the drawer reopens. */
export function paneNeedsReviveOnOpen(status: TerminalStatus | "idle"): boolean {
  // Only exited shells revive automatically. Error panes (incl. "attached
  // in another window") stay manual Reconnect so reopening the drawer
  // never steals a live PTY from another window.
  return status === "closed";
}

/**
 * Ephemeral PTYs are location-scoped server-side: create, ticket, connect,
 * resize and remove must all name the same location, or ownership/ticket
 * checks refuse them (resize silently failed that way).
 */
export function ephemeralLocationQuery(directory?: string): string {
  return directory ? `?location[directory]=${encodeURIComponent(directory)}` : "";
}

/**
 * Ephemeral create body. Deliberately no `command`: the server resolves the
 * configured shell (rally config `shell`, then `$SHELL`, then fallback) —
 * hardcoding `bash` here bypassed the owner's zsh entirely. No `env`
 * either: the owner's GUI terminal inherits the server's real environment
 * unsandboxed (agent-sandbox ZDOTDIR/HOME scrubbing must never leak in).
 */
export function ephemeralCreateBody(directory?: string): { title: string; cwd?: string } {
  return { title: "Terminal", ...(directory ? { cwd: directory } : {}) };
}

/** `type` of a persistent-PTY control frame, or undefined when it is not JSON. */
export function controlType(raw: string): string | undefined {
  try {
    const value: unknown = JSON.parse(raw);
    if (value !== null && typeof value === "object") {
      const type = (value as Record<string, unknown>).type;
      if (typeof type === "string") return type;
    }
  } catch {
    // Not JSON: ignore it instead of writing it into the terminal.
  }
  return undefined;
}

/**
 * Normalise one row from the terminal REST endpoints. Rows without an id are
 * unusable; every other field is defaulted so a slightly older server cannot
 * crash the tab strip.
 */
export function toTerminalInfo(value: unknown): TerminalInfo | null {
  if (value === null || typeof value !== "object") return null;
  const row = value as Record<string, unknown>;
  if (typeof row.id !== "string" || row.id.length === 0) return null;
  const size = (row.size ?? {}) as Record<string, unknown>;
  const output = (row.output ?? {}) as Record<string, unknown>;
  return {
    id: row.id,
    title: typeof row.title === "string" ? row.title : row.id,
    command: typeof row.command === "string" ? row.command : "",
    args: Array.isArray(row.args)
      ? row.args.filter((arg): arg is string => typeof arg === "string")
      : [],
    cwd: typeof row.cwd === "string" ? row.cwd : "",
    status: row.status === "exited" ? "exited" : "running",
    pid: typeof row.pid === "number" ? row.pid : 0,
    ...(typeof row.exitCode === "number" ? { exitCode: row.exitCode } : {}),
    sessionID: typeof row.sessionID === "string" ? row.sessionID : "",
    userTitle: typeof row.userTitle === "string" ? row.userTitle : null,
    foregroundProcess: typeof row.foregroundProcess === "string" ? row.foregroundProcess : null,
    size: {
      cols: typeof size.cols === "number" ? size.cols : 80,
      rows: typeof size.rows === "number" ? size.rows : 24,
    },
    output: {
      head: typeof output.head === "number" ? output.head : 0,
      tail: typeof output.tail === "number" ? output.tail : 0,
    },
  };
}

/**
 * `GET /experimental/session/{sessionID}/terminal` — the session's persistent
 * terminals, oldest first. `serverUrl` is accepted so callers can stay
 * transport-agnostic; the request goes through the shared `api()` client.
 */
export function listTerminals(_serverUrl: string, sessionId: string): Promise<TerminalInfo[]> {
  return api<unknown>(`/experimental/session/${encodeURIComponent(sessionId)}/terminal`).then(
    (value) => (Array.isArray(value) ? value.map(toTerminalInfo).filter((i): i is TerminalInfo => i !== null) : []),
  );
}

/**
 * `POST /experimental/session/{sessionID}/terminal` — spawn a persistent shell
 * owned by `sessionId`. The size is a starting point; the surface's first fit
 * sends the real one.
 */
export function createTerminal(
  _serverUrl: string,
  sessionId: string,
  opts: { directory?: string; cols: number; rows: number },
): Promise<TerminalInfo> {
  return api<unknown>(`/experimental/session/${encodeURIComponent(sessionId)}/terminal`, {
    method: "POST",
    body: {
      title: "Terminal",
      args: [],
      env: {},
      ...(opts.directory ? { cwd: opts.directory } : {}),
      size: { cols: opts.cols, rows: opts.rows },
    },
  }).then((value) => {
    const info = toTerminalInfo(value);
    if (!info) throw new Error("terminal create returned no id");
    return info;
  });
}

/**
 * `DELETE /experimental/persistent-pty/{ptyID}` — best effort: a terminal that
 * already exited (or a server that went away) has nothing to clean up, and that
 * must never reach the UI. `sessionId` is accepted for callers that describe the
 * whole cleanup.
 */
/**
 * `PUT /experimental/persistent-pty/{ptyID}` with `{title}` — sets the
 * server-side user title (a rename), so the tab name survives reloads and
 * shows in every client. Best effort: the local label already changed.
 */
export async function renameTerminal(ptyId: string, title: string | null): Promise<void> {
  try {
    await api(`/experimental/persistent-pty/${encodeURIComponent(ptyId)}`, {
      method: "PUT",
      body: { title },
    });
  } catch {
    // Local layout persistence still carries the rename for this client.
  }
}

export async function removeTerminal(
  _serverUrl: string,
  ptyId: string,
  _sessionId?: string,
): Promise<void> {
  try {
    await api<void>(`/experimental/persistent-pty/${encodeURIComponent(ptyId)}`, {
      method: "DELETE",
    });
  } catch {
    // Nothing to do: the PTY is gone either way.
  }
}

/**
 * `DELETE /pty/{ptyID}` — kill an ephemeral PTY. Closing an ephemeral tab
 * through the persistent endpoint 404s and leaks the running shell, so the
 * hook must route by pane kind. Best effort, like `removeTerminal`.
 */
export async function removeEphemeralTerminal(
  ptyId: string,
  directory?: string,
): Promise<void> {
  try {
    await api<void>(`/pty/${encodeURIComponent(ptyId)}${ephemeralLocationQuery(directory)}`, {
      method: "DELETE",
    });
  } catch {
    // Nothing to do: the PTY is gone either way.
  }
}

/**
 * Create an xterm terminal and start connecting to a rally PTY. The returned
 * handle is available synchronously; connection progress is reported through
 * `status` / `onStatusChange` and `ready`. Failures are written inside the
 * terminal and reported through the status callback, never thrown.
 */
export function startTerminalSession(options: TerminalSessionOptions): TerminalSession {
  const base = origin(options.serverUrl);
  const headers = { "Content-Type": "application/json", ...authHeader(options.serverUrl) };
  const controller = new AbortController();

  // An explicit PTY or a session binding means the server owns the PTY.
  let transport: Transport = options.ptyId || options.sessionId ? "persistent" : "ephemeral";
  let ptyId: string | null = options.ptyId ?? null;

  const element = document.createElement("div");
  Object.assign(element.style, { width: "100%", height: "100%" });
  hiddenHost().appendChild(element);

  const term = new Terminal({
    fontFamily:
      '"OpenMono", "JetBrainsMono Nerd Font", "Liberation Mono", "SF Mono", "SFMono-Regular", Menlo, Consolas, monospace',
    fontSize: 12,
    theme: { background: "#000000", foreground: "#f5f5f5", cursor: "#346bf1" },
    convertEol: true,
    cursorBlink: true,
    scrollback: 5000,
  });
  const fit = new FitAddon();
  term.loadAddon(fit);
  term.open(element);

  let socket: WebSocket | null = null;
  let disposed = false;
  let currentStatus: TerminalStatus = "connecting";
  let currentError: string | undefined;
  let retriesLeft = MAX_RETRIES;
  /** A server restart can lose the PTY entirely; recreate it at most once. */
  let recreated = false;
  let notFoundCount = 0;
  /** Notice to print after the next replay (reset on attach would wipe it). */
  let pendingNotice: string | undefined;
  let retryTimer: number | undefined;
  let resizeTimer: number | undefined;
  /** The server accepted this attachment (its `attached` frame arrived). */
  let attached = false;
  /** Last size the server accepted, so identical fits are not re-sent. */
  let pushedSize: { cols: number; rows: number } | null = null;
  /** Streaming decoder: one character can straddle two binary frames. */
  let decoder = new TextDecoder();
  const listeners = new Set<(status: TerminalStatus, message?: string) => void>();

  let resolveReady!: () => void;
  const ready = new Promise<void>((resolve) => {
    resolveReady = resolve;
  });

  const setStatus = (status: TerminalStatus, message?: string) => {
    if (disposed || (status === currentStatus && message === currentError)) return;
    currentStatus = status;
    currentError = message;
    for (const listener of listeners) listener(status, message);
  };

  const fitNow = () => {
    if (disposed) return;
    // fit() needs a measurable box; skip while the surface is hidden.
    if (element.clientWidth === 0 || element.clientHeight === 0) return;
    try {
      fit.fit();
    } catch {
      // The surface may not be measurable yet; the observer will retry.
    }
  };
  const observer = new ResizeObserver(() => fitNow());
  observer.observe(element);
  fitNow();

  /** Tell the server the surface size; failures are retried by the next fit. */
  const pushSize = async (cols: number, rows: number): Promise<void> => {
    const id = ptyId;
    if (!id || disposed) return;
    if (pushedSize?.cols === cols && pushedSize.rows === rows) return;
    try {
      if (transport === "persistent" && socket?.readyState === WebSocket.OPEN) {
        // Framed resize control: the daemon applies it to this attachment
        // immediately, and later input frames carry the same size.
        socket.send(encodeTerminalFrame(0, cols, rows));
      } else if (transport === "persistent") {
        await api(`/experimental/persistent-pty/${encodeURIComponent(id)}`, {
          method: "PUT",
          body: { size: { cols, rows } },
        });
      } else {
        await api(`/pty/${encodeURIComponent(id)}${ephemeralLocationQuery(options.directory)}`, {
          method: "PUT",
          body: { size: { cols, rows } },
        });
      }
      pushedSize = { cols, rows };
    } catch {
      // A resize to a hidden or just-closed pane must never surface an error.
    }
  };

  // Resizing the window or the panel changes xterm's geometry; forward it to
  // the PTY so full-screen programs reflow. Debounced because a drag emits a
  // resize per frame, and skipped while the drawer is hidden or not connected.
  const resizeSubscription = term.onResize(({ cols, rows }) => {
    if (disposed || currentStatus !== "connected") return;
    if (element.clientWidth === 0 || element.clientHeight === 0) return;
    if (resizeTimer !== undefined) window.clearTimeout(resizeTimer);
    resizeTimer = window.setTimeout(() => {
      resizeTimer = undefined;
      void pushSize(cols, rows);
    }, RESIZE_DEBOUNCE_MS);
  });

  // Send raw keystrokes, not JSON commands. Registered once so a reconnect
  // never stacks a second writer on the terminal.
  const dataSubscription = term.onData((data: string) => {
    if (socket?.readyState !== WebSocket.OPEN) return;
    if (transport === "persistent") {
      socket.send(encodeTerminalFrame(1, term.cols, term.rows, data));
    } else {
      socket.send(data);
    }
  });

  // Chords xterm would otherwise swallow (see terminalKeyAction). Returning
  // false keeps xterm from also typing them into the shell.
  term.attachCustomKeyEventHandler((event: KeyboardEvent) => {
    const action = terminalKeyAction(event);
    if (!action) return true;
    event.preventDefault();
    event.stopPropagation();
    if (action === "copy-or-sigint" && !term.getSelection()) {
      // Nothing selected: plain Ctrl+C is SIGINT for the shell program.
      return true;
    }
    if (action === "toggle" || action === "close-drawer") {
      window.dispatchEvent(
        new CustomEvent("rally:toggle-terminal", { detail: action }),
      );
    } else if (action.startsWith("tab-") || action.startsWith("pane-") ||
      action === "new-tab" || action.startsWith("split-") || action === "close-pane") {
      window.dispatchEvent(new CustomEvent("rally:terminal-action", { detail: action }));
    } else if (action === "copy" || action === "copy-or-sigint") {
      const selection = term.getSelection();
      if (selection) {
        void copyText(selection);
        // Clear after copying so the next Ctrl+C is SIGINT again, not a
        // re-copy trap while a runaway process needs interrupting.
        term.clearSelection();
      }
    } else {
      void navigator.clipboard
        ?.readText()
        .then((text) => {
          if (text) term.paste(text);
        })
        .catch(() => undefined);
    }
    return false;
  });

  const finish = () => resolveReady();

  /** Leave the session in `error` with a readable message. */
  const fail = (message: string) => {
    if (disposed) return;
    log("error", "terminal", message);
    term.writeln(`\r\n[terminal unavailable: ${message}]`);
    setStatus("error", message);
    finish();
  };

  /**
   * Retry the same PTY after an unexpected close. `connecting` keeps the header
   * honest so a retry reads as "Connecting…", not as a dead "Disconnected".
   */
  const scheduleRetry = (reason: string, httpStatus?: number) => {
    if (disposed) return;
    // A 404 from a responding server is definitive (the PTY is gone), apart
    // from a brief handoff-adoption window after a restart: three in a row
    // is enough to stop retrying the dead id.
    if (httpStatus === 404) notFoundCount += 1;
    const action = terminalRetryAction({ httpStatus, notFoundCount, retriesLeft, recreated });
    if (action === "recreate") {
      // The server no longer knows this PTY (404 on the connect token, e.g.
      // `rally serve` restarted without adopting the daemon). Retrying the
      // same id can never succeed: spawn a fresh shell and say so in the
      // terminal instead of leaving a dead Error pane. Works for ephemeral
      // panes too — they previously failed here and stayed dead.
      recreated = true;
      ptyId = null;
      transport = options.sessionId ? "persistent" : "ephemeral";
      pushedSize = null;
      retriesLeft = MAX_RETRIES;
      notFoundCount = 0;
      pendingNotice = "[terminal lost (server restarted) — starting a new shell]";
      setStatus("connecting", undefined);
      void connect();
      return;
    }
    if (action === "fail") {
      fail(`Terminal connection lost (${reason})`);
      return;
    }
    const delay = Math.min(RETRY_BASE_MS * 2 ** (MAX_RETRIES - retriesLeft), RETRY_MAX_MS);
    retriesLeft -= 1;
    log("warn", "terminal", `retry in ${delay}ms (${reason}), ${retriesLeft} attempts left`);
    setStatus("connecting", undefined);
    if (retryTimer !== undefined) window.clearTimeout(retryTimer);
    retryTimer = window.setTimeout(() => {
      retryTimer = undefined;
      void connect();
    }, delay);
  };

  /** Exchange a PTY for a one-time WebSocket ticket. */
  async function ticketFor(id: string): Promise<string> {
    const path =
      transport === "persistent"
        ? `/api/experimental/persistent-pty/${encodeURIComponent(id)}/connect-token`
        : `/api/pty/${encodeURIComponent(id)}/connect-token${ephemeralLocationQuery(options.directory)}`;
    const response = await fetch(`${base}${path}`, {
      method: "POST",
      headers: { ...headers, "x-opencode-ticket": "1" },
      signal: controller.signal,
    });
    if (!response.ok) {
      const error = new Error(`pty.connect-token failed (${response.status})`) as Error & {
        status?: number;
      };
      error.status = response.status;
      throw error;
    }
    const body = (await response.json()) as { data?: { ticket?: string }; ticket?: string };
    const ticket = body.data?.ticket ?? body.ticket;
    if (!ticket) throw new Error("connect-token returned no ticket");
    return ticket;
  }

  /** A persistent terminal's own id, creating one when the session has none. */
  async function ensurePty(): Promise<string | null> {
    if (ptyId) return ptyId;
    if (options.sessionId) {
      const info = await createTerminal(options.serverUrl, options.sessionId, {
        directory: options.directory,
        cols: term.cols,
        rows: term.rows,
      });
      if (disposed) {
        // The surface went away while the shell was spawning.
        void removeTerminal(options.serverUrl, info.id, options.sessionId);
        return null;
      }
      transport = "persistent";
      ptyId = info.id;
      return ptyId;
    }

    // Ephemeral fallback: throwaway PTY in the selected project cwd. No
    // command — the server resolves the configured shell (see
    // ephemeralCreateBody); the location query scopes ownership/config to
    // that project, matching ticket/connect/resize/remove.
    const created = await fetch(`${base}/api/pty${ephemeralLocationQuery(options.directory)}`, {
      method: "POST",
      headers,
      body: JSON.stringify(ephemeralCreateBody(options.directory)),
      signal: controller.signal,
    });
    if (!created.ok) {
      const error = new Error(`pty.create failed (${created.status})`) as Error & {
        status?: number;
      };
      error.status = created.status;
      throw error;
    }
    const body = (await created.json()) as { data?: { id?: string }; id?: string };
    const id = body.data?.id ?? body.id;
    if (!id) throw new Error("pty.create returned no id");
    transport = "ephemeral";
    ptyId = id;
    return id;
  }

  function handlePersistentFrame(data: unknown): void {
    if (typeof data === "string") {
      // Text frames are control JSON, never terminal output.
      const type = controlType(data);
      if (type === "attached") {
        // A reattach replays the server's buffer from the start; clear the
        // screen first so it is never drawn twice. A fresh decoder also drops a
        // half-decoded character left over from the previous socket.
        attached = true;
        decoder = new TextDecoder();
        term.reset();
      } else if (type === "replay_complete") {
        // Replay is on screen and live output follows; we are live now.
        // A proven-live attach earns a fresh recreate/404 budget, so a
        // later server restart can recreate again instead of failing.
        recreated = false;
        notFoundCount = 0;
        if (pendingNotice) {
          term.writeln(`\r\n${pendingNotice}`);
          pendingNotice = undefined;
        }
        setStatus("connected");
        finish();
        // The PTY may still have the size of a previous window or app run.
        void pushSize(term.cols, term.rows);
      }
      // `resized` and other control events carry no terminal bytes.
      return;
    }
    if (!(data instanceof ArrayBuffer)) return;
    term.write(decoder.decode(new Uint8Array(data), { stream: true }));
  }

  function handleEphemeralFrame(data: unknown): void {
    // Text frames are output; binary frames are `0x00` + JSON cursor metadata.
    if (typeof data === "string") term.write(data);
  }

  function handleClose(event: CloseEvent): void {
    if (disposed) return;
    log(
      "warn",
      "terminal",
      `socket closed: code ${event.code}${event.reason ? ` (${event.reason})` : ""}, attached=${attached}, transport=${transport}`,
    );
    const outcome = terminalCloseOutcome(event.code, transport, attached);
    if (outcome === "in-use") {
      // The attach was refused: another window holds this terminal. Keep the
      // PTY (it is alive there) and say so instead of retrying or deleting it.
      fail("This terminal is attached in another window.");
      return;
    }
    if (outcome === "exited") {
      // The output stream ended: the shell exited (`exit`, Ctrl+D), was
      // removed, or the server closed it. Clear exited state — the tab
      // offers Restart (fresh shell) and Close (remove), never a dead
      // "[connection closed]" drawer.
      if (transport === "ephemeral") term.writeln("\r\n[shell exited]");
      setStatus("closed", "Terminal exited");
      finish();
      return;
    }
    // Anything else is a dropped socket or a server restart: keep the PTY id
    // and reconnect to the same screen instead of spawning another shell.
    scheduleRetry(`close ${event.code}`);
  }

  async function openSocket(id: string): Promise<void> {
    try {
      const ticket = await ticketFor(id);
      if (disposed) return;
      // Each socket must prove itself: a refusal on a retry is "in use", not
      // "exited", even if an earlier attempt had attached.
      attached = false;
      // A fresh socket (first attach, retry, server restart) must re-push
      // the surface size even if it matches what a previous socket sent.
      pushedSize = null;
      const wsBase = base.replace(/^http/, "ws");
      const url =
        transport === "persistent"
          ? persistentConnectUrl(wsBase, id, ticket, attachmentId(), Boolean(options.takeover))
          : `${wsBase}/api/pty/${encodeURIComponent(id)}/connect?ticket=${encodeURIComponent(ticket)}` +
            (options.directory
              ? `&location[directory]=${encodeURIComponent(options.directory)}`
              : "");
      const ws = new WebSocket(url);
      ws.binaryType = "arraybuffer";
      socket = ws;

      ws.onopen = () => {
        if (disposed) return;
        // One outage gets a full budget of retries.
        retriesLeft = MAX_RETRIES;
        recreated = false;
        notFoundCount = 0;
        if (transport === "ephemeral") {
          term.writeln("\x1b[2J\x1b[H");
          setStatus("connected");
          finish();
        }
      };
      ws.onmessage = (event: MessageEvent<unknown>) => {
        if (disposed) return;
        if (transport === "persistent") handlePersistentFrame(event.data);
        else handleEphemeralFrame(event.data);
      };
      ws.onerror = () => {
        // The browser always follows an error with a close; `onclose` decides
        // between a retry and a final error.
      };
      ws.onclose = (event: CloseEvent) => {
        if (disposed) return;
        if (socket === ws) socket = null;
        handleClose(event);
      };
    } catch (error) {
      if (disposed) return;
      scheduleRetry(describe(error), (error as { status?: number }).status);
    }
  }

  /** Resolve (or create) the PTY, then attach to it. */
  async function connect(): Promise<void> {
    try {
      const id = await ensurePty();
      if (disposed || !id) return;
      await openSocket(id);
    } catch (error) {
      if (disposed) return;
      // Carry the HTTP status so a definitive refusal (bad cwd, auth)
      // fails fast instead of retrying for ~13s into the same wall.
      scheduleRetry(describe(error), (error as { status?: number }).status);
    }
  }

  const session: TerminalSession = {
    element,
    get status() {
      return currentStatus;
    },
    get errorMessage() {
      return currentError;
    },
    get ptyId() {
      return ptyId;
    },
    ready,
    focus: () => term.focus(),
    fit: fitNow,
    attach: (container: HTMLElement) => {
      if (disposed) return;
      if (element.parentElement !== container) container.appendChild(element);
      fitNow();
    },
    detach: () => {
      if (disposed) return;
      const host = hiddenHost();
      if (element.parentElement !== host) host.appendChild(element);
    },
    dispose: () => {
      if (disposed) return;
      disposed = true;
      if (retryTimer !== undefined) window.clearTimeout(retryTimer);
      if (resizeTimer !== undefined) window.clearTimeout(resizeTimer);
      controller.abort();
      observer.disconnect();
      resizeSubscription.dispose();
      dataSubscription.dispose();
      listeners.clear();
      socket?.close();
      // Never deletes the PTY: a persistent terminal is expected to survive.
      term.dispose();
      element.remove();
      finish();
    },
    onStatusChange: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };

  // Handshake in the background so callers get the handle immediately.
  void connect();

  return session;
}
