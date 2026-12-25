/**
 * Composer draft persistence + prompt stash.
 *
 * Drafts are kept per thread (the composer's context key: a session id, or
 * "home") so a restart or thread switch does not eat a long prompt. The
 * stash is a small park-and-recall list for prompts that are not for the
 * current thread yet.
 *
 * Storage is this app's localStorage, unencrypted on this device — the
 * composer says so where the stash is shown ({@link DRAFT_PRIVACY_NOTE}).
 * Everything is capped and drafts expire, so the store cannot grow without
 * bound: at most {@link DRAFT_LIMIT} drafts of {@link DRAFT_CHAR_LIMIT}
 * characters, dropped after {@link DRAFT_TTL_MS}; at most
 * {@link STASH_LIMIT} stashed prompts.
 */

export const DRAFT_CHAR_LIMIT = 50_000;
export const DRAFT_LIMIT = 30;
export const DRAFT_TTL_MS = 30 * 24 * 60 * 60 * 1000;
export const STASH_LIMIT = 20;

export const DRAFT_PRIVACY_NOTE =
  "Drafts and stashed prompts are stored unencrypted in this app's local storage on this device.";

const DRAFTS_KEY = "rally.composer-drafts.v1";
const STASH_KEY = "rally.composer-stash.v1";

export interface DraftEntry {
  text: string;
  updatedAt: number;
}

export type DraftMap = Record<string, DraftEntry>;

export interface StashEntry {
  id: string;
  text: string;
  createdAt: number;
}

export interface DraftStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

function defaultStorage(): DraftStorage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

function capText(text: string): string {
  return text.length > DRAFT_CHAR_LIMIT ? text.slice(0, DRAFT_CHAR_LIMIT) : text;
}

/** Parse + prune (expired, malformed, over-limit) a stored draft map. */
export function parseDrafts(raw: string | null, now = Date.now()): DraftMap {
  if (!raw) return {};
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return {};
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
  const entries: Array<[string, DraftEntry]> = [];
  for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
    if (!key || !value || typeof value !== "object") continue;
    const entry = value as Partial<DraftEntry>;
    if (typeof entry.text !== "string" || entry.text.trim() === "") continue;
    const updatedAt = typeof entry.updatedAt === "number" ? entry.updatedAt : 0;
    if (now - updatedAt > DRAFT_TTL_MS) continue;
    entries.push([key, { text: capText(entry.text), updatedAt }]);
  }
  entries.sort((a, b) => b[1].updatedAt - a[1].updatedAt);
  return Object.fromEntries(entries.slice(0, DRAFT_LIMIT));
}

/** Insert/replace one draft (empty text removes it) and re-apply the caps. */
export function upsertDraft(
  drafts: DraftMap,
  key: string,
  text: string,
  now = Date.now(),
): DraftMap {
  const next: DraftMap = { ...drafts };
  if (text.trim() === "") {
    delete next[key];
  } else {
    next[key] = { text: capText(text), updatedAt: now };
  }
  return parseDrafts(JSON.stringify(next), now);
}

export function readDraft(
  key: string,
  storage: DraftStorage | null = defaultStorage(),
  now = Date.now(),
): string {
  if (!storage || !key) return "";
  try {
    return parseDrafts(storage.getItem(DRAFTS_KEY), now)[key]?.text ?? "";
  } catch {
    return "";
  }
}

/** Persist (or, for empty text, clear) one thread's draft. Best-effort. */
export function writeDraft(
  key: string,
  text: string,
  storage: DraftStorage | null = defaultStorage(),
  now = Date.now(),
): void {
  if (!storage || !key) return;
  try {
    const drafts = upsertDraft(parseDrafts(storage.getItem(DRAFTS_KEY), now), key, text, now);
    if (Object.keys(drafts).length === 0) storage.removeItem(DRAFTS_KEY);
    else storage.setItem(DRAFTS_KEY, JSON.stringify(drafts));
  } catch {
    // Quota/privacy mode: the in-memory draft still works for this session.
  }
}

/** Parse + cap a stored stash list, newest first. */
export function parseStash(raw: string | null): StashEntry[] {
  if (!raw) return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];
  const entries: StashEntry[] = [];
  for (const value of parsed) {
    if (!value || typeof value !== "object") continue;
    const entry = value as Partial<StashEntry>;
    if (typeof entry.text !== "string" || entry.text.trim() === "") continue;
    entries.push({
      id: typeof entry.id === "string" && entry.id ? entry.id : `stash-${entries.length}`,
      text: capText(entry.text),
      createdAt: typeof entry.createdAt === "number" ? entry.createdAt : 0,
    });
  }
  entries.sort((a, b) => b.createdAt - a.createdAt);
  return entries.slice(0, STASH_LIMIT);
}

/** Park a prompt at the front of the stash (exact duplicates collapse). */
export function addStashEntry(
  stash: StashEntry[],
  text: string,
  now = Date.now(),
  id = `stash-${now.toString(36)}-${stash.length}`,
): StashEntry[] {
  if (text.trim() === "") return stash;
  const capped = capText(text);
  return [
    { id, text: capped, createdAt: now },
    ...stash.filter((entry) => entry.text !== capped),
  ].slice(0, STASH_LIMIT);
}

export function removeStashEntry(stash: StashEntry[], id: string): StashEntry[] {
  return stash.filter((entry) => entry.id !== id);
}

export function readStash(storage: DraftStorage | null = defaultStorage()): StashEntry[] {
  if (!storage) return [];
  try {
    return parseStash(storage.getItem(STASH_KEY));
  } catch {
    return [];
  }
}

export function writeStash(
  stash: StashEntry[],
  storage: DraftStorage | null = defaultStorage(),
): void {
  if (!storage) return;
  try {
    const capped = parseStash(JSON.stringify(stash));
    if (capped.length === 0) storage.removeItem(STASH_KEY);
    else storage.setItem(STASH_KEY, JSON.stringify(capped));
  } catch {
    // Best-effort, like drafts.
  }
}

/** One-line preview for a stash row. */
export function stashPreview(text: string, limit = 90): string {
  const collapsed = text.replace(/\s+/g, " ").trim();
  return collapsed.length > limit ? `${collapsed.slice(0, limit - 1)}…` : collapsed;
}
