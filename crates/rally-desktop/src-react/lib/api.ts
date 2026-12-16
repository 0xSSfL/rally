/**
 * Small, strict-typed client for rally's HTTP API.
 *
 * The webview never talks to the outside world directly: every call goes to
 * the local `rally serve` instance whose address is supplied by Tauri. When
 * running in a plain browser (Vite preview) we fall back to the dev address.
 * All helpers degrade to safe empty values so a missing/older server never
 * takes the UI down.
 */
import { invoke } from "@tauri-apps/api/core";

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
  [key: string]: unknown;
}

export interface MessageInfo {
  id: string;
  type: string;
  text?: string;
  agent?: string;
  model?: string | ModelRef;
  content?: Array<{
    type: string;
    text?: string;
    state?: {
      status?: string;
      input?: Record<string, unknown>;
      content?: Array<{ type?: string; text?: string }>;
      metadata?: Record<string, unknown>;
      [key: string]: unknown;
    };
    [key: string]: unknown;
  }>;
  time?: { created?: number; completed?: number };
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
  [key: string]: unknown;
}

/** Last path segment, so `/home/me/Work/rally` reads as `rally`. */
function projectName(path: string | undefined): string | undefined {
  if (!path) return undefined;
  const trimmed = path.replace(/[\\/]+$/, "");
  return trimmed.split(/[\\/]/).pop() || trimmed;
}

/** The server sends `canonical`; every component reads `worktree`, and the
 *  display name is derived from the folder when the server omits one. */
function normalizeProject(project: ProjectInfo): ProjectInfo {
  const canonical = typeof project.canonical === "string" ? project.canonical : undefined;
  const worktree = project.worktree ?? canonical;
  return {
    ...project,
    ...(worktree ? { worktree } : {}),
    ...(project.name || !worktree ? {} : { name: projectName(worktree) }),
  };
}

export interface McpInfo {
  name: string;
  status?: string;
  [key: string]: unknown;
}

export interface SkillInfo {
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

export interface ServerInfo {
  version?: string;
  hostname?: string | null;
  pid?: number;
  [key: string]: unknown;
}

export interface MachineInfo {
  id: string;
  name?: string;
  host?: string;
  [key: string]: unknown;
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
      return { origin: parsed.toString().replace(/\/+$/, ""), headers, token };
    });
  }
  return connectionPromise;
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
  ) {
    super(message);
    this.name = "ApiError";
  }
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
    const record = payload as Record<string, unknown>;
    if ("data" in record) return (record.data ?? undefined) as T;
  }
  return payload as T;
}

/** Perform a request against `${base}/api${path}` and unwrap the envelope. */
export async function api<T>(path: string, init: ApiInit = {}): Promise<T> {
  const conn = await connection();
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
    throw new ApiError(`Cannot reach rally server: ${String(cause)}`, 0);
  }

  if (response.status === 204) return undefined as T;

  const text = await response.text();
  let payload: unknown = null;
  if (text.length > 0) {
    try {
      payload = JSON.parse(text) as unknown;
    } catch {
      payload = text;
    }
  }

  if (!response.ok) {
    const record =
      payload !== null && typeof payload === "object" ? (payload as Record<string, unknown>) : null;
    const detail = record ? (record.message ?? record.error ?? response.statusText) : payload;
    throw new ApiError(String(detail ?? response.statusText), response.status);
  }

  return init.raw ? (payload as T) : unwrap<T>(payload);
}

/** Swallow every failure and hand back a usable default. */
async function safe<T>(path: string, fallback: T, init?: ApiInit): Promise<T> {
  try {
    return await api<T>(path, init);
  } catch {
    return fallback;
  }
}

function asArray<T>(value: unknown): T[] {
  return Array.isArray(value) ? (value as T[]) : [];
}

// ---------------------------------------------------------------------------
// Helpers used by the UI
// ---------------------------------------------------------------------------

/** `GET /api/session` — `{ data: SessionInfo[], cursor }` or bare array. */
export function listSessions(): Promise<SessionInfo[]> {
  return safe<unknown>("/session?limit=100&order=desc", []).then(asArray<SessionInfo>);
}

/** `GET /api/session/{id}/message` */
export function listMessages(id: string): Promise<MessageInfo[]> {
  return safe<unknown>(
    `/session/${encodeURIComponent(id)}/message?order=asc&limit=200`,
    [],
  ).then(asArray<MessageInfo>);
}

/** `GET /api/agent` */
export function listAgents(): Promise<AgentInfo[]> {
  return safe<unknown>("/agent", []).then(asArray<AgentInfo>);
}

/** `GET /api/model` */
export function listModels(): Promise<ModelInfo[]> {
  return safe<unknown>("/model", []).then(asArray<ModelInfo>);
}

/** `GET /api/project` */
export function listProjects(): Promise<ProjectInfo[]> {
  return safe<unknown>("/project", [])
    .then(asArray<ProjectInfo>)
    .then((projects) => projects.map(normalizeProject));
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

export interface NewProject {
  name: string;
  path: string;
  git?: string;
}

/**
 * Best-effort native folder picker. It goes through the existing Tauri IPC
 * bridge using the dialog plugin's command id, so no extra JS dependency is
 * needed. Shells without that plugin (or a cancelled picker) simply return
 * null and the caller keeps its plain-text path field.
 */
export async function pickFolder(title = "Choose a project folder"): Promise<string | null> {
  try {
    const result = await invoke<string | string[] | null>("plugin:dialog|open", {
      options: { directory: true, multiple: false, title },
    });
    if (typeof result === "string" && result.length > 0) return result;
    if (Array.isArray(result) && typeof result[0] === "string" && result[0].length > 0) {
      return result[0];
    }
  } catch {
    // Folder picking is optional; the absolute-path input is always available.
  }
  return null;
}

/**
 * `POST /api/project`. Some rally server versions have no create route and
 * answer 404; callers inspect `ApiError.status` to fall back to local storage.
 * Unlike `safe`, this propagates failures so the UI can react to them.
 */
export function createProject(project: NewProject): Promise<ProjectInfo> {
  const body: Record<string, string> = { name: project.name, path: project.path };
  if (project.git) body.git = project.git;
  return api<ProjectInfo>("/project", { method: "POST", body });
}

// ---------------------------------------------------------------------------
// Locally-added projects
//
// The server only exposes GET + PATCH for projects. When POST is unavailable we
// still let people add an entry, but keep it in localStorage under a rally key
// and merge it into the list. These helpers are deliberately defensive: a
// hardened webview may deny storage, in which case we degrade to in-memory.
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

/** Read the locally-added projects, ignoring anything malformed or stale. */
export function listLocalProjects(): LocalProject[] {
  try {
    const raw = localStorage.getItem(LOCAL_PROJECTS_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter(isLocalProject) : [];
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

/** Persist a new local project and return the stored entry (with its id). */
export function addLocalProject(project: NewProject): LocalProject {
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

/** Remove a locally-added project by id. */
export function removeLocalProject(id: string): void {
  persistLocalProjects(listLocalProjects().filter((project) => project.id !== id));
}

// ---------------------------------------------------------------------------
// Project dialog / active project
//
// The shell owns the single "Add project" dialog, but the Projects page and the
// sidebar both need to open it and to learn when the project list changed. A
// tiny window-event bus keeps those pieces decoupled without adding a state
// library. Everything degrades to a no-op outside the browser.
// ---------------------------------------------------------------------------

export type ProjectDialogMode = "open" | "create";

export const OPEN_PROJECT_DIALOG_EVENT = "rally:open-project-dialog";
export const PROJECTS_CHANGED_EVENT = "rally:projects-changed";
const ACTIVE_PROJECT_KEY = "rally.active-project";

/** Open the shared project dialog, optionally selecting its initial tab. */
export function openProjectDialog(mode: ProjectDialogMode = "open"): void {
  window.dispatchEvent(new CustomEvent<ProjectDialogMode>(OPEN_PROJECT_DIALOG_EVENT, { detail: mode }));
}

/** Tell the sidebar and Projects page to re-read projects from storage/server. */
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

export function setActiveProjectId(id: string): void {
  try {
    localStorage.setItem(ACTIVE_PROJECT_KEY, id);
  } catch {
    // Ignore quota / privacy-mode failures; the current session still updates.
  }
  announceProjectsChanged();
}

/**
 * Directory of the active project, used as the location of file-scoped
 * requests such as `@` file search. The local project store answers
 * synchronously when it holds the active id; otherwise this falls back to the
 * first server project, which needs the network. `await` works for both cases.
 */
export function activeProjectDirectory(): string | undefined | Promise<string | undefined> {
  const id = getActiveProjectId();
  if (id) {
    const local = listLocalProjects().find((project) => project.id === id);
    if (local) return local.worktree;
  }
  return listProjects().then((projects) => projects[0]?.worktree);
}

export type ProjectSaveResult = {
  source: "server" | "local";
  project: ProjectInfo;
};

/**
 * Add a project through the server, falling back to local storage when this
 * server version has no project-create endpoint. Shared by the dialog's two
 * tabs so both use the same rally API / local-store behaviour.
 */
export async function addProject(input: NewProject): Promise<ProjectSaveResult> {
  try {
    return { source: "server", project: await createProject(input) };
  } catch (cause) {
    if (cause instanceof ApiError && cause.status === 404) {
      return { source: "local", project: addLocalProject(input) };
    }
    throw cause;
  }
}

/** `GET /api/provider` */
export function listProviders(): Promise<ProviderInfo[]> {
  return safe<unknown>("/provider", []).then(asArray<ProviderInfo>);
}

/** `GET /api/mcp` */
export function listMcp(): Promise<McpInfo[]> {
  return safe<unknown>("/mcp", []).then(asArray<McpInfo>);
}

/** `GET /api/skill` */
export function listSkills(): Promise<SkillInfo[]> {
  return safe<unknown>("/skill", []).then(asArray<SkillInfo>);
}

/** `GET /api/info` */
export function getInfo(): Promise<ServerInfo> {
  return safe<ServerInfo>("/info", {});
}

/**
 * `GET /api/machine`. Older servers do not expose this route; in that case the
 * environment picker simply falls back to the local machine.
 */
export function listMachines(): Promise<MachineInfo[]> {
  return safe<unknown>("/machine", []).then(asArray<MachineInfo>);
}

/** `GET /api/session/{id}` */
export function getSession(id: string): Promise<SessionInfo | null> {
  return safe<SessionInfo | null>(`/session/${encodeURIComponent(id)}`, null);
}

export interface NewSession {
  title?: string;
  agent?: string;
  model?: ModelRef;
}

/** `POST /api/session` */
export function createSession(options: NewSession = {}): Promise<SessionInfo | null> {
  return safe<SessionInfo | null>("/session", null, { method: "POST", body: options });
}

/** `POST /api/session/{id}/prompt` */
export function sendPrompt(id: string, text: string): Promise<unknown> {
  return safe<unknown>(`/session/${encodeURIComponent(id)}/prompt`, null, {
    method: "POST",
    body: { text },
  });
}

/** `POST /api/session/{id}/agent` */
export function setSessionAgent(id: string, agent: string): Promise<void> {
  return safe<void>(`/session/${encodeURIComponent(id)}/agent`, undefined, {
    method: "POST",
    body: { agent },
  });
}

/** `POST /api/session/{id}/model` */
export function setSessionModel(id: string, model: ModelRef): Promise<void> {
  return safe<void>(`/session/${encodeURIComponent(id)}/model`, undefined, {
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
