/**
 * Typed HTTP client for rally's OpenAPI-generated server API.
 *
 * All paths are relative to the base URL returned by `server_url` and are
 * prefixed with `/api`. Response envelopes follow `generated.rs`:
 *   Data     -> { data: T }
 *   Location -> { location: { directory }, data: T }
 *   Bare     -> T as-is
 *   NoContent -> empty 204
 *
 * Newer/optional endpoints may 404 on older servers. Every added method is
 * wrapped so a 404 resolves to a safe empty default instead of throwing.
 */

// ---------------------------------------------------------------------------
// Wire types (mirrors assets/openapi.json)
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
  viewed?: number;
  archived?: number;
}

export interface SessionInfo {
  id: string;
  parentID?: string | null;
  projectID: string;
  agent?: string;
  model?: ModelRef | null;
  title?: string;
  subpath?: string;
  cost?: number;
  outcome?: string;
  time: SessionTime;
  /** `location.directory` is the session's working directory. */
  location: { directory: string };
}

export interface PageCursor {
  previous: string | null;
  next: string | null;
}

/** `GET /api/session` is Bare, but the handler returns this object. */
export interface SessionsResponse {
  data: SessionInfo[];
  cursor: PageCursor;
}

export interface MessageTime {
  created: number;
  completed?: number;
  firstToken?: number;
  streamed?: number;
  ran?: number;
}

export interface TextPart {
  type: "text";
  text: string;
}

export interface ReasoningPart {
  type: "reasoning";
  text: string;
}

export interface ToolPart {
  type: "tool";
  id: string;
  name: string;
  state?: { status?: string; [key: string]: unknown };
  time?: MessageTime;
}

export type AssistantPart = TextPart | ReasoningPart | ToolPart | { type: string; [key: string]: unknown };

export interface StructuredError {
  type: string;
  message: string;
  [key: string]: unknown;
}

interface MessageBase {
  id: string;
  type: string;
  time?: MessageTime;
  metadata?: Record<string, unknown>;
}

export interface UserMessage extends MessageBase {
  type: "user";
  text: string;
}

export interface AssistantMessage extends MessageBase {
  type: "assistant";
  agent: string;
  model: string | ModelRef;
  content: AssistantPart[];
  finish?: string;
  error?: StructuredError | null;
}

export type MessageInfo = UserMessage | AssistantMessage | MessageBase;

/** `GET /api/session/{sessionID}/message` is Bare but paged. */
export interface MessagesResponse {
  data: MessageInfo[];
  cursor: PageCursor;
}

export interface AgentInfo {
  id: string;
  name: string;
  description?: string;
  model?: ModelRef;
  mode?: string;
  hidden?: boolean;
}

/** `Model.Info` from the live API. Extra fields are optional for old servers. */
export interface ModelInfo {
  id: string;
  modelID: string;
  providerID: string;
  name: string;
  enabled?: boolean;
  status?: string;
  canonical?: string;
  type?: string;
  family?: string;
  compatibility?: unknown;
  package?: string;
  /** Alias names exposed by the provider. */
  variants?: string[];
  /** Some versions expose the context window directly instead of via `limit`. */
  contextLength?: number;
  limit?: { context?: number; input?: number; output?: number };
  time?: { released?: number };
  cost?: Array<Record<string, unknown>>;
  capabilities?: Record<string, unknown>;
  [key: string]: unknown;
}

export interface ProviderInfo {
  id: string;
  name: string;
  activation?: string;
  package?: string;
}

export interface DataEnvelope<T> {
  data: T;
}

export interface LocationEnvelope<T> {
  location: { directory: string };
  data: T;
}

export interface CreateSessionOptions {
  title?: string;
  agent?: string;
  model?: ModelRef;
}

// --- Additional API shapes -------------------------------------------------

/** `GET /api/info` (Bare). Kept open-ended; `version` is the stable field. */
export interface ServerInfo {
  version?: string;
  pid?: number;
  hostname?: string | null;
  urls?: string[];
  paths?: { tmp?: string; [key: string]: unknown };
  capabilities?: Record<string, unknown> | null;
  [key: string]: unknown;
}

export interface McpServerInfo {
  name: string;
  status?: string;
  [key: string]: unknown;
}

export interface McpResourceInfo {
  uri?: string;
  name?: string;
  server?: string;
  [key: string]: unknown;
}

export interface SkillInfo {
  name: string;
  description?: string;
  [key: string]: unknown;
}

export interface CommandInfo {
  name: string;
  description?: string;
  [key: string]: unknown;
}

export interface ProjectInfo {
  id: string;
  worktree?: string;
  name?: string;
  [key: string]: unknown;
}

export interface CredentialInfo {
  id: string;
  providerID?: string;
  [key: string]: unknown;
}

export interface IntegrationInfo {
  id: string;
  name?: string;
  [key: string]: unknown;
}

export interface VcsFileStatus {
  file: string;
  status?: string;
  additions?: number;
  deletions?: number;
  [key: string]: unknown;
}

export interface VcsBranchInfo {
  name?: string;
  current?: boolean;
  [key: string]: unknown;
}

export interface FileInfo {
  name: string;
  type?: string;
  [key: string]: unknown;
}

export interface FileDiffInfo {
  file: string;
  patch: string;
  status?: string;
  additions?: number;
  deletions?: number;
  [key: string]: unknown;
}

export interface PermissionRequestInfo {
  id: string;
  sessionID?: string;
  action?: string;
  resources?: string[];
  [key: string]: unknown;
}

/** Wire values of `Permission.Reply`. */
export type PermissionReplyChoice = "once" | "always" | "reject";

export interface WorktreeInfo {
  [key: string]: unknown;
}

export interface UsageLimitsInfo {
  [key: string]: unknown;
}

export interface TodoInfo {
  [key: string]: unknown;
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

export class ApiError extends Error {
  readonly status: number;

  constructor(message: string, status: number) {
    super(message);
    this.name = "ApiError";
    this.status = status;
  }
}

interface RequestOptions {
  method?: "GET" | "POST" | "PATCH" | "PUT" | "DELETE";
  body?: unknown;
}

export class RallyApi {
  private readonly origin: string;
  private readonly headers: Record<string, string>;
  private readonly authToken: string | undefined;

  constructor(private readonly baseUrl: string) {
    const parsed = new URL(baseUrl);
    // `rally serve` protects the API with Basic auth. Accept credentials in
    // RALLY_SERVER_URL (http://user:password@host:port) — browsers refuse to
    // send URL credentials in fetch(), so strip them and set the header.
    // rally's HTTP API keeps opencode's Basic-auth username (`opencode`) for
    // wire compatibility — see crates/rally-server/src/auth.rs. Accept URLs
    // with just a password (`http://:password@host:port`) too.
    const username = decodeURIComponent(parsed.username) || "opencode";
    const password = decodeURIComponent(parsed.password);
    // Some deployments pass a token as a query parameter instead of Basic auth.
    this.authToken =
      parsed.searchParams.get("authToken") ?? parsed.searchParams.get("token") ?? undefined;
    this.headers = { "Content-Type": "application/json" };
    if (username || password) {
      this.headers.Authorization = `Basic ${btoa(`${username}:${password}`)}`;
      parsed.username = "";
      parsed.password = "";
    }
    // Keep the origin free of credentials/query strings; the token (if any)
    // is appended per request by `request()`.
    parsed.search = "";
    parsed.hash = "";
    this.origin = parsed.toString().replace(/\/+$/, "");
  }

  get serverUrl(): string {
    return this.origin;
  }

  private static query(params: Record<string, string | number | undefined>): string {
    const search = new URLSearchParams();
    for (const [key, value] of Object.entries(params)) {
      if (value !== undefined && value !== "") search.append(key, String(value));
    }
    const encoded = search.toString();
    return encoded.length > 0 ? `?${encoded}` : "";
  }

  /** Append the optional URL token to a path that may already have a query. */
  private withAuthToken(path: string): string {
    if (!this.authToken) return path;
    const suffix = RallyApi.query({ authToken: this.authToken });
    return path.includes("?") ? `${path}&${suffix.slice(1)}` : `${path}${suffix}`;
  }

  private async request<T>(path: string, options: RequestOptions = {}): Promise<T> {
    let response: Response;
    try {
      response = await fetch(`${this.origin}/api${this.withAuthToken(path)}`, {
        method: options.method ?? "GET",
        headers: this.headers,
        body: options.body === undefined ? undefined : JSON.stringify(options.body),
      });
    } catch (cause) {
      throw new ApiError(`Cannot reach server at ${this.baseUrl}: ${String(cause)}`, 0);
    }

    if (response.status === 204) {
      return undefined as T;
    }
    if (!response.ok) {
      const raw = await response.text().catch(() => "");
      let detail = raw;
      try {
        const parsed = JSON.parse(raw) as { message?: string; data?: { message?: string } };
        detail = parsed.message ?? parsed.data?.message ?? raw;
      } catch {
        // Keep the raw text.
      }
      throw new ApiError(
        detail.trim().length > 0 ? detail.trim() : `${response.status} ${response.statusText}`,
        response.status,
      );
    }
    return (await response.json()) as T;
  }

  /** A missing endpoint (404) degrades to `fallback`; all other errors throw. */
  private async withFallback<T>(work: () => Promise<T>, fallback: T): Promise<T> {
    try {
      return await work();
    } catch (error) {
      if (error instanceof ApiError && error.status === 404) return fallback;
      throw error;
    }
  }

  /** Tolerate Data / Location envelopes as well as bare bodies. */
  private static unwrap<T>(body: unknown): T | null {
    if (body === null || body === undefined) return null;
    if (typeof body === "object" && !Array.isArray(body)) {
      const record = body as Record<string, unknown>;
      if ("data" in record) return (record.data ?? null) as T | null;
    }
    return body as T;
  }

  /** Defensive read of an envelope-wrapped value. */
  private async safeData<T>(path: string, fallback: T, options?: RequestOptions): Promise<T> {
    return this.withFallback(async () => {
      return RallyApi.unwrap<T>(await this.request<unknown>(path, options)) ?? fallback;
    }, fallback);
  }

  /** Defensive read of an endpoint returning a bare object. */
  private async safeObject<T extends object>(path: string, fallback: T): Promise<T> {
    return this.withFallback(async () => {
      const body = await this.request<unknown>(path);
      return body !== null && typeof body === "object" && !Array.isArray(body)
        ? (body as T)
        : fallback;
    }, fallback);
  }

  /** Defensive read of an array endpoint (Bare or envelope-wrapped). */
  private async safeArray<T>(path: string, fallback: T[] = []): Promise<T[]> {
    return this.withFallback(async () => {
      const value = RallyApi.unwrap<unknown>(await this.request<unknown>(path));
      return Array.isArray(value) ? (value as T[]) : fallback;
    }, fallback);
  }

  /** Build a `location[directory]` deepObject query parameter. */
  private static directoryQuery(directory?: string): string {
    if (!directory) return "";
    return RallyApi.query({ "location[directory]": directory });
  }

  private static sessionPath(id: string, suffix = ""): string {
    return `/session/${encodeURIComponent(id)}${suffix}`;
  }

  /** Bare response containing `{ data, cursor }`. */
  listSessions(): Promise<SessionsResponse> {
    return this.request<SessionsResponse>("/session?limit=100&order=desc");
  }

  /** Data envelope -> SessionInfo. */
  async createSession(options: CreateSessionOptions = {}): Promise<SessionInfo> {
    const response = await this.request<DataEnvelope<SessionInfo>>("/session", {
      method: "POST",
      body: {
        ...(options.title ? { title: options.title } : {}),
        ...(options.agent ? { agent: options.agent } : {}),
        ...(options.model ? { model: options.model } : {}),
      },
    });
    return response.data;
  }

  async getSession(id: string): Promise<SessionInfo> {
    const response = await this.request<DataEnvelope<SessionInfo>>(RallyApi.sessionPath(id));
    return response.data;
  }

  /** Bare response containing `{ data, cursor }`, oldest first by default. */
  listMessages(sessionId: string, order: "asc" | "desc" = "asc"): Promise<MessagesResponse> {
    return this.request<MessagesResponse>(
      `${RallyApi.sessionPath(sessionId, "/message")}?order=${order}&limit=200`,
    );
  }

  /** Body: `{ text }`. Data envelope -> created inbox message. */
  async sendPrompt(sessionId: string, text: string): Promise<unknown> {
    const response = await this.request<DataEnvelope<unknown>>(
      RallyApi.sessionPath(sessionId, "/prompt"),
      { method: "POST", body: { text } },
    );
    return response.data;
  }

  /** NoContent response. */
  switchAgent(sessionId: string, agent: string): Promise<void> {
    return this.request<void>(RallyApi.sessionPath(sessionId, "/agent"), {
      method: "POST",
      body: { agent },
    });
  }

  /** NoContent response; `model` is a Model.Ref object. */
  switchModel(sessionId: string, model: ModelRef): Promise<void> {
    return this.request<void>(RallyApi.sessionPath(sessionId, "/model"), {
      method: "POST",
      body: { model },
    });
  }

  /** Bare response -> `{ interrupted }`. */
  interrupt(sessionId: string): Promise<{ interrupted: boolean }> {
    return this.request<{ interrupted: boolean }>(RallyApi.sessionPath(sessionId, "/interrupt"), {
      method: "POST",
    });
  }

  /** Location envelope -> AgentInfo[]. */
  async listAgents(): Promise<AgentInfo[]> {
    const response = await this.request<LocationEnvelope<AgentInfo[]>>("/agent");
    return response.data;
  }

  /** Location envelope -> ModelInfo[]. */
  async listModels(): Promise<ModelInfo[]> {
    const response = await this.request<LocationEnvelope<ModelInfo[]>>("/model");
    return response.data;
  }

  /** Location envelope -> ProviderInfo[]. */
  async listProviders(): Promise<ProviderInfo[]> {
    const response = await this.request<LocationEnvelope<ProviderInfo[]>>("/provider");
    return response.data;
  }

  // --- Added endpoints (defensive: 404 -> empty default) -------------------

  /** `GET /api/model/default` (Location envelope). */
  getDefaultModel(): Promise<ModelInfo | null> {
    return this.safeData<ModelInfo | null>("/model/default", null);
  }

  /**
   * The live server only defines `GET /api/model/default`; there is no
   * `model.default.set` operation. This attempts a POST for forward
   * compatibility and resolves to `null` when the route is absent (404).
   */
  setDefaultModel(body: ModelRef | Record<string, unknown>): Promise<ModelInfo | null> {
    return this.safeData<ModelInfo | null>("/model/default", null, { method: "POST", body });
  }

  /** `GET /api/config` (Bare). The config object is large; keep it untyped. */
  getConfig(): Promise<Record<string, unknown>> {
    return this.safeObject<Record<string, unknown>>("/config", {});
  }

  /** `GET /api/info` (Bare) -> version/build information. */
  getInfo(): Promise<Record<string, unknown>> {
    return this.safeObject<Record<string, unknown>>("/info", {});
  }

  /** `GET /api/mcp` (Location envelope). */
  listMcp(): Promise<McpServerInfo[]> {
    return this.safeArray<McpServerInfo>("/mcp");
  }

  /** `GET /api/mcp/resource` (Location envelope). */
  listMcpResources(): Promise<McpResourceInfo[]> {
    return this.safeArray<McpResourceInfo>("/mcp/resource");
  }

  /** `GET /api/project` (Bare). */
  listProjects(): Promise<ProjectInfo[]> {
    return this.safeArray<ProjectInfo>("/project");
  }

  /** `GET /api/skill` (Location envelope). */
  listSkills(): Promise<SkillInfo[]> {
    return this.safeArray<SkillInfo>("/skill");
  }

  /** `GET /api/command` (Location envelope). */
  listCommands(): Promise<CommandInfo[]> {
    return this.safeArray<CommandInfo>("/command");
  }

  /** `GET /api/credential` (Data envelope). */
  listCredentials(): Promise<CredentialInfo[]> {
    return this.safeArray<CredentialInfo>("/credential");
  }

  /** `GET /api/integration` (Location envelope). */
  listIntegrations(): Promise<IntegrationInfo[]> {
    return this.safeArray<IntegrationInfo>("/integration");
  }

  /**
   * `GET /api/session/{id}/diff` (Data envelope -> FileDiff.Info[]).
   * Returned as patch strings for the inspector UI.
   */
  getSessionDiff(id: string): Promise<string[]> {
    return this.safeArray<FileDiffInfo>(RallyApi.sessionPath(id, "/diff")).then((diffs) =>
      diffs.map((diff) => (typeof diff === "string" ? diff : diff.patch ?? JSON.stringify(diff))),
    );
  }

  /** `GET /api/vcs/status` (Location envelope -> Vcs.FileStatus[]). */
  getVcsStatus(directory?: string): Promise<VcsFileStatus[]> {
    const query = RallyApi.directoryQuery(directory);
    return this.safeArray<VcsFileStatus>(`/vcs/status${query}`);
  }

  /** `GET /api/vcs/branch` (`vcs.branch.list`, Location envelope). */
  vcsBranch(directory?: string): Promise<VcsBranchInfo[]> {
    const query = RallyApi.directoryQuery(directory);
    return this.safeArray<VcsBranchInfo>(`/vcs/branch${query}`);
  }

  /** `GET /api/fs/list` (Location envelope). Returned as file names. */
  listFiles(directory?: string, path?: string): Promise<string[]> {
    const query = RallyApi.query({
      "location[directory]": directory,
      path,
    });
    return this.safeArray<FileInfo>(`/fs/list${query}`).then((files) =>
      files.map((file) =>
        typeof file === "string"
          ? file
          : (file as { path?: string; name?: string }).path ??
            (file as { name?: string }).name ??
            JSON.stringify(file),
      ),
    );
  }

  /** `GET /api/permission/request` (`permission.request.list`, Location envelope). */
  listPermissions(): Promise<PermissionRequestInfo[]> {
    return this.safeArray<PermissionRequestInfo>("/permission/request");
  }

  /**
   * `POST /api/session/{sessionID}/permission/{requestID}/reply` — the live
   * API has no standalone `permission.reply`; both IDs are required.
   */
  replyPermission(
    sessionId: string,
    requestId: string,
    reply: PermissionReplyChoice | { decision: PermissionReplyChoice; message?: string },
  ): Promise<void> {
    const body = typeof reply === "string" ? { decision: reply } : reply;
    return this.withFallback(
      () =>
        this.request<void>(
          `${RallyApi.sessionPath(sessionId, `/permission/${encodeURIComponent(requestId)}/reply`)}`,
          { method: "POST", body },
        ),
      undefined as void,
    );
  }

  /** `GET /api/worktree` (Bare). */
  listWorktrees(): Promise<WorktreeInfo[]> {
    return this.safeArray<WorktreeInfo>("/worktree");
  }

  /** `GET /api/experimental/usage/limits` (Location envelope). */
  listUsageLimits(): Promise<UsageLimitsInfo | null> {
    return this.safeData<UsageLimitsInfo | null>("/experimental/usage/limits", null);
  }

  /**
   * No todo endpoint exists in the live OpenAPI spec. This probes the
   * customary session-scoped route and resolves to `[]` on 404.
   */
  listTodos(id?: string): Promise<TodoInfo[]> {
    const path = id ? RallyApi.sessionPath(id, "/todo") : "/todo";
    return this.safeArray<TodoInfo>(path);
  }
}
