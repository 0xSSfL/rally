/**
 * Selected right-panel tab persistence.
 *
 * The panel remembers its tab per thread/session, with the last explicitly
 * selected tab overall as the fallback for new threads (and for screens with
 * no session yet). Closing and reopening the panel therefore returns to the
 * tab the user left — Changes, Browser, Files, … — never a forced default.
 *
 * This is a presentation preference, persisted in localStorage as one small
 * record: `{ global, sessions: { [sessionId]: tab } }`. The session map is
 * capped (oldest entries pruned) so it cannot grow without bound. Anything
 * malformed or naming an unknown tab degrades to the fallback instead of
 * breaking the panel. Pure helpers take a storage so they are unit-testable
 * without a DOM.
 */

export const RIGHT_PANEL_TABS = [
  "details",
  "browser",
  "team",
  "files",
  "changes",
  "github",
] as const;

export type RightPanelTab = (typeof RIGHT_PANEL_TABS)[number];

/** Only used when nothing has ever been stored. */
export const DEFAULT_RIGHT_PANEL_TAB: RightPanelTab = "details";

export const RIGHT_PANEL_TAB_KEY = "rally.right-panel-tab";

/** Session entries kept; older threads fall back to the global tab. */
export const RIGHT_PANEL_MAX_SESSIONS = 100;

export interface RightPanelStorage {
  getItem: (key: string) => string | null;
  setItem: (key: string, value: string) => void;
}

interface RightPanelRecord {
  global?: RightPanelTab;
  sessions: Record<string, RightPanelTab>;
}

function browserStorage(): RightPanelStorage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

export function isRightPanelTab(value: unknown): value is RightPanelTab {
  return (
    typeof value === "string" &&
    (RIGHT_PANEL_TABS as ReadonlyArray<string>).includes(value)
  );
}

/** Parse a persisted record; malformed input degrades to an empty record. */
export function parseRightPanelRecord(
  raw: string | null | undefined,
): RightPanelRecord {
  if (!raw) return { sessions: {} };
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return { sessions: {} };
    }
    const record = parsed as { global?: unknown; sessions?: unknown };
    const sessions: Record<string, RightPanelTab> = {};
    if (
      record.sessions &&
      typeof record.sessions === "object" &&
      !Array.isArray(record.sessions)
    ) {
      for (const [sessionId, tab] of Object.entries(record.sessions)) {
        if (sessionId && isRightPanelTab(tab)) sessions[sessionId] = tab;
      }
    }
    return {
      ...(isRightPanelTab(record.global) ? { global: record.global } : {}),
      sessions,
    };
  } catch {
    return { sessions: {} };
  }
}

function readRecord(storage: RightPanelStorage | null): RightPanelRecord {
  if (!storage) return { sessions: {} };
  try {
    return parseRightPanelRecord(storage.getItem(RIGHT_PANEL_TAB_KEY));
  } catch {
    return { sessions: {} };
  }
}

/**
 * The tab stored for one session, or null when that thread has none yet
 * (callers then apply the global fallback without freezing it as the
 * thread's own choice).
 */
export function storedRightPanelTabForSession(
  sessionId: string | null | undefined,
  storage: RightPanelStorage | null = browserStorage(),
): RightPanelTab | null {
  if (!sessionId) return null;
  return readRecord(storage).sessions[sessionId] ?? null;
}

/**
 * Resolve the tab to show: the session's own tab first, then the last
 * explicitly selected tab overall, then the default.
 */
export function storedRightPanelTab(
  sessionId?: string | null,
  storage: RightPanelStorage | null = browserStorage(),
): RightPanelTab {
  const record = readRecord(storage);
  if (sessionId && record.sessions[sessionId]) return record.sessions[sessionId];
  return record.global ?? DEFAULT_RIGHT_PANEL_TAB;
}

/**
 * Record an explicit selection: always as the global fallback, and as the
 * session's own tab when a session is known. Invalid tabs are ignored.
 * Re-selecting a session moves it to the newest end of the capped map.
 */
export function persistRightPanelTab(
  tab: RightPanelTab,
  sessionId?: string | null,
  storage: RightPanelStorage | null = browserStorage(),
): void {
  if (!isRightPanelTab(tab) || !storage) return;
  const record = readRecord(storage);
  record.global = tab;
  if (sessionId) {
    delete record.sessions[sessionId];
    record.sessions[sessionId] = tab;
    const ids = Object.keys(record.sessions);
    for (const stale of ids.slice(0, Math.max(0, ids.length - RIGHT_PANEL_MAX_SESSIONS))) {
      delete record.sessions[stale];
    }
  }
  try {
    storage.setItem(RIGHT_PANEL_TAB_KEY, JSON.stringify(record));
  } catch {
    // Persisting is best effort; the in-memory selection still applies.
  }
}
