/**
 * Comment-on-diff/file → composer: the pure formatting and draft-keeping
 * logic behind the inline comment boxes in ChangesPane and FilesPane.
 *
 * A confirmed comment is handed to the composer through the same window
 * event the transcript selection toolbar uses (`rally:selection-insert`,
 * see components/selectionToolbar.tsx): chat.tsx appends the text as a
 * blockquote to the visible composer's draft, focuses it and leaves the
 * caret at the end. Nothing is auto-sent. Because the composer blockquotes
 * every line, {@link formatCommentForComposer} produces a self-contained
 * block — header with path + line range, the snippet in a code fence, then
 * the user's comment under its own label — that stays readable quoted.
 *
 * Drafts live in a module-level store, not component state: the details
 * panel unmounts a pane when its tab switches, and a half-written comment
 * must survive that. The store is session-only (nothing is persisted).
 */
import type { DiffLine } from "./changes";
import { maskSecrets } from "./maskSecrets";

/** Which pane a comment target belongs to; open-box state is kept per pane. */
export type CommentScope = "changes" | "files";

export type CommentKind = "diff-file" | "diff-hunk" | "file" | "file-selection";

export interface CommentTarget {
  scope: CommentScope;
  kind: CommentKind;
  /** Repository-/project-relative path, as shown in the pane. */
  path: string;
  /** First line the comment is about (1-based), when known. */
  startLine?: number;
  /** Last line the comment is about (1-based), when known. */
  endLine?: number;
  /**
   * Which side of a diff the line numbers refer to. `"old"` means the lines
   * were deleted, so the range is labelled as deleted lines. Defaults to
   * the new/current file.
   */
  lineSide?: "new" | "old";
  /** Raw diff or file text the comment is about; truncated when formatted. */
  snippet?: string;
  /** Code-fence info string (`"diff"`, a file extension, …). */
  language?: string;
}

// ---------------------------------------------------------------------------
// Snippet truncation
// ---------------------------------------------------------------------------

/** Snippet caps for the composer block: enough context, never a file dump. */
export const MAX_SNIPPET_LINES = 40;
export const MAX_SNIPPET_CHARS = 3000;
export const MAX_SNIPPET_LINE_CHARS = 240;

export interface TruncatedSnippet {
  text: string;
  /** Lines dropped by the caps (0 when everything fit). */
  omittedLines: number;
  /** True when any cap cut content, including a single over-long line. */
  truncated: boolean;
}

/**
 * Cap a snippet by lines, total characters and per-line length. Long lines
 * are cut with an ellipsis rather than dropped, so minified/generated lines
 * still show their start. Line counting for `omittedLines` only counts
 * whole lines left out, not characters cut from kept lines.
 */
export function truncateSnippet(
  snippet: string,
  limits: { maxLines?: number; maxChars?: number; maxLineChars?: number } = {},
): TruncatedSnippet {
  const maxLines = limits.maxLines ?? MAX_SNIPPET_LINES;
  const maxChars = limits.maxChars ?? MAX_SNIPPET_CHARS;
  const maxLineChars = limits.maxLineChars ?? MAX_SNIPPET_LINE_CHARS;

  const normalized = snippet.replace(/\r\n?/g, "\n").replace(/\n+$/, "");
  if (!normalized) return { text: "", omittedLines: 0, truncated: false };

  const lines = normalized.split("\n");
  const kept: string[] = [];
  let chars = 0;
  let truncated = false;

  for (const raw of lines) {
    if (kept.length >= maxLines) break;
    let line = raw;
    if (line.length > maxLineChars) {
      line = `${line.slice(0, maxLineChars)}…`;
      truncated = true;
    }
    // +1 for the newline joining this line to the previous one.
    const cost = line.length + (kept.length > 0 ? 1 : 0);
    if (chars + cost > maxChars) {
      if (kept.length === 0) {
        // One huge line: keep its head rather than nothing.
        kept.push(`${line.slice(0, Math.max(0, maxChars - 1))}…`);
        truncated = true;
      }
      break;
    }
    kept.push(line);
    chars += cost;
  }

  const omittedLines = lines.length - kept.length;
  if (omittedLines > 0) truncated = true;
  return { text: kept.join("\n"), omittedLines, truncated };
}

// ---------------------------------------------------------------------------
// Formatting the composer block
// ---------------------------------------------------------------------------

function cleanLine(value: string): string {
  return value.replace(/[\r\n]+/g, " ").trim();
}

/** A path safe to wrap in a single-backtick code span. */
function codeSpanPath(path: string): string {
  return cleanLine(path).replace(/`/g, "'");
}

/** Fence info strings are one token; keep only safe characters. */
function fenceLanguage(language: string | undefined): string {
  return (language ?? "").replace(/[^A-Za-z0-9+#._-]/g, "").slice(0, 24);
}

/** A fence longer than any backtick run inside the snippet. */
export function fenceFor(snippet: string): string {
  let longest = 0;
  for (const run of snippet.match(/`+/g) ?? []) {
    longest = Math.max(longest, run.length);
  }
  return "`".repeat(Math.max(3, longest + 1));
}

function validLine(value: number | undefined): number | undefined {
  if (value === undefined || !Number.isFinite(value)) return undefined;
  const line = Math.floor(value);
  return line >= 1 ? line : undefined;
}

/**
 * Human line-range label: `"line 12"`, `"lines 12–18"`, or the deleted-side
 * forms. Empty when the target has no usable line numbers.
 */
export function formatLineRange(target: CommentTarget): string {
  let start = validLine(target.startLine);
  let end = validLine(target.endLine);
  if (start === undefined && end === undefined) return "";
  if (start === undefined) start = end;
  if (end === undefined) end = start;
  if (start !== undefined && end !== undefined && end < start) {
    [start, end] = [end, start];
  }
  const deleted = target.lineSide === "old";
  if (start === end) return deleted ? `deleted line ${start}` : `line ${start}`;
  return deleted ? `deleted lines ${start}–${end}` : `lines ${start}–${end}`;
}

/**
 * The text dispatched to the composer for a confirmed comment: a header
 * naming the file (and lines), the truncated snippet in a code fence when
 * there is one, and the comment itself under a `My comment:` label so the
 * agent can tell quoted context from the instruction. The comment text is
 * preserved verbatim apart from edge trimming — RTL (Arabic/Darija) text
 * gets no bidi control characters inserted into it.
 */
export function formatCommentForComposer(target: CommentTarget, comment: string): string {
  const range = formatLineRange(target);
  const header = range
    ? `Comment on \`${codeSpanPath(target.path)}\` (${range}):`
    : `Comment on \`${codeSpanPath(target.path)}\`:`;
  const parts = [header];

  // Mask before truncating: a secret straddling a cap would otherwise
  // leak its head into the composer (and the preview, which masks the
  // truncated text, would disagree with what is actually inserted).
  const snippet = target.snippet ? truncateSnippet(maskSecrets(target.snippet)) : null;
  if (snippet && snippet.text) {
    const fence = fenceFor(snippet.text);
    parts.push(`${fence}${fenceLanguage(target.language)}\n${snippet.text}\n${fence}`);
    if (snippet.truncated) {
      parts.push(
        snippet.omittedLines > 0
          ? `_(snippet truncated: ${snippet.omittedLines} more ${
              snippet.omittedLines === 1 ? "line" : "lines"
            } not shown)_`
          : "_(snippet truncated)_",
      );
    }
  }

  parts.push(`My comment:\n${comment.trim()}`);
  return parts.join("\n\n");
}

/**
 * Stable identity of a comment target, used to key drafts. Deliberately
 * excludes the snippet text: if the diff refreshes under an open box, the
 * draft still belongs to the same file/hunk/selection.
 */
export function commentTargetKey(target: CommentTarget): string {
  const start = validLine(target.startLine) ?? "";
  const end = validLine(target.endLine) ?? "";
  return [
    target.scope,
    target.kind,
    target.path,
    target.lineSide ?? "new",
    `${start}-${end}`,
  ].join(":");
}

// ---------------------------------------------------------------------------
// Target constructors
// ---------------------------------------------------------------------------

/** Fence language for a file path, from its extension (`""` when none). */
export function languageFromPath(path: string): string {
  const name = path.slice(path.lastIndexOf("/") + 1);
  const dot = name.lastIndexOf(".");
  if (dot <= 0) return "";
  return fenceLanguage(name.slice(dot + 1).toLowerCase());
}

/** Whole-file comment in the Changes pane; the patch is the context. */
export function diffFileTarget(path: string, patch?: string): CommentTarget {
  return {
    scope: "changes",
    kind: "diff-file",
    path,
    snippet: patch?.trim() ? patch : undefined,
    language: "diff",
  };
}

/** Whole-file comment in the Files pane; no snippet — the agent can read it. */
export function wholeFileTarget(path: string): CommentTarget {
  return { scope: "files", kind: "file", path };
}

/** Comment on selected file text, with the lines the selection spans. */
export function fileSelectionTarget(
  path: string,
  selectedText: string,
  startLine: number,
  endLine: number,
): CommentTarget {
  return {
    scope: "files",
    kind: "file-selection",
    path,
    startLine,
    endLine,
    snippet: selectedText,
    language: languageFromPath(path),
  };
}

// ---------------------------------------------------------------------------
// Diff hunk grouping
// ---------------------------------------------------------------------------

export interface DiffHunk {
  /** The `@@ … @@` header line. */
  header: DiffLine;
  /** Lines after the header, up to the next hunk. */
  lines: DiffLine[];
  /** New-file line range covered, when the hunk touches the new file. */
  startLine?: number;
  endLine?: number;
  /** Old-file line range covered, when the hunk touches the old file. */
  oldStartLine?: number;
  oldEndLine?: number;
  /** Header + line texts, ready to use as a comment snippet. */
  snippet: string;
}

export interface GroupedPatch {
  /** Lines before the first hunk (file headers, binary notices, …). */
  preamble: DiffLine[];
  hunks: DiffHunk[];
}

/**
 * Split parsed patch lines into a preamble and per-hunk groups so the diff
 * viewer can put a comment affordance on each hunk. Meta lines after a hunk
 * header (e.g. `\ No newline at end of file`) stay with that hunk.
 */
export function groupDiffHunks(lines: readonly DiffLine[]): GroupedPatch {
  const preamble: DiffLine[] = [];
  const hunks: DiffHunk[] = [];
  let current: DiffHunk | null = null;

  for (const line of lines) {
    if (line.kind === "hunk") {
      current = { header: line, lines: [], snippet: line.text };
      hunks.push(current);
      continue;
    }
    if (!current) {
      preamble.push(line);
      continue;
    }
    current.lines.push(line);
    if (line.newLine !== undefined) {
      current.startLine =
        current.startLine === undefined ? line.newLine : Math.min(current.startLine, line.newLine);
      current.endLine =
        current.endLine === undefined ? line.newLine : Math.max(current.endLine, line.newLine);
    }
    if (line.oldLine !== undefined) {
      current.oldStartLine =
        current.oldStartLine === undefined
          ? line.oldLine
          : Math.min(current.oldStartLine, line.oldLine);
      current.oldEndLine =
        current.oldEndLine === undefined
          ? line.oldLine
          : Math.max(current.oldEndLine, line.oldLine);
    }
  }

  for (const hunk of hunks) {
    hunk.snippet = [hunk.header.text, ...hunk.lines.map((line) => line.text)].join("\n");
  }
  return { preamble, hunks };
}

/**
 * Comment target for one hunk. The range is the new-file range, except for
 * a pure-deletion hunk (no new-file lines), which reports the deleted
 * old-file range instead.
 */
export function diffHunkTarget(path: string, hunk: DiffHunk): CommentTarget {
  if (hunk.startLine !== undefined) {
    return {
      scope: "changes",
      kind: "diff-hunk",
      path,
      startLine: hunk.startLine,
      endLine: hunk.endLine,
      lineSide: "new",
      snippet: hunk.snippet,
      language: "diff",
    };
  }
  return {
    scope: "changes",
    kind: "diff-hunk",
    path,
    startLine: hunk.oldStartLine,
    endLine: hunk.oldEndLine,
    lineSide: "old",
    snippet: hunk.snippet,
    language: "diff",
  };
}

// ---------------------------------------------------------------------------
// Selection → line range (Files pane)
// ---------------------------------------------------------------------------

/**
 * 1-based line range a character selection spans in `text`. A selection
 * ending exactly at a line start does not claim that next line. Offsets are
 * clamped and may be given in either order.
 */
export function selectionLineRange(
  text: string,
  startOffset: number,
  endOffset: number,
): { startLine: number; endLine: number } {
  const clamp = (value: number) =>
    Math.max(0, Math.min(text.length, Number.isFinite(value) ? Math.floor(value) : 0));
  let start = clamp(startOffset);
  let end = clamp(endOffset);
  if (end < start) [start, end] = [end, start];

  const lineAt = (offset: number) => {
    let line = 1;
    for (let index = 0; index < offset; index++) {
      if (text.charCodeAt(index) === 10) line++;
    }
    return line;
  };

  const startLine = lineAt(start);
  const endLine = end > start ? lineAt(end - 1) : startLine;
  return { startLine, endLine };
}

// ---------------------------------------------------------------------------
// Draft store (survives pane unmount on tab switch)
// ---------------------------------------------------------------------------

/**
 * In-memory comment drafts + which box is open, per pane. Module-level via
 * {@link commentDrafts} because the details panel unmounts panes on tab
 * switch; component state would lose a half-written comment.
 */
export class CommentDraftStore {
  private drafts = new Map<string, string>();
  private open = new Map<CommentScope, CommentTarget | null>();

  getDraft(key: string): string {
    return this.drafts.get(key) ?? "";
  }

  setDraft(key: string, text: string): void {
    if (text) this.drafts.set(key, text);
    else this.drafts.delete(key);
  }

  clearDraft(key: string): void {
    this.drafts.delete(key);
  }

  getOpen(scope: CommentScope): CommentTarget | null {
    return this.open.get(scope) ?? null;
  }

  setOpen(scope: CommentScope, target: CommentTarget | null): void {
    this.open.set(scope, target);
  }
}

/** The shared store both panes read/write. Session-only, never persisted. */
export const commentDrafts = new CommentDraftStore();
