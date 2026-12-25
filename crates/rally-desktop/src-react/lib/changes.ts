/**
 * Changes panel data layer: the `vcs.*` HTTP routes and the unified-diff
 * parser that feeds the inline diff viewer.
 *
 * Every request is scoped to a project directory through the server's
 * `location[directory]` parameter. `loadChanges` tolerates a missing `/vcs`
 * info route and turns "no VCS provider" / HTTP 503 into `NotGitRepositoryError`
 * so the UI can show a dedicated empty state.
 */
import { ApiError, api } from "./api";

export type ChangeStatus = "added" | "deleted" | "modified";

export interface VcsBranch {
  current?: string;
  default?: string;
}

/** `GET /vcs` */
export interface VcsInfo {
  provider?: string;
  branch?: VcsBranch;
}

/** One row of `GET /vcs/status`. */
export interface VcsStatusFile {
  file: string;
  additions: number;
  deletions: number;
  status: ChangeStatus;
}

/** One row of `GET /vcs/diff?mode=working…`. `more` means the server truncated it. */
export interface VcsDiffFile extends VcsStatusFile {
  patch: string;
  more?: true;
}

export interface ChangesResult {
  /** Current branch name, or `null` when HEAD is detached. */
  branch: string | null;
  files: VcsStatusFile[];
  diffs: VcsDiffFile[];
}

/**
 * How often the open Changes panel silently re-reads the working tree.
 * The server only pushes `vcs.branch.updated` over SSE — there is no
 * worktree-change event — so a short poll while the panel is open (and
 * the document visible) is what makes external edits appear live.
 */
export const CHANGES_POLL_MS = 3000;

/**
 * Cheap fingerprint of a load result: a silent refresh whose fingerprint
 * matches the state on screen is dropped, so polling never re-renders
 * (or collapses) an unchanged list. Patch text is hashed, not retained.
 */
export function changesFingerprint(result: ChangesResult): string {
  let hash = 5381;
  const mix = (text: string) => {
    for (let i = 0; i < text.length; i++) hash = ((hash << 5) + hash + text.charCodeAt(i)) | 0;
  };
  mix(result.branch ?? "");
  for (const file of result.files) {
    mix(`${file.file}\0${file.status}\0${file.additions}\0${file.deletions}\0`);
  }
  for (const diff of result.diffs) {
    mix(diff.file);
    mix(diff.patch);
    if (diff.more) mix("more");
  }
  return `${result.files.length}:${result.diffs.length}:${hash}`;
}

/** Rendering caps: larger patches / files past this count are never parsed. */
export const MAX_DIFF_BYTES = 256 * 1024;
export const MAX_DIFF_FILES = 100;
export const DIFF_TOO_LARGE_MESSAGE = "Diff too large";

/** Thrown when the requested directory is not a version-controlled repository. */
export class NotGitRepositoryError extends Error {
  constructor(message = "This folder isn't a git repository.") {
    super(message);
    this.name = "NotGitRepositoryError";
  }
}

const locationParam = (directory: string) => `location[directory]=${encodeURIComponent(directory)}`;

const encoder = new TextEncoder();

/** True when the patch exceeds the per-file rendering cap. */
export function patchTooLarge(patch: string): boolean {
  // UTF-8 is never shorter than the UTF-16 length, so this fast path is exact.
  if (patch.length > MAX_DIFF_BYTES) return true;
  return encoder.encode(patch).byteLength > MAX_DIFF_BYTES;
}

/** True when a file at `index` must not have its diff rendered. */
export function skipPatch(index: number, patch: string): boolean {
  return index >= MAX_DIFF_FILES || patchTooLarge(patch);
}

async function vcsRequest<T>(path: string, signal?: AbortSignal): Promise<T> {
  try {
    return await api<T>(path, { signal });
  } catch (error) {
    if (error instanceof ApiError && error.status === 503) {
      throw new NotGitRepositoryError();
    }
    throw error;
  }
}

/**
 * Load branch info, working-tree status and working-tree diffs for `directory`.
 * `/vcs` failures are tolerated; a provider-less `/vcs` answer or a 503 from
 * status/diff means the folder is not a repository.
 */
export async function loadChanges(directory: string, signal?: AbortSignal): Promise<ChangesResult> {
  const location = locationParam(directory);
  const [info, status, diffs] = await Promise.all([
    api<VcsInfo>(`/vcs?${location}`, { signal }).catch(() => null),
    vcsRequest<VcsStatusFile[]>(`/vcs/status?${location}`, signal),
    vcsRequest<VcsDiffFile[]>(
      `/vcs/diff?mode=working&context=3&untracked=files&${location}`,
      signal,
    ),
  ]);

  if (info && !info.provider) throw new NotGitRepositoryError();

  const branch = info?.branch?.current ?? null;
  return {
    branch,
    files: Array.isArray(status) ? status : [],
    diffs: Array.isArray(diffs) ? diffs : [],
  };
}

// ---------------------------------------------------------------------------
// Unified diff parser
// ---------------------------------------------------------------------------

export type DiffLineKind = "add" | "del" | "context" | "hunk" | "meta";

export interface DiffLine {
  kind: DiffLineKind;
  /** Raw line text, without its trailing newline (and without `\r`). */
  text: string;
  /** Line number in the old file (deletions and context lines). */
  oldLine?: number;
  /** Line number in the new file (additions and context lines). */
  newLine?: number;
}

const HUNK_HEADER = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/;

function parseCount(value: string | undefined): number {
  return value === undefined ? 1 : Number(value);
}

/**
 * Split a unified diff into typed lines. Hunk line counters follow the
 * `@@ -oldStart,oldCount +newStart,newCount @@` header, so `---` / `+++` file
 * headers are only treated as meta outside a hunk, and `\ No newline at end of
 * file` never consumes a line number. Binary patches (`Binary files … differ`,
 * `GIT binary patch`) have no hunks and come back as meta lines.
 */
export function parsePatch(patch: string): DiffLine[] {
  const result: DiffLine[] = [];
  if (!patch) return result;

  const rawLines = patch.split("\n");
  if (rawLines.length > 0 && rawLines[rawLines.length - 1] === "") rawLines.pop();

  let oldLine = 0;
  let newLine = 0;
  let oldRemaining = 0;
  let newRemaining = 0;
  let inHunk = false;

  for (const raw of rawLines) {
    const text = raw.endsWith("\r") ? raw.slice(0, -1) : raw;

    // "\ No newline at end of file" annotates the preceding line; it belongs
    // to no side's line numbering and can appear between a - and a + line.
    if (text.startsWith("\\")) {
      result.push({ kind: "meta", text });
      continue;
    }

    const hunk = HUNK_HEADER.exec(text);
    if (hunk) {
      oldLine = Number(hunk[1]);
      oldRemaining = parseCount(hunk[2]);
      newLine = Number(hunk[3]);
      newRemaining = parseCount(hunk[4]);
      inHunk = oldRemaining > 0 || newRemaining > 0;
      result.push({ kind: "hunk", text });
      continue;
    }

    if (inHunk && oldRemaining <= 0 && newRemaining <= 0) inHunk = false;

    if (inHunk) {
      if (text.startsWith("+")) {
        result.push({ kind: "add", text, newLine: newLine++ });
        newRemaining--;
        continue;
      }
      if (text.startsWith("-")) {
        result.push({ kind: "del", text, oldLine: oldLine++ });
        oldRemaining--;
        continue;
      }
      if (text.startsWith(" ") || text === "") {
        result.push({ kind: "context", text, oldLine: oldLine++, newLine: newLine++ });
        oldRemaining--;
        newRemaining--;
        continue;
      }
      // A non-diff line inside a hunk means the hunk ended early (malformed).
      inHunk = false;
    }

    result.push({ kind: "meta", text });
  }

  return result;
}
