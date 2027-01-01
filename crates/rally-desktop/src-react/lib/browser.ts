/**
 * Pure browser-pane logic: address normalization and the preview-mode
 * history stack. Kept out of the component so both are unit-testable
 * without a DOM or the Tauri shell.
 *
 * Normalization mirrors the Rust `normalize_url` in
 * `src-tauri/src/browser.rs`: only HTTP(S), no embedded credentials, a bare
 * port means localhost, localhost-ish hosts default to HTTP and everything
 * else to HTTPS.
 */

const MAX_ADDRESS_LENGTH = 4096;

export function normalizeBrowserUrl(input: string): string {
  const value = input.trim();
  if (!value) {
    throw new Error("Enter a website address or localhost port.");
  }
  if (value.length > MAX_ADDRESS_LENGTH || /[\u0000-\u0020\u007f]/.test(value)) {
    throw new Error("Enter a valid website address, like example.com or localhost:3000.");
  }
  let candidate: string;
  if (/^\d{1,5}$/.test(value)) {
    candidate = `http://localhost:${value}`;
  } else if (value.startsWith("//")) {
    candidate = `https:${value}`;
  } else if (/^[a-z][a-z\d+.-]*:\/\//i.test(value)) {
    candidate = value;
  } else if (/^(localhost|127\.\d+\.\d+\.\d+|\[::1\])(?::\d+)?(?:[/?#]|$)/i.test(value)) {
    candidate = `http://${value}`;
  } else if (/^[a-z][a-z\d+.-]*:/i.test(value)) {
    // A scheme-like prefix. `example.com:8080/page` is a host and port, not
    // a scheme; `javascript:...`, `data:...`, `example.com:abc` are refused.
    const colon = value.indexOf(":");
    const tail = value.slice(colon + 1);
    const port = tail.split(/[/?#]/)[0] ?? "";
    if (/^\d+$/.test(port) && value.slice(0, colon).includes(".")) {
      candidate = `https://${value}`;
    } else if (/^https?:/i.test(value)) {
      candidate = value;
    } else {
      throw new Error("Use an HTTP or HTTPS address without embedded credentials.");
    }
  } else {
    candidate = `https://${value}`;
  }
  let url: URL;
  try {
    url = new URL(candidate);
  } catch {
    throw new Error("Enter a valid website address, like example.com or localhost:3000.");
  }
  if (!["http:", "https:"].includes(url.protocol) || !url.hostname || url.username || url.password) {
    throw new Error("Use an HTTP or HTTPS address without embedded credentials.");
  }
  return url.href;
}

/**
 * Is this a link the UI may render as a clickable href? Server-supplied
 * URLs (e.g. an OAuth authorization URL) are only ever http/https;
 * anything else (`file:`, `javascript:`, a custom protocol handler)
 * must render as plain text, never as a link the platform would launch.
 */
export function isHttpUrl(value: string): boolean {
  try {
    const url = new URL(value);
    return (url.protocol === "http:" || url.protocol === "https:") && !!url.hostname;
  } catch {
    return false;
  }
}

/** Hostname for the title row when the real page title is not readable. */
export function browserHostLabel(url: string): string {
  try {
    return new URL(url).hostname;
  } catch {
    return url;
  }
}

/** Conventional favicon location for a page URL, or null if unparseable. */
export function browserFaviconUrl(url: string): string | null {
  try {
    return `${new URL(url).origin}/favicon.ico`;
  } catch {
    return null;
  }
}

/**
 * Preview-mode history. The native guest reports real history flags, but a
 * cross-origin <iframe> exposes neither its URL nor its history to the
 * parent (access throws), so the pane tracks the addresses it opened
 * itself. An in-page link click is recorded as an unknown (`null`) entry:
 * back/forward skip unknown entries to the nearest known address, and
 * forward into a page we never knew the address of stays disabled rather
 * than pretending.
 */
export interface BrowserHistory {
  entries: (string | null)[];
  index: number;
}

export const EMPTY_BROWSER_HISTORY: BrowserHistory = { entries: [], index: -1 };

const MAX_HISTORY_ENTRIES = 50;

function push(history: BrowserHistory, entry: string | null): BrowserHistory {
  const entries = [...history.entries.slice(0, history.index + 1), entry].slice(
    -MAX_HISTORY_ENTRIES,
  );
  return { entries, index: entries.length - 1 };
}

export function pushBrowserHistory(history: BrowserHistory, url: string): BrowserHistory {
  if (history.entries[history.index] === url) return history;
  return push(history, url);
}

export function pushUnknownBrowserHistory(history: BrowserHistory): BrowserHistory {
  if (history.index < 0) return history;
  return push(history, null);
}

/** Nearest known entry before/after the current one, if any. */
export function browserHistoryTarget(
  history: BrowserHistory,
  direction: "back" | "forward",
): { index: number; url: string } | null {
  const step = direction === "back" ? -1 : 1;
  for (let i = history.index + step; i >= 0 && i < history.entries.length; i += step) {
    const url = history.entries[i];
    if (url) return { index: i, url };
  }
  return null;
}

/** Zoom levels offered by the pane menu, as scale factors. */
export const BROWSER_ZOOM_STEPS = [0.5, 0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3] as const;

/**
 * One-time migration for the pre-fix zoom bug: an old build persisted
 * 0.5 as the effective default, so a stored 0.5 with no migration
 * marker is that bug value, not a user choice, and resets to 100%.
 * Once migrated (marker present), a user-chosen 50% is respected.
 */
export function migrateStoredBrowserZoom(stored: number, migrated: boolean): number {
  if (!migrated && stored === 0.5) return 1;
  return clampBrowserZoom(stored);
}

export function clampBrowserZoom(value: number): number {
  // No stored zoom reads as Number(null) === 0: that is "unset", not 50%.
  if (!Number.isFinite(value) || value <= 0) return 1;
  return Math.min(3, Math.max(0.5, value));
}

/** Next zoom step in `direction` from the level nearest `current`. */
export function stepBrowserZoom(current: number, direction: "in" | "out"): number {
  const steps: readonly number[] = BROWSER_ZOOM_STEPS;
  if (direction === "in") {
    return steps.find((step) => step > current + 0.001) ?? steps[steps.length - 1] ?? 1;
  }
  return [...steps].reverse().find((step) => step < current - 0.001) ?? steps[0] ?? 1;
}

/**
 * Shell action strings for `browser_action`. The shell validates these
 * again (`parse_action` in browser.rs); this only builds them.
 */
export function browserZoomAction(zoom: number): string {
  return `zoom:${clampBrowserZoom(zoom)}`;
}

export function browserFindAction(text: string): string {
  return `find:${text.slice(0, 500)}`;
}

/** Clear one profile's site data in the shell (`clear-profile:<id>`). */
export function browserClearProfileAction(profileId: string): string {
  return `clear-profile:${profileId}`;
}

/** One local TCP listener from the shell's `browser_listeners` command. */
export interface BrowserListener {
  port: number;
  process: string;
  address?: string;
  cwd?: string;
  /** Started from inside the open project directory. */
  inProject: boolean;
}

/** True for loopback/wildcard binds, which answer on localhost. */
export function isLoopbackListenerAddress(address?: string): boolean {
  if (!address) return true;
  const host =
    address
      .replace(/^\w+:\/\//, "")
      .replace(/^\[|\](?=:)/g, "")
      .split(":")[0]
      ?.toLowerCase() ?? "";
  return (
    host === "" ||
    host === "localhost" ||
    host === "0.0.0.0" ||
    host === "::" ||
    host === "::1" ||
    host.startsWith("127.")
  );
}

function insideDirectory(cwd: string | undefined, directory: string | undefined): boolean {
  if (!cwd || !directory) return false;
  const root = directory.replace(/[\\/]+$/, "");
  return cwd === root || cwd.startsWith(`${root}/`) || cwd.startsWith(`${root}\\`);
}

/**
 * Defensive shaping of the shell's listener rows for the start page:
 * invalid rows drop, one row per port (a project listener beats a
 * loopback one beats any other bind), project servers first, then by
 * port. The shell already dedupes; this keeps a stale or partial reply
 * from rendering nonsense or duplicate keys.
 */
export function normalizeBrowserListeners(
  input: unknown,
  projectDirectory?: string,
): BrowserListener[] {
  if (!Array.isArray(input)) return [];
  const byPort = new Map<number, BrowserListener>();
  const rank = (listener: BrowserListener) =>
    (listener.inProject ? 0 : 2) + (isLoopbackListenerAddress(listener.address) ? 0 : 1);
  for (const item of input) {
    if (typeof item !== "object" || item === null) continue;
    const row = item as Record<string, unknown>;
    const port = row.port;
    if (typeof port !== "number" || !Number.isInteger(port) || port < 1 || port > 65535) {
      continue;
    }
    const clean = (value: unknown, max: number) =>
      typeof value === "string"
        ? value.replace(/[\u0000-\u001f\u007f]/g, "").slice(0, max) || undefined
        : undefined;
    const cwd = clean(row.cwd, 1024);
    const listener: BrowserListener = {
      port,
      process: clean(row.process, 128) ?? "Local server",
      address: clean(row.address, 128),
      cwd,
      inProject: insideDirectory(cwd, projectDirectory),
    };
    const existing = byPort.get(port);
    if (!existing || rank(listener) < rank(existing)) byPort.set(port, listener);
  }
  return [...byPort.values()].sort(
    (a, b) => Number(b.inProject) - Number(a.inProject) || a.port - b.port,
  );
}

/** One-click address for a listener row. */
export function browserListenerUrl(listener: Pick<BrowserListener, "port">): string {
  return `http://localhost:${listener.port}`;
}
