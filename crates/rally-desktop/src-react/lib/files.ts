/**
 * Files panel data layer: the `fs.*` HTTP routes, location scoping and the
 * text limits of the viewer.
 *
 * Paths are relative to the active project directory. This module normalizes
 * them to `/` separators with no trailing separator, even where the server
 * lists directories with the platform separator (`src/`).
 */
import { api, getServerUrl, type FileSystemEntry } from "./api";

/** One normalized row of `fs.list` / `fs.find`. */
export interface DirectoryEntry {
  /** Relative path, `/` separators, no trailing separator. */
  path: string;
  /** Last path segment, for display. */
  name: string;
  type: "file" | "directory";
}

/** The viewer renders at most this much of a file, measured in UTF-8 bytes. */
export const VIEWER_MAX_BYTES = 512 * 1024;

export interface FileContents {
  text: string;
  /** The file is larger than the cap; `text` is only its first bytes. */
  truncated: boolean;
  /** The payload contains NUL bytes, so it is not shown as text. */
  binary: boolean;
}

const location = (directory: string) => `location[directory]=${encodeURIComponent(directory)}`;

/** `/` separators, no leading `./`, no trailing separator, `.` becomes ``. */
export function normalizePath(path: string): string {
  const normalized = path.replace(/\\/g, "/").replace(/^\.\/+/, "").replace(/\/+$/, "");
  return normalized === "." ? "" : normalized;
}

export function baseName(path: string): string {
  const parts = normalizePath(path).split("/").filter(Boolean);
  return parts[parts.length - 1] ?? "";
}

/** Split a relative path into its clickable breadcrumb segments. */
export function pathSegments(path: string): string[] {
  return normalizePath(path).split("/").filter(Boolean);
}

function toEntry(entry: FileSystemEntry): DirectoryEntry {
  const path = normalizePath(entry.path);
  return {
    path,
    name: baseName(path) || path,
    type: entry.type === "directory" ? "directory" : "file",
  };
}

/** `fs.list` of one directory; omit `path` (or pass "") for the project root. */
export async function listDirectory(
  directory: string,
  path = "",
  signal?: AbortSignal,
): Promise<DirectoryEntry[]> {
  const relative = normalizePath(path);
  const query = `${relative ? `path=${encodeURIComponent(relative)}&` : ""}${location(directory)}`;
  const entries = await api<FileSystemEntry[]>(`/fs/list?${query}`, { signal });
  return Array.isArray(entries) ? entries.map(toEntry) : [];
}

/** `fs.find` for files matching `query` under the project directory. */
export async function searchFiles(
  directory: string,
  query: string,
  limit = 50,
  signal?: AbortSignal,
): Promise<DirectoryEntry[]> {
  const entries = await api<FileSystemEntry[]>(
    `/fs/find?query=${encodeURIComponent(query)}&type=file&limit=${limit}&${location(directory)}`,
    { signal },
  );
  return Array.isArray(entries) ? entries.map(toEntry) : [];
}

/** `fs.read` is a wildcard route: encode each segment, never the slashes. */
export function encodeFilePath(path: string): string {
  return normalizePath(path)
    .split("/")
    .map(encodeURIComponent)
    .join("/");
}

/**
 * Cut `text` to `max` UTF-8 bytes without splitting a code point. The byte at
 * the cut is the first excluded one; back over continuation bytes until a
 * leading byte (or the start) is reached.
 */
function capUtf8(text: string, max: number): { text: string; truncated: boolean } {
  const bytes = new TextEncoder().encode(text);
  if (bytes.byteLength <= max) return { text, truncated: false };
  let end = max;
  while (end > 0 && (bytes[end]! & 0xc0) === 0x80) end--;
  return { text: new TextDecoder().decode(bytes.subarray(0, end)), truncated: true };
}

/** `fs.read`: the file's text, capped for the viewer. */
export async function readFile(
  directory: string,
  path: string,
  signal?: AbortSignal,
): Promise<FileContents> {
  const payload = await api<unknown>(`/fs/read/${encodeFilePath(path)}?${location(directory)}`, {
    raw: true,
    signal,
  });
  // The API client parses a JSON-looking body, so a file that happens to be
  // valid JSON arrives as a value; re-serialize it to keep the viewer textual.
  const text =
    typeof payload === "string"
      ? payload
      : payload === null || payload === undefined
        ? ""
        : JSON.stringify(payload, null, 2);
  const binary = text.includes("\0");
  const capped = capUtf8(text, VIEWER_MAX_BYTES);
  return { text: capped.text, truncated: capped.truncated, binary };
}

/**
 * Tailwind text tone for a file by its extension, so a tree reads at a glance
 * (the reference app uses per-type file icons; we tint one icon instead).
 */
export function fileTone(name: string): string {
  const ext = name.includes(".") ? name.slice(name.lastIndexOf(".") + 1).toLowerCase() : "";
  switch (ext) {
    case "rs":
      return "text-orange-300";
    case "ts":
    case "tsx":
    case "js":
    case "jsx":
      return "text-sky-300";
    case "json":
      return "text-yellow-300";
    case "toml":
    case "lock":
      return "text-red-300";
    case "css":
      return "text-violet-300";
    case "sh":
    case "bash":
      return "text-emerald-300";
    default:
      return "text-muted";
  }
}

const IMAGE_EXTENSIONS = new Set(["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico", "avif"]);

/** True for files the viewer can show as an image instead of "Binary file". */
export function isImagePath(path: string): boolean {
  const ext = path.includes(".") ? path.slice(path.lastIndexOf(".") + 1).toLowerCase() : "";
  return IMAGE_EXTENSIONS.has(ext);
}

/** True for Markdown files, which get a rendered/raw toggle in the viewer. */
export function isMarkdownPath(path: string): boolean {
  return /\.(md|markdown|mdx)$/i.test(path);
}

/**
 * Direct `fs.read` URL for an `<img>` source: the route serves the file
 * with its real mime type, and the auth token rides in the query string
 * (an `<img>` cannot set headers), mirroring `mediaUrl` in lib/api.ts.
 */
export async function fileUrl(directory: string, path: string): Promise<string> {
  const parsed = new URL(await getServerUrl());
  const username = decodeURIComponent(parsed.username) || "opencode";
  const password = decodeURIComponent(parsed.password);
  const token =
    parsed.searchParams.get("authToken") ??
    parsed.searchParams.get("token") ??
    (password ? btoa(`${username}:${password}`) : null);
  parsed.username = "";
  parsed.password = "";
  parsed.search = "";
  parsed.hash = "";
  const origin = parsed.toString().replace(/\/+$/, "");
  const query = `${location(directory)}${token ? `&auth_token=${encodeURIComponent(token)}` : ""}`;
  return `${origin}/api/fs/read/${encodeFilePath(path)}?${query}`;
}
