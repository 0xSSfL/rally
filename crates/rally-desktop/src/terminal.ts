/** Terminal drawer backed by rally's `/api/pty` WebSocket endpoint. */

import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";

export interface TerminalOptions {
  serverUrl: string;
  directory?: string;
  onClose: () => void;
  onError: (message: string) => void;
}

export interface TerminalHandle {
  focus(): void;
  dispose(): void;
}

function authHeader(url: string): Record<string, string> {
  const parsed = new URL(url);
  if (!parsed.username && !parsed.password) return {};
  const username = decodeURIComponent(parsed.username) || "opencode";
  const password = decodeURIComponent(parsed.password);
  return { Authorization: `Basic ${btoa(`${username}:${password}`)}` };
}

function origin(url: string): string {
  const parsed = new URL(url);
  parsed.username = "";
  parsed.password = "";
  parsed.pathname = "";
  parsed.search = "";
  return parsed.toString().replace(/\/+$/, "");
}

export async function mountTerminalDrawer(
  host: HTMLElement,
  options: TerminalOptions,
): Promise<TerminalHandle> {
  const base = origin(options.serverUrl);
  const headers = { "Content-Type": "application/json", ...authHeader(options.serverUrl) };

  host.replaceChildren();
  const bar = document.createElement("div");
  bar.className = "term-bar";
  const title = document.createElement("span");
  title.textContent = "Terminal";
  const close = document.createElement("button");
  close.className = "btn";
  close.textContent = "Close";
  close.addEventListener("click", () => options.onClose());
  bar.append(title, close);
  const surface = document.createElement("div");
  surface.className = "term-surface";
  host.append(bar, surface);

  const term = new Terminal({
    fontFamily: '"SF Mono", "SFMono-Regular", Menlo, Consolas, monospace',
    fontSize: 12,
    theme: { background: "#000000", foreground: "#f5f5f5", cursor: "#346bf1" },
    convertEol: true,
    cursorBlink: true,
    scrollback: 5000,
  });
  const fit = new FitAddon();
  term.loadAddon(fit);
  term.open(surface);
  fit.fit();
  term.focus();

  let socket: WebSocket | null = null;
  let disposed = false;

  try {
    const created = await fetch(`${base}/api/pty`, {
      method: "POST",
      headers,
      body: JSON.stringify({
        command: "bash",
        ...(options.directory ? { cwd: options.directory } : {}),
      }),
    });
    if (!created.ok) throw new Error(`pty.create failed (${created.status})`);
    const body = (await created.json()) as { data?: { id?: string }; id?: string };
    const ptyId = body.data?.id ?? body.id;
    if (!ptyId) throw new Error("pty.create returned no id");

    const ticketResponse = await fetch(`${base}/api/pty/${encodeURIComponent(ptyId)}/connect-token`, {
      method: "POST",
      headers: { ...headers, "x-opencode-ticket": "1" },
    });
    if (!ticketResponse.ok) throw new Error(`pty.connect-token failed (${ticketResponse.status})`);
    const ticketBody = (await ticketResponse.json()) as {
      data?: { ticket?: string };
      ticket?: string;
    };
    const ticket = ticketBody.data?.ticket ?? ticketBody.ticket;
    if (!ticket) throw new Error("connect-token returned no ticket");

    const wsBase = base.replace(/^http/, "ws");
    socket = new WebSocket(`${wsBase}/api/pty/${encodeURIComponent(ptyId)}/connect?ticket=${encodeURIComponent(ticket)}`);
    socket.binaryType = "arraybuffer";

    socket.onopen = () => {
      term.writeln("\x1b[2J\x1b[H");
    };
    socket.onmessage = (event) => {
      // Text frames are PTY output; binary frames are server cursor metadata.
      if (typeof event.data === "string") {
        term.write(event.data);
      }
    };
    socket.onerror = () => options.onError("Terminal connection failed");
    socket.onclose = () => {
      if (!disposed) term.writeln("\r\n[connection closed]");
    };

    term.onData((data) => {
      if (socket?.readyState === WebSocket.OPEN) socket.send(data);
    });
  } catch (error) {
    term.writeln(`\r\n[terminal unavailable: ${error instanceof Error ? error.message : String(error)}]`);
    options.onError(error instanceof Error ? error.message : String(error));
  }

  const observer = new ResizeObserver(() => {
    if (!disposed) fit.fit();
  });
  observer.observe(surface);

  return {
    focus: () => term.focus(),
    dispose: () => {
      disposed = true;
      observer.disconnect();
      socket?.close();
      term.dispose();
    },
  };
}
