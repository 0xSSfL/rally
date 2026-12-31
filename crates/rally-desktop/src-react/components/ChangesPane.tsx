/**
 * Changes panel: working-tree status and inline unified diffs for the active
 * project.
 *
 * Data comes from `lib/changes.ts` (the server's `vcs.get`, `vcs.status` and
 * `vcs.diff` routes), scoped to the session directory or the active project.
 * Patches are parsed lazily when a file row expands. The list stays live:
 * a silent poll every {@link CHANGES_POLL_MS} while the panel is open and
 * the document visible (the server pushes only `vcs.branch.updated`, no
 * worktree-change event), plus an immediate refresh on window focus and on
 * that SSE event. Silent refreshes keep expanded rows and open comments,
 * and an unchanged fingerprint is dropped without re-rendering.
 *
 * The "By turn" view scopes changes to one prompt: the server's snapshot
 * diff for that turn (`session.diff`), falling back to the turn's recorded
 * tool edits (labelled as derived, never dressed up as a snapshot). Turn
 * actions fork the thread from before a prompt, edit-and-rerun a prompt in
 * a fork, or stage a rewind (files restored at once, clearable until
 * committed) — see `lib/turns.ts`.
 *
 * Review comments: every file row and every diff hunk has a Comment button
 * opening an inline box ({@link InlineCommentBox}, shared with FilesPane).
 * Confirming inserts the quoted context + comment into the composer's draft
 * through the selection toolbar's insert event — never auto-sent. Drafts
 * live in `lib/diffComment.ts`'s store so a pane tab switch (which unmounts
 * this pane) does not lose a half-written comment.
 */
import { useNavigate } from "@tanstack/react-router";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { useActiveSession } from "../lib/activeSession";
import { maskSecretLines, maskSecrets } from "../lib/maskSecrets";
import { safeDisplayText } from "../lib/displayEscape";
import { activeProjectDirectory, errorMessage, listMessages } from "../lib/api";
import {
  CHANGES_POLL_MS,
  DIFF_TOO_LARGE_MESSAGE,
  changesFingerprint,
  NotGitRepositoryError,
  loadChanges,
  parsePatch,
  skipPatch,
  type ChangeStatus,
  type DiffLine,
  type DiffLineKind,
  type VcsDiffFile,
  type VcsStatusFile,
} from "../lib/changes";
import {
  commentDrafts,
  commentTargetKey,
  diffFileTarget,
  diffHunkTarget,
  formatCommentForComposer,
  formatLineRange,
  groupDiffHunks,
  truncateSnippet,
  type CommentTarget,
  type DiffHunk,
} from "../lib/diffComment";
import { fileTone } from "../lib/files";
import { sendPromptWithDelivery } from "../lib/steer";
import {
  clearRewind,
  commitRewind,
  deriveTurns,
  forkSession,
  loadTurnDiff,
  mergeTurnEdits,
  stageRewind,
  type StagedRewind,
  type Turn,
  type TurnDiffFile,
} from "../lib/turns";
import { useLiveRefresh } from "../lib/hooks";
import { formatChord, matches } from "../lib/keymap";
import { Icon, type IconName } from "./icons";
import { SELECTION_INSERT_EVENT, type SelectionInsertDetail } from "./selectionToolbar";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function ToolButton({
  icon,
  label,
  disabled = false,
  spinning = false,
  onClick,
}: {
  icon: IconName;
  label: string;
  disabled?: boolean;
  spinning?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onClick}
      className="grid size-7 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground disabled:opacity-30 disabled:hover:bg-transparent disabled:hover:text-muted"
    >
      <Icon name={icon} className={`size-3.5 ${spinning ? "animate-spin" : ""}`} />
    </button>
  );
}

// ---------------------------------------------------------------------------
// Inline comment box (shared with FilesPane)
// ---------------------------------------------------------------------------

/**
 * The "Comment" affordance: icon-only where space is tight (file rows),
 * labelled where there is room (hunk bars, the file viewer header).
 */
export function CommentButton({
  label,
  active = false,
  labelled = false,
  onClick,
}: {
  label: string;
  active?: boolean;
  labelled?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      aria-pressed={active}
      title={label}
      onClick={onClick}
      className={
        labelled
          ? `inline-flex h-6 shrink-0 items-center gap-1 rounded-md px-1.5 text-3xs font-medium outline-none hover:bg-canvas hover:text-foreground ${
              active ? "bg-canvas text-foreground" : "text-muted"
            }`
          : `grid size-7 shrink-0 place-items-center rounded-md outline-none hover:bg-canvas hover:text-foreground ${
              active ? "bg-canvas text-foreground" : "text-muted"
            }`
      }
    >
      <Icon name="chat" className="size-3.5" />
      {labelled && <span>Comment</span>}
    </button>
  );
}

/**
 * Inline comment editor for one diff/file target. Shows the path and line
 * context it will quote, keeps its draft in the shared store (so closing the
 * box or switching pane tabs does not lose it), and on confirm dispatches
 * the selection-insert event: chat.tsx appends the formatted block to the
 * composer's draft, focused with the caret ready — nothing is sent.
 * Mod+Enter confirms, plain Enter is a newline, Esc closes (draft kept).
 */
export function InlineCommentBox({
  target,
  onClose,
}: {
  target: CommentTarget;
  onClose: () => void;
}) {
  const key = commentTargetKey(target);
  // Keyed draft state: switching straight from one target's box to another
  // reuses this component instance, and must not carry the old draft over.
  const [draftState, setDraftState] = useState(() => ({
    key,
    text: commentDrafts.getDraft(key),
  }));
  if (draftState.key !== key) {
    setDraftState({ key, text: commentDrafts.getDraft(key) });
  }
  const draft = draftState.text;
  const setDraft = (text: string) => setDraftState({ key, text });
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);

  // Focus on open, caret after any restored draft.
  useEffect(() => {
    const textarea = textareaRef.current;
    if (!textarea) return;
    textarea.focus();
    textarea.setSelectionRange(textarea.value.length, textarea.value.length);
  }, [key]);

  const range = formatLineRange(target);
  // Mask before truncating, exactly as formatCommentForComposer does,
  // so the preview shows what will actually land in the composer.
  // Memoized on the snippet: masking re-scans the whole patch, and
  // this box re-renders on every draft keystroke.
  const preview = useMemo(
    () => (target.snippet ? truncateSnippet(maskSecrets(target.snippet)) : null),
    [target.snippet],
  );
  const canConfirm = draft.trim().length > 0;

  const confirm = () => {
    if (!canConfirm) return;
    window.dispatchEvent(
      new CustomEvent<SelectionInsertDetail>(SELECTION_INSERT_EVENT, {
        detail: {
          text: formatCommentForComposer(target, draft),
          kind: "comment",
        },
      }),
    );
    commentDrafts.clearDraft(key);
    onClose();
  };

  return (
    <div
      data-comment-box={key}
      className="shrink-0 border-t border-border bg-surface px-2 py-2"
      onKeyDown={(event) => {
        if (matches(event, "mod+enter")) {
          // Also stop propagation: Mod+Enter is the composer's send chord
          // in some submit modes, and confirming a comment must never send.
          event.preventDefault();
          event.stopPropagation();
          confirm();
        } else if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          onClose();
        }
      }}
    >
      <div className="flex min-w-0 items-center gap-1.5">
        <Icon name="chat" className="size-3.5 shrink-0 text-muted" />
        <span
          dir="ltr"
          className="min-w-0 truncate font-mono text-11 text-foreground"
          title={target.path}
        >
          {target.path}
        </span>
        {range && <span className="shrink-0 text-3xs text-muted">({range})</span>}
        <span className="min-w-0 flex-1" />
        <button
          type="button"
          aria-label="Close comment box (draft is kept)"
          title="Close (draft is kept)"
          onClick={onClose}
          className="grid size-6 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground"
        >
          <Icon name="x" className="size-3.5" />
        </button>
      </div>
      {preview?.text && (
        <pre
          dir="ltr"
          className="mt-1.5 max-h-28 overflow-auto rounded-md border border-border bg-canvas px-2 py-1.5 font-mono text-3xs leading-[1.5] whitespace-pre text-muted"
        >
          {preview.text}
          {preview.truncated ? "\n…" : ""}
        </pre>
      )}
      <textarea
        ref={textareaRef}
        dir="auto"
        rows={3}
        value={draft}
        aria-label={`Comment on ${target.path}${range ? ` (${range})` : ""}`}
        placeholder="Comment for the agent…"
        onChange={(event) => {
          setDraft(event.target.value);
          commentDrafts.setDraft(key, event.target.value);
        }}
        className="mt-1.5 w-full resize-y rounded-md border border-border bg-canvas px-2 py-1.5 text-xs leading-relaxed text-foreground outline-none placeholder:text-muted focus:border-accent/60"
      />
      <div className="mt-1.5 flex items-center gap-1.5">
        <span className="min-w-0 flex-1 truncate text-3xs text-muted">
          {formatChord("mod+enter")} adds to composer · Enter for a new line · Esc closes
        </span>
        <button
          type="button"
          onClick={onClose}
          className="inline-flex h-7 shrink-0 items-center rounded-md px-2.5 text-11 font-medium text-muted outline-none hover:bg-canvas hover:text-foreground"
        >
          Cancel
        </button>
        <button
          type="button"
          disabled={!canConfirm}
          onClick={confirm}
          className="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-md bg-accent px-2.5 text-11 font-medium text-onaccent outline-none hover:opacity-90 disabled:opacity-40"
        >
          <Icon name="send" className="size-3" />
          Add to composer
        </button>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// States
// ---------------------------------------------------------------------------

interface ReadyState {
  kind: "ready";
  branch: string | null;
  files: VcsStatusFile[];
  diffs: VcsDiffFile[];
}

type ChangesState =
  | { kind: "loading" }
  | ReadyState
  | { kind: "not-git" }
  | { kind: "error"; message: string };

const SKELETON_WIDTHS = ["w-2/3", "w-1/2", "w-3/4", "w-2/5", "w-3/5"];

function SkeletonRows() {
  return (
    <div className="flex-1 space-y-1 overflow-hidden p-1" role="status" aria-label="Loading changes">
      <span className="sr-only">Loading changes…</span>
      {SKELETON_WIDTHS.map((width, index) => (
        <div key={index} className="flex items-center gap-1.5 rounded-md px-2 py-1.5">
          <span className="size-3 shrink-0 animate-pulse rounded-sm bg-raised" />
          <span className="size-4 shrink-0 animate-pulse rounded-sm bg-raised" />
          <span className={`h-3 animate-pulse rounded-sm bg-raised ${width}`} />
          <span className="ml-auto h-3 w-10 shrink-0 animate-pulse rounded-sm bg-raised" />
        </div>
      ))}
    </div>
  );
}

function EmptyState({
  icon,
  title,
  message,
}: {
  icon: IconName;
  title: string;
  message: string;
}) {
  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-3 px-6 text-center">
      <div className="grid size-10 place-items-center rounded-lg border border-border bg-surface text-muted">
        <Icon name={icon} className="size-5" />
      </div>
      <div>
        <p className="text-sm font-medium text-foreground">{title}</p>
        <p className="mt-1 text-11 text-muted">{message}</p>
      </div>
    </div>
  );
}

function ErrorState({ message, onRetry }: { message: string; onRetry: () => void }) {
  return (
    <div
      role="alert"
      className="flex flex-1 flex-col items-center justify-center gap-3 px-6 text-center"
    >
      <div className="grid size-10 place-items-center rounded-lg border border-border bg-surface text-danger">
        <Icon name="info" className="size-5" />
      </div>
      <div>
        <p className="text-sm font-medium text-foreground">Couldn't load changes</p>
        <p className="mt-1 text-11 break-words text-muted">{message}</p>
      </div>
      <button
        type="button"
        onClick={onRetry}
        className="inline-flex h-7 items-center gap-2 rounded-md border border-border bg-raised px-3 text-11 font-medium text-foreground outline-none hover:bg-canvas"
      >
        Try again
      </button>
    </div>
  );
}

// ---------------------------------------------------------------------------
// File rows + diff viewer
// ---------------------------------------------------------------------------

const STATUS_BADGE: Record<ChangeStatus, { letter: string; tone: string; label: string; dot: string }> = {
  added: {
    letter: "A",
    tone: "bg-success/10 text-success",
    label: "Added",
    dot: "bg-success",
  },
  modified: {
    letter: "M",
    tone: "bg-warning/10 text-warning",
    label: "Modified",
    dot: "bg-warning",
  },
  deleted: {
    letter: "D",
    tone: "bg-danger/10 text-danger",
    label: "Deleted",
    dot: "bg-danger",
  },
};

function badgeFor(status: ChangeStatus): { letter: string; tone: string; label: string; dot: string } {
  return STATUS_BADGE[status] ?? STATUS_BADGE.modified;
}

/** Split a repository-relative path into its file name and its folder. */
function splitPath(path: string): { name: string; dir: string } {
  const at = path.lastIndexOf("/");
  return at < 0
    ? { name: path, dir: "" }
    : { name: path.slice(at + 1), dir: path.slice(0, at) };
}

/** Row tint of one diff line (the colors the user approved). */
function lineClass(kind: DiffLineKind): string {
  switch (kind) {
    case "add":
      return "bg-success/10 text-success";
    case "del":
      return "bg-danger/10 text-danger";
    case "hunk":
      return "text-muted";
    case "meta":
      return "text-muted/70";
    case "context":
      return "text-muted";
  }
}

/** One run of diff lines with the sticky old/new line-number gutter. */
function DiffLines({ lines }: { lines: readonly DiffLine[] }) {
  // Masked as a run so PEM private-key bodies (not just the header) hide.
  const masked = maskSecretLines(lines.map((line) => line.text));
  if (lines.length === 0) return null;
  return (
    <div className="min-h-0 overflow-x-auto">
      <pre className="min-w-max py-1 font-mono text-11 leading-[1.55]">
        {lines.map((line, index) => (
          <span key={index} className={`flex ${lineClass(line.kind)}`}>
            <span className="sticky left-0 z-[1] flex shrink-0 select-none bg-canvas text-muted">
              <span className="w-10 shrink-0 pr-2 pl-2 text-right">{line.oldLine ?? ""}</span>
              <span className="w-10 shrink-0 pr-2 text-right">{line.newLine ?? ""}</span>
            </span>
            <span className="whitespace-pre pr-4 pl-2">{masked[index]}</span>
          </span>
        ))}
      </pre>
    </div>
  );
}

interface CommentWiring {
  openComment: CommentTarget | null;
  onToggleComment: (target: CommentTarget) => void;
  onCloseComment: () => void;
}

function isOpenFor(openComment: CommentTarget | null, target: CommentTarget): boolean {
  return openComment !== null && commentTargetKey(openComment) === commentTargetKey(target);
}

/**
 * One hunk: a header bar (outside the horizontal scroller, so its Comment
 * button is always reachable) over the hunk's lines, with the comment box
 * opening directly under the header it is about.
 */
function HunkView({
  path,
  hunk,
  openComment,
  onToggleComment,
  onCloseComment,
}: { path: string; hunk: DiffHunk } & CommentWiring) {
  const target = diffHunkTarget(path, hunk);
  const open = isOpenFor(openComment, target);
  const range = formatLineRange(target);
  return (
    <div className="border-t border-border/60 first:border-t-0">
      <div className="flex items-center gap-1 bg-raised/40 pr-1 pl-2">
        <span
          dir="ltr"
          title={safeDisplayText(hunk.header.text)}
          className="min-w-0 flex-1 truncate py-1 font-mono text-11 text-muted"
        >
          {safeDisplayText(hunk.header.text)}
        </span>
        <CommentButton
          labelled
          active={open}
          label={`Comment on ${path}${range ? ` (${range})` : ""}`}
          onClick={() => onToggleComment(target)}
        />
      </div>
      {open && <InlineCommentBox target={target} onClose={onCloseComment} />}
      <DiffLines lines={hunk.lines} />
    </div>
  );
}

/** Mounted only while a row is expanded, so large patches are parsed lazily. */
function DiffView({
  path,
  patch,
  ...wiring
}: { path: string; patch: string } & CommentWiring) {
  const grouped = useMemo(() => groupDiffHunks(parsePatch(patch)), [patch]);
  if (grouped.preamble.length === 0 && grouped.hunks.length === 0) {
    return <p className="px-3 py-2 text-11 text-muted">No textual changes</p>;
  }
  return (
    <div>
      <DiffLines lines={grouped.preamble} />
      {grouped.hunks.map((hunk, index) => (
        <HunkView key={index} path={path} hunk={hunk} {...wiring} />
      ))}
    </div>
  );
}

function ExpandedDiff({
  index,
  diff,
  ...wiring
}: { index: number; diff?: VcsDiffFile } & CommentWiring) {
  if (!diff) {
    return <p className="px-3 py-2 text-11 text-muted">No diff available.</p>;
  }
  if (skipPatch(index, diff.patch)) {
    return <p className="px-3 py-2 text-11 text-muted">{DIFF_TOO_LARGE_MESSAGE}</p>;
  }
  if (!diff.patch.trim()) {
    return <p className="px-3 py-2 text-11 text-muted">No textual changes.</p>;
  }
  return (
    <>
      {diff.more && (
        <p className="border-b border-border bg-warning/10 px-3 py-1.5 text-3xs text-warning">
          Diff truncated: showing part of this file.
        </p>
      )}
      <DiffView path={diff.file} patch={diff.patch} {...wiring} />
    </>
  );
}

// ---------------------------------------------------------------------------
// By-turn view: per-turn changes + fork / edit-prompt / rewind
// ---------------------------------------------------------------------------

type TurnAction =
  | { kind: "idle" }
  | { kind: "edit"; text: string }
  | { kind: "rewind-confirm" }
  | { kind: "staged"; staged: StagedRewind }
  | { kind: "working"; label: string };

function TurnFileList({
  files,
  openComment,
  onToggleComment,
  onCloseComment,
}: {
  files: readonly { file: string; additions?: number; deletions?: number; patch?: string; status?: string }[];
} & CommentWiring) {
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  if (files.length === 0) {
    return <p className="px-2 py-2 text-11 text-muted">No file changes in this turn.</p>;
  }
  return (
    <div className="p-1.5">
      {files.map((file, index) => {
        const open = expanded.has(file.file);
        const badge = badgeFor(
          file.status === "added" || file.status === "deleted" ? file.status : "modified",
        );
        const { name, dir } = splitPath(file.file);
        const target = diffFileTarget(file.file, file.patch);
        const commentOpen = isOpenFor(openComment, target);
        return (
          <div
            key={file.file}
            className={`mb-1.5 overflow-hidden rounded-lg border bg-canvas/40 ${
              open ? "border-border" : "border-border/60"
            }`}
          >
            <div className="flex items-center pr-1 hover:bg-raised">
              <button
                type="button"
                title={file.file}
                aria-expanded={open}
                onClick={() =>
                  setExpanded((prev) => {
                    const next = new Set(prev);
                    if (next.has(file.file)) next.delete(file.file);
                    else next.add(file.file);
                    return next;
                  })
                }
                className="flex min-w-0 flex-1 items-center gap-1.5 px-2 py-1.5 text-left outline-none focus-visible:bg-raised"
              >
                <Icon name={open ? "chevronDown" : "chevronRight"} className="size-3 shrink-0 text-muted" />
                <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${badge.dot}`} />
                <span className={`min-w-0 shrink truncate text-11 font-medium ${fileTone(name)}`}>
                  {name}
                </span>
                {dir ? (
                  <span className="min-w-0 flex-1 truncate text-3xs text-muted">{dir}</span>
                ) : (
                  <span className="flex-1" />
                )}
                {file.additions !== undefined && (
                  <span className="shrink-0 font-mono text-3xs tabular-nums text-success">
                    +{file.additions}
                  </span>
                )}
                {file.deletions !== undefined && (
                  <span className="shrink-0 font-mono text-3xs tabular-nums text-danger">
                    -{file.deletions}
                  </span>
                )}
              </button>
              <CommentButton
                active={commentOpen}
                label={`Comment on ${file.file}`}
                onClick={() => onToggleComment(target)}
              />
            </div>
            {commentOpen && <InlineCommentBox target={target} onClose={onCloseComment} />}
            {open && (
              <div className="overflow-hidden border-t border-border bg-canvas">
                {file.patch ? (
                  skipPatch(index, file.patch) ? (
                    <p className="px-3 py-2 text-11 text-muted">{DIFF_TOO_LARGE_MESSAGE}</p>
                  ) : (
                    <DiffView
                      path={file.file}
                      patch={file.patch}
                      openComment={openComment}
                      onToggleComment={onToggleComment}
                      onCloseComment={onCloseComment}
                    />
                  )
                ) : (
                  <p className="px-3 py-2 text-11 text-muted">
                    Edited in this turn; no patch was recorded for it.
                  </p>
                )}
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}

function TurnsView({
  openComment,
  onToggleComment,
  onCloseComment,
}: CommentWiring) {
  const navigate = useNavigate();
  const session = useActiveSession();
  const sessionId = session?.id;
  const [turns, setTurns] = useState<Turn[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [snapshot, setSnapshot] = useState<
    | { kind: "loading" }
    | { kind: "ready"; files: TurnDiffFile[] }
    | { kind: "error"; message: string }
    | null
  >(null);
  const [action, setAction] = useState<TurnAction>({ kind: "idle" });
  const [actionError, setActionError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const loadTurns = useCallback(async () => {
    if (!sessionId) return;
    try {
      const messages = await listMessages(sessionId);
      const derived = deriveTurns(messages);
      setTurns(derived);
      setLoadError(null);
      setSelectedId((current) =>
        current && derived.some((turn) => turn.userMessageId === current)
          ? current
          : (derived[derived.length - 1]?.userMessageId ?? null),
      );
    } catch (cause) {
      setLoadError(errorMessage(cause));
    }
  }, [sessionId]);

  useEffect(() => {
    setTurns(null);
    setAction({ kind: "idle" });
    void loadTurns();
    const timer = window.setInterval(() => {
      if (!document.hidden) void loadTurns();
    }, 5_000);
    return () => window.clearInterval(timer);
  }, [loadTurns]);

  const selected = useMemo(
    () => turns?.find((turn) => turn.userMessageId === selectedId) ?? null,
    [turns, selectedId],
  );

  // Snapshot diff for the selected turn; empty/error falls back to the
  // derived tool edits, labelled as such.
  useEffect(() => {
    if (!sessionId || !selectedId) {
      setSnapshot(null);
      return;
    }
    let live = true;
    setSnapshot({ kind: "loading" });
    loadTurnDiff(sessionId, selectedId)
      .then((files) => {
        if (live) setSnapshot({ kind: "ready", files });
      })
      .catch((cause: unknown) => {
        if (live) setSnapshot({ kind: "error", message: errorMessage(cause) });
      });
    return () => {
      live = false;
    };
  }, [sessionId, selectedId]);

  if (!sessionId) {
    return (
      <EmptyState
        icon="chat"
        title="No thread open"
        message="Open a thread to see what each turn changed."
      />
    );
  }
  if (turns === null && !loadError) return <SkeletonRows />;
  if (loadError && turns === null) {
    return <ErrorState message={loadError} onRetry={() => void loadTurns()} />;
  }
  if (!turns || turns.length === 0) {
    return (
      <EmptyState
        icon="chat"
        title="No turns yet"
        message="Send a prompt and its changes will appear here, turn by turn."
      />
    );
  }

  const derivedFiles = selected ? mergeTurnEdits(selected.edits) : [];
  const snapshotFiles = snapshot?.kind === "ready" ? snapshot.files : null;
  const usingSnapshot = snapshotFiles !== null && snapshotFiles.length > 0;
  const shownFiles = usingSnapshot ? snapshotFiles : derivedFiles;

  const run = async (label: string, work: () => Promise<void>) => {
    setAction({ kind: "working", label });
    setActionError(null);
    setNotice(null);
    try {
      await work();
    } catch (cause) {
      setActionError(errorMessage(cause));
      setAction({ kind: "idle" });
    }
  };

  const forkFrom = (turn: Turn, editedPrompt?: string) =>
    run(editedPrompt ? "Forking and sending…" : "Forking…", async () => {
      const forked = await forkSession(sessionId, turn.userMessageId);
      if (editedPrompt) {
        await sendPromptWithDelivery(forked.id, editedPrompt, "queue");
      }
      setAction({ kind: "idle" });
      await navigate({ to: "/thread/$id", params: { id: forked.id } });
    });

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {/* Turn picker, newest last like the transcript; scrolls sideways. */}
      <div
        className="flex shrink-0 gap-1 overflow-x-auto border-b border-border px-2 py-1.5"
        role="tablist"
        aria-label="Turns"
      >
        {turns.map((turn, index) => {
          const active = turn.userMessageId === selectedId;
          const fileCount = mergeTurnEdits(turn.edits).length;
          return (
            <button
              key={turn.userMessageId}
              type="button"
              role="tab"
              aria-selected={active}
              title={turn.prompt}
              onClick={() => {
                setSelectedId(turn.userMessageId);
                setAction({ kind: "idle" });
                setActionError(null);
              }}
              className={`flex max-w-44 shrink-0 items-center gap-1.5 rounded-md border px-2 py-1 text-left outline-none focus-visible:ring-2 focus-visible:ring-accent ${
                active
                  ? "border-accent/60 bg-accent/10 text-foreground"
                  : "border-border bg-canvas text-muted hover:text-foreground"
              }`}
            >
              <span className="shrink-0 text-3xs font-medium tabular-nums">#{index + 1}</span>
              <span dir="auto" className="min-w-0 truncate text-2xs">
                {turn.prompt || "(no text)"}
              </span>
              {fileCount > 0 && (
                <span className="shrink-0 font-mono text-3xs tabular-nums">
                  <span className="text-success">+{turn.additions}</span>{" "}
                  <span className="text-danger">-{turn.deletions}</span>
                  {turn.totalsPartial ? "+" : ""}
                </span>
              )}
            </button>
          );
        })}
      </div>

      {selected && (
        <>
          <div className="shrink-0 border-b border-border px-2 py-1.5">
            <p dir="auto" className="line-clamp-2 text-2xs text-foreground" title={selected.prompt}>
              {selected.prompt || "(attachment-only prompt)"}
            </p>
            <p className="mt-0.5 text-3xs text-muted" role="status">
              {snapshot?.kind === "loading"
                ? "Loading this turn's snapshot diff…"
                : usingSnapshot
                  ? `Snapshot diff for this turn · ${snapshotFiles.length} ${snapshotFiles.length === 1 ? "file" : "files"}`
                  : snapshot?.kind === "error"
                    ? `Snapshot diff unavailable (${snapshot.message}) — showing edits recorded by this turn's tools; shell-made changes are not included.`
                    : "No snapshot diff for this turn — showing edits recorded by this turn's tools; shell-made changes are not included."}
            </p>
            <div className="mt-1.5 flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                disabled={action.kind === "working"}
                onClick={() => void forkFrom(selected)}
                title="Copy the thread up to before this prompt and open the copy"
                className="inline-flex h-7 items-center gap-1.5 rounded-md border border-border bg-raised px-2.5 text-11 font-medium text-foreground outline-none hover:bg-canvas disabled:opacity-40"
              >
                <Icon name="split" className="size-3.5" />
                Fork from here
              </button>
              <button
                type="button"
                disabled={action.kind === "working"}
                onClick={() => setAction({ kind: "edit", text: selected.prompt })}
                title="Edit this prompt and rerun it in a fork; this thread stays as-is"
                className="inline-flex h-7 items-center gap-1.5 rounded-md border border-border bg-raised px-2.5 text-11 font-medium text-foreground outline-none hover:bg-canvas disabled:opacity-40"
              >
                <Icon name="edit" className="size-3.5" />
                Edit prompt &amp; fork
              </button>
              <button
                type="button"
                disabled={action.kind === "working" || action.kind === "staged"}
                onClick={() => setAction({ kind: "rewind-confirm" })}
                title="Restore files to before this turn (staged; clearable until committed)"
                className="inline-flex h-7 items-center gap-1.5 rounded-md border border-border bg-raised px-2.5 text-11 font-medium text-foreground outline-none hover:bg-canvas disabled:opacity-40"
              >
                <Icon name="arrowLeft" className="size-3.5" />
                Rewind to before this turn
              </button>
              {action.kind === "working" && (
                <span className="text-3xs text-muted" role="status">
                  {action.label}
                </span>
              )}
            </div>

            {action.kind === "edit" && (
              <div className="mt-2">
                <textarea
                  dir="auto"
                  rows={3}
                  value={action.text}
                  aria-label="Edited prompt"
                  onChange={(event) => setAction({ kind: "edit", text: event.target.value })}
                  className="w-full resize-y rounded-md border border-border bg-canvas px-2 py-1.5 text-xs leading-relaxed text-foreground outline-none focus:border-accent/60"
                />
                <div className="mt-1.5 flex items-center gap-1.5">
                  <span className="min-w-0 flex-1 truncate text-3xs text-muted">
                    Runs in a fork; this thread is not changed.
                  </span>
                  <button
                    type="button"
                    onClick={() => setAction({ kind: "idle" })}
                    className="inline-flex h-7 items-center rounded-md px-2.5 text-11 font-medium text-muted outline-none hover:bg-raised hover:text-foreground"
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    disabled={action.text.trim().length === 0}
                    onClick={() => void forkFrom(selected, action.text.trim())}
                    className="inline-flex h-7 items-center gap-1.5 rounded-md bg-accent px-2.5 text-11 font-medium text-onaccent outline-none hover:opacity-90 disabled:opacity-40"
                  >
                    <Icon name="split" className="size-3" />
                    Fork &amp; send
                  </button>
                </div>
              </div>
            )}

            {action.kind === "rewind-confirm" && (
              <div
                role="alertdialog"
                aria-label="Confirm rewind"
                className="mt-2 rounded-md border border-warning/50 bg-warning/10 px-2 py-2"
              >
                <p className="text-2xs text-foreground">
                  Staging a rewind restores files to before this turn{" "}
                  <strong>right away</strong>. You can clear it to put the files back, or commit
                  it to also drop this and later messages. The thread must be idle.
                </p>
                <div className="mt-1.5 flex items-center gap-1.5">
                  <span className="min-w-0 flex-1" />
                  <button
                    type="button"
                    onClick={() => setAction({ kind: "idle" })}
                    className="inline-flex h-7 items-center rounded-md px-2.5 text-11 font-medium text-muted outline-none hover:bg-raised hover:text-foreground"
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      void run("Staging rewind…", async () => {
                        const staged = await stageRewind(sessionId, selected.userMessageId);
                        setAction({ kind: "staged", staged });
                        setNotice(
                          staged.files.length > 0
                            ? `Rewind staged: ${staged.files.length} ${staged.files.length === 1 ? "file" : "files"} restored.`
                            : "Rewind staged: no files needed restoring.",
                        );
                      })
                    }
                    className="inline-flex h-7 items-center gap-1.5 rounded-md border border-warning/60 bg-warning/15 px-2.5 text-11 font-medium text-foreground outline-none hover:bg-warning/25"
                  >
                    Stage rewind
                  </button>
                </div>
              </div>
            )}

            {action.kind === "staged" && (
              <div
                role="alertdialog"
                aria-label="Rewind staged"
                className="mt-2 rounded-md border border-warning/50 bg-warning/10 px-2 py-2"
              >
                <p className="text-2xs text-foreground">
                  Rewind staged
                  {action.staged.files.length > 0
                    ? ` — restored: ${action.staged.files.map((file) => file.file).join(", ")}`
                    : " — no files changed"}
                  . Commit drops this and later messages; clear puts the files back.
                </p>
                <div className="mt-1.5 flex items-center gap-1.5">
                  <span className="min-w-0 flex-1" />
                  <button
                    type="button"
                    onClick={() =>
                      void run("Clearing rewind…", async () => {
                        await clearRewind(sessionId);
                        setAction({ kind: "idle" });
                        setNotice("Rewind cleared; files restored to their later state.");
                        void loadTurns();
                      })
                    }
                    className="inline-flex h-7 items-center rounded-md border border-border bg-raised px-2.5 text-11 font-medium text-foreground outline-none hover:bg-canvas"
                  >
                    Clear (undo)
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      void run("Committing rewind…", async () => {
                        await commitRewind(sessionId);
                        setAction({ kind: "idle" });
                        setNotice("Rewind committed.");
                        void loadTurns();
                      })
                    }
                    className="inline-flex h-7 items-center gap-1.5 rounded-md border border-warning/60 bg-warning/15 px-2.5 text-11 font-medium text-foreground outline-none hover:bg-warning/25"
                  >
                    Commit rewind
                  </button>
                </div>
              </div>
            )}

            {notice && (
              <p className="mt-1.5 text-3xs text-muted" role="status">
                {notice}
              </p>
            )}
            {actionError && (
              <p className="mt-1.5 text-3xs text-danger" role="alert">
                {actionError}
              </p>
            )}
          </div>

          <div className="min-h-0 flex-1 overflow-y-auto">
            {snapshot?.kind === "loading" && derivedFiles.length === 0 ? (
              <SkeletonRows />
            ) : (
              <TurnFileList
                files={shownFiles}
                openComment={openComment}
                onToggleComment={onToggleComment}
                onCloseComment={onCloseComment}
              />
            )}
          </div>
        </>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

export function ChangesPane({ directory }: { directory?: string }) {
  const [view, setView] = useState<"all" | "turns">("all");
  const [resolvedDirectory, setResolvedDirectory] = useState<string | null>(directory ?? null);
  const [resolving, setResolving] = useState(!directory);
  const [state, setState] = useState<ChangesState>({ kind: "loading" });
  const [refreshing, setRefreshing] = useState(false);
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  // Restored from the shared store: switching pane tabs unmounts this pane,
  // and an open comment box (with its draft) must come back with it.
  const [openComment, setOpenCommentState] = useState<CommentTarget | null>(() =>
    commentDrafts.getOpen("changes"),
  );

  const setOpenComment = (target: CommentTarget | null) => {
    commentDrafts.setOpen("changes", target);
    setOpenCommentState(target);
  };
  const toggleComment = (target: CommentTarget) => {
    setOpenComment(isOpenFor(openComment, target) ? null : target);
  };

  // Prefer the session's directory; otherwise fall back to the active project.
  useEffect(() => {
    if (directory) {
      setResolvedDirectory(directory);
      setResolving(false);
      return;
    }
    let live = true;
    setResolving(true);
    void Promise.resolve(activeProjectDirectory())
      .then((dir) => {
        if (!live) return;
        setResolvedDirectory(dir ?? null);
        setResolving(false);
      })
      .catch(() => {
        if (!live) return;
        setResolvedDirectory(null);
        setResolving(false);
      });
    return () => {
      live = false;
    };
  }, [directory]);

  useEffect(() => {
    // Keep the file holding a restored open comment expanded, so the box is
    // visible again after a tab switch instead of hiding in a closed row.
    const restored = commentDrafts.getOpen("changes");
    setExpanded(restored ? new Set([restored.path]) : new Set());
  }, [resolvedDirectory]);

  // Live loading: first load for a directory shows the skeleton; every
  // later refresh (poll, focus, SSE, manual) is silent — expanded rows and
  // open comments survive, and an unchanged fingerprint is dropped.
  const loadSeq = useRef(0);
  const fingerprint = useRef<string | null>(null);
  const inFlight = useRef<AbortController | null>(null);
  const load = useCallback(
    async (silent: boolean) => {
      if (!resolvedDirectory) return;
      if (silent && inFlight.current) return; // never stack polls
      const seq = ++loadSeq.current;
      inFlight.current?.abort();
      const controller = new AbortController();
      inFlight.current = controller;
      if (!silent) {
        fingerprint.current = null;
        setState({ kind: "loading" });
      } else {
        setRefreshing(true);
      }
      try {
        const result = await loadChanges(resolvedDirectory, controller.signal);
        if (seq !== loadSeq.current) return;
        const next = changesFingerprint(result);
        if (next !== fingerprint.current) {
          fingerprint.current = next;
          setState({ kind: "ready", ...result });
        }
      } catch (error) {
        if (seq !== loadSeq.current || controller.signal.aborted) return;
        if (error instanceof NotGitRepositoryError) {
          fingerprint.current = null;
          setState((prev) => (prev.kind === "not-git" ? prev : { kind: "not-git" }));
        } else if (!silent) {
          setState({ kind: "error", message: errorText(error) });
        }
        // A silent refresh failing transiently keeps the last good list;
        // the next poll retries. A not-git/error state still recovers
        // because a later success replaces it above.
        else {
          setState((prev) =>
            prev.kind === "ready" ? prev : { kind: "error", message: errorText(error) },
          );
        }
      } finally {
        if (seq === loadSeq.current) {
          inFlight.current = null;
          setRefreshing(false);
        }
      }
    },
    [resolvedDirectory],
  );

  useEffect(() => {
    if (!resolvedDirectory) return;
    void load(false);
    const timer = window.setInterval(() => {
      if (!document.hidden) void load(true);
    }, CHANGES_POLL_MS);
    const onFocus = () => void load(true);
    const onVisibility = () => {
      if (!document.hidden) void load(true);
    };
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibility);
      loadSeq.current++;
      inFlight.current?.abort();
      inFlight.current = null;
    };
  }, [resolvedDirectory, load]);

  // Branch switches push over SSE; refresh at once instead of waiting
  // for the next poll tick.
  useLiveRefresh(() => void load(true), Boolean(resolvedDirectory), {
    filter: (event) => event.type.startsWith("vcs."),
  });

  const ready = state.kind === "ready" ? state : null;

  const sortedFiles = useMemo(() => {
    if (!ready) return [];
    return [...ready.files].sort((a, b) => a.file.localeCompare(b.file));
  }, [ready]);

  const diffsByFile = useMemo(() => {
    const map = new Map<string, VcsDiffFile>();
    if (!ready) return map;
    for (const diff of ready.diffs) map.set(diff.file, diff);
    return map;
  }, [ready]);

  const totals = useMemo(() => {
    let additions = 0;
    let deletions = 0;
    for (const file of sortedFiles) {
      additions += Number.isFinite(file.additions) ? file.additions : 0;
      deletions += Number.isFinite(file.deletions) ? file.deletions : 0;
    }
    return { additions, deletions };
  }, [sortedFiles]);

  const toggleFile = (file: string) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(file)) next.delete(file);
      else next.add(file);
      return next;
    });
  };

  const branchLabel = state.kind === "ready" ? (state.branch ?? "Detached") : "Changes";
  const loading = resolving || state.kind === "loading";
  const fileCount = sortedFiles.length;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex h-10 shrink-0 items-center gap-1.5 border-b border-border px-2">
        <Icon name="branch" className="ml-1 size-3.5 shrink-0 text-muted" />
        <div
          className="flex shrink-0 items-center gap-0.5 rounded-md border border-border bg-canvas p-0.5"
          role="tablist"
          aria-label="Changes view"
        >
          {(
            [
              ["all", "All changes"],
              ["turns", "By turn"],
            ] as const
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={view === id}
              onClick={() => setView(id)}
              className={`h-6 rounded px-2 text-11 font-medium outline-none focus-visible:ring-2 focus-visible:ring-accent ${
                view === id ? "bg-raised text-foreground" : "text-muted hover:text-foreground"
              }`}
            >
              {label}
            </button>
          ))}
        </div>
        {view === "all" && state.kind === "ready" && (
          <>
            <span className="shrink-0 text-11 tabular-nums text-muted">
              {fileCount} {fileCount === 1 ? "file" : "files"}
            </span>
            {fileCount > 0 && (
              <>
                <span className="shrink-0 font-mono text-11 tabular-nums text-success">+{totals.additions}</span>
                <span className="shrink-0 font-mono text-11 tabular-nums text-danger">-{totals.deletions}</span>
              </>
            )}
            <span
              className="min-w-0 truncate rounded-sm bg-raised px-1.5 py-0.5 font-mono text-3xs text-muted"
              title={`Branch: ${branchLabel}`}
            >
              {branchLabel}
            </span>
          </>
        )}
        <span className="min-w-0 flex-1" />
        <ToolButton
          icon="refresh"
          label="Refresh changes"
          disabled={!resolvedDirectory || loading}
          spinning={(loading || refreshing) && !!resolvedDirectory}
          onClick={() => void load(true)}
        />
      </div>

      {view === "turns" ? (
        <TurnsView
          openComment={openComment}
          onToggleComment={toggleComment}
          onCloseComment={() => setOpenComment(null)}
        />
      ) : resolving ? (
        <SkeletonRows />
      ) : !resolvedDirectory ? (
        <EmptyState
          icon="folder"
          title="No project open"
          message="Open a project to see its changes"
        />
      ) : state.kind === "loading" ? (
        <SkeletonRows />
      ) : state.kind === "not-git" ? (
        <EmptyState
          icon="branch"
          title="Not a git repository"
          message="This folder isn't a git repository."
        />
      ) : state.kind === "error" ? (
        <ErrorState
          message={state.message}
          onRetry={() => void load(false)}
        />
      ) : fileCount === 0 ? (
        <EmptyState
          icon="check"
          title="Working tree clean"
          message="No modified files in this working tree."
        />
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto p-1.5">
          {sortedFiles.map((file, index) => {
            const open = expanded.has(file.file);
            const diff = diffsByFile.get(file.file);
            const badge = badgeFor(file.status);
            const { name, dir } = splitPath(file.file);
            // The whole patch is the per-file context, unless it is one of
            // the patches the viewer itself refuses to render.
            const fileTarget = diffFileTarget(
              file.file,
              diff && !skipPatch(index, diff.patch) ? diff.patch : undefined,
            );
            const fileCommentOpen = isOpenFor(openComment, fileTarget);
            return (
              <div
                key={file.file}
                className={`mb-1.5 overflow-hidden rounded-lg border bg-canvas/40 ${
                  open ? "border-border" : "border-border/60"
                }`}
              >
                <div className="flex items-center pr-1 hover:bg-raised">
                  <button
                    type="button"
                    title={file.file}
                    aria-expanded={open}
                    onClick={() => toggleFile(file.file)}
                    className="flex min-w-0 flex-1 items-center gap-1.5 px-2 py-1.5 text-left outline-none focus-visible:bg-raised"
                  >
                    <Icon
                      name={open ? "chevronDown" : "chevronRight"}
                      className="size-3 shrink-0 text-muted"
                    />
                    <span
                      aria-hidden="true"
                      className={`size-1.5 shrink-0 rounded-full ${badge.dot}`}
                    />
                    <span className={`min-w-0 shrink truncate text-11 font-medium ${fileTone(name)}`}>
                      {name}
                    </span>
                    {dir ? (
                      <span className="min-w-0 flex-1 truncate text-3xs text-muted">{dir}</span>
                    ) : (
                      <span className="flex-1" />
                    )}
                    <span className="shrink-0 font-mono text-3xs tabular-nums text-success">
                      +{file.additions}
                    </span>
                    <span className="shrink-0 font-mono text-3xs tabular-nums text-danger">
                      -{file.deletions}
                    </span>
                    <span className={`shrink-0 rounded px-1 py-0.5 text-3xs ${badge.tone}`}>
                      {badge.label}
                    </span>
                  </button>
                  <CommentButton
                    active={fileCommentOpen}
                    label={`Comment on ${file.file}`}
                    onClick={() => toggleComment(fileTarget)}
                  />
                </div>
                {fileCommentOpen && (
                  <InlineCommentBox target={fileTarget} onClose={() => setOpenComment(null)} />
                )}
                {open && (
                  <div className="overflow-hidden border-t border-border bg-canvas">
                    <ExpandedDiff
                      index={index}
                      diff={diff}
                      openComment={openComment}
                      onToggleComment={toggleComment}
                      onCloseComment={() => setOpenComment(null)}
                    />
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
