/**
 * Per-turn changes + rewind/fork.
 *
 * The server already snapshots the working tree around every assistant
 * step, and `GET /api/session/{id}/diff?from=<userMessageID>` returns the
 * immutable patch for exactly that turn (snapshot tree → snapshot tree).
 * That is the primary source here. When it returns nothing (history that
 * predates snapshots, a turn that only ran shell commands, an older
 * server), the UI falls back to the file edits recorded on the turn's own
 * tool parts (`state.metadata.files`, written by the edit/write/patch
 * tools) — and labels which source it is showing, because the fallback
 * misses shell-made changes and is not a snapshot.
 *
 * Rewind uses the server's staged revert: `revert/stage` restores files
 * to their state before the chosen user message *immediately* and returns
 * the diff it undid; `revert/clear` puts the files back; `revert/commit`
 * keeps the restore and drops the messages from that point on. Fork uses
 * `session.fork` with `before` — a copy of the thread up to (not
 * including) the chosen prompt, which is also how "edit this prompt and
 * rerun" works without touching the original thread.
 */
import { api, type MessageInfo, type SessionInfo } from "./api";

// ---------------------------------------------------------------------------
// Turn derivation (pure)
// ---------------------------------------------------------------------------

export interface TurnFileEdit {
  file: string;
  status?: string;
  additions?: number;
  deletions?: number;
  patch?: string;
  /** Tool that recorded the edit (`edit`, `write`, `patch`, …). */
  tool: string;
}

export interface Turn {
  /** The user message that opened the turn; the diff/fork/revert anchor. */
  userMessageId: string;
  prompt: string;
  createdAt?: number;
  assistantMessages: number;
  /** File edits derived from the turn's tool parts (fallback source). */
  edits: TurnFileEdit[];
  additions: number;
  deletions: number;
  /** True when any edit lacked counts, so totals are a floor, not exact. */
  totalsPartial: boolean;
}

const EDIT_TOOLS = new Set(["edit", "write", "patch", "apply_patch", "multiedit"]);

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function str(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

function num(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

/** File edits recorded on one tool part, from metadata or its input path. */
export function toolPartEdits(part: {
  name?: string;
  state?: { status?: string; input?: unknown; metadata?: Record<string, unknown> };
}): TurnFileEdit[] {
  const tool = part.name ?? "";
  const metadata = part.state?.metadata;
  const rawFiles = isRecord(metadata) ? metadata.files : undefined;
  if (Array.isArray(rawFiles)) {
    const edits: TurnFileEdit[] = [];
    for (const entry of rawFiles) {
      if (!isRecord(entry)) continue;
      const file = str(entry.file) ?? str(entry.path);
      if (!file) continue;
      edits.push({
        file,
        status: str(entry.status),
        additions: num(entry.additions),
        deletions: num(entry.deletions),
        patch: typeof entry.patch === "string" ? entry.patch : undefined,
        tool: tool || "edit",
      });
    }
    if (edits.length > 0) return edits;
  }
  // No recorded diff: an edit-tool call still names the file it touched.
  // Only completed calls count — a streaming/failed edit may not have landed.
  if (EDIT_TOOLS.has(tool) && part.state?.status === "completed" && isRecord(part.state.input)) {
    const file =
      str(part.state.input.path) ?? str(part.state.input.filePath) ?? str(part.state.input.file);
    if (file) return [{ file, tool }];
  }
  return [];
}

/**
 * Group a transcript into turns: each user message opens a turn, and the
 * assistant messages after it (until the next user message) belong to it.
 * Synthetic messages (subagent reports) do not open turns. Oldest first.
 */
export function deriveTurns(messages: readonly MessageInfo[]): Turn[] {
  const turns: Turn[] = [];
  let current: Turn | null = null;
  for (const message of messages) {
    if (message.type === "user") {
      current = {
        userMessageId: message.id,
        prompt: typeof message.text === "string" ? message.text : "",
        createdAt: message.time?.created,
        assistantMessages: 0,
        edits: [],
        additions: 0,
        deletions: 0,
        totalsPartial: false,
      };
      turns.push(current);
      continue;
    }
    if (!current || message.type !== "assistant") continue;
    current.assistantMessages += 1;
    for (const part of message.content ?? []) {
      if (part.type !== "tool") continue;
      for (const edit of toolPartEdits(part)) {
        current.edits.push(edit);
        if (edit.additions === undefined && edit.deletions === undefined) {
          current.totalsPartial = true;
        }
        current.additions += edit.additions ?? 0;
        current.deletions += edit.deletions ?? 0;
      }
    }
  }
  return turns;
}

/** Merge a turn's edits per file (last patch wins, counts add up). */
export function mergeTurnEdits(edits: readonly TurnFileEdit[]): TurnFileEdit[] {
  const byFile = new Map<string, TurnFileEdit>();
  for (const edit of edits) {
    const existing = byFile.get(edit.file);
    if (!existing) {
      byFile.set(edit.file, { ...edit });
      continue;
    }
    existing.additions =
      existing.additions === undefined && edit.additions === undefined
        ? undefined
        : (existing.additions ?? 0) + (edit.additions ?? 0);
    existing.deletions =
      existing.deletions === undefined && edit.deletions === undefined
        ? undefined
        : (existing.deletions ?? 0) + (edit.deletions ?? 0);
    if (edit.patch) existing.patch = edit.patch;
    if (edit.status) existing.status = edit.status;
  }
  return [...byFile.values()].sort((a, b) => a.file.localeCompare(b.file));
}

// ---------------------------------------------------------------------------
// Server calls
// ---------------------------------------------------------------------------

export interface TurnDiffFile {
  file: string;
  status?: string;
  additions: number;
  deletions: number;
  patch: string;
}

/**
 * `GET /api/session/{id}/diff?from=<userMessageID>&context=3` — the
 * snapshot patch for one turn. Empty when the server has no snapshot for
 * it; throws on transport/HTTP failure so the UI can say so honestly.
 */
export async function loadTurnDiff(
  sessionId: string,
  userMessageId: string,
  signal?: AbortSignal,
): Promise<TurnDiffFile[]> {
  const rows = await api<unknown>(
    `/session/${encodeURIComponent(sessionId)}/diff?from=${encodeURIComponent(userMessageId)}&context=3`,
    { signal },
  );
  if (!Array.isArray(rows)) return [];
  const files: TurnDiffFile[] = [];
  for (const row of rows) {
    if (!isRecord(row)) continue;
    const file = str(row.file) ?? str(row.path);
    if (!file) continue;
    files.push({
      file,
      status: str(row.status),
      additions: num(row.additions) ?? 0,
      deletions: num(row.deletions) ?? 0,
      patch: typeof row.patch === "string" ? row.patch : "",
    });
  }
  return files;
}

/**
 * `POST /api/session/{id}/fork` — copy the thread. With `before`, the copy
 * ends just before that message (the edit-prompt-and-rerun anchor);
 * without it, the whole thread is copied.
 */
export async function forkSession(
  sessionId: string,
  before?: string,
): Promise<SessionInfo> {
  const session = await api<SessionInfo>(`/session/${encodeURIComponent(sessionId)}/fork`, {
    method: "POST",
    body: before ? { before } : {},
  });
  if (!session || typeof session.id !== "string" || session.id.length === 0) {
    throw new Error("The server answered without a forked session.");
  }
  return session;
}

export interface StagedRewind {
  messageID: string;
  files: TurnDiffFile[];
}

/**
 * `POST /api/session/{id}/revert/stage` — restores files to their state
 * before `userMessageId` *now* and returns what was undone. Reversible
 * with {@link clearRewind} until {@link commitRewind}.
 */
export async function stageRewind(
  sessionId: string,
  userMessageId: string,
): Promise<StagedRewind> {
  const revert = await api<Record<string, unknown>>(
    `/session/${encodeURIComponent(sessionId)}/revert/stage`,
    { method: "POST", body: { messageID: userMessageId, files: true } },
  );
  const files: TurnDiffFile[] = [];
  if (Array.isArray(revert?.files)) {
    for (const row of revert.files) {
      if (!isRecord(row)) continue;
      const file = str(row.file) ?? str(row.path);
      if (!file) continue;
      files.push({
        file,
        status: str(row.status),
        additions: num(row.additions) ?? 0,
        deletions: num(row.deletions) ?? 0,
        patch: typeof row.patch === "string" ? row.patch : "",
      });
    }
  }
  return { messageID: str(revert?.messageID) ?? userMessageId, files };
}

/** `DELETE /api/session/{id}/revert` — undo a staged rewind (files back). */
export async function clearRewind(sessionId: string): Promise<void> {
  await api<void>(`/session/${encodeURIComponent(sessionId)}/revert`, { method: "DELETE" });
}

/**
 * `POST /api/session/{id}/revert/commit` — keep the staged restore and
 * drop the messages from the rewind point on.
 */
export async function commitRewind(sessionId: string): Promise<void> {
  await api<void>(`/session/${encodeURIComponent(sessionId)}/revert/commit`, {
    method: "POST",
    body: {},
  });
}
