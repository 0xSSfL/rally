/**
 * Device-local sidebar organization for sessions: pin, hide, and which
 * parents have their subagent children expanded.
 *
 * These are presentation preferences, not server state — hiding a thread
 * here never deletes or archives it server-side, and the Search dialog
 * still finds hidden threads (dimmed, labelled) so nothing is ever lost.
 * Persisted in localStorage; pure helpers below are unit-tested, the
 * React hook at the bottom is the only stateful part.
 */
import { useCallback, useEffect, useRef, useState } from "react";

export const PINNED_SESSIONS_KEY = "rally.pinned-sessions";
export const HIDDEN_SESSIONS_KEY = "rally.hidden-sessions";
/**
 * Parents whose subagent children are expanded in the sidebar. Children
 * are collapsed by default (that is the anti-flood point), so the stored
 * set is the expanded exceptions; absence means collapsed.
 */
export const EXPANDED_SUBAGENTS_KEY = "rally.expanded-subagents";

/** Fired on `window` after any save, so sidebar and Search stay in sync. */
export const SESSION_PREFS_EVENT = "rally:session-prefs";

export interface SessionPrefs {
  pinned: ReadonlySet<string>;
  hidden: ReadonlySet<string>;
  expandedParents: ReadonlySet<string>;
}

export const EMPTY_SESSION_PREFS: SessionPrefs = {
  pinned: new Set(),
  hidden: new Set(),
  expandedParents: new Set(),
};

export interface SessionPrefsStorage {
  getItem: (key: string) => string | null;
  setItem: (key: string, value: string) => void;
}

function browserStorage(): SessionPrefsStorage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

/** Parse a persisted id set; anything malformed degrades to empty. */
export function parseIdSet(raw: string | null | undefined): Set<string> {
  if (!raw) return new Set();
  try {
    const parsed: unknown = JSON.parse(raw);
    return new Set(
      Array.isArray(parsed)
        ? parsed.filter((value): value is string => typeof value === "string" && value.length > 0)
        : [],
    );
  } catch {
    return new Set();
  }
}

export function loadSessionPrefs(
  storage: SessionPrefsStorage | null = browserStorage(),
): SessionPrefs {
  if (!storage) return EMPTY_SESSION_PREFS;
  return {
    pinned: parseIdSet(storage.getItem(PINNED_SESSIONS_KEY)),
    hidden: parseIdSet(storage.getItem(HIDDEN_SESSIONS_KEY)),
    expandedParents: parseIdSet(storage.getItem(EXPANDED_SUBAGENTS_KEY)),
  };
}

export function saveSessionPrefs(
  prefs: SessionPrefs,
  storage: SessionPrefsStorage | null = browserStorage(),
): void {
  if (storage) {
    try {
      storage.setItem(PINNED_SESSIONS_KEY, JSON.stringify([...prefs.pinned]));
      storage.setItem(HIDDEN_SESSIONS_KEY, JSON.stringify([...prefs.hidden]));
      storage.setItem(EXPANDED_SUBAGENTS_KEY, JSON.stringify([...prefs.expandedParents]));
    } catch {
      // Storage can be unavailable; the in-memory state still applies.
    }
  }
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(SESSION_PREFS_EVENT));
  }
}

function withSet(
  prefs: SessionPrefs,
  field: keyof SessionPrefs,
  next: Set<string>,
): SessionPrefs {
  return { ...prefs, [field]: next };
}

export function toggleInSet(set: ReadonlySet<string>, id: string): Set<string> {
  const next = new Set(set);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  return next;
}

export function togglePinned(prefs: SessionPrefs, id: string): SessionPrefs {
  return withSet(prefs, "pinned", toggleInSet(prefs.pinned, id));
}

export function toggleHidden(prefs: SessionPrefs, id: string): SessionPrefs {
  return withSet(prefs, "hidden", toggleInSet(prefs.hidden, id));
}

export function toggleExpandedParent(prefs: SessionPrefs, id: string): SessionPrefs {
  return withSet(prefs, "expandedParents", toggleInSet(prefs.expandedParents, id));
}

export type BulkAction = "pin" | "unpin" | "hide" | "unhide";

/** Apply one bulk action to many ids at once (multi-select in the sidebar). */
export function applyBulk(
  prefs: SessionPrefs,
  ids: Iterable<string>,
  action: BulkAction,
): SessionPrefs {
  const field = action === "pin" || action === "unpin" ? "pinned" : "hidden";
  const next = new Set(prefs[field]);
  for (const id of ids) {
    if (action === "pin" || action === "hide") next.add(id);
    else next.delete(id);
  }
  return withSet(prefs, field, next);
}

// ---------------------------------------------------------------------------
// Grouping / partitioning
// ---------------------------------------------------------------------------

export interface SessionLike {
  id: string;
  parentID?: string | null;
  kind?: string;
  type?: string;
  metadata?: { kind?: unknown; type?: unknown; [key: string]: unknown };
}

/**
 * A thread is a chat session (`ses_…`), never a terminal. PTY sessions live
 * behind `/api/pty` with `pty_…` ids (shell tool runs use `sh_…`); if one
 * ever leaks into a session list — older server, mixed payload — it must not
 * render as a thread in the sidebar, Search, the tile picker or needs-you,
 * and must not inflate thread counts. Legacy ids without a known prefix
 * still count as threads.
 */
export function isThreadSession(session: SessionLike): boolean {
  if (/^(pty|sh)_/.test(session.id)) return false;
  const kind = [session.kind, session.type, session.metadata?.kind, session.metadata?.type]
    .filter((value): value is string => typeof value === "string")
    .map((value) => value.toLowerCase());
  return !kind.some((value) => ["terminal", "pty", "shell"].includes(value));
}

/** Drop non-thread rows (terminals) from a session list. */
export function threadSessions<T extends SessionLike>(sessions: readonly T[]): T[] {
  return sessions.filter(isThreadSession);
}

export interface SessionGroups<T extends SessionLike> {
  /** Top-level sessions, input order preserved. Orphan children (parent not
   *  in the list, e.g. beyond the server page) count as roots so they are
   *  never silently dropped. */
  roots: T[];
  childrenByParent: Map<string, T[]>;
}

export function groupSessions<T extends SessionLike>(sessions: readonly T[]): SessionGroups<T> {
  sessions = threadSessions(sessions);
  const ids = new Set(sessions.map((session) => session.id));
  const roots: T[] = [];
  const childrenByParent = new Map<string, T[]>();
  for (const session of sessions) {
    const parent = session.parentID;
    if (parent && parent !== session.id && ids.has(parent)) {
      const children = childrenByParent.get(parent) ?? [];
      children.push(session);
      childrenByParent.set(parent, children);
    } else {
      roots.push(session);
    }
  }
  return { roots, childrenByParent };
}

export interface SessionPartition<T extends SessionLike> {
  pinned: T[];
  recent: T[];
  hidden: T[];
}

/**
 * Split root sessions into the sidebar's Pinned / Recent / Hidden sections.
 * Hidden wins over pinned (a hidden thread leaves both lists until unhidden,
 * keeping its pin for when it returns). Input order is preserved within
 * each section, so callers sort first.
 */
export function partitionSessions<T extends SessionLike>(
  roots: readonly T[],
  prefs: SessionPrefs,
): SessionPartition<T> {
  const pinned: T[] = [];
  const recent: T[] = [];
  const hidden: T[] = [];
  for (const session of roots) {
    if (prefs.hidden.has(session.id)) hidden.push(session);
    else if (prefs.pinned.has(session.id)) pinned.push(session);
    else recent.push(session);
  }
  return { pinned, recent, hidden };
}

// ---------------------------------------------------------------------------
// Search ranking (title-first)
// ---------------------------------------------------------------------------

/**
 * Score `query` against a result's title and secondary text (project name,
 * provider, path…). Higher is better; -1 means no match.
 *
 * Title-first: an exact/prefix/word-start/substring title hit always beats
 * any secondary-only hit. Multi-token queries match in any order, and every
 * token must hit somewhere. Empty query scores 0 (caller keeps its order).
 */
export function scoreMatch(title: string, secondary: string, query: string): number {
  const tokens = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (tokens.length === 0) return 0;
  const titleLower = title.toLowerCase();
  const secondaryLower = secondary.toLowerCase();
  let score = 0;
  for (const token of tokens) {
    if (titleLower === token) score += 100;
    else if (titleLower.startsWith(token)) score += 80;
    else if (new RegExp(`(^|[^\\p{L}\\p{N}])${escapeRegExp(token)}`, "u").test(titleLower)) {
      score += 60;
    } else if (titleLower.includes(token)) score += 40;
    else if (secondaryLower.includes(token)) score += 10;
    else return -1;
  }
  // Shorter titles are usually the more specific hit.
  return score - Math.min(titleLower.length, 100) / 1000;
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** Filter + rank items by {@link scoreMatch}; stable for equal scores. */
export function rankMatches<T>(
  items: readonly T[],
  query: string,
  titleOf: (item: T) => string,
  secondaryOf: (item: T) => string = () => "",
): T[] {
  if (!query.trim()) return [...items];
  return items
    .map((item, index) => ({ item, index, score: scoreMatch(titleOf(item), secondaryOf(item), query) }))
    .filter((entry) => entry.score >= 0)
    .sort((a, b) => b.score - a.score || a.index - b.index)
    .map((entry) => entry.item);
}

// ---------------------------------------------------------------------------
// Needs-you
// ---------------------------------------------------------------------------

export interface PermissionLike {
  id: string;
  sessionID?: string;
}

/**
 * Distinct sessions blocked on the user, in request order. A request with
 * no session id still counts (as itself) but cannot be jumped to, so it is
 * reported with a null session id. Count only — never message text.
 */
export function needsYouSessions(
  permissions: readonly PermissionLike[],
): Array<string | null> {
  const seen = new Set<string>();
  const result: Array<string | null> = [];
  for (const permission of permissions) {
    // A terminal never needs you as a thread.
    if (permission.sessionID && !isThreadSession({ id: permission.sessionID })) continue;
    const key = permission.sessionID ?? `request:${permission.id}`;
    if (seen.has(key)) continue;
    seen.add(key);
    result.push(permission.sessionID ?? null);
  }
  return result;
}

// ---------------------------------------------------------------------------
// React hook
// ---------------------------------------------------------------------------

/**
 * Live session prefs: loads from localStorage, persists every update, and
 * re-reads when another surface (Search dialog, another tab) changes them.
 */
export function useSessionPrefs(): [SessionPrefs, (update: (prefs: SessionPrefs) => SessionPrefs) => void] {
  const [prefs, setPrefs] = useState<SessionPrefs>(() => loadSessionPrefs());

  useEffect(() => {
    const reload = () => {
      // Without storage the in-memory state is the only copy; keep it.
      if (browserStorage()) setPrefs(loadSessionPrefs());
    };
    const onStorage = (event: StorageEvent) => {
      if (
        event.key === PINNED_SESSIONS_KEY ||
        event.key === HIDDEN_SESSIONS_KEY ||
        event.key === EXPANDED_SUBAGENTS_KEY
      ) {
        reload();
      }
    };
    window.addEventListener(SESSION_PREFS_EVENT, reload);
    window.addEventListener("storage", onStorage);
    return () => {
      window.removeEventListener(SESSION_PREFS_EVENT, reload);
      window.removeEventListener("storage", onStorage);
    };
  }, []);

  const latest = useRef(prefs);
  latest.current = prefs;
  const update = useCallback((fn: (prefs: SessionPrefs) => SessionPrefs) => {
    // Compute + persist outside a state updater: saveSessionPrefs fires a
    // window event other hook instances listen to, which must not happen
    // during another component's render.
    const next = fn(latest.current);
    if (next === latest.current) return;
    latest.current = next;
    setPrefs(next);
    saveSessionPrefs(next);
  }, []);

  return [prefs, update];
}
