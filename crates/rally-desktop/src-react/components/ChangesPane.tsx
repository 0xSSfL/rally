/**
 * Changes panel: working-tree status and inline unified diffs for the active
 * project.
 *
 * Data comes from `lib/changes.ts` (the server's `vcs.get`, `vcs.status` and
 * `vcs.diff` routes), scoped to the session directory or the active project.
 * Patches are parsed lazily when a file row expands, and the fetch only runs
 * on mount, directory change and manual refresh — nothing polls.
 */
import { useEffect, useMemo, useState } from "react";

import { activeProjectDirectory } from "../lib/api";
import {
  DIFF_TOO_LARGE_MESSAGE,
  NotGitRepositoryError,
  loadChanges,
  parsePatch,
  skipPatch,
  type ChangeStatus,
  type DiffLineKind,
  type VcsDiffFile,
  type VcsStatusFile,
} from "../lib/changes";
import { fileTone } from "../lib/files";
import { Icon, type IconName } from "./icons";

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

/** Mounted only while a row is expanded, so large patches are parsed lazily. */
function DiffView({ patch }: { patch: string }) {
  const lines = useMemo(() => parsePatch(patch), [patch]);
  if (lines.length === 0) {
    return <p className="px-3 py-2 text-11 text-muted">No textual changes</p>;
  }
  return (
    <div className="min-h-0 overflow-x-auto">
      <pre className="min-w-max py-1 font-mono text-11 leading-[1.55]">
        {lines.map((line, index) => (
          <span key={index} className={`flex ${lineClass(line.kind)}`}>
            <span className="sticky left-0 z-[1] flex shrink-0 select-none bg-canvas text-muted">
              <span className="w-10 shrink-0 pr-2 pl-2 text-right">{line.oldLine ?? ""}</span>
              <span className="w-10 shrink-0 pr-2 text-right">{line.newLine ?? ""}</span>
            </span>
            <span className="whitespace-pre pr-4 pl-2">{line.text}</span>
          </span>
        ))}
      </pre>
    </div>
  );
}

function ExpandedDiff({ index, diff }: { index: number; diff?: VcsDiffFile }) {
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
      <DiffView patch={diff.patch} />
    </>
  );
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

export function ChangesPane({ directory }: { directory?: string }) {
  const [resolvedDirectory, setResolvedDirectory] = useState<string | null>(directory ?? null);
  const [resolving, setResolving] = useState(!directory);
  const [state, setState] = useState<ChangesState>({ kind: "loading" });
  const [refreshToken, setRefreshToken] = useState(0);
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());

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
    setExpanded(new Set());
  }, [resolvedDirectory]);

  // Load on mount, directory change and manual refresh only.
  useEffect(() => {
    if (!resolvedDirectory) return;
    const controller = new AbortController();
    let live = true;
    setState({ kind: "loading" });
    loadChanges(resolvedDirectory, controller.signal)
      .then((result) => {
        if (!live) return;
        setState({ kind: "ready", ...result });
      })
      .catch((error: unknown) => {
        if (!live) return;
        if (error instanceof NotGitRepositoryError) {
          setState({ kind: "not-git" });
        } else {
          setState({ kind: "error", message: errorText(error) });
        }
      });
    return () => {
      live = false;
      controller.abort();
    };
  }, [resolvedDirectory, refreshToken]);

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
        <span className="min-w-0 truncate text-13 font-medium text-foreground">All changes</span>
        {state.kind === "ready" && (
          <>
            <span className="shrink-0 text-11 text-muted">
              {fileCount} {fileCount === 1 ? "file" : "files"}
            </span>
            {fileCount > 0 && (
              <>
                <span className="shrink-0 font-mono text-11 text-success">+{totals.additions}</span>
                <span className="shrink-0 font-mono text-11 text-danger">-{totals.deletions}</span>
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
          spinning={loading && !!resolvedDirectory}
          onClick={() => setRefreshToken((value) => value + 1)}
        />
      </div>

      {resolving ? (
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
          onRetry={() => setRefreshToken((value) => value + 1)}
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
            return (
              <div
                key={file.file}
                className={`mb-1.5 overflow-hidden rounded-lg border bg-canvas/40 ${
                  open ? "border-border" : "border-border/60"
                }`}
              >
                <button
                  type="button"
                  title={file.file}
                  aria-expanded={open}
                  onClick={() => toggleFile(file.file)}
                  className="flex w-full items-center gap-1.5 px-2 py-1.5 text-left outline-none hover:bg-raised focus-visible:bg-raised"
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
                  <span className="shrink-0 font-mono text-3xs text-success">
                    +{file.additions}
                  </span>
                  <span className="shrink-0 font-mono text-3xs text-danger">
                    -{file.deletions}
                  </span>
                  <span className={`shrink-0 rounded px-1 py-0.5 text-3xs ${badge.tone}`}>
                    {badge.label}
                  </span>
                </button>
                {open && (
                  <div className="overflow-hidden border-t border-border bg-canvas">
                    <ExpandedDiff index={index} diff={diff} />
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
