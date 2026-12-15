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
import { log } from "./log";

export type TerminalStatus = "connecting" | "connected" | "error" | "closed";

export interface TerminalSession {
  /** Root element xterm renders into. Owned by the session; safe to move. */
  readonly element: HTMLElement;
  readonly status: TerminalStatus;
  readonly errorMessage?: string;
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
const MAX_RETRIES = 3;
const RETRY_BASE_MS = 400;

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

/** `type` of a persistent-PTY control frame, or undefined when it is not JSON. */
function controlType(raw: string): string | undefined {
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
function toTerminalInfo(value: unknown): TerminalInfo | null {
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
      if (transport === "persistent") {
        await api(`/experimental/persistent-pty/${encodeURIComponent(id)}`, {
          method: "PUT",
          body: { size: { cols, rows } },
        });
      } else {
        const location = options.directory
          ? `?location[directory]=${encodeURIComponent(options.directory)}`
          : "";
        await api(`/pty/${encodeURIComponent(id)}${location}`, {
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
    if (socket?.readyState === WebSocket.OPEN) socket.send(data);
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
  const scheduleRetry = (reason: string) => {
    if (disposed) return;
    if (retriesLeft <= 0) {
      fail(`Terminal connection lost (${reason})`);
      return;
    }
    const delay = RETRY_BASE_MS * 2 ** (MAX_RETRIES - retriesLeft);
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
        : `/api/pty/${encodeURIComponent(id)}/connect-token`;
    const response = await fetch(`${base}${path}`, {
      method: "POST",
      headers: { ...headers, "x-opencode-ticket": "1" },
      signal: controller.signal,
    });
    if (!response.ok) throw new Error(`pty.connect-token failed (${response.status})`);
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

    // Ephemeral fallback: today's throwaway PTY.
    const created = await fetch(`${base}/api/pty`, {
      method: "POST",
      headers,
      body: JSON.stringify({
        command: "bash",
        ...(options.directory ? { cwd: options.directory } : {}),
      }),
      signal: controller.signal,
    });
    if (!created.ok) throw new Error(`pty.create failed (${created.status})`);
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
    if (event.code === 4404) {
      if (!attached) {
        // The attach was refused: another window holds this terminal. Keep the
        // PTY (it is alive there) and say so instead of retrying or deleting it.
        fail("This terminal is attached in another window.");
        return;
      }
      // The server no longer has this terminal (removed or exited).
      setStatus("closed", "Terminal exited");
      finish();
      return;
    }
    if (event.code === 1000) {
      // The output stream ended: the shell exited (`exit`, Ctrl+D) or the
      // server closed it. The drawer drops that tab.
      if (transport === "ephemeral") term.writeln("\r\n[connection closed]");
      setStatus("closed", transport === "persistent" ? "Terminal exited" : "Connection closed");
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
      const wsBase = base.replace(/^http/, "ws");
      const url =
        transport === "persistent"
          ? `${wsBase}/api/experimental/persistent-pty/${encodeURIComponent(id)}/connect` +
            `?ticket=${encodeURIComponent(ticket)}` +
            `&attachment_id=${encodeURIComponent(attachmentId())}` +
            `&takeover=${options.takeover ? "true" : "false"}`
          : `${wsBase}/api/pty/${encodeURIComponent(id)}/connect?ticket=${encodeURIComponent(ticket)}`;
      const ws = new WebSocket(url);
      ws.binaryType = "arraybuffer";
      socket = ws;

      ws.onopen = () => {
        if (disposed) return;
        // One outage gets a full budget of retries.
        retriesLeft = MAX_RETRIES;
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
      scheduleRetry(describe(error));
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
      scheduleRetry(describe(error));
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
