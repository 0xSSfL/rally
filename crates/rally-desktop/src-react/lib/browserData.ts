/**
 * Persisted browser-pane data: profiles, history, bookmarks, downloads
 * and user scripts. Pure list logic plus defensive parsing of whatever is
 * in localStorage, so it is unit-testable without a DOM.
 *
 * This is the pane's own record, separate from the native guest's site
 * data (cookies/local storage live in the guest profile directory owned
 * by the Rust shell). Clearing one does not clear the other; the pane's
 * clear-data panel says which is which.
 *
 * Profiles: `default` is the original persistent guest profile, named
 * profiles each get their own guest data directory in the shell, and
 * `incognito` is a non-persistent guest whose visits are never recorded
 * in history. History is kept per persistent profile; bookmarks are
 * shared (an explicit user save), downloads are shared except that
 * incognito downloads are not recorded.
 */

export interface BrowserHistoryEntry {
  url: string;
  title: string;
  visitedAt: number;
  visits: number;
}

export interface BrowserBookmark {
  url: string;
  title: string;
  addedAt: number;
}

export interface BrowserDownload {
  /** `url|path` — the shell may report a download more than once. */
  id: string;
  url: string;
  path: string;
  state: "started" | "finished" | "failed";
  at: number;
  /** Final size in bytes, when the shell reported it. */
  size?: number;
}

export interface BrowserUserScript {
  id: string;
  name: string;
  code: string;
  enabled: boolean;
  /**
   * Sites this script may run on, as match patterns (see
   * `normalizeUserScriptMatch`). Empty means it never runs: a script is
   * scoped to nothing until the user names its sites, so a stored script
   * can never silently start running everywhere.
   */
  matches: string[];
  createdAt: number;
}

export type BrowserProfileKind = "default" | "incognito" | "named";

export interface BrowserProfile {
  /** `default`, `incognito`, or a slug the shell uses as a directory name. */
  id: string;
  name: string;
  kind: BrowserProfileKind;
}

export const DEFAULT_BROWSER_PROFILE: BrowserProfile = {
  id: "default",
  name: "Default",
  kind: "default",
};
export const INCOGNITO_BROWSER_PROFILE: BrowserProfile = {
  id: "incognito",
  name: "Incognito",
  kind: "incognito",
};

export const BROWSER_STORAGE_KEYS = {
  history: "rally.browser.history",
  bookmarks: "rally.browser.bookmarks",
  downloads: "rally.browser.downloads",
  scripts: "rally.browser.userscripts",
  zoom: "rally.browser.zoom",
  zoomMigrated: "rally.browser.zoomMigratedV1",
  profiles: "rally.browser.profiles",
  activeProfile: "rally.browser.activeProfile",
  listenerScope: "rally.browser.listenerScope",
} as const;

export const MAX_HISTORY_ENTRIES = 500;
export const MAX_BOOKMARKS = 500;
export const MAX_DOWNLOAD_RECORDS = 100;
export const MAX_USER_SCRIPTS = 20;
export const MAX_NAMED_BROWSER_PROFILES = 12;
export const MAX_USER_SCRIPT_MATCHES = 20;
/** Mirrors the shell's per-script cap in `browser.rs`. */
export const MAX_USER_SCRIPT_BYTES = 64 * 1024;

/**
 * A profile id becomes a directory name in the shell, so it is a strict
 * slug: lowercase letters, digits and inner hyphens, never a path.
 * Mirrors `parse_profile` in `browser.rs`.
 */
export function isBrowserProfileId(value: unknown): value is string {
  return typeof value === "string" && /^[a-z0-9](?:[a-z0-9-]{0,30}[a-z0-9])?$/.test(value);
}

/** History storage key for a profile; incognito history is never stored. */
export function browserHistoryStorageKey(profileId: string): string | null {
  if (profileId === INCOGNITO_BROWSER_PROFILE.id) return null;
  if (profileId === DEFAULT_BROWSER_PROFILE.id) return BROWSER_STORAGE_KEYS.history;
  return isBrowserProfileId(profileId) ? `${BROWSER_STORAGE_KEYS.history}.${profileId}` : null;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function webUrl(value: unknown): string | null {
  if (typeof value !== "string" || value.length > 4096) return null;
  try {
    const url = new URL(value);
    return url.protocol === "http:" || url.protocol === "https:" ? url.href : null;
  } catch {
    return null;
  }
}

function text(value: unknown, max: number): string {
  return typeof value === "string" ? value.replace(/[\u0000-\u001f\u007f]/g, "").slice(0, max) : "";
}

function stamp(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value > 0 ? value : 0;
}

function parseList(raw: string | null): unknown[] {
  if (!raw) return [];
  try {
    const value: unknown = JSON.parse(raw);
    return Array.isArray(value) ? value : [];
  } catch {
    return [];
  }
}

/**
 * Stored profiles, always headed by Default and Incognito (they exist
 * whether or not storage mentions them). Only well-formed named profiles
 * survive parsing; a malformed entry can never shadow the built-ins.
 */
export function parseBrowserProfiles(raw: string | null): BrowserProfile[] {
  const profiles: BrowserProfile[] = [DEFAULT_BROWSER_PROFILE, INCOGNITO_BROWSER_PROFILE];
  const seen = new Set(profiles.map((profile) => profile.id));
  for (const item of parseList(raw)) {
    if (!isRecord(item)) continue;
    if (!isBrowserProfileId(item.id) || seen.has(item.id)) continue;
    const name = text(item.name, 40).trim();
    if (!name) continue;
    seen.add(item.id);
    profiles.push({ id: item.id, name, kind: "named" });
    if (profiles.length >= MAX_NAMED_BROWSER_PROFILES + 2) break;
  }
  return profiles;
}

/** The stored active profile id, falling back to Default when unknown. */
export function parseActiveBrowserProfile(
  raw: string | null,
  profiles: BrowserProfile[],
): string {
  let value: unknown = raw;
  try {
    value = raw === null ? null : JSON.parse(raw);
  } catch {
    value = raw;
  }
  return typeof value === "string" && profiles.some((profile) => profile.id === value)
    ? value
    : DEFAULT_BROWSER_PROFILE.id;
}

export function browserProfileById(
  profiles: BrowserProfile[],
  id: string,
): BrowserProfile {
  return profiles.find((profile) => profile.id === id) ?? DEFAULT_BROWSER_PROFILE;
}

/** Slug for a new named profile, made unique against `profiles`. */
export function browserProfileSlug(name: string, profiles: BrowserProfile[]): string {
  const base =
    name
      .toLowerCase()
      .normalize("NFKD")
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 28)
      .replace(/-+$/g, "") || "profile";
  const taken = new Set(profiles.map((profile) => profile.id));
  if (!taken.has(base)) return base;
  for (let counter = 2; ; counter += 1) {
    const candidate = `${base}-${counter}`;
    if (!taken.has(candidate)) return candidate;
  }
}

/**
 * Add a named profile. Refuses blank or duplicate names and stops at the
 * cap, returning the list unchanged so the caller can say why.
 */
export function addBrowserProfile(
  profiles: BrowserProfile[],
  name: string,
): BrowserProfile[] {
  const clean = text(name, 40).trim();
  const named = profiles.filter((profile) => profile.kind === "named");
  if (
    !clean ||
    named.length >= MAX_NAMED_BROWSER_PROFILES ||
    profiles.some((profile) => profile.name.toLowerCase() === clean.toLowerCase())
  ) {
    return profiles;
  }
  return [...profiles, { id: browserProfileSlug(clean, profiles), name: clean, kind: "named" }];
}

/** Remove a named profile; Default and Incognito cannot be removed. */
export function removeBrowserProfile(
  profiles: BrowserProfile[],
  id: string,
): BrowserProfile[] {
  const target = profiles.find((profile) => profile.id === id);
  if (!target || target.kind !== "named") return profiles;
  return profiles.filter((profile) => profile.id !== id);
}

/**
 * One user-script match pattern, canonicalized, or null when invalid.
 *
 * Grammar (mirrored by `parse_match_pattern` in `browser.rs`, which
 * re-validates before generating the guard that runs in the guest):
 * - `*` — every site; only ever stored when the user typed it explicitly.
 * - `example.com` — that host, HTTP or HTTPS.
 * - `*.example.com` — the host and its subdomains.
 * - `https://example.com`, `http://localhost:3000` — scheme and/or port
 *   pinned. A trailing `/*` path is accepted and dropped; other paths
 *   are refused rather than silently widened to the whole host.
 */
export function normalizeUserScriptMatch(input: string): string | null {
  const value = input.trim().toLowerCase();
  if (!value || value.length > 255 || /[\s\u0000-\u001f\u007f]/.test(value)) return null;
  if (value === "*") return "*";
  let scheme = "";
  let rest = value;
  const schemeMatch = /^(https?|\*):\/\//.exec(value);
  if (schemeMatch) {
    scheme = schemeMatch[1] === "*" ? "" : (schemeMatch[1] ?? "");
    rest = value.slice(schemeMatch[0].length);
  } else if (value.includes("://")) {
    return null;
  }
  const slash = rest.indexOf("/");
  let host = rest;
  if (slash >= 0) {
    const path = rest.slice(slash);
    if (path !== "/" && path !== "/*") return null;
    host = rest.slice(0, slash);
  }
  if (!host || host.includes("@")) return null;
  let port = "";
  const bracketed = /^\[([0-9a-f:]+)\](?::(\d{1,5}))?$/.exec(host);
  if (bracketed) {
    host = `[${bracketed[1]}]`;
    port = bracketed[2] ?? "";
  } else {
    const colon = host.lastIndexOf(":");
    if (colon >= 0) {
      port = host.slice(colon + 1);
      host = host.slice(0, colon);
      if (!/^\d{1,5}$/.test(port)) return null;
    }
    const bare = host.startsWith("*.") ? host.slice(2) : host;
    if (
      !bare ||
      bare.includes("*") ||
      bare.startsWith(".") ||
      bare.endsWith(".") ||
      bare.includes("..") ||
      !/^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)*$/.test(bare)
    ) {
      return null;
    }
  }
  if (port && (Number(port) < 1 || Number(port) > 65535)) return null;
  const authority = port ? `${host}:${port}` : host;
  return scheme ? `${scheme}://${authority}` : authority;
}

/** Parse a comma/space separated pattern list, reporting what was refused. */
export function parseUserScriptMatches(input: string | readonly string[]): {
  matches: string[];
  invalid: string[];
} {
  const parts = typeof input === "string" ? input.split(/[\s,]+/) : [...input];
  const matches: string[] = [];
  const invalid: string[] = [];
  for (const part of parts) {
    if (!part.trim()) continue;
    const normalized = normalizeUserScriptMatch(part);
    if (!normalized) {
      invalid.push(part.trim());
    } else if (!matches.includes(normalized) && matches.length < MAX_USER_SCRIPT_MATCHES) {
      matches.push(normalized);
    }
  }
  return { matches, invalid };
}

/** Whether a canonical pattern covers a page URL. */
export function userScriptMatchCovers(pattern: string, url: string): boolean {
  const normalized = normalizeUserScriptMatch(pattern);
  if (!normalized) return false;
  let page: URL;
  try {
    page = new URL(url);
  } catch {
    return false;
  }
  if (page.protocol !== "http:" && page.protocol !== "https:") return false;
  if (normalized === "*") return true;
  let scheme = "";
  let authority = normalized;
  const schemeMatch = /^(https?):\/\//.exec(normalized);
  if (schemeMatch) {
    scheme = schemeMatch[1] ?? "";
    authority = normalized.slice(schemeMatch[0].length);
  }
  if (scheme && page.protocol !== `${scheme}:`) return false;
  let host = authority;
  let port = "";
  const bracketed = /^\[([^\]]+)\](?::(\d+))?$/.exec(authority);
  if (bracketed) {
    host = bracketed[1] ?? "";
    port = bracketed[2] ?? "";
  } else {
    const colon = authority.lastIndexOf(":");
    if (colon >= 0) {
      port = authority.slice(colon + 1);
      host = authority.slice(0, colon);
    }
  }
  if (port) {
    const effective = page.port || (page.protocol === "https:" ? "443" : "80");
    if (effective !== port) return false;
  }
  const hostname = page.hostname.toLowerCase();
  if (host.startsWith("*.")) {
    const domain = host.slice(2);
    return hostname === domain || hostname.endsWith(`.${domain}`);
  }
  return hostname === host;
}

export function parseBrowserHistory(raw: string | null): BrowserHistoryEntry[] {
  const seen = new Set<string>();
  const entries: BrowserHistoryEntry[] = [];
  for (const item of parseList(raw)) {
    if (!isRecord(item)) continue;
    const url = webUrl(item.url);
    if (!url || seen.has(url)) continue;
    seen.add(url);
    entries.push({
      url,
      title: text(item.title, 300) || new URL(url).hostname,
      visitedAt: stamp(item.visitedAt),
      visits:
        typeof item.visits === "number" && Number.isFinite(item.visits)
          ? Math.max(1, Math.floor(item.visits))
          : 1,
    });
    if (entries.length >= MAX_HISTORY_ENTRIES) break;
  }
  return entries;
}

export function parseBrowserBookmarks(raw: string | null): BrowserBookmark[] {
  const seen = new Set<string>();
  const bookmarks: BrowserBookmark[] = [];
  for (const item of parseList(raw)) {
    if (!isRecord(item)) continue;
    const url = webUrl(item.url);
    if (!url || seen.has(url)) continue;
    seen.add(url);
    bookmarks.push({
      url,
      title: text(item.title, 300) || new URL(url).hostname,
      addedAt: stamp(item.addedAt),
    });
    if (bookmarks.length >= MAX_BOOKMARKS) break;
  }
  return bookmarks;
}

export function parseBrowserDownloads(raw: string | null): BrowserDownload[] {
  const downloads: BrowserDownload[] = [];
  for (const item of parseList(raw)) {
    if (!isRecord(item)) continue;
    const url = typeof item.url === "string" ? item.url.slice(0, 4096) : "";
    const path = text(item.path, 1024);
    if (!url) continue;
    downloads.push({
      id: `${url}|${path}`,
      url,
      path,
      // A download still marked started from a previous session did not
      // finish under our watch; do not claim it is still running.
      state: item.state === "finished" ? "finished" : "failed",
      at: stamp(item.at),
      size: typeof item.size === "number" && item.size >= 0 ? item.size : undefined,
    });
    if (downloads.length >= MAX_DOWNLOAD_RECORDS) break;
  }
  return downloads;
}

export function parseBrowserUserScripts(raw: string | null): BrowserUserScript[] {
  const scripts: BrowserUserScript[] = [];
  for (const item of parseList(raw)) {
    if (!isRecord(item)) continue;
    const code = typeof item.code === "string" ? item.code : "";
    if (!code || code.length > MAX_USER_SCRIPT_BYTES) continue;
    scripts.push({
      id: text(item.id, 64) || `script-${scripts.length}`,
      name: text(item.name, 80) || "Untitled script",
      code,
      // Never resurrect an enabled script from malformed storage.
      enabled: item.enabled === true,
      // Scripts stored before origin scoping have no `matches`: they get
      // an empty scope and stop running until the user names their
      // sites, instead of keeping the old run-everywhere behaviour.
      matches: parseUserScriptMatches(
        Array.isArray(item.matches)
          ? item.matches.filter((match): match is string => typeof match === "string")
          : [],
      ).matches,
      createdAt: stamp(item.createdAt),
    });
    if (scripts.length >= MAX_USER_SCRIPTS) break;
  }
  return scripts;
}

/**
 * Record a visit, newest first. Re-reporting the page already on top only
 * refreshes its title (the shell reports URL before title), so status
 * events do not inflate the visit count.
 */
export function recordBrowserVisit(
  history: BrowserHistoryEntry[],
  url: string,
  title: string,
  now: number,
): BrowserHistoryEntry[] {
  const clean = webUrl(url);
  if (!clean) return history;
  const label = text(title, 300) || new URL(clean).hostname;
  const [top, ...rest] = history;
  if (top?.url === clean) {
    if (top.title === label) return history;
    return [{ ...top, title: label }, ...rest];
  }
  const existing = history.find((entry) => entry.url === clean);
  const entry: BrowserHistoryEntry = {
    url: clean,
    title: label,
    visitedAt: now,
    visits: (existing?.visits ?? 0) + 1,
  };
  return [entry, ...history.filter((item) => item.url !== clean)].slice(0, MAX_HISTORY_ENTRIES);
}

export function removeBrowserHistoryEntry(
  history: BrowserHistoryEntry[],
  url: string,
): BrowserHistoryEntry[] {
  return history.filter((entry) => entry.url !== url);
}

export function isBrowserBookmarked(bookmarks: BrowserBookmark[], url: string): boolean {
  const clean = webUrl(url);
  return clean !== null && bookmarks.some((bookmark) => bookmark.url === clean);
}

export function toggleBrowserBookmark(
  bookmarks: BrowserBookmark[],
  url: string,
  title: string,
  now: number,
): BrowserBookmark[] {
  const clean = webUrl(url);
  if (!clean) return bookmarks;
  if (bookmarks.some((bookmark) => bookmark.url === clean)) {
    return bookmarks.filter((bookmark) => bookmark.url !== clean);
  }
  const bookmark: BrowserBookmark = {
    url: clean,
    title: text(title, 300) || new URL(clean).hostname,
    addedAt: now,
  };
  return [bookmark, ...bookmarks].slice(0, MAX_BOOKMARKS);
}

export function removeBrowserBookmark(
  bookmarks: BrowserBookmark[],
  url: string,
): BrowserBookmark[] {
  return bookmarks.filter((bookmark) => bookmark.url !== url);
}

function matches(query: string, ...fields: string[]): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  return fields.some((field) => field.toLowerCase().includes(needle));
}

export function searchBrowserHistory(
  history: BrowserHistoryEntry[],
  query: string,
): BrowserHistoryEntry[] {
  return history.filter((entry) => matches(query, entry.title, entry.url));
}

export function searchBrowserBookmarks(
  bookmarks: BrowserBookmark[],
  query: string,
): BrowserBookmark[] {
  return bookmarks.filter((bookmark) => matches(query, bookmark.title, bookmark.url));
}

export interface BrowserSuggestion {
  url: string;
  title: string;
  bookmarked: boolean;
}

/**
 * Address-bar suggestions from bookmarks and history. Bookmarks rank
 * first, then most-visited, then most recent; each URL appears once.
 */
export function browserSuggestions(
  query: string,
  history: BrowserHistoryEntry[],
  bookmarks: BrowserBookmark[],
  limit = 8,
): BrowserSuggestion[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [];
  const byUrl = new Map<string, BrowserSuggestion & { visits: number; at: number }>();
  for (const entry of history) {
    if (matches(needle, entry.title, entry.url)) {
      byUrl.set(entry.url, {
        url: entry.url,
        title: entry.title,
        bookmarked: false,
        visits: entry.visits,
        at: entry.visitedAt,
      });
    }
  }
  for (const bookmark of bookmarks) {
    if (!matches(needle, bookmark.title, bookmark.url)) continue;
    const existing = byUrl.get(bookmark.url);
    if (existing) {
      existing.bookmarked = true;
      existing.title = bookmark.title;
    } else {
      byUrl.set(bookmark.url, {
        url: bookmark.url,
        title: bookmark.title,
        bookmarked: true,
        visits: 0,
        at: bookmark.addedAt,
      });
    }
  }
  return [...byUrl.values()]
    .sort(
      (a, b) =>
        Number(b.bookmarked) - Number(a.bookmarked) || b.visits - a.visits || b.at - a.at,
    )
    .slice(0, limit)
    .map(({ url, title, bookmarked }) => ({ url, title, bookmarked }));
}

/** Insert or update a download record; duplicate shell events collapse. */
export function upsertBrowserDownload(
  downloads: BrowserDownload[],
  event: { url: string; path: string; state: BrowserDownload["state"]; size?: number },
  now: number,
): BrowserDownload[] {
  const id = `${event.url}|${event.path}`;
  const existing = downloads.find((download) => download.id === id);
  if (existing && existing.state === event.state) return downloads;
  if (existing && existing.state !== "started") return downloads;
  const record: BrowserDownload = { id, url: event.url, path: event.path, state: event.state, at: now, size: event.size };
  return [record, ...downloads.filter((download) => download.id !== id)].slice(
    0,
    MAX_DOWNLOAD_RECORDS,
  );
}

export function addBrowserUserScript(
  scripts: BrowserUserScript[],
  name: string,
  code: string,
  matches: readonly string[],
  now: number,
): BrowserUserScript[] {
  if (!code.trim() || code.length > MAX_USER_SCRIPT_BYTES || scripts.length >= MAX_USER_SCRIPTS) {
    return scripts;
  }
  return [
    ...scripts,
    {
      id: `script-${now.toString(36)}-${scripts.length}`,
      name: text(name, 80) || "Untitled script",
      code,
      // A new script never runs until the user explicitly enables it,
      // and then only on the sites named here.
      enabled: false,
      matches: parseUserScriptMatches(matches).matches,
      createdAt: now,
    },
  ];
}

/** Replace one script's site scope with the parsed pattern list. */
export function updateBrowserUserScriptMatches(
  scripts: BrowserUserScript[],
  id: string,
  matches: readonly string[],
): BrowserUserScript[] {
  const parsed = parseUserScriptMatches(matches).matches;
  return scripts.map((script) => (script.id === id ? { ...script, matches: parsed } : script));
}

export interface BrowserUserScriptInput {
  code: string;
  matches: string[];
}

/**
 * Enabled, scoped scripts for the shell to inject, in list order. An
 * enabled script with no sites is left out entirely; the shell applies
 * the same rule again when it builds the guard.
 */
export function enabledBrowserUserScripts(
  scripts: BrowserUserScript[],
): BrowserUserScriptInput[] {
  return scripts
    .filter((script) => script.enabled && script.matches.length > 0)
    .map((script) => ({ code: script.code, matches: [...script.matches] }));
}
