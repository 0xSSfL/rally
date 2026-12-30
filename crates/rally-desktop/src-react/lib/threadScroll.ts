/**
 * Per-thread transcript scroll position.
 *
 * Leaving a thread (another thread, Settings, home) unmounts its
 * transcript, and returning used to always land at the bottom — a
 * reader who had scrolled to the top to re-read lost their place.
 * The transcript now records its scroll offset per session id and
 * restores it on return.
 *
 * An entry is either "at the bottom" (the reader was following new
 * output; returning follows the bottom again, however much arrived
 * meanwhile) or an explicit offset (the reader had scrolled up;
 * returning restores that offset and does not stick to the bottom
 * until they scroll back down themselves).
 *
 * Entries live in memory for the session and in sessionStorage so a
 * webview reload keeps them; they are capped (oldest dropped) and
 * never persisted across app restarts, where stale offsets into a
 * changed transcript would be worse than landing at the bottom.
 */

export const THREAD_SCROLL_LIMIT = 50;

const SCROLL_KEY = "rally.thread-scroll.v1";

export interface ThreadScrollEntry {
  /** scrollTop in px when the reader had scrolled up. */
  top: number;
  /** The reader was at (or following) the bottom. */
  atBottom: boolean;
  updatedAt: number;
}

export type ThreadScrollMap = Record<string, ThreadScrollEntry>;

export interface ScrollStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

function defaultStorage(): ScrollStorage | null {
  try {
    return typeof window === "undefined" ? null : window.sessionStorage;
  } catch {
    return null;
  }
}

/** Drop malformed entries and cap the map to the most recent sessions. */
export function pruneThreadScroll(map: ThreadScrollMap): ThreadScrollMap {
  const entries = Object.entries(map).filter(
    ([id, entry]) =>
      id.length > 0 &&
      entry !== null &&
      typeof entry === "object" &&
      Number.isFinite(entry.top) &&
      entry.top >= 0 &&
      typeof entry.atBottom === "boolean" &&
      Number.isFinite(entry.updatedAt),
  );
  entries.sort((a, b) => b[1].updatedAt - a[1].updatedAt);
  return Object.fromEntries(entries.slice(0, THREAD_SCROLL_LIMIT));
}

export function parseThreadScroll(raw: string | null): ThreadScrollMap {
  if (!raw) return {};
  try {
    const parsed: unknown = JSON.parse(raw);
    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    return pruneThreadScroll(parsed as ThreadScrollMap);
  } catch {
    return {};
  }
}

/** Insert/replace one session's position, returning a new capped map. */
export function upsertThreadScroll(
  map: ThreadScrollMap,
  sessionID: string,
  position: { top: number; atBottom: boolean },
  now = Date.now(),
): ThreadScrollMap {
  if (!sessionID || !Number.isFinite(position.top)) return map;
  return pruneThreadScroll({
    ...map,
    [sessionID]: {
      top: Math.max(0, position.top),
      atBottom: position.atBottom,
      updatedAt: now,
    },
  });
}

/**
 * What a returning transcript should do with a saved entry:
 * follow the bottom (no entry, or the reader was following), or
 * restore the saved offset without sticking.
 */
export function resolveThreadScrollRestore(
  entry: ThreadScrollEntry | null | undefined,
): { kind: "bottom" } | { kind: "offset"; top: number } {
  if (!entry || entry.atBottom) return { kind: "bottom" };
  return { kind: "offset", top: Math.max(0, entry.top) };
}

// In-memory copy: the authoritative read path while the app runs, so a
// restore never depends on storage being available or fast. Storage is
// written through for reload survival only.
let memory: ThreadScrollMap | null = null;

function load(storage: ScrollStorage | null): ThreadScrollMap {
  if (memory !== null) return memory;
  let raw: string | null = null;
  try {
    raw = storage?.getItem(SCROLL_KEY) ?? null;
  } catch {
    raw = null;
  }
  memory = parseThreadScroll(raw);
  return memory;
}

export function readThreadScroll(
  sessionID: string,
  storage: ScrollStorage | null = defaultStorage(),
): ThreadScrollEntry | null {
  return load(storage)[sessionID] ?? null;
}

export function writeThreadScroll(
  sessionID: string,
  position: { top: number; atBottom: boolean },
  storage: ScrollStorage | null = defaultStorage(),
  now = Date.now(),
): void {
  memory = upsertThreadScroll(load(storage), sessionID, position, now);
  try {
    storage?.setItem(SCROLL_KEY, JSON.stringify(memory));
  } catch {
    // Storage full/blocked: the in-memory copy still restores.
  }
}

/** Test seam: forget the in-memory copy (storage is left untouched). */
export function resetThreadScrollMemory(): void {
  memory = null;
}

/**
 * May the transcript restore `sessionID`'s saved position now? Only once,
 * and only when messages are actually on screen. The caller keys the
 * transcript by session id, so the messages it renders always belong to
 * `sessionID` — without that key a switch renders the old thread's
 * messages under the new id for a frame, and restoring then would mark
 * the new thread restored at the old thread's height.
 */
export function canRestoreThreadScroll(
  sessionID: string | undefined,
  restoredFor: string | null,
  messageCount: number,
): boolean {
  return Boolean(sessionID) && restoredFor !== sessionID && messageCount > 0;
}

/**
 * May this scroll offset be recorded for `forSessionID`? Only while that
 * session is still the one on screen and the transcript actually
 * overflows. The identity check is the switch guard: an effect cleanup
 * that runs after the session changed would otherwise read the new
 * thread's offset and overwrite the old thread's saved position with it.
 * (Keying by session id makes the cleanup an unmount, where the ids still
 * match and the final position is captured; this gate is the belt to
 * that braces for any unkeyed reuse.)
 */
export function canSaveThreadScroll(
  forSessionID: string | undefined,
  currentSessionID: string | undefined,
  scrollHeight: number,
  clientHeight: number,
): boolean {
  return (
    Boolean(forSessionID) &&
    forSessionID === currentSessionID &&
    scrollHeight > clientHeight
  );
}
