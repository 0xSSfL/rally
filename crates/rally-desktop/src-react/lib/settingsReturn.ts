/**
 * Where Settings returns to when it closes.
 *
 * Settings is a route, so opening it unmounts whatever was on screen.
 * Closing used to rely on `history.back()`, which is not a contract:
 * the previous history entry is not guaranteed to be the view the user
 * opened Settings from (redirects, replace navigations, a fresh
 * webview), and when it was not, the user landed on the home
 * conversation instead of back in their thread.
 *
 * Instead the root layout remembers the last non-Settings pathname
 * (every entry point — Ctrl/Cmd+comma, sidebar, command palette,
 * toasts — passes through it) and closing Settings navigates there
 * explicitly. The value lives in sessionStorage so a reload while
 * Settings is open still returns to the same place; it is not kept
 * across app restarts, where "back" has no meaning. A direct entry
 * into Settings (nothing remembered) closes to the conversation.
 */

const RETURN_KEY = "rally.settings-return.v1";
const MAX_PATH_LENGTH = 512;

export interface ReturnStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

function defaultStorage(): ReturnStorage | null {
  try {
    return typeof window === "undefined" ? null : window.sessionStorage;
  } catch {
    return null;
  }
}

/** True for `/settings` and `/settings/<section>` (not `/settingsXYZ`). */
export function isSettingsPath(pathname: string): boolean {
  return pathname === "/settings" || pathname.startsWith("/settings/");
}

/**
 * A remembered return target is only ever an in-app pathname: absolute,
 * single-slash, no scheme/host, no Settings itself, no control chars.
 * Anything else (stale, hand-edited, or hostile storage) is rejected
 * rather than navigated to.
 */
export function sanitizeReturnPath(value: unknown): string | null {
  if (typeof value !== "string") return null;
  if (value.length === 0 || value.length > MAX_PATH_LENGTH) return null;
  if (!value.startsWith("/") || value.startsWith("//")) return null;
  if (value.includes("\\") || /[\u0000-\u001f\u007f]/.test(value)) return null;
  if (isSettingsPath(value)) return null;
  return value;
}

/**
 * Record the view Settings should return to. Called by the root layout
 * on every route change; Settings paths themselves are ignored so
 * moving between sections never overwrites the origin.
 */
export function rememberSettingsReturn(
  pathname: string,
  storage: ReturnStorage | null = defaultStorage(),
): void {
  const target = sanitizeReturnPath(pathname);
  if (target === null || storage === null) return;
  try {
    storage.setItem(RETURN_KEY, target);
  } catch {
    // Storage full/blocked: closing falls back to the conversation.
  }
}

export function readSettingsReturn(
  storage: ReturnStorage | null = defaultStorage(),
): string | null {
  if (storage === null) return null;
  try {
    return sanitizeReturnPath(storage.getItem(RETURN_KEY));
  } catch {
    return null;
  }
}

/**
 * The pathname closing Settings navigates to: the remembered origin,
 * or the conversation for a direct entry with nothing remembered.
 */
export function resolveSettingsCloseTarget(
  remembered: string | null | undefined,
): string {
  return sanitizeReturnPath(remembered) ?? "/";
}

/** Session id when the return target is a thread, else null. */
export function threadIdFromPath(pathname: string | null | undefined): string | null {
  if (!pathname) return null;
  const match = /^\/thread\/([^/]+)\/?$/.exec(pathname);
  if (!match?.[1]) return null;
  try {
    return decodeURIComponent(match[1]);
  } catch {
    return match[1];
  }
}
