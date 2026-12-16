/**
 * `@` file mentions for the composer.
 *
 * The rules follow the reference app's file picker: an `@` only opens the menu
 * at the start of a word (so `me@example.com` and `pkg@1.2` stay ordinary
 * text), a quoted `@"path with spaces.ts"` can be searched and re-opened, and
 * an accepted path is quoted whenever it is not a plain path token.
 *
 * Searches are project-scoped: the server resolves `location[directory]`, so
 * without a directory the search would run in the server's own cwd and return
 * unrelated files. `searchProjectFiles` refuses that case, caches answers for
 * a short while, and shares one in-flight request per directory + query.
 */
import { findFiles, type FileSystemEntry } from "./api";

export interface MentionToken {
  /** Index of the `@`. */
  start: number;
  /** End of the token, so acceptance replaces all of it. */
  end: number;
  /** Text being searched: the unquoted path inside `@"…"`, else the word. */
  query: string;
  quoted: boolean;
}

/** Paths longer than this are not worth searching for a mention. */
const MAX_QUERY = 256;
/** A plain path needs no quoting: letters, digits and the usual path marks. */
const PLAIN_PATH = /^[\p{L}\p{N}_./-]+$/u;

/**
 * The `@` token around the caret, if any.
 *
 * Quoted tokens are matched first: `@"…` runs to its closing quote (a partial
 * escape is kept as typed so the query stays searchable while typing), and the
 * query is JSON-unescaped when it parses. Unquoted tokens stop at whitespace
 * and at the punctuation that would end a mention in prose.
 */
export function mentionToken(value: string, caret: number): MentionToken | null {
  const at = Math.min(Math.max(caret, 0), value.length);
  const before = value.slice(0, at);
  // The `@` must begin a word: start of text, whitespace, or an opening
  // bracket. The nearest one wins, so `@a b @c` is the token for `c`.
  const start = before.lastIndexOf("@");
  if (start < 0) return null;
  const previous = start === 0 ? "" : before[start - 1]!;
  if (previous !== "" && !/[\s([{]/u.test(previous)) return null;
  const raw = before.slice(start + 1);

  if (raw.startsWith('"') || raw.startsWith("“")) {
    // Inside `@"…"`: unescape so search terms with spaces stay usable.
    let body = raw.slice(1);
    if (/[\r\n]/u.test(body)) return null;
    // Read to the closing quote in the rest of the draft, honouring escapes.
    let escaped = false;
    let end = at;
    for (let i = at; i < value.length; i += 1) {
      const ch = value[i]!;
      if (!escaped && (ch === '"' || ch === "”")) {
        end = i + 1;
        break;
      }
      if (!escaped && /[\r\n]/.test(ch)) break;
      if (!escaped && ch === "\\") escaped = true;
      else escaped = false;
    }
    // A caret after the closing quote still reads the finished path.
    if (body.endsWith('"') || body.endsWith("”")) body = body.slice(0, -1);
    let query = body;
    try {
      query = JSON.parse(`"${body.replace(/”/gu, '"')}"`) as string;
    } catch {
      // A partially typed escape is still searchable as typed.
    }
    return query.length <= MAX_QUERY ? { start, end, query, quoted: true } : null;
  }

  // Unquoted: the word cannot contain whitespace or prose punctuation.
  if (/[\s()[\]{}",;]/u.test(raw)) return null;
  let end = at;
  while (end < value.length && !/[\s()[\]{}",;]/.test(value[end]!)) end += 1;
  return raw.length <= MAX_QUERY ? { start, end, query: raw, quoted: false } : null;
}

/** What an accepted mention inserts, before its `@`: quoted when needed. */
export function mentionInsertion(path: string): string {
  return PLAIN_PATH.test(path) ? path : JSON.stringify(path);
}

/** The exact text inserted for an accepted mention, including the `@`. */
export function insertMention(path: string): string {
  return `@${mentionInsertion(path)}`;
}

/** Replace an whole token with `insertion`, leaving the caret after it. */
export function replaceToken(
  value: string,
  token: MentionToken,
  insertion: string,
): { text: string; caret: number } {
  const text = `${value.slice(0, token.start)}${insertion} ${value.slice(token.end)}`;
  return { text, caret: token.start + insertion.length + 1 };
}

// ---------------------------------------------------------------------------
// Recents
// ---------------------------------------------------------------------------

const RECENT_KEY = "rally.mention.recent";
const RECENT_MAX = 8;

/** Recently mentioned paths, newest first. Never throws. */
export function recentMentions(): string[] {
  try {
    const raw = window.localStorage.getItem(RECENT_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return Array.isArray(parsed) ? parsed.filter((v): v is string => typeof v === "string") : [];
  } catch {
    return [];
  }
}

/** Put a path at the head of the recents, deduped and bounded. Never throws. */
export function rememberMention(path: string): void {
  try {
    const next = [path, ...recentMentions().filter((p) => p !== path)].slice(0, RECENT_MAX);
    window.localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  } catch {
    // localStorage can be unavailable (privacy mode); recents are optional.
  }
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

const CACHE_TTL_MS = 30_000;
const CACHE_MAX = 32;

interface CacheEntry {
  at: number;
  files: FileSystemEntry[];
}

const cache = new Map<string, CacheEntry>();
const inflight = new Map<string, Promise<FileSystemEntry[]>>();

function cacheKey(directory: string, query: string): string {
  return `${directory}\u0000${query}`;
}

/**
 * Project files matching `query`, deduped and briefly cached.
 *
 * `directory` is required: a search without a location would run in the
 * server's cwd. Failures resolve to an empty list so the menu keeps its other
 * sections.
 */
export async function searchProjectFiles(
  directory: string,
  query: string,
  signal?: AbortSignal,
): Promise<FileSystemEntry[]> {
  if (!directory || query.length === 0) return [];
  const key = cacheKey(directory, query);
  const hit = cache.get(key);
  if (hit && Date.now() - hit.at < CACHE_TTL_MS) return hit.files;
  const pending = inflight.get(key);
  if (pending) return pending;

  const request = findFiles(query, directory)
    .then((files) => {
      if (!signal?.aborted) {
        cache.set(key, { at: Date.now(), files });
        // Oldest entry out: the map keeps insertion order.
        if (cache.size > CACHE_MAX) {
          const oldest = cache.keys().next().value;
          if (oldest !== undefined) cache.delete(oldest);
        }
      }
      return files;
    })
    .catch(() => [])
    .finally(() => inflight.delete(key));

  inflight.set(key, request);
  return request;
}
