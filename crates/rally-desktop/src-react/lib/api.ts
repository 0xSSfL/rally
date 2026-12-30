/**
 * Small, strict-typed client for rally's HTTP API.
 *
 * The webview never talks to the outside world directly: every call goes to
 * the local `rally serve` instance whose address is supplied by Tauri. When
 * running in a plain browser (Vite preview) we fall back to the dev address.
 * Helpers degrade to safe empty values so a missing/older server never takes
 * the UI down — but failures are not silent: every outcome is recorded in
 * the connection store (lib/connection.ts), which drives the root banner
 * that separates "server unreachable" from a genuinely empty result.
 */
import { invoke } from "@tauri-apps/api/core";

import type { PromptFileInput } from "./attachments";
import { connectionStore, isUnreachableStatus } from "./connection";
import {
  parseCustomModelTestResult,
  parseCustomProviders,
  type CustomModelSavePayload,
  type CustomModelTestPayload,
  type CustomModelTestResult,
  type CustomProvider,
  type CustomProviderAccountSavePayload,
} from "./customModels";
import {
  parseIntegrations,
  parseOAuthAttempt,
  parseOAuthAttemptStatus,
  parseProviderCatalog,
  type CatalogProvider,
  type Integration,
  type OAuthAttempt,
  type OAuthAttemptStatus,
} from "./providerCatalog";
import { threadSessions } from "./sessionPrefs";
import {
  looksLikeExtensions,
  normalizeExtensions,
  type ExtensionAction,
  type ExtensionKind,
  type ExtensionsInfo,
} from "./skillsPlugins";

export type {
  ExtensionAction,
  ExtensionKind,
  ExtensionPolicy,
  ExtensionsInfo,
} from "./skillsPlugins";
import {
  validateSchedulerInput,
  type SchedulerAutomation,
  type SchedulerHistoryEntry,
  type SchedulerInput,
  type SchedulerList,
} from "./scheduler";

export type {
  SchedulerAction,
  SchedulerAutomation,
  SchedulerDirectory,
  SchedulerHistoryEntry,
  SchedulerInput,
  SchedulerList,
  SchedulerTrigger,
} from "./scheduler";

export type { PromptFileInput } from "./attachments";
export { connectionStore, isUnreachableStatus } from "./connection";
export type { ConnectionState, ConnectionStatus } from "./connection";

const FALLBACK_SERVER_URL = "http://127.0.0.1:4096";

// ---------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------

export interface ModelRef {
  id: string;
  providerID: string;
  variant?: string;
}

export interface SessionTime {
  created: number;
  updated: number;
  busy?: number;
  idle?: number;
}

export interface SessionInfo {
  id: string;
  title?: string;
  projectID?: string;
  parentID?: string | null;
  agent?: string;
  model?: ModelRef | null;
  time: SessionTime;
  location?: { directory?: string };
  cost?: number;
  /** Terminal outcome when the server reports one (e.g. "completed"). */
  outcome?: string;
  metadata?: { agentName?: string; [key: string]: unknown };
  [key: string]: unknown;
}

/** One entry of a completed/error tool part's `content`. */
export interface ToolContentInfo {
  type: string;
  text?: string;
  uri?: string;
  mime?: string;
  name?: string;
  [key: string]: unknown;
}

/**
 * State of a tool part. `status` is exactly
 * `streaming | running | completed | error`; while streaming, `input` is the
 * raw (partial) JSON string, afterwards it is the parsed object. There are
 * no title/output/tool fields — output lives in `content`, failures in
 * `error`, and tool-specific extras in the open `metadata` map. See
 * lib/toolpart.ts for normalization.
 */
export interface ToolStateInfo {
  status?: string;
  input?: Record<string, unknown> | string;
  content?: ToolContentInfo[];
  metadata?: Record<string, unknown>;
  error?: { type?: string; message?: string; status?: number | string };
  [key: string]: unknown;
}

/** One content part of a message, in stream order. */
export interface MessagePartInfo {
  type: string;
  /** Text/reasoning body. */
  text?: string;
  /** Tool parts: call id, tool name, state and timing. */
  id?: string;
  name?: string;
  executed?: boolean;
  state?: ToolStateInfo;
  time?: { created?: number; ran?: number; completed?: number };
  [key: string]: unknown;
}

/**
 * One file stored on a user message. Bytes arrive inline as base64
 * `data` (with `mime`), or — when the server keeps them in its blob
 * store — as a `media:<hash>` `uri` to resolve through
 * `GET /api/experimental/media/{hash}`; see `storedFileImageSrc` in
 * lib/attachments.ts. `source` records where the file came from
 * (`{type: "inline"}` or `{type: "uri", uri}`).
 */
export interface StoredFileAttachment {
  data?: string;
  mime?: string;
  uri?: string;
  name?: string;
  description?: string;
  source?: { type: string; uri?: string };
  mention?: { start: number; end: number; text: string };
}

/** Token usage of one assistant step, as reported by the provider. */
export interface MessageTokens {
  input?: number;
  output?: number;
  reasoning?: number;
  cache?: { read?: number; write?: number };
}

export interface MessageInfo {
  id: string;
  /** `user | assistant | synthetic | idle | compaction | …`; synthetic carries subagent results. */
  type: string;
  text?: string;
  agent?: string;
  model?: string | ModelRef;
  content?: MessagePartInfo[];
  /** Files attached to a user message, in attach order. */
  files?: StoredFileAttachment[];
  /** Synthetic subagent results: `{ source, childID, agent, state }`. */
  metadata?: Record<string, unknown>;
  /**
   * Step timing (epoch ms). Assistant steps carry `firstToken` (first
   * streamed output token) and `streamed` (response body fully streamed)
   * once known; `completed` lands when the step finishes. See
   * lib/turnMetrics.ts for how a turn aggregates these.
   */
  time?: { created?: number; firstToken?: number; streamed?: number; completed?: number };
  /** Assistant steps: provider-reported cost in USD, when known. */
  cost?: number;
  /** Assistant steps: provider-reported token usage, when known. */
  tokens?: MessageTokens;
  /** Assistant steps: finish reason (`stop`, `tool-calls`, …). */
  finish?: string;
  [key: string]: unknown;
}

/**
 * One pending input row from `GET /api/session/{id}/inbox`. The server sends an
 * untagged union (`user`, `synthetic`, `compaction`, `move`); only the fields the
 * UI relies on are typed, the rest stays open.
 */
export interface SessionInboxItem {
  id: string;
  type?: string;
  delivery?: string;
  /** Some payloads carry the prompt text at the top level. */
  text?: string;
  payload?: { text?: string; [key: string]: unknown };
  [key: string]: unknown;
}

/** Prompt-ish text of an inbox row, or undefined for control items. */
export function inboxItemText(item: SessionInboxItem): string | undefined {
  const raw =
    typeof item.text === "string"
      ? item.text
      : item.payload !== undefined && typeof item.payload.text === "string"
        ? item.payload.text
        : undefined;
  const text = raw?.trim();
  return text !== undefined && text.length > 0 ? text : undefined;
}

export interface AgentInfo {
  id: string;
  name?: string;
  description?: string;
  model?: ModelRef;
  [key: string]: unknown;
}

export interface ModelInfo {
  id: string;
  modelID?: string;
  providerID?: string;
  name?: string;
  contextLength?: number;
  limit?: { context?: number; input?: number; output?: number };
  /** Modalities the model takes/produces (e.g. input: ["text", "image", "pdf"]). */
  capabilities?: { input?: string[]; output?: string[]; tools?: boolean };
  /**
   * Reasoning-effort variants the catalog offers for this model, in catalog
   * order (e.g. `[{id:"low"},{id:"high"},{id:"max"}]`). The chosen id rides
   * on `ModelRef.variant`; absent/empty means Default only. See
   * lib/modelVariants.ts — never invent efforts the catalog did not offer.
   */
  variants?: { id: string }[];
  [key: string]: unknown;
}

export interface ProviderInfo {
  id: string;
  name?: string;
  [key: string]: unknown;
}

export interface ProjectInfo {
  id: string;
  name?: string;
  /** Full folder path. The server calls this `canonical`. */
  worktree?: string;
  canonical?: string;
  vcs?: string;
  time?: { created?: number; updated?: number; active?: number; archived?: number };
  /** `POST /api/rally/project` outcome flags (absent on list rows). */
  alreadyExists?: boolean;
  directoryExisted?: boolean;
  createdDirectory?: boolean;
  /** Folder that was asked for; can differ from `canonical` (subfolder, second clone). */
  directory?: string;
  [key: string]: unknown;
}

/** Last path segment, so `/home/me/Work/rally` reads as `rally`. */
export function projectName(path: string | undefined): string | undefined {
  if (!path) return undefined;
  const trimmed = path.replace(/[\\/]+$/, "");
  return trimmed.split(/[\\/]/).pop() || trimmed;
}

/** The server sends `canonical`; every component reads `worktree`, and the
 *  display name is derived from the folder when the server omits one. */
export function normalizeProject(project: ProjectInfo): ProjectInfo {
  const canonical = typeof project.canonical === "string" ? project.canonical : undefined;
  const worktree = project.worktree ?? canonical;
  return {
    ...project,
    ...(worktree ? { worktree } : {}),
    ...(canonical ? { canonical } : worktree ? { canonical: worktree } : {}),
    ...(project.name || !worktree ? {} : { name: projectName(worktree) }),
  };
}

/**
 * Identity of a folder path for de-duplication: trailing separators ignored.
 * Case is folded only for Windows-shaped paths (`C:\…`, UNC), where the
 * filesystem is case-insensitive; `/home/me/App` and `/home/me/app` are
 * different folders on Linux and must not merge.
 */
export function projectPathKey(path: string): string {
  const trimmed = path.trim().replace(/[\\/]+$/, "");
  const windowsShaped = /^[a-zA-Z]:[\\/]/.test(trimmed) || trimmed.startsWith("\\\\");
  return windowsShaped ? trimmed.toLowerCase() : trimmed;
}

/** Absolute on POSIX (`/…`), Windows (`C:\…`, `C:/…`) or UNC (`\\host\share`). */
export function isAbsolutePath(path: string): boolean {
  const value = path.trim();
  return value.startsWith("/") || /^[a-zA-Z]:[\\/]/.test(value) || value.startsWith("\\\\");
}

/**
 * One row per folder. The same canonical directory can appear twice when a
 * project's identity changed (a fresh `git init` folder later gaining a
 * remote/root commit), and a legacy local entry can shadow a server row.
 * Server rows beat local ones; among server rows the shared `global`
 * identity loses to a real one, then the most recently updated wins. The
 * surviving row keeps the first-seen position so lists do not reshuffle.
 */
export function dedupeProjects(projects: ProjectInfo[]): ProjectInfo[] {
  const rank = (project: ProjectInfo): number => {
    const local = (project as LocalProject).local === true;
    return (local ? 0 : 2) + (project.id === "global" ? 0 : 1);
  };
  const byKey = new Map<string, { project: ProjectInfo; index: number }>();
  projects.forEach((raw, index) => {
    const project = normalizeProject(raw);
    const key = projectPathKey(project.worktree ?? project.canonical ?? project.id);
    const existing = byKey.get(key);
    if (!existing) {
      byKey.set(key, { project, index });
      return;
    }
    const better =
      rank(project) > rank(existing.project) ||
      (rank(project) === rank(existing.project) &&
        (project.time?.updated ?? 0) > (existing.project.time?.updated ?? 0));
    if (better) byKey.set(key, { project, index: existing.index });
  });
  return [...byKey.values()].sort((a, b) => a.index - b.index).map((entry) => entry.project);
}

export interface McpInfo {
  name: string;
  status?: string;
  [key: string]: unknown;
}

/** One row of `GET /api/skill`. */
export interface SkillInfo {
  id?: string;
  name: string;
  description?: string;
  /** True when the agent may load the skill on its own initiative. */
  autoinvoke?: boolean;
  /** SKILL.md location (folder/file path, or https URL for remote skills). */
  path?: string;
  /** Full SKILL.md text, shown by Settings → Skills → View SKILL.md. */
  content?: string;
  source?: unknown;
  [key: string]: unknown;
}

/** Generated `Plugin.Source`: builtin | package | local | sdk. */
export interface PluginSourceInfo {
  type: string;
  /** npm package spec (package source). */
  target?: string;
  version?: string;
  outdated?: boolean;
  updating?: boolean;
  /** Filesystem path (local source). */
  path?: string;
  [key: string]: unknown;
}

/** Generated `Plugin.State`: `{status:"active"}` / `{status:"failed",error}`. */
export interface PluginStateInfo {
  status?: string;
  type?: string;
  error?: string;
  ref?: string;
  [key: string]: unknown;
}

/** One row of `GET /api/plugin` (generated `Plugin.Info`). */
export interface PluginInfo {
  id?: string;
  name?: string;
  description?: string;
  source: PluginSourceInfo;
  features?: {
    server?: boolean;
    tui?: boolean;
    rpc?: boolean;
    gui?: boolean;
    [key: string]: unknown;
  };
  state?: PluginStateInfo;
  [key: string]: unknown;
}

/** One row of `GET /api/command` (generated `Command.Info`). */
export interface CommandInfo {
  name: string;
  description?: string;
  [key: string]: unknown;
}

export interface PermissionInfo {
  id: string;
  sessionID?: string;
  action?: string;
  resources?: string[];
  [key: string]: unknown;
}

/**
 * Rally's own identity block on `GET /api/info`, beside the
 * upstream-compatible fields. Absent on services that predate the
 * handshake — that absence is exactly how the GUI detects an old
 * background service (see lib/serviceVersion.ts).
 */
export interface RallyServiceInfo {
  /** Rally build, e.g. `0.3.0+abc1234`; absent on unstamped dev builds. */
  build?: string;
  /** Upstream-compatible version the service reports as `version`. */
  version?: string;
  /** Handshake protocol revision; bumped when required fields change. */
  handshake?: number;
  /** Feature capabilities this service build provides. */
  capabilities?: string[];
}

export interface ServerInfo {
  version?: string;
  hostname?: string | null;
  pid?: number;
  urls?: string[];
  capabilities?: { persistentPty?: boolean | null };
  rally?: RallyServiceInfo;
  [key: string]: unknown;
}

export interface MachineInfo {
  id: string;
  name?: string;
  host?: string;
  [key: string]: unknown;
}

/**
 * One environment (`GET /api/rally/environments`).
 *
 * The split that matters: this PC is the **control** machine — Rally
 * config, providers and credentials live here and never move. An
 * environment is only where work happens: workspace files, sessions and
 * execution live on that machine's rally server. `local` means the
 * workspace is on the control machine itself.
 */
export type EnvironmentKind = "local" | "ssh" | "url" | "relay";
export type EnvironmentStatus = "connected" | "available" | "offline" | "unknown";

export interface EnvironmentInfo {
  id: string;
  name: string;
  kind: EnvironmentKind;
  status: EnvironmentStatus;
  /** Human-readable address/state line from the server. */
  detail?: string;
  /** A rally server already listening here (kind "url" only). */
  url?: string;
  /** SSH alias/host (kind "ssh" only). */
  ssh?: string;
  harnesses?: string[];
}

export interface EnvironmentInput {
  name: string;
  ssh?: string;
  url?: string;
  /** Write-only: stored in machines.json on the control machine, never returned. */
  password?: string;
}

export interface EnvironmentTest {
  ok: boolean;
  /** False when no check ran (SSH) — `ok` is then false without claiming failure. */
  tested: boolean;
  message: string;
}

export interface EnvironmentCreateResult {
  environment: EnvironmentInfo;
  test: EnvironmentTest;
}

/**
 * Client-side mirror of the server's environment validation, so the form
 * can flag the field before a round trip. The server re-validates
 * everything; its message wins when they disagree.
 */
export function validateEnvironmentInput(input: EnvironmentInput): string | null {
  const name = input.name.trim();
  if (!name) return "Give the environment a name.";
  if (name.length > 100) return "Environment name must be at most 100 characters.";
  if (name.toLowerCase() === "local")
    return "“Local” is reserved for this computer; choose another name.";
  if (/[/\\]/.test(name)) return "Environment name must not contain slashes.";
  const ssh = input.ssh?.trim();
  const url = input.url?.trim();
  if (ssh && url) return "Give either an SSH host or a server URL, not both.";
  if (!ssh && !url) return "Give an SSH host or a server URL for this environment.";
  if (ssh) {
    if (input.password?.trim())
      return "A password only applies to a server URL, not an SSH host.";
    if (ssh.startsWith("-") || !/^[A-Za-z0-9._@:\-[\]]+$/.test(ssh))
      return `SSH host “${ssh}” is not a valid host or ~/.ssh/config alias.`;
  }
  if (url) {
    let parsed: URL;
    try {
      parsed = new URL(url);
    } catch {
      return `Server URL “${url}” is not a valid URL.`;
    }
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:")
      return "Server URL must start with http:// or https://.";
    if (!parsed.hostname)
      return "Server URL must include a host, e.g. http://10.0.0.4:4096.";
    if (parsed.username || parsed.password)
      return "Put the password in the password field, not inside the server URL.";
  }
  return null;
}

/** One row of `GET /api/fs/find` or `GET /api/fs/list`. */
export interface FileSystemEntry {
  path: string;
  type: "file" | "directory" | string;
}

// ---------------------------------------------------------------------------
// Connection
// ---------------------------------------------------------------------------

let urlPromise: Promise<string> | undefined;

/**
 * Base URL of the local server. The Rust shell exposes this through the
 * `server_url` command; in a browser preview `invoke` rejects and we use the
 * well-known dev address instead.
 */
export function getServerUrl(): Promise<string> {
  if (!urlPromise) {
    urlPromise = (async () => {
      try {
        const value = await invoke<string>("server_url");
        if (typeof value === "string" && value.trim().length > 0) {
          return value.trim().replace(/\/+$/, "");
        }
      } catch {
        // Not running inside Tauri (or the command is not ready yet).
      }
      return FALLBACK_SERVER_URL;
    })();
  }
  return urlPromise;
}

/** Forget a cached address (used by the "Reconnect" action). */
export function resetServerUrl(): void {
  urlPromise = undefined;
  connectionPromise = undefined;
  resolvedConnection = undefined;
}

function base64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary);
}

interface Connection {
  origin: string;
  headers: Record<string, string>;
  /**
   * `auth_token` for EventSource, which cannot set headers. The server expects
   * Base64("user:password") here — a raw password is rejected with 401.
   */
  token: string | null;
}

let connectionPromise: Promise<Connection> | undefined;

/** Last resolved connection, for synchronous URL building (media links). */
let resolvedConnection: Connection | undefined;

function connection(): Promise<Connection> {
  if (!connectionPromise) {
    connectionPromise = getServerUrl().then((raw) => {
      const parsed = new URL(raw);
      const username = decodeURIComponent(parsed.username) || "opencode";
      const password = decodeURIComponent(parsed.password);
      const basic = base64(`${username}:${password}`);
      const token =
        parsed.searchParams.get("authToken") ??
        parsed.searchParams.get("token") ??
        (password.length > 0 ? basic : null);

      const headers: Record<string, string> = {
        "Content-Type": "application/json",
        Accept: "application/json",
      };
      if (parsed.username.length > 0 || password.length > 0) {
        headers.Authorization = `Basic ${basic}`;
      }

      // Strip credentials and query strings: browsers refuse to send URL
      // credentials with fetch(), and the token is added per request instead.
      parsed.username = "";
      parsed.password = "";
      parsed.search = "";
      parsed.hash = "";
      resolvedConnection = {
        origin: parsed.toString().replace(/\/+$/, ""),
        headers,
        token,
      };
      return resolvedConnection;
    });
  }
  return connectionPromise;
}

/**
 * URL of a stored media blob (`GET /api/experimental/media/{hash}`), for
 * `<img>` sources that cannot set headers — the auth token rides in the
 * query string, exactly as in {@link eventSourceUrl}. Synchronous: once
 * any request has resolved the connection (always true by the time a
 * transcript renders) the absolute URL is returned; before that, the
 * bare path, while resolution is kicked off for the next render.
 */
export function mediaUrl(hash: string): string {
  const path = `/api/experimental/media/${encodeURIComponent(hash)}`;
  if (!resolvedConnection) {
    void connection().catch(() => undefined);
    return path;
  }
  const query = resolvedConnection.token
    ? `?auth_token=${encodeURIComponent(resolvedConnection.token)}`
    : "";
  return `${resolvedConnection.origin}${path}${query}`;
}

/** Human-safe server URL: credentials replaced with bullets. */
export async function displayServerUrl(): Promise<string> {
  const url = new URL(await getServerUrl());
  const credentials = url.username || url.password ? `${url.username}:${url.password}@` : "";
  return url.toString().replace(credentials, credentials ? "••••@" : "").replace(/\/$/, "");
}

/** URL for live updates. Never poll; EventSource only. */
export async function eventSourceUrl(): Promise<string> {
  const conn = await connection();
  const query = conn.token ? `?auth_token=${encodeURIComponent(conn.token)}` : "";
  return `${conn.origin}/api/event${query}`;
}

// ---------------------------------------------------------------------------
// Request plumbing
// ---------------------------------------------------------------------------

export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
    /** Worktree remove refused: retry with force after user confirms. */
    readonly forceRequired?: boolean,
  ) {
    super(message);
    this.name = "ApiError";
  }
}

/**
 * The message to show a person for a failed request: the server's own
 * `{_tag, message}` text when it sent one (api() puts it on ApiError),
 * never a bare status or "[object Object]".
 */
export function errorMessage(cause: unknown): string {
  if (cause instanceof Error && cause.message.trim().length > 0) return cause.message;
  if (cause !== null && typeof cause === "object") {
    const message = (cause as Record<string, unknown>).message;
    if (typeof message === "string" && message.trim().length > 0) return message;
  }
  return String(cause);
}

export interface ApiInit {
  method?: "GET" | "POST" | "PATCH" | "PUT" | "DELETE";
  body?: unknown;
  signal?: AbortSignal;
  /** Skip `{ data }` / `{ location, data }` unwrapping. */
  raw?: boolean;
}

function unwrap<T>(payload: unknown): T {
  if (payload !== null && typeof payload === "object" && !Array.isArray(payload)) {
    const record: Record<string, unknown> | null = payload as Record<string, unknown>;
    if ("data" in record) return (record.data ?? undefined) as T;
  }
  return payload as T;
}

/** True when a rejection is the caller cancelling, not the server failing. */
export function isAbortError(cause: unknown): boolean {
  return (
    cause !== null &&
    typeof cause === "object" &&
    "name" in cause &&
    (cause as { name?: unknown }).name === "AbortError"
  );
}

/**
 * Perform a request against `${base}/api${path}` and unwrap the envelope.
 *
 * Every outcome feeds the connection store: a transport failure marks the
 * server offline (root banner), any HTTP response marks it reachable, and
 * an HTTP error status is kept as `lastError` without claiming the server
 * is down. Caller aborts record nothing.
 */
export async function api<T>(path: string, init: ApiInit = {}): Promise<T> {
  let conn: Connection;
  try {
    conn = await connection();
  } catch (cause) {
    const error = new ApiError(`Cannot reach rally server: ${String(cause)}`, 0);
    connectionStore.markOffline(error.message);
    throw error;
  }
  const suffix = conn.token
    ? `${path.includes("?") ? "&" : "?"}auth_token=${encodeURIComponent(conn.token)}`
    : "";
  let response: Response;
  try {
    response = await fetch(`${conn.origin}/api${path}${suffix}`, {
      method: init.method ?? "GET",
      headers: conn.headers,
      body: init.body === undefined ? undefined : JSON.stringify(init.body),
      signal: init.signal,
    });
  } catch (cause) {
    if (isAbortError(cause) || init.signal?.aborted) {
      throw new ApiError("Request aborted", 0);
    }
    const error = new ApiError(`Cannot reach rally server: ${String(cause)}`, 0);
    connectionStore.markOffline(error.message);
    throw error;
  }

  if (response.status === 204) {
    connectionStore.markOnline();
    return undefined as T;
  }

  let text: string;
  try {
    text = await response.text();
  } catch (cause) {
    if (isAbortError(cause) || init.signal?.aborted) {
      throw new ApiError("Request aborted", 0);
    }
    // The connection dropped mid-body: as unreachable as a refused fetch.
    const error = new ApiError(`Cannot reach rally server: ${String(cause)}`, 0);
    connectionStore.markOffline(error.message);
    throw error;
  }
  let payload: unknown = null;
  if (text.length > 0) {
    try {
      payload = JSON.parse(text) as unknown;
    } catch {
      payload = text;
    }
  }

  if (!response.ok) {
    const record: Record<string, unknown> | null =
      payload !== null && typeof payload === "object" ? (payload as Record<string, unknown>) : null;
    // Tagged errors nest the message: {name:"WorktreeError",data:{message,forceRequired}}
    const nested =
      record?.data !== null && typeof record?.data === "object"
        ? (record.data as Record<string, unknown>)
        : null;
    const detail = record
      ? (record.message ?? nested?.message ?? record.error ?? response.statusText)
      : payload;
    const error = new ApiError(
      String(detail ?? response.statusText),
      response.status,
      nested?.forceRequired === true ? true : undefined,
    );
    // The server answered, so it is reachable; keep the failure visible in
    // the store without raising the offline banner.
    connectionStore.markRequestError(error.message);
    throw error;
  }

  connectionStore.markOnline();
  return init.raw ? (payload as T) : unwrap<T>(payload);
}

/**
 * Hand back a usable default on failure so callers keep working. The
 * failure itself is NOT swallowed: `api()` has already recorded it in the
 * connection store, so the UI can show "unreachable" instead of rendering
 * the fallback as a genuinely empty result.
 */
async function safe<T>(path: string, fallback: T, init?: ApiInit): Promise<T> {
  try {
    return await api<T>(path, init);
  } catch {
    return fallback;
  }
}

let probePromise: Promise<boolean> | undefined;

/**
 * Probe reachability via `GET /api/info`. Resolves true when the server
 * answered at all — even an HTTP error (older server, no `/info`) proves
 * reachability — and false only on a transport failure. The outcome is
 * recorded in the connection store by `api()`. Concurrent probes share one
 * request.
 */
export function probeConnection(): Promise<boolean> {
  if (!probePromise) {
    probePromise = (async () => {
      try {
        await api<unknown>("/info");
        return true;
      } catch (cause) {
        return cause instanceof ApiError && !isUnreachableStatus(cause.status);
      }
    })().finally(() => {
      probePromise = undefined;
    });
  }
  return probePromise;
}

/**
 * The banner's Retry: forget the cached server address first (a restarted
 * server may be on a new port, re-supplied by Tauri), then re-probe.
 */
export function retryConnection(): Promise<boolean> {
  resetServerUrl();
  return probeConnection();
}

function asArray<T>(value: unknown): T[] {
  return Array.isArray(value) ? (value as T[]) : [];
}

// ---------------------------------------------------------------------------
// Helpers used by the UI
// ---------------------------------------------------------------------------

/** `GET /api/session` — `{ data: SessionInfo[], cursor }` or bare array. */
export function listSessions(): Promise<SessionInfo[]> {
  // Terminals are PTYs (`/api/pty`), never threads: filter at this boundary
  // so sidebar, Search, tiles and counts can never list one.
  return safe<unknown>("/session?limit=100&order=desc", []).then((page) =>
    threadSessions(asArray<SessionInfo>(page)),
  );
}

/**
 * `GET /api/session/{id}/message` — the newest 200 messages, oldest first.
 *
 * Fetched `order=desc` from the tail and reversed: `order=asc&limit=200`
 * pinned the transcript to the *oldest* 200 messages, so long threads never
 * showed new turns. Unlike most helpers this one **throws** on failure
 * instead of degrading to `[]`, so a failed refresh cannot wipe a transcript
 * that is already on screen (see useRemote's preserve-on-error).
 */
export async function listMessages(id: string): Promise<MessageInfo[]> {
  const page = await api<unknown>(
    `/session/${encodeURIComponent(id)}/message?order=desc&limit=200`,
  );
  return asArray<MessageInfo>(page).reverse();
}

/**
 * Every message in a session, oldest first — for export, where the
 * transcript's newest-200 page would silently truncate long threads.
 * Pages `order=asc` through the server cursor (`cursor.next`, raw
 * envelope) until a short page, a missing/repeated cursor, or a safety
 * bound of 100 pages (20,000 messages). Throws on failure like
 * `listMessages`, so export can fall back to the loaded transcript.
 */
export async function listAllMessages(id: string): Promise<MessageInfo[]> {
  const all: MessageInfo[] = [];
  const seen = new Set<string>();
  let cursor: string | null = null;
  for (let page = 0; page < 100; page++) {
    const query: string = cursor
      ? `cursor=${encodeURIComponent(cursor)}&limit=200`
      : "order=asc&limit=200";
    const payload: unknown = await api<unknown>(
      `/session/${encodeURIComponent(id)}/message?${query}`,
      { raw: true },
    );
    const record: Record<string, unknown> | null =
      payload !== null && typeof payload === "object" && !Array.isArray(payload)
        ? (payload as Record<string, unknown>)
        : null;
    const items = asArray<MessageInfo>(record ? record.data : payload);
    for (const item of items) {
      if (item && typeof item.id === "string") {
        if (seen.has(item.id)) continue;
        seen.add(item.id);
      }
      all.push(item);
    }
    const next: unknown =
      record?.cursor !== null && typeof record?.cursor === "object"
        ? (record.cursor as Record<string, unknown>).next
        : null;
    if (items.length < 200 || typeof next !== "string" || next === cursor) break;
    cursor = next;
  }
  return all;
}

/**
 * `GET /api/session?parentID=<id>` — child (subagent) sessions of a thread.
 * Null on failure, so callers can show an honest "status unknown" instead of
 * mistaking a failed lookup for "no children".
 */
export async function listChildSessions(parentID: string): Promise<SessionInfo[] | null> {
  try {
    const page = await api<unknown>(
      `/session?parentID=${encodeURIComponent(parentID)}&limit=100`,
    );
    return threadSessions(asArray<SessionInfo>(page));
  } catch {
    return null;
  }
}

/**
 * `GET /api/session/active` — `{ data: { [sessionID]: { type: "running" } } }`
 * (unwrapped by `api`). Null on failure: unknown is not "nothing running".
 */
export async function listActiveSessions(): Promise<Record<
  string,
  { type?: string }
> | null> {
  try {
    const active = await api<unknown>("/session/active");
    if (active !== null && typeof active === "object" && !Array.isArray(active)) {
      return active as Record<string, { type?: string }>;
    }
    return {};
  } catch {
    return null;
  }
}

/** `GET /api/agent` */
export function listAgents(): Promise<AgentInfo[]> {
  return safe<unknown>("/agent", []).then(asArray<AgentInfo>);
}

/** `GET /api/model` */
export function listModels(): Promise<ModelInfo[]> {
  return safe<unknown>("/model", []).then(asArray<ModelInfo>);
}

/**
 * `GET /api/project` — bare array of project rows.
 *
 * Unlike most list helpers this **throws** on failure: "the server did not
 * answer" must never render as "you have no projects". Callers that can
 * degrade catch it and say so (the connection store also records it).
 */
export async function listProjects(): Promise<ProjectInfo[]> {
  const projects = asArray<ProjectInfo>(await api<unknown>("/project"));
  return dedupeProjects(projects);
}

/**
 * `GET /api/fs/find` — files matching `query`, resolved against `directory`
 * (the server's location) when given. A missing route, an unknown location or
 * an unreachable server yields no rows so the `@` menu keeps its other sources.
 */
export async function findFiles(
  query: string,
  directory?: string,
  limit = 20,
): Promise<FileSystemEntry[]> {
  try {
    const location = directory ? `&location[directory]=${encodeURIComponent(directory)}` : "";
    const entries = await api<FileSystemEntry[]>(
      `/fs/find?query=${encodeURIComponent(query)}&type=file&limit=${limit}${location}`,
    );
    return Array.isArray(entries) ? entries : [];
  } catch {
    return [];
  }
}

export type ProjectMode = "existing" | "create";

export interface NewProject {
  /** Display name to persist; omitted keeps any name the project already has. */
  name?: string;
  /** Absolute folder path on the server's machine. */
  path: string;
  mode: ProjectMode;
  /** Run `git init` in the folder (only ever when explicitly requested). */
  gitInit?: boolean;
  /** Clone this repository into `path` (create mode only; https/ssh/git URLs). */
  gitUrl?: string;
}

/**
 * Client-side mirror of the server's project validation, so a form can flag
 * the field before a round trip. The server re-validates everything; its
 * message wins when they disagree. Returns the first problem, or null.
 */
export function validateProjectInput(input: NewProject): string | null {
  const path = input.path.trim();
  if (!path) return "Enter the full path to the project folder.";
  if (!isAbsolutePath(path)) {
    return `Project path must be an absolute path (starting with /), not “${path}”.`;
  }
  if (input.name !== undefined && input.name.trim().length > 200) {
    return "Project name must be at most 200 characters.";
  }
  const gitUrl = input.gitUrl?.trim();
  if (gitUrl) {
    if (input.mode === "existing") {
      return "A git URL clones into a new folder; clear it to open the existing folder.";
    }
    if (!/^(https|ssh|git):\/\//.test(gitUrl) || /\s/.test(gitUrl)) {
      return "Git URL must be an https://, ssh:// or git:// URL (scp-like git@host:path is not accepted; write ssh://git@host/path).";
    }
  }
  return null;
}

/**
 * Native folder picker (tauri-plugin-dialog, registered in the desktop
 * shell with the `dialog:allow-open` capability). Returns the chosen
 * folder, or null when the user cancelled or no picker exists (plain
 * browser preview) — the absolute-path input always remains available.
 */
export async function pickFolder(title = "Choose a project folder"): Promise<string | null> {
  try {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const result = await open({ directory: true, multiple: false, title });
    return typeof result === "string" && result.length > 0 ? result : null;
  } catch {
    return null;
  }
}

/**
 * `POST /api/rally/project` — open, create or clone a project folder and
 * persist it (name included) on the server. There is deliberately **no**
 * localStorage fallback: a failure (relative path, missing folder, clone
 * error, unreachable server) throws `ApiError` with the server's message
 * so the form can show it instead of silently saving a phantom project.
 */
export async function createProject(project: NewProject): Promise<ProjectInfo> {
  const problem = validateProjectInput(project);
  if (problem) throw new ApiError(problem, 400);
  const body: Record<string, unknown> = { path: project.path.trim(), mode: project.mode };
  if (project.name?.trim()) body.name = project.name.trim();
  if (project.gitInit) body.gitInit = true;
  if (project.gitUrl?.trim()) body.gitUrl = project.gitUrl.trim();
  const created = await api<ProjectInfo>("/rally/project", { method: "POST", body });
  if (!created || typeof created.id !== "string" || !(created.canonical ?? created.worktree)) {
    throw new ApiError("The server answered without a project; nothing was saved.", 500);
  }
  return normalizeProject(created);
}

/**
 * `DELETE /api/rally/project/{id}` — delete the project, its worktree rows
 * and every root thread it owns (subagent children cascade). Files on disk
 * are never touched. `excludeFolders` names GUI-local-only project folders
 * (no server row): threads inside them belong to that local project, so
 * the backend must not delete them with this one — without the list, a
 * local project nested inside the target would lose threads the confirm
 * dialog counted under the local project. Throws `ApiError` with the
 * server's message: `400` for the shared `global` project, `404` for an
 * unknown id, `409` when a thread appeared under the project during
 * deletion (nothing else was removed; retry), `501` on a server too old
 * to delete projects. Resolves the root-thread count the server deleted.
 */
export async function deleteProject(
  id: string,
  excludeFolders: string[] = [],
): Promise<{ deletedSessions: number }> {
  const outcome = await api<{ deletedSessions?: unknown }>(
    `/rally/project/${encodeURIComponent(id)}`,
    {
      method: "DELETE",
      ...(excludeFolders.length > 0 ? { body: { excludeFolders } } : {}),
    },
  );
  return {
    deletedSessions:
      typeof outcome?.deletedSessions === "number" ? outcome.deletedSessions : 0,
  };
}

/**
 * `DELETE /api/session/{id}` — delete one thread and its subagent children.
 * Throws on failure; there is no silent "probably deleted".
 */
export async function deleteSession(id: string): Promise<void> {
  await api<void>(`/session/${encodeURIComponent(id)}`, { method: "DELETE" });
}

/**
 * `POST /api/session/{id}/move` — move a thread to another project's folder.
 * The server queues the move on the session's inbox, so a running thread
 * lands in the new project at its next drain point and announces
 * `session.moved`; an idle one moves straight away. Throws on failure
 * (unknown session, missing folder) with the server's message.
 */
export async function moveSessionToProject(
  sessionId: string,
  directory: string,
): Promise<void> {
  await api<void>(`/session/${encodeURIComponent(sessionId)}/move`, {
    method: "POST",
    body: { directory },
  });
}

// ---------------------------------------------------------------------------
// Legacy locally-added projects
//
// Older GUI builds saved added projects in localStorage because the server
// had no create route. That fallback is gone — adding goes through
// `POST /api/rally/project` and failures surface — but entries already saved
// locally are still listed and removable, and opening one registers it with
// the server (migrate-on-open) and drops the local copy. Helpers are
// defensive: a hardened webview may deny storage.
// ---------------------------------------------------------------------------

const LOCAL_PROJECTS_KEY = "rally.local-projects";

export interface LocalProject extends ProjectInfo {
  id: string;
  name: string;
  worktree: string;
  local: true;
  git?: string;
}

function isLocalProject(value: unknown): value is LocalProject {
  if (value === null || typeof value !== "object") return false;
  const record = value as Record<string, unknown>;
  return (
    record.local === true &&
    typeof record.id === "string" &&
    typeof record.name === "string" &&
    typeof record.worktree === "string"
  );
}

/**
 * Read the legacy locally-added projects, ignoring anything malformed.
 * Duplicates by folder (the old dialog appended one per open) collapse to
 * the first entry, and the cleaned list is written back.
 */
export function listLocalProjects(): LocalProject[] {
  try {
    const raw = localStorage.getItem(LOCAL_PROJECTS_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const seen = new Set<string>();
    const projects = parsed.filter(isLocalProject).filter((project) => {
      const key = projectPathKey(project.worktree);
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    });
    if (projects.length !== parsed.length) persistLocalProjects(projects);
    return projects;
  } catch {
    return [];
  }
}

function persistLocalProjects(projects: LocalProject[]): void {
  try {
    localStorage.setItem(LOCAL_PROJECTS_KEY, JSON.stringify(projects));
  } catch {
    // Ignore quota / privacy-mode failures; the in-memory list still updates.
  }
}

/**
 * Persist a legacy local project entry. No current flow creates these —
 * adding a project registers it with the server — but the helper stays for
 * the stored shape, de-duplicated by folder so it can never append the
 * hidden duplicates the old dialog produced.
 */
export function addLocalProject(project: {
  name: string;
  path: string;
  git?: string;
}): LocalProject {
  const existing = listLocalProjects().find(
    (entry) => projectPathKey(entry.worktree) === projectPathKey(project.path),
  );
  if (existing) return existing;
  const created: LocalProject = {
    id: `local-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`,
    name: project.name,
    worktree: project.path,
    ...(project.git ? { git: project.git } : {}),
    local: true,
  };
  persistLocalProjects([...listLocalProjects(), created]);
  return created;
}

/** Remove a legacy locally-added project by id; removing the active one clears it. */
export function removeLocalProject(id: string): void {
  persistLocalProjects(listLocalProjects().filter((project) => project.id !== id));
  if (getActiveProjectId() === id) clearActiveProject();
}

/** Drop legacy local entries for folders the server now knows about. */
export function pruneLocalProjects(paths: Array<string | undefined>): void {
  const keys = new Set(
    paths.filter((path): path is string => Boolean(path)).map(projectPathKey),
  );
  if (keys.size === 0) return;
  const current = listLocalProjects();
  const kept = current.filter((project) => !keys.has(projectPathKey(project.worktree)));
  if (kept.length !== current.length) persistLocalProjects(kept);
}

// ---------------------------------------------------------------------------
// Project dialog / active project
//
// The shell owns the single "Add project" dialog, but the Projects page and the
// sidebar both need to open it and to learn when the project list changed. A
// tiny window-event bus keeps those pieces decoupled without adding a state
// library. Everything degrades to a no-op outside the browser.
// ---------------------------------------------------------------------------

export type ProjectDialogMode = "open" | "add" | "create";

export const OPEN_PROJECT_DIALOG_EVENT = "rally:open-project-dialog";
export const PROJECTS_CHANGED_EVENT = "rally:projects-changed";
const ACTIVE_PROJECT_KEY = "rally.active-project";
const ACTIVE_PROJECT_DIRECTORY_KEY = "rally.active-project-directory";

/** Open the shared project dialog, optionally selecting its initial tab. */
export function openProjectDialog(mode: ProjectDialogMode = "open"): void {
  window.dispatchEvent(new CustomEvent<ProjectDialogMode>(OPEN_PROJECT_DIALOG_EVENT, { detail: mode }));
}

/** Tell the sidebar, root layout and Projects page to re-read projects. */
export function announceProjectsChanged(): void {
  window.dispatchEvent(new Event(PROJECTS_CHANGED_EVENT));
}

export function getActiveProjectId(): string | null {
  try {
    return localStorage.getItem(ACTIVE_PROJECT_KEY);
  } catch {
    return null;
  }
}

/**
 * The folder the active project was opened at, remembered beside its id.
 * The server list alone cannot always answer this: a subfolder of a
 * repository and a second clone of a known remote share the project's
 * canonical directory, but sessions must scope to the folder actually
 * chosen. Only trusted while it belongs to the active id.
 */
export function getActiveProjectDirectorySnapshot(): string | undefined {
  try {
    const raw = localStorage.getItem(ACTIVE_PROJECT_DIRECTORY_KEY);
    if (!raw) return undefined;
    const parsed: unknown = JSON.parse(raw);
    if (parsed === null || typeof parsed !== "object") return undefined;
    const record: Record<string, unknown> | null = parsed as Record<string, unknown>;
    return record.id === getActiveProjectId() && typeof record.directory === "string"
      ? record.directory
      : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Make a project active. Pass its folder when known so session scoping is
 * exact; switching id without a folder forgets the previous snapshot
 * rather than scoping the new project to the old one's directory.
 */
export function setActiveProjectId(id: string, directory?: string): void {
  try {
    const previous = getActiveProjectId();
    localStorage.setItem(ACTIVE_PROJECT_KEY, id);
    if (directory) {
      localStorage.setItem(
        ACTIVE_PROJECT_DIRECTORY_KEY,
        JSON.stringify({ id, directory }),
      );
    } else if (previous !== id) {
      localStorage.removeItem(ACTIVE_PROJECT_DIRECTORY_KEY);
    }
  } catch {
    // Ignore quota / privacy-mode failures; the current session still updates.
  }
  announceProjectsChanged();
}

/** No active project: new threads then use the server's working directory. */
export function clearActiveProject(): void {
  try {
    localStorage.removeItem(ACTIVE_PROJECT_KEY);
    localStorage.removeItem(ACTIVE_PROJECT_DIRECTORY_KEY);
  } catch {
    // Ignore quota / privacy-mode failures.
  }
  announceProjectsChanged();
}

/**
 * Pure core of {@link activeProjectDirectory}, split out for tests: the
 * active id's own folder, never "the first project in the list".
 */
export function resolveActiveProjectDirectory(
  activeId: string | null,
  localProjects: ProjectInfo[],
  serverProjects: ProjectInfo[],
  snapshotDirectory?: string,
): string | undefined {
  if (!activeId) return undefined;
  const local = localProjects.find((project) => project.id === activeId);
  if (local?.worktree) return local.worktree;
  if (snapshotDirectory) return snapshotDirectory;
  const server = serverProjects.find((project) => project.id === activeId);
  return server?.directory ?? server?.worktree ?? server?.canonical;
}

/**
 * Directory of the active project, used to scope new sessions and
 * file-scoped requests. Undefined when no project is active — callers must
 * not substitute another project's folder. A server failure falls back to
 * the remembered snapshot instead of guessing.
 */
export async function activeProjectDirectory(): Promise<string | undefined> {
  const id = getActiveProjectId();
  if (!id) return undefined;
  const local = listLocalProjects();
  const snapshot = getActiveProjectDirectorySnapshot();
  const known = resolveActiveProjectDirectory(id, local, [], snapshot);
  if (known) return known;
  try {
    return resolveActiveProjectDirectory(id, local, await listProjects(), snapshot);
  } catch {
    return undefined;
  }
}

export type ProjectSaveResult = {
  source: "server";
  project: ProjectInfo;
};

/**
 * Add a project through the server (`POST /api/rally/project`). Failures
 * throw with the server's message — there is no silent local fallback.
 * On success any legacy local entry for the same folder is pruned, so the
 * project exists exactly once, on the server.
 */
export async function addProject(input: NewProject): Promise<ProjectSaveResult> {
  const project = await createProject(input);
  pruneLocalProjects([input.path, project.directory, project.canonical, project.worktree]);
  announceProjectsChanged();
  return { source: "server", project };
}

/**
 * Register a legacy local project with the server (migrate-on-open) and
 * return the server row. The local copy is pruned by {@link addProject};
 * a failure (folder gone, server down) throws and the local entry stays.
 */
export async function migrateLocalProject(local: LocalProject): Promise<ProjectInfo> {
  const { project } = await addProject({
    name: local.name,
    path: local.worktree,
    mode: "existing",
  });
  return project;
}

/**
 * Session location for the active project, migrating a legacy local entry
 * first so the thread is scoped to a folder the server has verified.
 * Undefined only when no project is active (the server then uses its own
 * working directory); throws when an active project exists but its folder
 * cannot be registered or resolved (stale id, server list unavailable),
 * rather than silently starting the thread in the server's working
 * directory while the UI claims it is in the active project.
 */
export async function activeProjectLocation(): Promise<{ directory: string } | undefined> {
  const id = getActiveProjectId();
  if (!id) return undefined;
  const local = listLocalProjects().find((project) => project.id === id);
  if (local) {
    const project = await migrateLocalProject(local);
    const directory = project.directory ?? project.worktree ?? local.worktree;
    setActiveProjectId(project.id, directory);
    return { directory };
  }
  const directory = await activeProjectDirectory();
  if (!directory) {
    throw new ApiError(
      "The active project's folder could not be found on the server, so the thread was not started. Open the project again (or clear it) and retry.",
      409,
    );
  }
  return { directory };
}

/** `GET /api/provider` */
export function listProviders(): Promise<ProviderInfo[]> {
  return safe<unknown>("/provider", []).then(asArray<ProviderInfo>);
}

// ---------------------------------------------------------------------------
// Custom providers/models (user-declared OpenAI-compatible endpoints).
// Types, validation and payload building live in lib/customModels.ts. The
// server never returns a saved API key — only `hasApiKey` — so nothing here
// can display one. Mutations throw on failure so the dialog can show the
// server's message inline instead of pretending the save worked.
// ---------------------------------------------------------------------------

export type {
  CustomModel,
  CustomModelSavePayload,
  CustomModelTestPayload,
  CustomModelTestResult,
  CustomProvider,
  CustomProviderAccountSavePayload,
  DiscoveredModel,
} from "./customModels";
export type {
  CatalogModel,
  CatalogProvider,
  Integration,
  IntegrationConnection,
  IntegrationMethod,
  MergedProvider,
  OAuthAttempt,
  OAuthAttemptStatus,
  ProviderAccount,
} from "./providerCatalog";

/** `GET /api/rally/custom-models` — saved custom providers and their models.
 *  Throws on failure (an unreachable server must not look like "none saved"
 *  in the Add model dialog); list views that can degrade catch it. */
export async function listCustomModels(): Promise<CustomProvider[]> {
  return parseCustomProviders(await api<unknown>("/rally/custom-models"));
}

/** `POST /api/rally/custom-models/test` — probe an endpoint (and optionally
 *  whether it serves `modelId`) without saving anything. */
export async function testCustomModel(
  payload: CustomModelTestPayload,
): Promise<CustomModelTestResult> {
  return parseCustomModelTestResult(
    await api<unknown>("/rally/custom-models/test", { method: "POST", body: payload }),
  );
}

/** `PUT /api/rally/custom-models` — create or update one custom model (and
 *  its provider). A payload without `apiKey` keeps the saved key. */
export function saveCustomModel(payload: CustomModelSavePayload): Promise<unknown> {
  return api<unknown>("/rally/custom-models", { method: "PUT", body: payload });
}

/** `POST /api/rally/custom-models/delete` — remove one custom model. */
export function deleteCustomModel(providerId: string, modelId: string): Promise<unknown> {
  return api<unknown>("/rally/custom-models/delete", {
    method: "POST",
    body: { providerId, modelId },
  });
}

/** `PUT /api/rally/custom-models` (batch form) — create or update one
 *  account provider entry with its whole model list. A payload without
 *  `apiKey` keeps the saved key; `baseUrl: ""` + `canonicalProviderId`
 *  inherits the catalog provider's base URL/package. */
export function saveCustomProviderAccount(
  payload: CustomProviderAccountSavePayload,
): Promise<unknown> {
  return api<unknown>("/rally/custom-models", { method: "PUT", body: payload });
}

/** `POST /api/rally/custom-models/delete-provider` — remove a whole custom
 *  provider/account entry, its models and its saved key. */
export function deleteCustomProvider(providerId: string): Promise<unknown> {
  return api<unknown>("/rally/custom-models/delete-provider", {
    method: "POST",
    body: { providerId },
  });
}

// ---------------------------------------------------------------------------
// Provider catalog + integrations (services, sign-in methods, accounts).
// Merge/selection logic lives in lib/providerCatalog.ts. Credential secrets
// never cross this boundary: connections carry only id/label/method, and a
// typed API key is sent once on connect/save and never read back.
// ---------------------------------------------------------------------------

/** `GET /api/rally/provider-catalog` — every connectable service with its
 *  default base URL, env names and catalog models. Throws on failure. */
export async function listProviderCatalog(): Promise<CatalogProvider[]> {
  return parseProviderCatalog(await api<unknown>("/rally/provider-catalog"));
}

/** `GET /api/integration` — sign-in methods and connected accounts per
 *  service. The first credential connection of a service is its active
 *  account. Throws on failure. */
export async function listIntegrations(): Promise<Integration[]> {
  return parseIntegrations(await api<unknown>("/integration"));
}

/** `POST /api/integration/{id}/connect/key` — connect an API-key account. */
export function connectIntegrationKey(
  integrationId: string,
  body: { key: string; label?: string },
): Promise<unknown> {
  return api<unknown>(`/integration/${encodeURIComponent(integrationId)}/connect/key`, {
    method: "POST",
    body,
  });
}

/** `POST /api/integration/{id}/connect/oauth` — start an OAuth sign-in;
 *  the attempt carries the URL/instructions to show the user. */
export async function startIntegrationOAuth(
  integrationId: string,
  body: { methodID: string; label?: string },
): Promise<OAuthAttempt> {
  return parseOAuthAttempt(
    await api<unknown>(`/integration/${encodeURIComponent(integrationId)}/connect/oauth`, {
      method: "POST",
      body,
    }),
  );
}

/** `GET /api/integration/{id}/connect/oauth/{attemptID}` — poll an attempt. */
export async function getIntegrationOAuthStatus(
  integrationId: string,
  attemptID: string,
): Promise<OAuthAttemptStatus> {
  return parseOAuthAttemptStatus(
    await api<unknown>(
      `/integration/${encodeURIComponent(integrationId)}/connect/oauth/${encodeURIComponent(attemptID)}`,
    ),
  );
}

/** `POST /api/integration/{id}/connect/oauth/{attemptID}/complete` — submit
 *  the pasted code (code-mode attempts) to finish sign-in. */
export function completeIntegrationOAuth(
  integrationId: string,
  attemptID: string,
  body: { code?: string } = {},
): Promise<unknown> {
  return api<unknown>(
    `/integration/${encodeURIComponent(integrationId)}/connect/oauth/${encodeURIComponent(attemptID)}/complete`,
    { method: "POST", body },
  );
}

/** `DELETE /api/integration/{id}/connect/oauth/{attemptID}` — cancel. */
export function cancelIntegrationOAuth(
  integrationId: string,
  attemptID: string,
): Promise<unknown> {
  return api<unknown>(
    `/integration/${encodeURIComponent(integrationId)}/connect/oauth/${encodeURIComponent(attemptID)}`,
    { method: "DELETE" },
  );
}

/** `POST /api/credential/{id}/activate` — make this account the active one
 *  for its service. */
export function activateCredential(credentialId: string): Promise<unknown> {
  return api<unknown>(`/credential/${encodeURIComponent(credentialId)}/activate`, {
    method: "POST",
    body: {},
  });
}

/** `PATCH /api/credential/{id}` — rename an account. */
export function renameCredential(credentialId: string, label: string): Promise<unknown> {
  return api<unknown>(`/credential/${encodeURIComponent(credentialId)}`, {
    method: "PATCH",
    body: { label },
  });
}

/** `DELETE /api/credential/{id}` — disconnect/remove an account. */
export function deleteCredential(credentialId: string): Promise<unknown> {
  return api<unknown>(`/credential/${encodeURIComponent(credentialId)}`, {
    method: "DELETE",
  });
}

/** `GET /api/mcp` */
export function listMcp(): Promise<McpInfo[]> {
  return safe<unknown>("/mcp", []).then(asArray<McpInfo>);
}

/** `GET /api/skill` — degrades to [] for menus that can carry on empty. */
export function listSkills(): Promise<SkillInfo[]> {
  return safe<unknown>("/skill", []).then(asArray<SkillInfo>);
}

/**
 * `GET /api/skill`, throwing on failure. Settings uses this so a failed
 * load surfaces as an error instead of a false "no skills installed".
 */
export async function listSkillsOrThrow(): Promise<SkillInfo[]> {
  return asArray<SkillInfo>(await api<unknown>("/skill"));
}

/** `GET /api/plugin` — loaded plugins; degrades to [] for menus. */
export function listPlugins(): Promise<PluginInfo[]> {
  return safe<unknown>("/plugin", []).then(asArray<PluginInfo>);
}

/** `GET /api/plugin`, throwing on failure (Settings; see listSkillsOrThrow). */
export async function listPluginsOrThrow(): Promise<PluginInfo[]> {
  return asArray<PluginInfo>(await api<unknown>("/plugin"));
}

/**
 * `POST /api/plugin/check` — re-check package sources for updates and
 * return the fresh inventory (outdated flags included). Throws so Settings
 * can show the server's reason instead of pretending "no updates".
 */
export async function checkPlugins(target?: string): Promise<PluginInfo[]> {
  const result = await api<unknown>("/plugin/check", {
    method: "POST",
    body: target ? { target } : {},
  });
  return asArray<PluginInfo>(result);
}

/**
 * `POST /api/plugin/update` — install updated package plugins by target
 * spec and reload them in the running server; no restart is needed.
 * Throws on failure (a partial update still reloads what installed).
 */
export async function updatePlugins(targets: string[]): Promise<void> {
  await api<unknown>("/plugin/update", { method: "POST", body: { targets } });
}

/** `GET /api/command` — server slash commands (config/plugin provided). */
export function listCommands(): Promise<CommandInfo[]> {
  return safe<unknown>("/command", []).then(asArray<CommandInfo>);
}

/**
 * `GET /api/rally/extensions` — config-installed skill/plugin entries plus
 * the permission policies that disable them, the global `configFile`
 * read/written, and whether a `rally.jsonc` shadows it. Throws on failure
 * (older server without the route) — and on an empty/unexpected payload
 * such as `{}`, which is not state — so Settings can say install/disable
 * is unavailable instead of rendering phantom empty state.
 */
export async function getExtensions(): Promise<ExtensionsInfo> {
  const result = await api<unknown>("/rally/extensions");
  if (!looksLikeExtensions(result)) {
    throw new Error(
      "the extensions endpoint answered without skills/plugins state, so install, remove and disable are unavailable",
    );
  }
  return normalizeExtensions(result);
}

/**
 * `POST /api/rally/extensions` — one install/remove/disable/enable change:
 * `{kind: "skill"|"plugin", action, value}` where value is the folder or
 * discovery base URL (skill install), npm spec/local path (plugin
 * install), the config entry (remove), or the skill id / plugin
 * target-or-path (disable/enable). Returns the fresh extensions state
 * when the server
 * sends one, else null (callers refetch). Throws on failure.
 */
export async function postExtension(
  kind: ExtensionKind,
  action: ExtensionAction,
  value: string,
): Promise<ExtensionsInfo | null> {
  const result = await api<unknown>("/rally/extensions", {
    method: "POST",
    body: { kind, action, value },
  });
  return looksLikeExtensions(result) ? normalizeExtensions(result) : null;
}

/** `GET /api/info` */
export function getInfo(): Promise<ServerInfo> {
  return safe<ServerInfo>("/info", {});
}

/**
 * `GET /api/rally/environments` — Local plus the environments saved on the
 * control machine. Throws on failure so settings can show the honest error
 * instead of an empty list; callers that can degrade catch it.
 */
export async function listEnvironments(): Promise<EnvironmentInfo[]> {
  const rows = asArray<EnvironmentInfo>(await api<unknown>("/rally/environments"));
  return rows.filter(
    (row) => row && typeof row.id === "string" && typeof row.name === "string",
  );
}

/**
 * `POST /api/rally/environments` — save (upsert by name) an environment on
 * the control machine and test it. The password, when given, is stored
 * there and never returned; providers/credentials are not sent anywhere.
 */
export async function createEnvironment(
  input: EnvironmentInput,
): Promise<EnvironmentCreateResult> {
  const problem = validateEnvironmentInput(input);
  if (problem) throw new ApiError(problem, 400);
  const body: Record<string, unknown> = { name: input.name.trim() };
  if (input.ssh?.trim()) body.ssh = input.ssh.trim();
  if (input.url?.trim()) body.url = input.url.trim();
  if (input.password?.trim()) body.password = input.password.trim();
  const result = await api<EnvironmentCreateResult>("/rally/environments", {
    method: "POST",
    body,
  });
  if (!result?.environment || typeof result.environment.name !== "string") {
    throw new ApiError("The server answered without an environment; nothing was saved.", 500);
  }
  return result;
}

export interface MemoryVaultStatus {
  path: string;
  exists: boolean;
  isVault: boolean;
  noteCount: number;
  truncated?: boolean;
  message: string;
}

/**
 * `GET /api/rally/memory/status?path=` — read-only check that a folder on
 * the control machine is the Obsidian memory vault (exists, `.obsidian/`,
 * note count). No note contents are returned.
 */
export async function memoryVaultStatus(path: string): Promise<MemoryVaultStatus> {
  return api<MemoryVaultStatus>(
    `/rally/memory/status?path=${encodeURIComponent(path.trim())}`,
  );
}

// ---------------------------------------------------------------------------
// Scheduler (`/api/rally/scheduler*`) — GUI management over automations.
// Create/edit permission asks surface in the owner session (not unattended).
// ---------------------------------------------------------------------------

export async function listScheduler(): Promise<SchedulerList> {
  const result = await api<SchedulerList>("/rally/scheduler");
  return {
    automations: (result?.automations ?? []).filter(
      (row) => row && typeof row.id === "string" && typeof row.name === "string",
    ),
    directories: result?.directories ?? [],
  };
}

export async function createSchedule(input: SchedulerInput): Promise<SchedulerAutomation> {
  const problem = validateSchedulerInput(input);
  if (problem) throw new ApiError(problem, 400);
  const result = await api<SchedulerAutomation>("/rally/scheduler", { method: "POST", body: input });
  if (!result?.id) throw new ApiError("The server answered without a schedule; nothing was saved.", 500);
  return result;
}

export async function updateSchedule(id: string, input: SchedulerInput): Promise<SchedulerAutomation> {
  const problem = validateSchedulerInput(input);
  if (problem) throw new ApiError(problem, 400);
  return api<SchedulerAutomation>(`/rally/scheduler/${encodeURIComponent(id)}`, {
    method: "PUT",
    body: input,
  });
}

export function pauseSchedule(id: string): Promise<SchedulerAutomation> {
  return api(`/rally/scheduler/${encodeURIComponent(id)}/pause`, { method: "POST" });
}

export function resumeSchedule(id: string): Promise<SchedulerAutomation> {
  return api(`/rally/scheduler/${encodeURIComponent(id)}/resume`, { method: "POST" });
}

/** Explicit owner run-now; the GUI confirms first. Schedule itself is not advanced. */
export function runScheduleNow(id: string): Promise<SchedulerAutomation> {
  return api(`/rally/scheduler/${encodeURIComponent(id)}/run`, { method: "POST" });
}

export async function scheduleHistory(id: string): Promise<SchedulerHistoryEntry[]> {
  const result = await api<{ history: SchedulerHistoryEntry[] }>(
    `/rally/scheduler/${encodeURIComponent(id)}/history`,
  );
  return result?.history ?? [];
}

export async function deleteSchedule(id: string): Promise<void> {
  await api<void>(`/rally/scheduler/${encodeURIComponent(id)}`, { method: "DELETE" });
}

/** `DELETE /api/rally/environments/{name}` — Local/relay are refused by the server. */
export async function deleteEnvironment(name: string): Promise<void> {
  await api<void>(`/rally/environments/${encodeURIComponent(name)}`, {
    method: "DELETE",
  });
}

/**
 * The environment picker rows for the startup gate, from the real
 * environments endpoint. Older servers without the route degrade to just
 * Local (the gate adds it) instead of breaking startup.
 */
export function listMachines(): Promise<MachineInfo[]> {
  return listEnvironments()
    .then((environments) =>
      environments
        .filter((environment) => environment.kind !== "local")
        .map((environment) => ({
          id: environment.id,
          name: environment.name,
          host: environment.detail ?? environment.url ?? environment.ssh,
          status: environment.status,
          kind: environment.kind,
        })),
    )
    .catch(() => []);
}

/**
 * Add a project in a chosen environment. Local goes through the control
 * machine's own server as before. A URL environment is asked directly —
 * the folder, the project row and later its sessions live on that server,
 * while config/providers stay on the control machine. SSH/relay
 * environments have no address this client can dial yet, so they fail
 * honestly instead of pretending the project was created there.
 */
export async function addProjectInEnvironment(
  environment: EnvironmentInfo,
  input: NewProject,
): Promise<ProjectSaveResult> {
  if (environment.kind === "local") return addProject(input);
  if (environment.kind !== "url" || !environment.url) {
    throw new ApiError(
      `“${environment.name}” is reached over ${environment.kind === "ssh" ? "SSH" : "the Connect relay"}, and this client cannot create projects there yet. Add it as a server-URL environment (rally serve on that machine) to create projects in its workspace.`,
      400,
    );
  }
  const problem = validateProjectInput(input);
  if (problem) throw new ApiError(problem, 400);
  const body: Record<string, unknown> = { path: input.path.trim(), mode: input.mode };
  if (input.name?.trim()) body.name = input.name.trim();
  if (input.gitInit) body.gitInit = true;
  if (input.gitUrl?.trim()) body.gitUrl = input.gitUrl.trim();
  const base = environment.url.replace(/\/+$/, "");
  let response: Response;
  try {
    response = await fetch(`${base}/api/rally/project`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Accept: "application/json" },
      body: JSON.stringify(body),
    });
  } catch (cause) {
    throw new ApiError(
      `Could not reach “${environment.name}” at ${base}: ${String(cause)}`,
      0,
    );
  }
  const payload: unknown = await response.json().catch(() => null);
  const record =
    payload !== null && typeof payload === "object"
      ? (payload as Record<string, unknown>)
      : null;
  if (!response.ok) {
    const detail =
      record && typeof record.message === "string"
        ? record.message
        : response.status === 401
          ? `“${environment.name}” rejected the request (401) — its rally server needs a password this client does not hold.`
          : `“${environment.name}” answered ${response.status}.`;
    throw new ApiError(detail, response.status);
  }
  const project = (record && "data" in record ? record.data : record) as ProjectInfo | null;
  if (!project || typeof project.id !== "string" || !(project.canonical ?? project.worktree)) {
    throw new ApiError(
      `“${environment.name}” answered without a project; nothing was saved.`,
      500,
    );
  }
  return { source: "server", project: normalizeProject(project) };
}

/** `GET /api/session/{id}` */
export function getSession(id: string): Promise<SessionInfo | null> {
  return safe<SessionInfo | null>(`/session/${encodeURIComponent(id)}`, null);
}

export interface NewSession {
  title?: string;
  agent?: string;
  model?: ModelRef;
  /** Workspace the session runs in; the server resolves `location.directory`. */
  location?: { directory: string };
}

/**
 * `POST /api/session`.
 *
 * Throws `ApiError` with the server's message instead of degrading to
 * null, so callers show *why* a thread could not start. A relative
 * `location.directory` is rejected here too: the server answers those
 * with a 500 defect, and scoping a thread to the wrong folder silently
 * is worse than not starting it.
 */
export async function createSession(options: NewSession = {}): Promise<SessionInfo> {
  const directory = options.location?.directory;
  if (directory !== undefined && !isAbsolutePath(directory)) {
    throw new ApiError(
      `Session directory must be an absolute path, not “${directory}”.`,
      400,
    );
  }
  const session = await api<SessionInfo>("/session", { method: "POST", body: options });
  if (!session || typeof session.id !== "string" || session.id.length === 0) {
    throw new ApiError("The server answered without a session; no thread was created.", 500);
  }
  return session;
}

// ---- worktrees ---------------------------------------------------------------

export interface WorktreeInfo {
  directory: string;
  strategy?: string;
}

/** `GET /api/worktree?projectID=` — registered worktrees for a project. */
export async function listWorktrees(projectID: string): Promise<WorktreeInfo[]> {
  const rows = await api<WorktreeInfo[]>(
    `/worktree?projectID=${encodeURIComponent(projectID)}`,
  );
  return Array.isArray(rows) ? rows.filter((row) => typeof row?.directory === "string") : [];
}

/** `POST /api/worktree` — creates branch + checkout; throws ApiError. */
export async function createWorktree(input: {
  projectID: string;
  name?: string;
  branch?: string;
}): Promise<WorktreeInfo> {
  const created = await api<WorktreeInfo>("/worktree", { method: "POST", body: input });
  if (!created || typeof created.directory !== "string" || created.directory.length === 0) {
    throw new ApiError("The server answered without a worktree directory.", 500);
  }
  return created;
}

/** `DELETE /api/worktree` — dirty worktrees throw with forceRequired. */
export async function removeWorktree(input: {
  projectID: string;
  directory: string;
  force: boolean;
}): Promise<void> {
  await api<void>("/worktree", { method: "DELETE", body: input });
}

/** Attachments and mentions that can ride along with a prompt. */
export interface SendPromptExtras {
  /** Client-generated prompt id: a retry with the same id reconciles on
   *  the server instead of queueing a duplicate (lib/promptQueue.ts). */
  id?: string;
  files?: PromptFileInput[];
  agents?: { name: string; mention?: { start: number; end: number; text: string } }[];
  skills?: { id: string; mention?: { start: number; end: number; text: string } }[];
}

/**
 * `POST /api/session/{id}/prompt` — resolves true when the server
 * accepted the prompt, false when it did not (unreachable, rejected
 * attachment, …). Failure is never silent: `api()` records it in the
 * connection store, and the boolean lets the caller keep the draft and
 * say so. Callers must check `=== false` / `!sent` — the old
 * null-on-failure contract is gone. Empty extras arrays are omitted
 * from the body.
 */
export async function sendPrompt(
  id: string,
  text: string,
  extras?: SendPromptExtras,
): Promise<boolean> {
  const body: Record<string, unknown> = { text };
  if (extras?.id) body.id = extras.id;
  if (extras?.files?.length) body.files = extras.files;
  if (extras?.agents?.length) body.agents = extras.agents;
  if (extras?.skills?.length) body.skills = extras.skills;
  try {
    await api<unknown>(`/session/${encodeURIComponent(id)}/prompt`, {
      method: "POST",
      body,
    });
    return true;
  } catch {
    return false;
  }
}

/**
 * `POST /api/session/{id}/command` — execute a server slash command
 * (`GET /api/command`) on the session, with `text` as its arguments.
 * Throws with the server's message (unknown command, execution failure)
 * so the composer can keep the draft and say why; extras ride along the
 * same way they do on a prompt.
 */
export async function runSessionCommand(
  id: string,
  name: string,
  text: string,
  extras?: SendPromptExtras,
): Promise<void> {
  const body: Record<string, unknown> = { name, text };
  if (extras?.files?.length) body.files = extras.files;
  if (extras?.agents?.length) body.agents = extras.agents;
  if (extras?.skills?.length) body.skills = extras.skills;
  await api<unknown>(`/session/${encodeURIComponent(id)}/command`, {
    method: "POST",
    body,
  });
}

/** `PATCH /api/session/{id}` — optional rename; never required to start. */
export async function renameSession(id: string, title: string): Promise<void> {
  await api<unknown>(`/session/${encodeURIComponent(id)}`, {
    method: "PATCH",
    body: { title },
  });
}

/** `POST /api/session/{id}/agent` */
export function setSessionAgent(id: string, agent: string): Promise<void> {
  return safe<void>(`/session/${encodeURIComponent(id)}/agent`, undefined, {
    method: "POST",
    body: { agent },
  });
}

/**
 * `POST /api/session/{id}/model` — switch the session's model (variant
 * included) before prompting.
 *
 * Throws `ApiError` with the server's message instead of swallowing the
 * failure: prompting anyway would silently run the previous model/effort.
 * Callers must surface the error, keep the draft, and never retry at a
 * downgraded variant on the user's behalf.
 */
export async function setSessionModel(id: string, model: ModelRef): Promise<void> {
  await api<unknown>(`/session/${encodeURIComponent(id)}/model`, {
    method: "POST",
    body: { model },
  });
}

/** `POST /api/session/{id}/interrupt` — stop the active execution, if any. */
export function interruptSession(id: string): Promise<void> {
  return safe<void>(`/session/${encodeURIComponent(id)}/interrupt`, undefined, {
    method: "POST",
    body: {},
  });
}

/** `GET /api/session/{id}/inbox` — prompts queued behind the running turn. */
export function listSessionInbox(id: string): Promise<SessionInboxItem[]> {
  return safe<unknown>(`/session/${encodeURIComponent(id)}/inbox`, []).then(
    asArray<SessionInboxItem>,
  );
}

/** `DELETE /api/session/{id}/inbox/{inboxID}` — cancel one queued prompt. */
export function cancelSessionInbox(id: string, inboxID: string): Promise<void> {
  return safe<void>(
    `/session/${encodeURIComponent(id)}/inbox/${encodeURIComponent(inboxID)}`,
    undefined,
    { method: "DELETE" },
  );
}

/** `GET /api/permission/request` */
export function listPermissions(): Promise<PermissionInfo[]> {
  return safe<unknown>("/permission/request", []).then(asArray<PermissionInfo>);
}

/**
 * `GET /api/permission/request`, fail-closed variant: throws on transport
 * failure, HTTP error, or a malformed (non-array) payload instead of
 * degrading to `[]`. Callers that must distinguish "no pending permission"
 * from "could not check" (the dormant sweep) use this; display callers keep
 * {@link listPermissions}.
 */
export async function listPermissionsStrict(): Promise<PermissionInfo[]> {
  const value = await api<unknown>("/permission/request");
  if (!Array.isArray(value)) {
    throw new ApiError("Malformed permission list response", 502);
  }
  return value as PermissionInfo[];
}

/** One recorded assistant step (or auxiliary compaction/title/generate row). */
export interface UsageRecordInfo {
  providerID: string;
  modelID: string;
  sessionID: string;
  timeCreated: number;
  tokens: {
    input: number;
    output: number;
    reasoning: number;
    cache: { read: number; write: number };
  };
  cost: number;
  credentialLabel?: string;
}

/**
 * `GET /api/rally/usage/records?from=&to=` — per-step recorded usage in
 * `[from, to)`, the same rows the TUI/CLI aggregate. The Usage page must use
 * these, not session lifetime totals bucketed by session creation (which
 * drops old sessions' recent spend, misattributes model switches, and only
 * ever saw the newest 100 sessions).
 */
export function getUsageRecords(from: number, to: number): Promise<UsageRecordInfo[]> {
  return safe<unknown>(`/rally/usage/records?from=${Math.floor(from)}&to=${Math.floor(to)}`, {}).then(
    (value) => {
      const records =
        value !== null && typeof value === "object" && !Array.isArray(value)
          ? (value as Record<string, unknown>).records
          : value;
      return asArray<UsageRecordInfo>(records);
    },
  );
}

/** `GET /api/experimental/usage/limits`
 *
 * The server answers `{ data: null }` when no provider reports limits, so a
 * non-object payload degrades to `{}` instead of reaching `Object.keys`. */
export function getUsageLimits(): Promise<Record<string, unknown>> {
  return safe<unknown>("/experimental/usage/limits", {}).then((value) =>
    value !== null && typeof value === "object" && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : {},
  );
}

/** `GET /api/vcs/status` */
export function getVcsStatus(): Promise<Array<Record<string, unknown>>> {
  return safe<unknown>("/vcs/status", []).then(asArray<Record<string, unknown>>);
}

/** `GET /api/vcs/branch` */
export function listBranches(): Promise<Array<Record<string, unknown>>> {
  return safe<unknown>("/vcs/branch", []).then(asArray<Record<string, unknown>>);
}
