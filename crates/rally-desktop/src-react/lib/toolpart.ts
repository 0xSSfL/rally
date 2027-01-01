/**
 * Pure normalization + presentation helpers for tool parts and subagent
 * results. No React, no fetching: everything here is unit-testable.
 *
 * Backend truth (verified against the server):
 * - Tool part: `{ type: "tool", id, name, executed?, state, time }` where
 *   `state = { status, input?, content?, metadata?, error? }` and status is
 *   exactly `streaming | running | completed | error`.
 *   - streaming: `input` is the raw, possibly partial, JSON **string**.
 *   - running: `input` is an object; `metadata` is `{}` (progress metadata
 *     arrives ephemerally over SSE and replaces it).
 *   - completed: `input` object, non-empty `content` of text/file entries,
 *     optional open `metadata` map. No title/output/tool fields exist.
 *   - error: `input`, `error: { type, message, status? }`, optional
 *     `content` / `metadata`.
 * - A completed `subagent` part with `metadata: { sessionID, status:
 *   "running" }` means the child was **spawned**, not that it finished. The
 *   result arrives later as a `type: "synthetic"` message whose metadata is
 *   `{ source: "subagent", childID, agent, state }` and whose text wraps the
 *   body in `<subagent ...>...</subagent>`.
 * - A finished `experimental_image_generate` background job reports as a
 *   synthetic message with metadata `{ source: "experimental_image_generate",
 *   jobID, state, path }` and text wrapping the outcome in
 *   `<image id="…" state="…">…</image>`; the metadata path is the requested
 *   stem (no extension), the body names the exact saved file.
 */

export type ToolStatus = "streaming" | "running" | "completed" | "error" | "unknown";

/** Icon names this module can return; a subset of components/icons IconName. */
export type ToolIconName =
  | "terminal"
  | "file"
  | "search"
  | "globe"
  | "bot"
  | "check"
  | "info"
  | "cube"
  | "spark"
  | "users"
  | "folder"
  | "command"
  | "plug"
  | "wrench"
  | "book"
  | "database"
  | "image";

export interface ToolContentEntry {
  type: string;
  text?: string;
  uri?: string;
  mime?: string;
  name?: string;
}

export interface ToolError {
  type?: string;
  message: string;
  status?: number | string;
}

export interface NormalizedTool {
  /** Call id (`part.id`); stable React key. Empty when the server omitted it. */
  id: string;
  /** Raw tool name as sent by the server, e.g. `grep`, `team_claim`. */
  name: string;
  /** Human-readable label, e.g. `Web search`, `Team claim`. */
  label: string;
  icon: ToolIconName;
  status: ToolStatus;
  /** Status string exactly as received (for honest "unknown" display). */
  rawStatus: string;
  /** Parsed input object, or null while streaming / when absent. */
  input: Record<string, unknown> | null;
  /** Raw input string while streaming (partial JSON), else null. */
  inputRaw: string | null;
  content: ToolContentEntry[];
  metadata: Record<string, unknown>;
  error: ToolError | null;
  executed?: boolean;
  time: { created?: number; ran?: number; completed?: number };
}

type Record_ = Record<string, unknown>;

function isRecord(value: unknown): value is Record_ {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function str(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

function num(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

const KNOWN_STATUSES: readonly string[] = ["streaming", "running", "completed", "error"];

export function normalizeStatus(raw: unknown): ToolStatus {
  return typeof raw === "string" && KNOWN_STATUSES.includes(raw)
    ? (raw as ToolStatus)
    : "unknown";
}

/** True while the call has not reached a terminal state we recognise. */
export function isToolActive(status: ToolStatus): boolean {
  return status === "streaming" || status === "running";
}

const LABELS: Record<string, string> = {
  shell: "Ran command",
  bash: "Ran command",
  read: "Read file",
  write: "Wrote file",
  edit: "Edited file",
  patch: "Edited file",
  apply_patch: "Edited file",
  grep: "Searched files",
  glob: "Listed files",
  list: "Listed files",
  webfetch: "Read web page",
  websearch: "Searched web",
  question: "Question",
  todowrite: "Todo list",
  todo: "Todo list",
  execute: "Ran code",
  skill: "Skill",
  subagent: "Subagent",
  task: "Subagent",
  experimental_image_generate: "Generate image",
};

/** Split a namespaced tool name (`mcp__server__do_thing`, `server.do-thing`). */
export function splitToolName(name: string): { namespace?: string; base: string } {
  if (name.includes("__")) {
    const segments = name.split("__").filter(Boolean);
    const base = segments[segments.length - 1] ?? name;
    // `mcp__<server>__<tool>`: the leading `mcp` is transport, not identity.
    const namespaceSegments = segments.slice(0, -1).filter((seg) => seg !== "mcp");
    const namespace = namespaceSegments.join(" · ");
    return namespace ? { namespace, base } : { base };
  }
  const dotted = name.match(/^([\w-]+)[./]([\w-]+)$/);
  if (dotted && !(name in LABELS)) return { namespace: dotted[1], base: dotted[2] ?? name };
  return { base: name };
}

function titleWords(raw: string): string {
  const words = raw.replace(/[_-]+/g, " ").trim();
  return words.length > 0 ? words[0]!.toUpperCase() + words.slice(1) : raw;
}

/**
 * Human-readable tool label. Known tools get a fixed label, `team_*` tools
 * read as "Team …", and MCP-namespaced names keep their server visible:
 * `mcp__github__create_issue` → "Github · Create issue".
 */
export function humanizeToolName(name: string): string {
  if (!name) return "Tool";
  const known = LABELS[name];
  if (known) return known;
  if (name.startsWith("team_")) return `Team ${name.slice(5).replace(/[_-]+/g, " ")}`;
  const { namespace, base } = splitToolName(name);
  const baseLabel = LABELS[base] ?? titleWords(base);
  if (namespace) return `${titleWords(namespace)} · ${baseLabel}`;
  return baseLabel;
}

export function toolIcon(name: string): ToolIconName {
  const { namespace, base } = splitToolName(name);
  if (name.startsWith("team_")) return "users";
  switch (base) {
    case "shell":
    case "bash":
      return "terminal";
    case "read":
    case "write":
    case "edit":
    case "patch":
    case "apply_patch":
      return "file";
    case "grep":
    case "glob":
    case "websearch":
      return "search";
    case "list":
      return "folder";
    case "webfetch":
      return "globe";
    case "subagent":
    case "task":
      return "bot";
    case "todowrite":
    case "todo":
      return "check";
    case "question":
      return "info";
    case "execute":
      return "command";
    case "skill":
      return "spark";
    case "experimental_image_generate":
      return "image";
    default:
      return namespace ? "plug" : "wrench";
  }
}

/** Visible status text; never icon-only, and unknown stays honestly unknown. */
export function statusLabel(tool: Pick<NormalizedTool, "status" | "rawStatus">): string {
  switch (tool.status) {
    case "streaming":
      return "Preparing";
    case "running":
      return "Running";
    case "completed":
      return "Completed";
    case "error":
      return "Failed";
    default:
      return tool.rawStatus ? `Unknown status (${tool.rawStatus})` : "Unknown status";
  }
}

function normalizeContent(raw: unknown): ToolContentEntry[] {
  if (!Array.isArray(raw)) return [];
  const entries: ToolContentEntry[] = [];
  for (const entry of raw) {
    if (!isRecord(entry)) continue;
    entries.push({
      type: str(entry.type) ?? "text",
      text: typeof entry.text === "string" ? entry.text : undefined,
      uri: str(entry.uri) ?? str(entry.url),
      mime: str(entry.mime) ?? str(entry.mimeType),
      name: str(entry.name),
    });
  }
  return entries;
}

function normalizeError(raw: unknown): ToolError | null {
  if (typeof raw === "string" && raw.length > 0) return { message: raw };
  if (!isRecord(raw)) return null;
  const message = str(raw.message) ?? str(raw.error) ?? "Tool failed";
  return {
    type: str(raw.type),
    message,
    status: num(raw.status) ?? str(raw.status),
  };
}

/**
 * Normalize one raw content part. Returns null for non-tool parts so callers
 * can render parts in stream order and branch on the result. Defensive about
 * shape drift (state as a bare string, fields hoisted onto the part) but the
 * canonical shape above is what the server sends.
 */
export function normalizeToolPart(part: unknown): NormalizedTool | null {
  if (!isRecord(part) || part.type !== "tool") return null;
  const state = isRecord(part.state) ? part.state : {};
  const rawStatus =
    (typeof part.state === "string" ? part.state : undefined) ??
    str(state.status) ??
    str(part.status) ??
    "";
  const status = normalizeStatus(rawStatus);
  const rawInput = state.input ?? part.input;
  const name = str(part.name) ?? str(part.tool) ?? "tool";
  const time = isRecord(part.time) ? part.time : isRecord(state.time) ? state.time : {};
  return {
    id: str(part.id) ?? "",
    name,
    label: humanizeToolName(name),
    icon: toolIcon(name),
    status,
    rawStatus,
    input: isRecord(rawInput) ? rawInput : null,
    inputRaw: typeof rawInput === "string" ? rawInput : null,
    content: normalizeContent(state.content ?? part.content),
    metadata: isRecord(state.metadata)
      ? state.metadata
      : isRecord(part.metadata)
        ? part.metadata
        : {},
    error: status === "error" ? (normalizeError(state.error ?? part.error) ?? { message: "Tool failed" }) : normalizeError(state.error ?? part.error),
    executed: typeof part.executed === "boolean" ? part.executed : undefined,
    time: {
      created: num(time.created),
      ran: num(time.ran),
      completed: num(time.completed),
    },
  };
}

/** Merge ephemeral SSE progress metadata over a running tool's metadata. */
export function withProgressMetadata(
  tool: NormalizedTool,
  progress: Record<string, unknown> | undefined,
): NormalizedTool {
  if (!progress || !isToolActive(tool.status)) return tool;
  return { ...tool, metadata: { ...tool.metadata, ...progress } };
}

/**
 * Best-effort field extraction from a still-streaming (partial JSON) input
 * string, so the card can show the command/path before the input completes.
 */
export function streamingInputField(raw: string, keys: readonly string[]): string | undefined {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (isRecord(parsed)) {
      for (const key of keys) {
        const value = str(parsed[key]);
        if (value) return value;
      }
    }
    return undefined;
  } catch {
    // Partial JSON: pull `"key": "value…` out with a tolerant scan.
    for (const key of keys) {
      const match = raw.match(
        new RegExp(`"${key}"\\s*:\\s*"((?:[^"\\\\]|\\\\.)*)`),
      );
      if (match?.[1]) {
        try {
          return JSON.parse(`"${match[1]}"`) as string;
        } catch {
          return match[1];
        }
      }
    }
    return undefined;
  }
}

function inputString(tool: NormalizedTool, keys: readonly string[]): string | undefined {
  if (tool.input) {
    for (const key of keys) {
      const value = str(tool.input[key]);
      if (value) return value;
    }
    return undefined;
  }
  if (tool.inputRaw) return streamingInputField(tool.inputRaw, keys);
  return undefined;
}

export interface TodoItem {
  content: string;
  status: string;
  priority?: string;
}

export function toolTodos(tool: NormalizedTool): TodoItem[] {
  const stored = tool.metadata.todos;
  const raw = Array.isArray(stored) && stored.length > 0 ? stored : tool.input?.todos;
  if (!Array.isArray(raw)) return [];
  const todos: TodoItem[] = [];
  for (const entry of raw) {
    if (typeof entry === "string") todos.push({ content: entry, status: "pending" });
    else if (isRecord(entry)) {
      const content = str(entry.content) ?? str(entry.title) ?? str(entry.text);
      if (content) {
        todos.push({
          content,
          status: str(entry.status) ?? "pending",
          priority: str(entry.priority),
        });
      }
    }
  }
  return todos;
}

export interface NestedToolCall {
  tool: string;
  label: string;
  icon: ToolIconName;
  status: ToolStatus;
  rawStatus: string;
  input?: unknown;
}

/**
 * Human one-liner for a nested call's input: only fields a person reads
 * (url, query, path, title…). Raw code, JSON and internal IDs (tabID…)
 * never show in the activity list; the raw modal has the full payload.
 */
export function nestedInputSummary(input: unknown): string {
  if (typeof input === "string") {
    const text = input.trim();
    if (!text || /[=;{}]/.test(text) || /\b\w*ID\b/.test(text)) return "";
    return text.split("\n")[0] ?? "";
  }
  if (!isRecord(input)) return "";
  for (const key of ["url", "query", "title", "path", "filePath", "pattern", "name", "description"]) {
    const value = str(input[key]);
    if (value) return value;
  }
  return "";
}

/** `execute` metadata: the nested calls it made, with honest statuses. */
export function nestedToolCalls(tool: NormalizedTool): NestedToolCall[] {
  const raw = tool.metadata.toolCalls;
  if (!Array.isArray(raw)) return [];
  const calls: NestedToolCall[] = [];
  for (const entry of raw) {
    if (!isRecord(entry)) continue;
    const name = str(entry.tool) ?? str(entry.name) ?? "tool";
    const rawStatus = str(entry.status) ?? "";
    calls.push({
      tool: name,
      label: humanizeToolName(name),
      icon: toolIcon(name),
      status: normalizeStatus(rawStatus),
      rawStatus,
      input: entry.input,
    });
  }
  return calls;
}

export interface DiffFile {
  file: string;
  status?: string;
  additions?: number;
  deletions?: number;
  patch?: string;
}

export function diffFiles(tool: NormalizedTool): DiffFile[] {
  const raw = tool.metadata.files;
  if (!Array.isArray(raw)) return [];
  const files: DiffFile[] = [];
  for (const entry of raw) {
    if (!isRecord(entry)) continue;
    const file = str(entry.file) ?? str(entry.path);
    if (!file) continue;
    files.push({
      file,
      status: str(entry.status),
      additions: num(entry.additions),
      deletions: num(entry.deletions),
      patch: typeof entry.patch === "string" ? entry.patch : undefined,
    });
  }
  return files;
}

export function diffTotals(tool: NormalizedTool): { additions: number; deletions: number } | null {
  const files = diffFiles(tool);
  if (files.length === 0) return null;
  let additions = 0;
  let deletions = 0;
  let seen = false;
  for (const file of files) {
    if (file.additions !== undefined || file.deletions !== undefined) seen = true;
    additions += file.additions ?? 0;
    deletions += file.deletions ?? 0;
  }
  return seen ? { additions, deletions } : null;
}

export interface QuestionAnswer {
  header?: string;
  question?: string;
  answers: string[];
}

export function questionAnswers(tool: NormalizedTool): QuestionAnswer[] {
  const rawQuestions = tool.input?.questions;
  const questions: Array<{ header?: string; question?: string }> = [];
  if (Array.isArray(rawQuestions)) {
    for (const entry of rawQuestions) {
      if (isRecord(entry)) {
        questions.push({ header: str(entry.header), question: str(entry.question) });
      }
    }
  }
  if (questions.length === 0) {
    const single = inputString(tool, ["question", "header"]);
    if (single) questions.push({ question: single });
  }
  const rawAnswers = tool.metadata.answers;
  const answerLists: string[][] = [];
  if (Array.isArray(rawAnswers)) {
    if (questions.length <= 1 && rawAnswers.every((entry) => typeof entry === "string")) {
      // One question, several selected options.
      if (rawAnswers.length > 0) answerLists.push(rawAnswers as string[]);
    } else {
      for (const entry of rawAnswers) {
        if (Array.isArray(entry)) {
          answerLists.push(entry.filter((v): v is string => typeof v === "string"));
        } else if (typeof entry === "string") answerLists.push([entry]);
      }
    }
  } else if (isRecord(rawAnswers)) {
    for (const value of Object.values(rawAnswers)) {
      if (Array.isArray(value)) {
        answerLists.push(value.filter((v): v is string => typeof v === "string"));
      } else if (typeof value === "string") answerLists.push([value]);
    }
  }
  const count = Math.max(questions.length, answerLists.length);
  const result: QuestionAnswer[] = [];
  for (let i = 0; i < count; i += 1) {
    result.push({ ...questions[i], answers: answerLists[i] ?? [] });
  }
  return result;
}

/**
 * One-line summary of what the tool was asked to do. Per-tool key priority:
 * a grep shows its pattern (not the path it searched), a shell its command,
 * a webfetch its URL, and so on.
 */
export function toolSummary(tool: NormalizedTool): string {
  const { base } = splitToolName(tool.name);
  switch (base) {
    case "shell":
    case "bash":
      return inputString(tool, ["command", "description"]) ?? "";
    case "read":
    case "write":
    case "edit":
    case "patch":
    case "apply_patch":
    case "list": {
      const path = inputString(tool, ["filePath", "path", "file"]);
      if (path) return path;
      const files = diffFiles(tool);
      return files.length > 0 ? files.map((f) => f.file).join(", ") : "";
    }
    case "grep": {
      const pattern = inputString(tool, ["pattern", "query"]);
      if (!pattern) return "";
      const scope = inputString(tool, ["path", "include"]);
      return scope ? `${pattern}  in ${scope}` : pattern;
    }
    case "glob": {
      const pattern = inputString(tool, ["pattern"]);
      if (!pattern) return "";
      const scope = inputString(tool, ["path"]);
      return scope ? `${pattern}  in ${scope}` : pattern;
    }
    case "webfetch":
      return inputString(tool, ["url"]) ?? "";
    case "websearch":
      return inputString(tool, ["query"]) ?? "";
    case "question": {
      const first = questionAnswers(tool)[0];
      return first?.header ?? first?.question ?? "";
    }
    case "todowrite":
    case "todo": {
      const todos = toolTodos(tool);
      if (todos.length === 0) return "";
      const done = todos.filter((t) => t.status === "completed").length;
      return `${done}/${todos.length} done`;
    }
    case "execute": {
      // Human label only: a model-written description, or what the code
      // touches ("browser code"). Raw code/IDs never leak into the row —
      // the raw modal still shows the full payload on demand.
      const calls = nestedToolCalls(tool);
      const rawDescription = inputString(tool, ["description"])?.split("\n")[0]?.trim();
      // A model-written description must not leak code/IDs into the row.
      const description =
        rawDescription && !/[=;{}]|\btabID\b|\bconst\b|=>/.test(rawDescription)
          ? rawDescription
          : undefined;
      const code = inputString(tool, ["code"]) ?? "";
      const subject = description || (/\bbrowser\b/.test(code) ? "browser code" : "");
      if (calls.length > 0) {
        return subject
          ? `${subject} · ${calls.length} call${calls.length === 1 ? "" : "s"}`
          : `${calls.length} nested call${calls.length === 1 ? "" : "s"}`;
      }
      return subject;
    }
    case "skill":
      return inputString(tool, ["id", "name", "skill"]) ?? "";
    case "subagent":
    case "task":
      return inputString(tool, ["description", "name", "agent"]) ?? "";
    case "experimental_image_generate":
      return inputString(tool, ["prompt", "path"]) ?? "";
    default: {
      if (tool.name.startsWith("team_")) {
        return (
          inputString(tool, ["description", "title", "task", "name", "id", "claimId", "taskId"]) ??
          ""
        );
      }
      return (
        inputString(tool, [
          "description",
          "title",
          "query",
          "url",
          "command",
          "pattern",
          "filePath",
          "path",
          "name",
          "id",
          "prompt",
        ]) ?? ""
      );
    }
  }
}

/** Joined text output, or "" when the tool produced none. */
export function toolOutputText(tool: NormalizedTool): string {
  return tool.content
    .filter((entry) => entry.type === "text" && typeof entry.text === "string")
    .map((entry) => entry.text ?? "")
    .join("\n")
    .trim();
}

export function toolOutputFiles(tool: NormalizedTool): ToolContentEntry[] {
  return tool.content.filter((entry) => entry.type === "file" && entry.uri);
}

const IMAGE_PATH = /\.(png|jpe?g|gif|webp|bmp|svg|avif)$/i;

/** Image files this tool viewed (read of an image), for thumbnail rows. */
export function viewedImageFiles(
  tool: Pick<NormalizedTool, "name" | "input" | "content">,
): ToolContentEntry[] {
  if (splitToolName(tool.name).base !== "read") return [];
  return tool.content.filter(
    (entry) =>
      entry.type === "file" &&
      entry.uri &&
      ((entry.mime ?? "").startsWith("image/") || IMAGE_PATH.test(entry.name ?? entry.uri)),
  );
}

/** True when a read tool viewed an image (output file or image path). */
export function isImageViewTool(
  tool: Pick<NormalizedTool, "name" | "input" | "content"> &
    Partial<Pick<NormalizedTool, "status">>,
): boolean {
  if (splitToolName(tool.name).base !== "read") return false;
  // A failed/running read has not viewed anything yet.
  if (tool.status && tool.status !== "completed") return false;
  if (viewedImageFiles(tool).length > 0) return true;
  const path =
    typeof tool.input?.filePath === "string"
      ? tool.input.filePath
      : typeof tool.input?.path === "string"
        ? tool.input.path
        : "";
  return IMAGE_PATH.test(path);
}

export interface ExitInfo {
  /** Chip text, e.g. `exit 0`, `exit 1`, `timeout`, `killed`, `SIGTERM`. */
  label: string;
  ok: boolean;
  exit?: number;
  signal?: string;
  timeout: boolean;
  killed: boolean;
  truncated: boolean;
}

/** Shell-style exit metadata, when the tool reported any. */
export function exitInfo(tool: NormalizedTool): ExitInfo | null {
  const meta = tool.metadata;
  const exit = num(meta.exit);
  const signal = str(meta.signal);
  const timeout = meta.timeout === true;
  const killed = meta.killed === true;
  const truncated = meta.truncated === true;
  if (exit === undefined && !signal && !timeout && !killed) return null;
  const label = timeout
    ? "timeout"
    : killed
      ? "killed"
      : signal
        ? signal
        : `exit ${exit}`;
  return {
    label,
    ok: exit === 0 && !signal && !timeout && !killed,
    exit,
    signal,
    timeout,
    killed,
    truncated,
  };
}

/**
 * Elapsed/run duration in ms. Terminal tools measure ran→completed (falling
 * back to created); active tools measure start→`now` so the UI can tick.
 */
export function toolDurationMs(tool: NormalizedTool, now: number = Date.now()): number | null {
  const start = tool.time.ran ?? tool.time.created;
  if (start === undefined) return null;
  const end = tool.time.completed ?? (isToolActive(tool.status) ? now : undefined);
  if (end === undefined) return null;
  return Math.max(0, end - start);
}

export function formatDuration(ms: number): string {
  if (ms < 1_000) return `${Math.round(ms)}ms`;
  const seconds = ms / 1_000;
  if (seconds < 60) return `${seconds < 10 ? seconds.toFixed(1) : Math.round(seconds)}s`;
  const minutes = Math.floor(seconds / 60);
  const rest = Math.round(seconds % 60);
  if (minutes < 60) return rest > 0 ? `${minutes}m ${rest}s` : `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  return `${hours}h ${minutes % 60}m`;
}

/** Readable input rows for the expanded card (not only raw JSON). */
export interface InputRow {
  key: string;
  /** Display value; multiline for long strings / nested structures. */
  value: string;
  multiline: boolean;
}

export function inputRows(tool: NormalizedTool): InputRow[] {
  if (!tool.input) return [];
  const rows: InputRow[] = [];
  for (const [key, value] of Object.entries(tool.input)) {
    if (value === undefined || value === null) continue;
    if (typeof value === "string") {
      rows.push({ key, value, multiline: value.includes("\n") || value.length > 120 });
    } else if (typeof value === "number" || typeof value === "boolean") {
      rows.push({ key, value: String(value), multiline: false });
    } else {
      rows.push({ key, value: JSON.stringify(value, null, 2), multiline: true });
    }
  }
  return rows;
}

// ---------------------------------------------------------------------------
// Subagents
// ---------------------------------------------------------------------------

export interface SubagentSpawn {
  childID: string;
  /** True when the spawn part completed: the child exists and was working. */
  spawned: boolean;
}

export function isSubagentTool(tool: NormalizedTool): boolean {
  return tool.name === "subagent" || tool.name === "task";
}

/**
 * A completed part that only acknowledges background work started:
 * subagent spawn, image job, or a shell call moved to background
 * (`metadata.status === "running"`). The work itself has not finished,
 * so these stay visible cards labelled "Started · background", never
 * counted or shown as completed.
 */
export function isBackgroundAck(tool: NormalizedTool): boolean {
  return (
    tool.status === "completed" &&
    (isSubagentTool(tool) ||
      tool.name === "experimental_image_generate" ||
      tool.metadata.status === "running")
  );
}

/**
 * Child session id from a subagent part, when known. A completed part with
 * `metadata.status === "running"` is a spawn acknowledgement — the child is
 * still working and its result has not arrived yet.
 */
export function subagentSpawn(tool: NormalizedTool): SubagentSpawn | null {
  if (!isSubagentTool(tool)) return null;
  const childID = str(tool.metadata.sessionID) ?? str(tool.metadata.childID);
  if (!childID) return null;
  return { childID, spawned: tool.status === "completed" };
}

export interface SubagentInput {
  name?: string;
  agent?: string;
  description?: string;
  prompt?: string;
}

export function subagentInput(tool: NormalizedTool): SubagentInput {
  return {
    name: inputString(tool, ["name"]),
    agent: inputString(tool, ["agent", "agentName", "subagent_type"]),
    description: inputString(tool, ["description"]),
    prompt: inputString(tool, ["prompt"]),
  };
}

export type SyntheticState = "completed" | "error" | "cancelled" | "unknown";

export interface SyntheticSubagentResult {
  childID?: string;
  agent?: string;
  state: SyntheticState;
  rawState: string;
  /** Body with the `<subagent …>` wrapper stripped. */
  body: string;
}

interface MessageLike {
  id?: string;
  type?: string;
  text?: string;
  content?: Array<{ type?: string; text?: string; id?: string }>;
  metadata?: Record<string, unknown>;
  error?: { type?: string; message?: string };
  time?: { created?: number; completed?: number };
  [key: string]: unknown;
}

function messageText(message: MessageLike): string {
  if (typeof message.text === "string" && message.text.length > 0) return message.text;
  return (message.content ?? [])
    .filter((part) => part.type === "text" && typeof part.text === "string")
    .map((part) => part.text ?? "")
    .join("\n");
}

/** Strip a `<subagent …>body</subagent>` wrapper, keeping the inner body. */
export function stripSubagentTags(text: string): string {
  const match = text.match(/<subagent\b[^>]*>([\s\S]*?)<\/subagent>/);
  return (match ? match[1]! : text).trim();
}

/**
 * Parse a synthetic subagent-result message, or null when the message is not
 * one. Detection is by metadata (`source: "subagent"`) with the wrapper tag
 * as a fallback for older payloads.
 */
export function parseSyntheticSubagent(message: MessageLike): SyntheticSubagentResult | null {
  if (message.type !== "synthetic") return null;
  const meta = isRecord(message.metadata) ? message.metadata : {};
  const text = messageText(message);
  const tagged = /<subagent\b/.test(text);
  if (meta.source !== "subagent" && !tagged) return null;
  const rawState = str(meta.state) ?? "";
  const state: SyntheticState =
    rawState === "completed" || rawState === "error" || rawState === "cancelled"
      ? rawState
      : "unknown";
  return {
    childID: str(meta.childID) ?? str(meta.sessionID),
    agent: str(meta.agent) ?? str(meta.agentName),
    state,
    rawState,
    body: stripSubagentTags(text),
  };
}

export interface SyntheticImageResult {
  state: SyntheticState;
  rawState: string;
  /** Outcome text with the `<image …>` wrapper stripped; never empty. */
  body: string;
  /** Exact saved file when the body names one, else the metadata path. */
  path?: string;
  /** Model reference from the body, e.g. `openai/gpt-image-2`. */
  model?: string;
}

/**
 * Parse a synthetic image-job notice, or null when the message is not one.
 * Detection is by metadata (`source: "experimental_image_generate"`) with
 * the `<image …>` wrapper as a fallback. The body is the server's own
 * outcome text — success ("Image request finished. Saved image: …") or the
 * failure reason — and is kept verbatim so an error is never swallowed
 * behind a generic label. The metadata path is only the requested stem,
 * so the exact saved path is read from the body when present.
 */
export function parseSyntheticImage(message: MessageLike): SyntheticImageResult | null {
  if (message.type !== "synthetic") return null;
  const meta = isRecord(message.metadata) ? message.metadata : {};
  const text = messageText(message);
  const tag = text.match(/<image\b([^>]*)>([\s\S]*?)<\/image>/);
  if (meta.source !== "experimental_image_generate" && !tag) return null;
  const tagState = tag?.[1]?.match(/\bstate="([^"]*)"/)?.[1];
  const rawState = str(meta.state) ?? tagState ?? "";
  const state: SyntheticState =
    rawState === "completed" || rawState === "error" || rawState === "cancelled"
      ? rawState
      : "unknown";
  const body = (tag ? tag[2]! : text).trim();
  const saved = body.match(/Saved image:\s*(.+?)\s*\(([^()]+)\)\.?\s*(?:\n|$)/);
  return {
    state,
    rawState,
    body:
      body ||
      (state === "error"
        ? "Image generation failed, but no error text was recorded."
        : "No image result text was recorded."),
    path: saved?.[1]?.trim() ?? str(meta.path),
    model: saved?.[2]?.trim(),
  };
}

export interface SyntheticShellResult {
  state: SyntheticState;
  rawState: string;
  /** Command from the wrapper tag (metadata carries no command). */
  command?: string;
  /** Output with the `<shell …>` wrapper stripped; never contains the tags. */
  body: string;
  exit?: number;
  signal?: string;
  /** True when the command was killed by a timeout (metadata is boolean). */
  timedOut: boolean;
  /** Timeout limit in seconds, when the body notice records it. */
  timeoutSeconds?: number;
  killed: boolean;
  truncated: boolean;
  /** True for commands the user ran themselves (`userNotification`). */
  byUser: boolean;
}

/**
 * Parse a synthetic shell-result notice, or null when the message is not
 * one. The backend (`ShellResult.notification`) wraps output in
 * `<shell id state command>…</shell>` for the model and stamps
 * `source: "shell"` metadata with exit/signal/timeout; the GUI must turn
 * that into a tool card, never render the raw wrapper as markdown.
 * Detection is by metadata with the wrapper tag as a fallback for older
 * payloads. The command attribute is not escaped by the backend, so it is
 * read greedily up to the closing `">` of the opening tag.
 */
export function parseSyntheticShell(message: MessageLike): SyntheticShellResult | null {
  if (message.type !== "synthetic") return null;
  const meta = isRecord(message.metadata) ? message.metadata : {};
  const text = messageText(message);
  const byUser = text.startsWith("The following shell command was executed by the user:");
  // The opening tag ends at the first `">\n` after `command="` — the
  // command itself may contain `>` (redirects) and quotes, so the body
  // is sliced from that match end, never from a `[^>]*>` tag scan.
  const opening = text.match(/<shell\b([\s\S]*?)">\n/);
  if (meta.source !== "shell" && !opening && !/<shell\b/.test(text)) return null;
  const command = opening?.[1]?.match(/\bcommand="([\s\S]*)$/)?.[1];
  const tagState = opening?.[1]?.match(/\bstate="([^"]*)"/)?.[1];
  const rawState = str(meta.state) ?? tagState ?? "";
  const state: SyntheticState =
    rawState === "completed" || rawState === "error" || rawState === "cancelled"
      ? rawState
      : "unknown";
  let body: string;
  if (opening?.index !== undefined) {
    const rest = text.slice(opening.index + opening[0].length);
    // Last closing tag wins: output may contain a literal `</shell>`.
    const close = rest.lastIndexOf("</shell>");
    body = (close >= 0 ? rest.slice(0, close) : rest).trim();
  } else {
    body = text
      .replace(/^The following shell command was executed by the user:\n?/, "")
      .replace(/<\/?shell\b[^>]*>/g, "")
      .trim();
  }
  const num = (value: unknown): number | undefined =>
    typeof value === "number" && Number.isFinite(value) ? value : undefined;
  // The backend appends its notice at the END of the body
  // ("Command timed out after 120 seconds…\nExit code: 143 (SIGTERM)"),
  // so body fallback matches are anchored to the tail — output that
  // merely echoes "Exit code: 1" must not fake a failure chip.
  // Metadata wins when both exist; metadata `timeout` is a boolean.
  const tail = body.slice(-400);
  const bodyExit = tail.match(/Exit code:\s*(-?\d+)(?:\s*\(([^)]+)\))?\s*$/);
  const bodyTimeout = tail.match(
    /Command timed out(?: after\s+([\d.]+)\s+seconds)?\. If it needs longer and isn't waiting for input, rerun with a larger timeout\.(?:\n+Exit code:\s*(?:-?\d+(?:\s*\([^)]+\))?|unknown))?\s*$/,
  );
  const timedOut = meta.timeout === true || bodyTimeout !== null;
  return {
    state,
    rawState,
    command: command?.trim() || undefined,
    body,
    exit: num(meta.exit) ?? (bodyExit ? Number(bodyExit[1]) : undefined),
    signal: str(meta.signal) ?? bodyExit?.[2],
    timedOut,
    timeoutSeconds: bodyTimeout?.[1] ? Number(bodyTimeout[1]) : undefined,
    killed: meta.killed === true,
    truncated: meta.truncated === true,
    byUser,
  };
}

export type TranscriptRow<T extends MessageLike> =
  | { kind: "message"; message: T }
  | {
      kind: "synthetic-group";
      /** Stable key: first message id of the run. */
      key: string;
      childID?: string;
      agent?: string;
      /** Latest state in the run. */
      state: SyntheticState;
      results: Array<{ message: T; result: SyntheticSubagentResult }>;
    };

/**
 * Plan transcript rows: consecutive synthetic results for the same child
 * (follow-up turns) collapse into one grouped card, and exact duplicates
 * (same child, state and body — e.g. a redelivered event) are dropped.
 * Everything else keeps its stream position.
 */
export function planTranscriptRows<T extends MessageLike>(
  messages: readonly T[],
): Array<TranscriptRow<T>> {
  const rows: Array<TranscriptRow<T>> = [];
  for (const message of messages) {
    const result = parseSyntheticSubagent(message);
    if (!result) {
      rows.push({ kind: "message", message });
      continue;
    }
    const last = rows[rows.length - 1];
    if (
      last?.kind === "synthetic-group" &&
      result.childID !== undefined &&
      last.childID === result.childID
    ) {
      const duplicate = last.results.some(
        (entry) => entry.result.state === result.state && entry.result.body === result.body,
      );
      if (!duplicate) last.results.push({ message, result });
      last.state = result.state;
      if (result.agent) last.agent = result.agent;
      continue;
    }
    rows.push({
      kind: "synthetic-group",
      key: message.id ?? `synthetic-${rows.length}`,
      childID: result.childID,
      agent: result.agent,
      state: result.state,
      results: [{ message, result }],
    });
  }
  return rows;
}

export type AssistantGroupEntry<T> =
  | { kind: "tool"; part: T; index: number; tool: NormalizedTool }
  | { kind: "thought"; part: T; index: number; text: string };

/** Backwards-compatible alias for tool-only consumers. */
export type ToolGroupEntry<T> = Extract<AssistantGroupEntry<T>, { kind: "tool" }>;

export type AssistantPartPlan<T> =
  | { kind: "part"; part: T; index: number }
  | { kind: "tool-group"; key: string; entries: Array<AssistantGroupEntry<T>> };

/**
 * Group each run of consecutive tool/thought parts so the transcript can
 * keep the whole run collapsed behind one summary, TUI-style
 * (`+ 2 commands · 1 edit · 1 thought`). Any other part (including an
 * empty live text placeholder) breaks the run: narration that belongs
 * between two tools must stay between them, never after both. Thoughts
 * join the group only when reasoning is shown; hidden reasoning is
 * omitted entirely rather than counted.
 */
export function planAssistantParts<T extends { type?: string; id?: string; text?: string }>(
  parts: readonly T[],
  options: { includeReasoning?: boolean } = {},
): Array<AssistantPartPlan<T>> {
  const includeReasoning = options.includeReasoning ?? true;
  const plan: Array<AssistantPartPlan<T>> = [];
  const pushEntry = (entry: AssistantGroupEntry<T>, key: string) => {
    const last = plan[plan.length - 1];
    if (last?.kind === "tool-group") {
      last.entries.push(entry);
      return;
    }
    plan.push({ kind: "tool-group", key, entries: [entry] });
  };
  const groupableTool = (part: T | undefined) => {
    if (!part || part.type === "reasoning") return null;
    const tool = normalizeToolPart(part);
    return tool && !isBackgroundAck(tool) ? tool : null;
  };
  for (let index = 0; index < parts.length; index++) {
    const part = parts[index]!;
    if (part.type === "reasoning") {
      // Hidden or still-empty reasoning is omitted, never counted.
      if (!includeReasoning || !(part.text ?? "").trim()) continue;
      // A thought run before narration + tools folds into that tool
      // group, so the transcript reads narration → collapsed
      // thought+tools → narration instead of a lone "1 thought" pill
      // above the message. Thoughts already trailing a tool group stay
      // with it; thought-only runs (no tools after the narration) keep
      // their own group in stream position.
      if (plan[plan.length - 1]?.kind !== "tool-group") {
        // Scan past narration and visible non-groupable parts (subagent
        // / image ack cards, files) to the next groupable tool: an ack
        // first must not resurrect the lone thought pill. Stop the scan
        // at narration after an ack/file so thoughts never jump past a
        // later answer; with no tool at all, thoughts move after the
        // ack/file instead of sitting above the narration. Pure
        // thought → narration keeps stream position.
        const thoughts: Array<AssistantGroupEntry<T>> = [];
        const intervening: Array<{ part: T; index: number }> = [];
        let sawVisibleCard = false;
        let k = index;
        while (k < parts.length && !groupableTool(parts[k])) {
          const scanned = parts[k]!;
          if (scanned.type === "reasoning") {
            if ((scanned.text ?? "").trim()) {
              thoughts.push({ kind: "thought", part: scanned, index: k, text: scanned.text ?? "" });
            }
          } else if (scanned.type === "text" && sawVisibleCard) {
            break;
          } else {
            if (scanned.type !== "text") sawVisibleCard = true;
            intervening.push({ part: scanned, index: k });
          }
          k++;
        }
        if (intervening.length > 0 && (groupableTool(parts[k]) || sawVisibleCard)) {
          for (const entry of intervening) plan.push({ kind: "part", ...entry });
          plan.push({
            kind: "tool-group",
            key: part.id || `thoughts:${index}`,
            entries: thoughts,
          });
          index = k - 1;
          continue;
        }
      }
      pushEntry(
        { kind: "thought", part, index, text: part.text ?? "" },
        part.id || `thoughts:${index}`,
      );
      continue;
    }
    const tool = normalizeToolPart(part);
    // Subagent/image parts stay visible cards: their "completed" status is
    // only a spawn/job-start acknowledgement, so a group summary would
    // claim completion while the child/job is still running.
    if (!tool || isBackgroundAck(tool)) {
      plan.push({ kind: "part", part, index });
      continue;
    }
    pushEntry(
      { kind: "tool", part, index, tool },
      tool.id || part.id || `tools:${index}`,
    );
  }
  return plan;
}

export type TurnBlock<M extends MessageLike> =
  | { kind: "message"; key: string; message: M }
  | Extract<TranscriptRow<M>, { kind: "synthetic-group" }>
  | {
      kind: "assistant-part";
      key: string;
      message: M;
      part: NonNullable<M["content"]>[number];
      index: number;
      streaming: boolean;
      /** Last text part of its message (streaming caret anchor). */
      lastText: boolean;
    }
  | {
      kind: "tool-group";
      key: string;
      entries: Array<
        AssistantGroupEntry<NonNullable<M["content"]>[number]> & { messageId: string }
      >;
    }
  | { kind: "assistant-actions"; key: string; message: M }
  | { kind: "assistant-working"; key: string; message: M }
  | { kind: "assistant-error"; key: string; message: M; errorText: string };

/**
 * Plan a whole transcript into render blocks, aggregating tool/thought
 * runs ACROSS assistant step messages within one turn. The server stores
 * each agent step as its own assistant message (thought + one tool), so
 * grouping per message explodes one turn into a row per step
 * (`1 command · 1 thought` × 7) where the TUI shows one summary
 * (`4 commands · 6 thoughts · 2 reads`). Adjacent tool-groups from
 * consecutive step messages merge here; narration, user messages,
 * synthetic results and visible cards (subagent/image/file) break the
 * run, so narration always stays before the tools it introduces and
 * between the runs it separates. Empty text placeholders never break a
 * run. Message actions are deferred until the run they follow ends, so
 * they cannot split a group either.
 */
export function planTurnBlocks<M extends MessageLike>(
  messages: readonly M[],
  options: { includeReasoning?: boolean } = {},
): Array<TurnBlock<M>> {
  const includeReasoning = options.includeReasoning ?? true;
  // A failed step that the router recovered from is followed by a
  // provider-failover notice; its red "Turn failed" card would contradict
  // the fallback answer, so the notice alone carries that story.
  const recoveredErrorIds = new Set<string>();
  messages.forEach((message, index) => {
    const next = messages[index + 1];
    if (
      message.id &&
      next?.type === "synthetic" &&
      next.metadata?.notice === "provider-failover"
    ) {
      recoveredErrorIds.add(message.id);
    }
  });
  const blocks: Array<TurnBlock<M>> = [];
  let pendingActions: Array<TurnBlock<M>> = [];
  const flushActions = () => {
    blocks.push(...pendingActions);
    pendingActions = [];
  };
  for (const row of planTranscriptRows(messages)) {
    if (row.kind === "synthetic-group") {
      flushActions();
      blocks.push(row);
      continue;
    }
    const message = row.message;
    // Internal system notices (environment/context injections) are for
    // the model, never the transcript.
    if (message.type === "system") continue;
    if (message.type !== "assistant") {
      // Rows that render nothing (empty synthetic/other notes) must not
      // break a tool run or leave a spacing gap.
      const text = messageText(message);
      if (
        message.type !== "user" &&
        !text.trim() &&
        !parseSyntheticSubagent(message) &&
        !parseSyntheticImage(message)
      ) {
        continue;
      }
      flushActions();
      blocks.push({ kind: "message", key: message.id ?? `message-${blocks.length}`, message });
      continue;
    }
    const parts = message.content ?? [];
    const streaming = message.time?.completed === undefined;
    const renderable = parts.some(
      (part) =>
        part.type === "tool" ||
        part.type === "file" ||
        (part.type === "text" && typeof part.text === "string" && part.text.trim().length > 0) ||
        (includeReasoning &&
          part.type === "reasoning" &&
          typeof part.text === "string" &&
          part.text.trim().length > 0),
    );
    if (!renderable) {
      // A failed step (provider limit, auth, …) often has empty content:
      // surface its error instead of silently dropping the turn.
      const errorText = message.error?.message?.trim();
      if (errorText && !(message.id && recoveredErrorIds.has(message.id))) {
        flushActions();
        blocks.push({
          kind: "assistant-error",
          key: `${message.id ?? "assistant"}:error`,
          message,
          errorText,
        });
        continue;
      }
      if (streaming) {
        flushActions();
        blocks.push({
          kind: "assistant-working",
          key: `${message.id ?? "assistant"}:working`,
          message,
        });
      }
      continue;
    }
    let lastTextIndex = -1;
    parts.forEach((part, index) => {
      if (part.type === "text" && part.text) lastTextIndex = index;
    });
    for (const entry of planAssistantParts(parts, { includeReasoning })) {
      if (entry.kind === "tool-group") {
        const entries = entry.entries.map((groupEntry) => ({
          ...groupEntry,
          messageId: message.id ?? "",
        }));
        const last = blocks[blocks.length - 1];
        if (last?.kind === "tool-group") {
          // Pending actions from an earlier narration land after the
          // merged run; they never split it.
          last.entries.push(...entries);
        } else {
          blocks.push({
            kind: "tool-group",
            key: `${message.id ?? "assistant"}:${entry.key}`,
            entries,
          });
        }
        continue;
      }
      const { part, index } = entry;
      // Empty placeholders render nothing and must not split a run.
      if (part.type === "text" && !(part.text ?? "").trim()) continue;
      if (part.type === "reasoning" && !(part.text ?? "").trim()) continue;
      blocks.push({
        kind: "assistant-part",
        key: `${message.id ?? "assistant"}:${part.id ?? index}`,
        message,
        part,
        index,
        streaming,
        lastText: index === lastTextIndex,
      });
    }
    const errorText = message.error?.message?.trim();
    if (errorText && !(message.id && recoveredErrorIds.has(message.id))) {
      flushActions();
      blocks.push({
        kind: "assistant-error",
        key: `${message.id ?? "assistant"}:error`,
        message,
        errorText,
      });
    }
    const text = parts
      .filter((part) => part.type === "text" && typeof part.text === "string")
      .map((part) => part.text ?? "")
      .join("\n");
    if (text.trim().length > 0 && !streaming) {
      // One actions row per turn, for the latest narration/answer: a row
      // under every step narration is spacing noise between tool runs.
      pendingActions = [{
        kind: "assistant-actions",
        key: `${message.id ?? "assistant"}:actions`,
        message,
      }];
    }
  }
  flushActions();
  return blocks;
}

/** Coarse category for the collapsed summary breakdown. */
export function toolCategory(name: string): string {
  const { base } = splitToolName(name);
  switch (base) {
    case "shell":
    case "bash":
    case "execute":
      return "command";
    case "edit":
    case "write":
    case "patch":
    case "apply_patch":
      return "edit";
    case "read":
    case "list":
      return "read";
    case "grep":
    case "glob":
      return "search";
    case "webfetch":
    case "websearch":
      return "web";
    case "subagent":
    case "task":
      return "subagent";
    default:
      return "tool";
  }
}

const CATEGORY_ORDER = ["image", "command", "edit", "read", "search", "web", "subagent", "thought", "tool"] as const;
const CATEGORY_PLURALS: Record<string, string> = {
  command: "commands",
  edit: "edits",
  read: "reads",
  search: "searches",
  web: "web calls",
  subagent: "subagents",
  thought: "thoughts",
  tool: "tools",
};

export interface ToolGroupSummary {
  count: number;
  thoughts: number;
  active: number;
  completed: number;
  failed: number;
  unknown: number;
  /** Aggregate status: failure wins, then active, then unknown. */
  status: ToolStatus;
  /** Category breakdown, e.g. `2 commands · 1 edit · 1 thought`. */
  title: string;
  /** Distinct tool labels in first-use order, e.g. `Grep · Shell · Read`. */
  labels: string;
  /** e.g. `1 running · 2 completed`, `1 failed · 2 completed`; empty for thought-only. */
  statusText: string;
}

/** Summary for a collapsed group: category breakdown and honest statuses. */
export function summarizeToolGroup(
  tools: readonly Pick<NormalizedTool, "name" | "label" | "status">[] &
    readonly Partial<Pick<NormalizedTool, "input" | "content">>[],
  thoughts = 0,
): ToolGroupSummary {
  const active = tools.filter((tool) => isToolActive(tool.status)).length;
  const completed = tools.filter((tool) => tool.status === "completed").length;
  const failed = tools.filter((tool) => tool.status === "error").length;
  const unknown = tools.filter((tool) => tool.status === "unknown").length;
  const status: ToolStatus =
    failed > 0
      ? "error"
      : active > 0
        ? "running"
        : unknown > 0
          ? "unknown"
          : "completed";
  const preparing = tools.filter((tool) => tool.status === "streaming").length;
  const running = tools.filter((tool) => tool.status === "running").length;
  const statusParts: string[] = [];
  if (running > 0) statusParts.push(`${running} running`);
  if (preparing > 0) statusParts.push(`${preparing} preparing`);
  if (failed > 0) statusParts.push(`${failed} failed`);
  if (completed > 0) statusParts.push(`${completed} completed`);
  if (unknown > 0) statusParts.push(`${unknown} unknown`);
  const counts = new Map<string, number>();
  for (const tool of tools) {
    const category =
      tool.input !== undefined && tool.content !== undefined &&
      isImageViewTool({ name: tool.name, input: tool.input, content: tool.content, status: tool.status })
        ? "image"
        : toolCategory(tool.name);
    counts.set(category, (counts.get(category) ?? 0) + 1);
  }
  if (thoughts > 0) counts.set("thought", thoughts);
  const title = CATEGORY_ORDER.filter((category) => counts.has(category))
    .map((category) => {
      const count = counts.get(category)!;
      if (category === "image") return `Viewed ${count} image${count === 1 ? "" : "s"}`;
      return `${count} ${count === 1 ? category : CATEGORY_PLURALS[category]}`;
    })
    .join(" · ");
  return {
    count: tools.length,
    thoughts,
    active,
    completed,
    failed,
    unknown,
    status,
    title: title || "No tools",
    labels: [...new Set(tools.map((tool) => tool.label))].join(" · "),
    statusText: statusParts.join(" · "),
  };
}

export interface LiveFragment {
  assistantMessageID: string;
  kind: "text" | "reasoning";
  /** Per-kind fragment index from the publisher (0, 1, … within the message). */
  ordinal: number;
  /** Global part sequence across kinds, when the server provides it. */
  partOrdinal?: number;
  text: string;
  ended: boolean;
}

export type LiveFragmentOverlay = ReadonlyMap<string, LiveFragment>;

function liveFragmentKey(f: Pick<LiveFragment, "assistantMessageID" | "kind" | "ordinal">): string {
  return `${f.assistantMessageID}:${f.kind}:${f.ordinal}`;
}

/**
 * Fold one SSE text/reasoning event into the live overlay. Durable REST
 * text stays empty until the fragment ends, while tool parts render at
 * once — without this overlay tools appear before the agent narration
 * that preceded them. Returns the same map when the event is unrelated.
 */
export function applyLiveFragmentEvent(
  overlay: LiveFragmentOverlay,
  type: string,
  payload: Record<string, unknown>,
): LiveFragmentOverlay {
  const match = /^session\.(text|reasoning)\.(started|delta|ended)$/.exec(type);
  if (!match) return overlay;
  const assistantMessageID = str(payload.assistantMessageID);
  const ordinal = typeof payload.ordinal === "number" ? payload.ordinal : undefined;
  if (!assistantMessageID || ordinal === undefined) return overlay;
  const kind = match[1] as LiveFragment["kind"];
  const phase = match[2]!;
  const key = liveFragmentKey({ assistantMessageID, kind, ordinal });
  const previous = overlay.get(key);
  const partOrdinal =
    typeof payload.partOrdinal === "number" ? payload.partOrdinal : previous?.partOrdinal;
  let text = previous?.text ?? "";
  let ended = previous?.ended ?? false;
  if (phase === "delta") {
    const delta = str(payload.delta) ?? str(payload.text) ?? "";
    if (!delta && previous) return overlay;
    text += delta;
  } else if (phase === "ended") {
    text = str(payload.text) ?? text;
    ended = true;
  } else if (previous) {
    return overlay;
  }
  const next = new Map(overlay);
  next.set(key, { assistantMessageID, kind, ordinal, partOrdinal, text, ended });
  return next;
}

/**
 * Merge live fragments into REST messages in place: the nth part of a
 * kind receives the nth fragment's text while REST is empty/shorter.
 * A fragment whose placeholder part has not landed yet is inserted at
 * its global `partOrdinal` slot — holding it invisible while the tool
 * parts after it already render is exactly the "tools before the agent
 * message" bug. Without a partOrdinal (legacy server) it stays held:
 * appending would put narration after the tools it preceded.
 */
export function mergeLiveFragments<T extends MessageLike>(
  messages: readonly T[],
  overlay: LiveFragmentOverlay,
): T[] {
  if (overlay.size === 0) return [...messages];
  const byMessage = new Map<string, LiveFragment[]>();
  for (const fragment of overlay.values()) {
    const list = byMessage.get(fragment.assistantMessageID) ?? [];
    list.push(fragment);
    byMessage.set(fragment.assistantMessageID, list);
  }
  return messages.map((message) => {
    const fragments = message.id ? byMessage.get(message.id) : undefined;
    if (!fragments) return message;
    let changed = false;
    const seen: Record<string, number> = {};
    const matched = new Set<LiveFragment>();
    const content = (message.content ?? []).map((part) => {
      if (part.type !== "text" && part.type !== "reasoning") return part;
      const ordinal = seen[part.type] ?? 0;
      seen[part.type] = ordinal + 1;
      const fragment = fragments.find((f) => f.kind === part.type && f.ordinal === ordinal);
      if (!fragment) return part;
      matched.add(fragment);
      if (fragment.text.length <= (part.text?.length ?? 0)) return part;
      changed = true;
      return { ...part, text: fragment.text };
    });
    // Placeholder not landed yet: insert at the global slot so pre-tool
    // narration renders before the collapsed tool group, T3-clean
    // (narration → tools → narration), instead of staying invisible
    // while later tool parts already show. Ascending partOrdinal keeps
    // final indices correct as earlier slots fill in.
    const held = fragments
      .filter(
        (f) =>
          !matched.has(f) && f.partOrdinal !== undefined && f.text.trim().length > 0,
      )
      .sort((a, b) => a.partOrdinal! - b.partOrdinal!);
    for (const fragment of held) {
      const at = Math.min(fragment.partOrdinal!, content.length);
      content.splice(at, 0, { type: fragment.kind, text: fragment.text });
      changed = true;
    }
    return changed ? { ...message, content } : message;
  });
}

/** Drop overlay entries REST has caught up with (ended + identical text). */
export function pruneLiveFragments<T extends MessageLike>(
  messages: readonly T[],
  overlay: LiveFragmentOverlay,
): LiveFragmentOverlay {
  if (overlay.size === 0) return overlay;
  const next = new Map(overlay);
  for (const message of messages) {
    if (!message.id || !message.content) continue;
    const seen: Record<string, number> = {};
    for (const part of message.content) {
      if (part.type !== "text" && part.type !== "reasoning") continue;
      const ordinal = seen[part.type] ?? 0;
      seen[part.type] = ordinal + 1;
      const key = liveFragmentKey({
        assistantMessageID: message.id,
        kind: part.type,
        ordinal,
      });
      const fragment = next.get(key);
      if (fragment?.ended && part.text === fragment.text) next.delete(key);
    }
    if (message.time?.completed !== undefined) {
      for (const [key, fragment] of next) {
        if (fragment.assistantMessageID === message.id && fragment.ended) next.delete(key);
      }
    }
  }
  return next.size === overlay.size ? overlay : next;
}

export type ChildStatus = "working" | "done" | "failed" | "cancelled" | "waiting" | "unknown";

export interface ChildStatusInput {
  /** From `GET /api/session/active`; undefined when that lookup failed. */
  active?: boolean;
  /** Latest synthetic result state for this child, if it arrived. */
  syntheticState?: SyntheticState;
  /** Session `outcome` field, when the server reports one. */
  outcome?: string;
  /** A permission request is blocking the child right now. */
  waitingApproval?: boolean;
  /** Live SSE said the child started a (follow-up) execution. */
  liveWorking?: boolean;
  /** Live SSE terminal signal, before the synthetic message lands. */
  liveTerminal?: "done" | "failed" | "cancelled";
}

/**
 * Honest child status. Live signals win over historical ones (a follow-up
 * turn after a completed result is "working" again); with no signal at all
 * the answer is "unknown", never a guessed success.
 */
export function deriveChildStatus(input: ChildStatusInput): ChildStatus {
  if (input.waitingApproval) return "waiting";
  if (input.liveWorking || input.active === true) return "working";
  if (input.liveTerminal) return input.liveTerminal;
  switch (input.syntheticState) {
    case "completed":
      return "done";
    case "error":
      return "failed";
    case "cancelled":
      return "cancelled";
    default:
      break;
  }
  const outcome = input.outcome?.toLowerCase() ?? "";
  if (["completed", "complete", "success", "succeeded", "done"].includes(outcome)) {
    return "done";
  }
  if (["error", "failed", "failure"].includes(outcome)) return "failed";
  if (["cancelled", "canceled", "interrupted", "aborted"].includes(outcome)) return "cancelled";
  return "unknown";
}

export function childStatusLabel(status: ChildStatus): string {
  switch (status) {
    case "working":
      return "Working";
    case "done":
      return "Done";
    case "failed":
      return "Failed";
    case "cancelled":
      return "Cancelled";
    case "waiting":
      return "Waiting for approval";
    default:
      return "Status unknown";
  }
}

/**
 * Interpret one SSE event addressed to a child session. Returns the activity
 * update to apply, or null when the event says nothing about the child.
 * `payload` is the event's `data` object (`{ sessionID, ... }`).
 */
export interface ChildEventUpdate {
  activity?: string;
  snippet?: string;
  waitingApproval?: boolean;
  liveWorking?: boolean;
  liveTerminal?: "done" | "failed" | "cancelled";
  /** Refetch the child session / active set to settle the status. */
  refetch?: boolean;
}

export function childEventUpdate(
  type: string,
  payload: Record<string, unknown>,
): ChildEventUpdate | null {
  switch (type) {
    case "session.tool.input.started": {
      const name = str(payload.name) ?? str(payload.tool) ?? str(payload.toolName);
      return {
        activity: name ? `Preparing ${humanizeToolName(name)}` : "Preparing a tool call",
        liveWorking: true,
        waitingApproval: false,
      };
    }
    case "session.tool.called": {
      const name = str(payload.name) ?? str(payload.tool) ?? str(payload.toolName);
      return {
        activity: name ? `Running ${humanizeToolName(name)}` : "Running a tool",
        liveWorking: true,
        waitingApproval: false,
      };
    }
    case "session.tool.success":
    case "session.tool.failed": {
      const name = str(payload.name) ?? str(payload.tool) ?? str(payload.toolName);
      return {
        activity: name
          ? `${humanizeToolName(name)} ${type.endsWith("failed") ? "failed" : "finished"}`
          : type.endsWith("failed")
            ? "A tool failed"
            : "A tool finished",
        liveWorking: true,
      };
    }
    case "session.text.delta": {
      const delta = str(payload.delta) ?? str(payload.text) ?? str(payload.content);
      return delta ? { snippet: delta, liveWorking: true } : { liveWorking: true };
    }
    // The server publishes `session.execution.*` (rally-schema SessionEvent);
    // the bare `execution.*` spellings are kept for older servers.
    case "session.execution.started":
    case "execution.started":
      return { activity: "Working", liveWorking: true, waitingApproval: false };
    case "session.execution.succeeded":
    case "execution.succeeded":
      return { liveWorking: false, liveTerminal: "done", waitingApproval: false, refetch: true };
    case "session.execution.failed":
    case "execution.failed":
      return { liveWorking: false, liveTerminal: "failed", waitingApproval: false, refetch: true };
    case "session.execution.interrupted":
    case "execution.interrupted":
      return {
        liveWorking: false,
        liveTerminal: "cancelled",
        waitingApproval: false,
        refetch: true,
      };
    case "permission.asked":
      return { activity: "Waiting for approval", waitingApproval: true };
    default:
      return null;
  }
}
