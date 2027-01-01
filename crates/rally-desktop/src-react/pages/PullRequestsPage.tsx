import { Link } from "@tanstack/react-router";
import { useState } from "react";

import { Icon } from "../components/icons";
import { Badge, Card, Page } from "../components/ui";
import { api, type SessionInfo } from "../lib/api";
import { useRemote } from "../lib/hooks";
import { threadSessions } from "../lib/sessionPrefs";
import { parseVcsContext, type VcsContext } from "./IssuesPage";

/**
 * Branches & threads (route `/pull-requests`, kept for old links).
 *
 * This page used to be titled "Pull requests" while listing local branches
 * and threads — and it rendered every branch as "undefined", because
 * `GET /api/vcs/branch` returns plain strings (`["main", …]`), not
 * `{ name, current }` objects. The current/default branch comes from
 * `GET /api/vcs`. There is no cross-repository PR list in rally; the real
 * PR for a branch lives in a thread's GitHub panel (per-directory, via
 * the server's `gh`), and this page says so instead of faking one.
 *
 * Loaders call `api()` directly: the `safe()`-wrapped helpers swallow
 * failures into `[]`, so error used to render as "no branches / no
 * threads". Error, loading and empty are distinct states per card.
 */

export interface BranchList {
  branches: string[];
  context: VcsContext | null;
  /** True when the server returned a full page, so more may exist. */
  maybeTruncated: boolean;
}

export const BRANCH_LIMIT = 100;

/** Parse `GET /api/vcs/branch`: an array of branch-name strings. */
export function parseBranches(raw: unknown): string[] {
  if (!Array.isArray(raw)) return [];
  const names: string[] = [];
  for (const entry of raw) {
    if (typeof entry === "string" && entry.length > 0) {
      names.push(entry);
    } else if (
      entry !== null &&
      typeof entry === "object" &&
      typeof (entry as Record<string, unknown>).name === "string"
    ) {
      // Tolerate an object shape if the server ever grows one.
      names.push((entry as Record<string, unknown>).name as string);
    }
  }
  return names;
}

/** Current branch first, the rest in server order; duplicates removed. */
export function orderBranches(
  branches: readonly string[],
  currentBranch: string | null,
): string[] {
  const unique = [...new Set(branches)];
  if (!currentBranch || !unique.includes(currentBranch)) return unique;
  return [currentBranch, ...unique.filter((name) => name !== currentBranch)];
}

/** Parse `GET /api/session` (bare array after unwrapping, or `{ data }`). */
export function parseThreads(raw: unknown): SessionInfo[] {
  const rows = Array.isArray(raw)
    ? raw
    : raw !== null &&
        typeof raw === "object" &&
        Array.isArray((raw as Record<string, unknown>).data)
      ? ((raw as Record<string, unknown>).data as unknown[])
      : [];
  const sessions = rows.filter(
    (row): row is SessionInfo =>
      row !== null &&
      typeof row === "object" &&
      typeof (row as Record<string, unknown>).id === "string",
  );
  return threadSessions(sessions);
}

async function loadBranches(): Promise<BranchList> {
  const [branches, context] = await Promise.allSettled([
    api<unknown>(`/vcs/branch?limit=${BRANCH_LIMIT}`),
    api<unknown>("/vcs"),
  ]);
  if (branches.status === "rejected") throw branches.reason;
  const names = parseBranches(branches.value);
  return {
    branches: names,
    context: context.status === "fulfilled" ? parseVcsContext(context.value) : null,
    maybeTruncated: names.length >= BRANCH_LIMIT,
  };
}

async function loadThreads(): Promise<SessionInfo[]> {
  return parseThreads(await api<unknown>("/session?limit=100&order=desc"));
}

const BRANCH_PAGE = 12;
const THREAD_PAGE = 8;
const TOUCH = "min-h-9 [@media(pointer:coarse)]:min-h-12";
const ACTION_LINK =
  `inline-flex ${TOUCH} items-center gap-1.5 rounded-lg border border-border px-3 text-sm text-foreground outline-none hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent`;
const PRIMARY_BUTTON =
  `inline-flex ${TOUCH} items-center gap-1.5 rounded-lg bg-accent px-3 text-sm font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50`;

function SkeletonRows({ label }: { label: string }) {
  return (
    <div role="status" aria-label={label} className="space-y-1 py-1">
      <span className="sr-only">{label}…</span>
      {["w-1/3", "w-1/2", "w-2/5", "w-3/5"].map((width, index) => (
        <div key={index} className="flex items-center gap-2.5 px-1 py-2" aria-hidden="true">
          <span className="size-4 shrink-0 animate-pulse rounded-sm bg-raised motion-reduce:animate-none" />
          <span className={`h-3 animate-pulse rounded-sm bg-raised motion-reduce:animate-none ${width}`} />
        </div>
      ))}
    </div>
  );
}

function CardError({
  title,
  detail,
  message,
  onRetry,
}: {
  title: string;
  detail: string;
  message: string;
  onRetry: () => void;
}) {
  return (
    <div role="alert" className="px-2 py-8 text-center">
      <Icon name="alertTriangle" className="mx-auto size-6 text-danger" />
      <h3 className="mt-3 text-sm font-medium text-foreground">{title}</h3>
      <p className="mx-auto mt-1 max-w-sm text-sm text-muted">{detail}</p>
      <p className="mx-auto mt-2 max-w-md break-words text-11 text-muted">{message}</p>
      <button type="button" onClick={onRetry} className={`${PRIMARY_BUTTON} mt-4`}>
        <Icon name="refresh" className="size-4" />
        Retry
      </button>
    </div>
  );
}

function StaleBanner({ message, onRetry }: { message: string; onRetry: () => void }) {
  return (
    <p
      role="alert"
      className="mb-3 flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg border border-danger/40 px-3 py-2 text-sm text-danger"
    >
      <span>Refresh failed — showing the last list the server gave. {message}</span>
      <button
        type="button"
        onClick={onRetry}
        className="font-medium underline outline-none focus-visible:ring-2 focus-visible:ring-accent"
      >
        Retry
      </button>
    </p>
  );
}

function ShowAllToggle({
  expanded,
  total,
  pageSize,
  noun,
  onToggle,
}: {
  expanded: boolean;
  total: number;
  pageSize: number;
  noun: string;
  onToggle: () => void;
}) {
  if (total <= pageSize) return null;
  return (
    <button
      type="button"
      aria-expanded={expanded}
      onClick={onToggle}
      className={`${ACTION_LINK} mt-3 w-full justify-center`}
    >
      {expanded
        ? `Show fewer (first ${pageSize})`
        : `Show all ${total} ${noun} (${total - pageSize} more)`}
    </button>
  );
}

export default function PullRequestsPage() {
  const branchesRemote = useRemote<BranchList | null>(loadBranches, null, []);
  const threadsRemote = useRemote<SessionInfo[] | null>(loadThreads, null, []);
  const [showAllBranches, setShowAllBranches] = useState(false);
  const [showAllThreads, setShowAllThreads] = useState(false);

  const branchData = branchesRemote.data;
  const context = branchData?.context ?? null;
  const ordered = orderBranches(branchData?.branches ?? [], context?.currentBranch ?? null);
  const visibleBranches = showAllBranches ? ordered : ordered.slice(0, BRANCH_PAGE);

  const threads = threadsRemote.data ?? [];
  const visibleThreads = showAllThreads ? threads : threads.slice(0, THREAD_PAGE);

  const refreshing = branchesRemote.loading || threadsRemote.loading;
  const refreshAll = () => {
    branchesRemote.reload();
    threadsRemote.reload();
  };

  return (
    <Page
      eyebrow="Source control"
      title="Branches & threads"
      description="Local branches in the repository this server is open on, and your recent threads. Rally has no cross-repository pull-request list — a branch's real PR is in its thread's GitHub panel."
      actions={
        <>
          <Link to="/issues" className={ACTION_LINK}>
            <Icon name="file" className="size-4 text-muted" />
            Working tree
          </Link>
          <button
            type="button"
            onClick={refreshAll}
            disabled={refreshing}
            className={PRIMARY_BUTTON}
          >
            <Icon
              name="refresh"
              className={`size-4 ${refreshing ? "animate-spin motion-reduce:animate-none" : ""}`}
            />
            {refreshing ? "Refreshing…" : "Refresh"}
          </button>
        </>
      }
    >
      <div className="mx-auto max-w-3xl space-y-5">
        <Card
          title={ordered.length > 0 ? `Branches (${ordered.length})` : "Branches"}
          description={
            context?.currentBranch
              ? `Current branch ${context.currentBranch}${context.provider ? ` · ${context.provider}` : ""}. Local branches only — nothing here is pushed or merged.`
              : "Local branches reported by the server. Nothing here is pushed or merged."
          }
        >
          {branchesRemote.error && branchData !== null && (
            <StaleBanner message={branchesRemote.error} onRetry={branchesRemote.reload} />
          )}
          {branchesRemote.loading && branchData === null ? (
            <SkeletonRows label="Loading branches" />
          ) : branchesRemote.error && branchData === null ? (
            <CardError
              title="Couldn’t load branches"
              detail="The server didn’t answer, so rally can’t say which branches exist."
              message={branchesRemote.error}
              onRetry={branchesRemote.reload}
            />
          ) : ordered.length === 0 ? (
            <div className="px-2 py-8 text-center">
              <Icon name="branch" className="mx-auto size-6 text-muted" />
              <h3 className="mt-3 text-sm font-medium text-foreground">
                {context && !context.provider
                  ? "No repository open"
                  : "No branches reported"}
              </h3>
              <p className="mx-auto mt-1 max-w-sm text-sm text-muted">
                {context && !context.provider
                  ? "The server isn’t open on a git or Mercurial repository, so there are no branches to list."
                  : context?.provider === "hg"
                    ? "This Mercurial repository doesn’t report a branch list here."
                    : "The server reported no local branches for its current repository."}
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
              <ul className="divide-y divide-border">
                {visibleBranches.map((name) => {
                  const isCurrent = name === context?.currentBranch;
                  const isDefault =
                    name === context?.defaultBranch && !isCurrent;
                  return (
                    <li key={name} className="flex items-center gap-2.5 py-2.5">
                      <Icon
                        name="branch"
                        className={`size-4 shrink-0 ${isCurrent ? "text-accent" : "text-muted"}`}
                      />
                      <span
                        dir="ltr"
                        title={name}
                        className={`bidi-isolate min-w-0 flex-1 truncate font-mono text-sm ${
                          isCurrent ? "font-medium text-foreground" : "text-foreground"
                        }`}
                      >
                        {name}
                      </span>
                      {isCurrent && <Badge tone="accent">current</Badge>}
                      {isDefault && <Badge tone="muted">default</Badge>}
                    </li>
                  );
                })}
              </ul>
              {branchData?.maybeTruncated && (
                <p className="mt-2 text-11 text-muted">
                  Showing the first {BRANCH_LIMIT} branches the server reports — there may
                  be more.
                </p>
              )}
              <ShowAllToggle
                expanded={showAllBranches}
                total={ordered.length}
                pageSize={BRANCH_PAGE}
                noun="branches"
                onToggle={() => setShowAllBranches((value) => !value)}
              />
            </>
          )}
        </Card>

        <Card
          title={threads.length > 0 ? `Recent threads (${threads.length})` : "Recent threads"}
          description="Newest first, as reported by the server (up to 100). Open one to see its GitHub panel and pull request."
        >
          {threadsRemote.error && threadsRemote.data !== null && (
            <StaleBanner message={threadsRemote.error} onRetry={threadsRemote.reload} />
          )}
          {threadsRemote.loading && threadsRemote.data === null ? (
            <SkeletonRows label="Loading threads" />
          ) : threadsRemote.error && threadsRemote.data === null ? (
            <CardError
              title="Couldn’t load threads"
              detail="The server didn’t answer, so rally can’t list your threads here."
              message={threadsRemote.error}
              onRetry={threadsRemote.reload}
            />
          ) : threads.length === 0 ? (
            <div className="px-2 py-8 text-center">
              <Icon name="chat" className="mx-auto size-6 text-muted" />
              <h3 className="mt-3 text-sm font-medium text-foreground">No threads yet</h3>
              <p className="mx-auto mt-1 max-w-sm text-sm text-muted">
                Start a thread and it will appear here, newest first.
              </p>
              <div className="mt-4 flex justify-center">
                <Link to="/" className={ACTION_LINK}>
                  Start a thread
                </Link>
              </div>
            </div>
          ) : (
            <>
              <ul className="divide-y divide-border">
                {visibleThreads.map((session) => (
                  <li key={session.id}>
                    <Link
                      to="/thread/$id"
                      params={{ id: session.id }}
                      title={session.title ?? "Untitled thread"}
                      className={`flex ${TOUCH} items-center gap-2.5 rounded-md px-1 py-2 outline-none hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent`}
                    >
                      <Icon name="chat" className="size-4 shrink-0 text-muted" />
                      <span dir="auto" className="min-w-0 flex-1 truncate text-sm text-foreground">
                        {session.title ?? "Untitled thread"}
                      </span>
                      {session.location?.directory && (
                        <span
                          dir="ltr"
                          title={session.location.directory}
                          className="bidi-isolate hidden max-w-48 shrink-0 truncate font-mono text-11 text-muted sm:block"
                        >
                          {session.location.directory}
                        </span>
                      )}
                      <Icon name="chevronRight" className="size-4 shrink-0 text-muted rtl:-scale-x-100" />
                    </Link>
                  </li>
                ))}
              </ul>
              <ShowAllToggle
                expanded={showAllThreads}
                total={threads.length}
                pageSize={THREAD_PAGE}
                noun="threads"
                onToggle={() => setShowAllThreads((value) => !value)}
              />
            </>
          )}
        </Card>
      </div>
    </Page>
  );
}
