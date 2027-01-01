import { Link } from "@tanstack/react-router";
import { useState } from "react";

import { Icon } from "../components/icons";
import { Card, Page } from "../components/ui";
import { api } from "../lib/api";
import { useRemote } from "../lib/hooks";

/**
 * Working tree (route `/issues`, kept for old links).
 *
 * This page used to be titled "Issues" while showing local file changes —
 * a placeholder wearing a real name. Rally has no issue tracker, so the
 * surface is now named for what it actually lists: the uncommitted changes
 * in the repository the server is open on (`GET /api/vcs/status`, with
 * `GET /api/vcs` for provider/current-branch context).
 *
 * The loaders call `api()` directly instead of the `safe()`-wrapped
 * helpers in lib/api.ts: those swallow failures into `[]`, which made a
 * failed load render as "working tree is clean" — a false-clean claim.
 * Here error, loading and empty are three different states.
 */

export type FileStatusKind = "added" | "modified" | "deleted" | "unknown";

export interface WorkingTreeFile {
  file: string;
  status: FileStatusKind;
  additions: number;
  deletions: number;
}

export interface VcsContext {
  provider: string | null;
  currentBranch: string | null;
  defaultBranch: string | null;
}

const STATUS_META: Record<
  FileStatusKind,
  { letter: string; label: string; classes: string }
> = {
  added: {
    letter: "A",
    label: "Added",
    classes: "border-success/40 bg-success/10 text-success",
  },
  modified: {
    letter: "M",
    label: "Modified",
    classes: "border-warning/40 bg-warning/10 text-warning",
  },
  deleted: {
    letter: "D",
    label: "Deleted",
    classes: "border-danger/40 bg-danger/10 text-danger",
  },
  unknown: {
    letter: "?",
    label: "Changed (status not reported)",
    classes: "border-border bg-canvas text-muted",
  },
};

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function count(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value > 0
    ? Math.floor(value)
    : 0;
}

/** Parse `GET /api/vcs/status`; malformed rows are dropped, never invented. */
export function parseWorkingTree(raw: unknown): WorkingTreeFile[] {
  if (!Array.isArray(raw)) return [];
  const files: WorkingTreeFile[] = [];
  for (const entry of raw) {
    const row = record(entry);
    if (!row || typeof row.file !== "string" || row.file.length === 0) continue;
    const status: FileStatusKind =
      row.status === "added" || row.status === "modified" || row.status === "deleted"
        ? row.status
        : "unknown";
    files.push({
      file: row.file,
      status,
      additions: count(row.additions),
      deletions: count(row.deletions),
    });
  }
  return files;
}

/** Parse `GET /api/vcs` (`{ provider?, branch: { current?, default? } }`). */
export function parseVcsContext(raw: unknown): VcsContext {
  const root = record(raw);
  const branch = record(root?.branch);
  const text = (value: unknown): string | null =>
    typeof value === "string" && value.length > 0 ? value : null;
  return {
    provider: text(root?.provider),
    currentBranch: text(branch?.current),
    defaultBranch: text(branch?.default),
  };
}

export interface WorkingTreeSummary {
  total: number;
  added: number;
  modified: number;
  deleted: number;
  additions: number;
  deletions: number;
}

export function summarizeWorkingTree(files: readonly WorkingTreeFile[]): WorkingTreeSummary {
  const summary: WorkingTreeSummary = {
    total: files.length,
    added: 0,
    modified: 0,
    deleted: 0,
    additions: 0,
    deletions: 0,
  };
  for (const file of files) {
    if (file.status === "added") summary.added += 1;
    if (file.status === "modified") summary.modified += 1;
    if (file.status === "deleted") summary.deleted += 1;
    summary.additions += file.additions;
    summary.deletions += file.deletions;
  }
  return summary;
}

interface WorkingTreeData {
  files: WorkingTreeFile[];
  context: VcsContext | null;
}

async function loadWorkingTree(): Promise<WorkingTreeData> {
  // Status is the page's subject and must fail loudly; the context call
  // only labels the empty state, so its failure degrades to "unknown".
  const [status, context] = await Promise.allSettled([
    api<unknown>("/vcs/status"),
    api<unknown>("/vcs"),
  ]);
  if (status.status === "rejected") throw status.reason;
  return {
    files: parseWorkingTree(status.value),
    context: context.status === "fulfilled" ? parseVcsContext(context.value) : null,
  };
}

const PAGE_SIZE = 12;
const TOUCH = "min-h-9 [@media(pointer:coarse)]:min-h-12";
const ACTION_LINK =
  `inline-flex ${TOUCH} items-center gap-1.5 rounded-lg border border-border px-3 text-sm text-foreground outline-none hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent`;
const PRIMARY_BUTTON =
  `inline-flex ${TOUCH} items-center gap-1.5 rounded-lg bg-accent px-3 text-sm font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50`;

function SkeletonRows() {
  return (
    <div role="status" aria-label="Loading working tree" className="space-y-1 py-1">
      <span className="sr-only">Loading working tree…</span>
      {["w-2/3", "w-1/2", "w-3/4", "w-2/5", "w-3/5"].map((width, index) => (
        <div key={index} className="flex items-center gap-2.5 px-1 py-2" aria-hidden="true">
          <span className="size-5 shrink-0 animate-pulse rounded-md bg-raised motion-reduce:animate-none" />
          <span className={`h-3 animate-pulse rounded-sm bg-raised motion-reduce:animate-none ${width}`} />
          <span className="ms-auto h-3 w-12 shrink-0 animate-pulse rounded-sm bg-raised motion-reduce:animate-none" />
        </div>
      ))}
    </div>
  );
}

export default function IssuesPage() {
  const { data, loading, error, reload } = useRemote<WorkingTreeData | null>(
    loadWorkingTree,
    null,
    [],
  );
  const [showAll, setShowAll] = useState(false);

  const files = data?.files ?? [];
  const context = data?.context ?? null;
  const summary = summarizeWorkingTree(files);
  const visible = showAll ? files : files.slice(0, PAGE_SIZE);
  const firstLoad = loading && data === null;

  return (
    <Page
      eyebrow="Source control"
      title="Working tree"
      description="Uncommitted changes in the repository this server is open on. Rally has no issue tracker — this page is the local working tree, nothing else."
      actions={
        <>
          <Link to="/pull-requests" className={ACTION_LINK}>
            <Icon name="branch" className="size-4 text-muted" />
            Branches &amp; threads
          </Link>
          <button
            type="button"
            onClick={reload}
            disabled={loading}
            className={PRIMARY_BUTTON}
          >
            <Icon
              name="refresh"
              className={`size-4 ${loading ? "animate-spin motion-reduce:animate-none" : ""}`}
            />
            {loading ? "Refreshing…" : "Refresh"}
          </button>
        </>
      }
    >
      <div className="mx-auto max-w-3xl space-y-5">
        <Card
          title={summary.total > 0 ? `Changed files (${summary.total})` : "Changed files"}
          description={
            context?.currentBranch
              ? `On branch ${context.currentBranch}${context.provider ? ` · ${context.provider}` : ""}, as reported by the server.`
              : "As reported by the server for its current repository."
          }
        >
          {error && data !== null && (
            <p
              role="alert"
              className="mb-3 flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg border border-danger/40 px-3 py-2 text-sm text-danger"
            >
              <span>Refresh failed — showing the last list the server gave. {error}</span>
              <button
                type="button"
                onClick={reload}
                className="font-medium underline outline-none focus-visible:ring-2 focus-visible:ring-accent"
              >
                Retry
              </button>
            </p>
          )}

          {firstLoad ? (
            <SkeletonRows />
          ) : error && data === null ? (
            <div role="alert" className="px-2 py-8 text-center">
              <Icon name="alertTriangle" className="mx-auto size-6 text-danger" />
              <h3 className="mt-3 text-sm font-medium text-foreground">
                Couldn’t check the working tree
              </h3>
              <p className="mx-auto mt-1 max-w-sm text-sm text-muted">
                The server didn’t answer, so rally can’t say whether the tree is clean.
              </p>
              <p className="mx-auto mt-2 max-w-md break-words text-11 text-muted">{error}</p>
              <button type="button" onClick={reload} className={`${PRIMARY_BUTTON} mt-4`}>
                <Icon name="refresh" className="size-4" />
                Retry
              </button>
            </div>
          ) : files.length === 0 ? (
            <div className="px-2 py-8 text-center">
              <Icon
                name={context && !context.provider ? "folder" : "check"}
                className="mx-auto size-6 text-muted"
              />
              <h3 className="mt-3 text-sm font-medium text-foreground">
                {context && !context.provider
                  ? "No repository open"
                  : "Working tree is clean"}
              </h3>
              <p className="mx-auto mt-1 max-w-sm text-sm text-muted">
                {context && !context.provider
                  ? "The server isn’t open on a git or Mercurial repository, so there are no local changes to list. Open a project to start work."
                  : "No uncommitted changes were reported. Start a thread and edits will show up here."}
              </p>
              <div className="mt-4 flex flex-wrap justify-center gap-2">
                <Link to="/projects" className={ACTION_LINK}>
                  Open a project
                </Link>
                <Link to="/" className={ACTION_LINK}>
                  Back to threads
                </Link>
              </div>
            </div>
          ) : (
            <>
              <p aria-live="polite" className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted">
                <span className="font-medium text-foreground">
                  {summary.total} changed {summary.total === 1 ? "file" : "files"}
                </span>
                {summary.added > 0 && <span>{summary.added} added</span>}
                {summary.modified > 0 && <span>{summary.modified} modified</span>}
                {summary.deleted > 0 && <span>{summary.deleted} deleted</span>}
                <span className="tabular-nums">
                  <span className="text-success">+{summary.additions}</span>{" "}
                  <span className="text-danger">−{summary.deletions}</span>
                </span>
              </p>
              <p className="mt-1 text-11 text-muted">
                A = added · M = modified · D = deleted. Counts are lines added / removed.
              </p>

              <ul className="mt-2 divide-y divide-border">
                {visible.map((file, index) => {
                  const meta = STATUS_META[file.status];
                  return (
                    <li
                      key={`${file.file}-${index}`}
                      className="flex items-center gap-2.5 py-2.5"
                    >
                      <span
                        role="img"
                        aria-label={meta.label}
                        title={meta.label}
                        className={`grid size-6 shrink-0 place-items-center rounded-md border font-mono text-11 font-semibold ${meta.classes}`}
                      >
                        {meta.letter}
                      </span>
                      <span
                        dir="ltr"
                        title={file.file}
                        className="bidi-isolate min-w-0 flex-1 truncate font-mono text-sm text-foreground"
                      >
                        {file.file}
                      </span>
                      <span className="shrink-0 text-11 tabular-nums text-muted">
                        {file.additions > 0 && (
                          <span className="text-success">+{file.additions}</span>
                        )}
                        {file.additions > 0 && file.deletions > 0 && " "}
                        {file.deletions > 0 && (
                          <span className="text-danger">−{file.deletions}</span>
                        )}
                        {file.additions === 0 && file.deletions === 0 && "—"}
                      </span>
                    </li>
                  );
                })}
              </ul>

              {files.length > PAGE_SIZE && (
                <button
                  type="button"
                  aria-expanded={showAll}
                  onClick={() => setShowAll((value) => !value)}
                  className={`${ACTION_LINK} mt-3 w-full justify-center`}
                >
                  {showAll
                    ? `Show fewer (first ${PAGE_SIZE})`
                    : `Show all ${files.length} files (${files.length - PAGE_SIZE} more)`}
                </button>
              )}
            </>
          )}
        </Card>
      </div>
    </Page>
  );
}
