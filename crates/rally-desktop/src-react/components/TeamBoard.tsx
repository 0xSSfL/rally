/**
 * Team board for the current thread: the collaboration generation(s) rooted
 * at this thread, plus its factory worktrees and claims.
 *
 * The snapshot endpoint is global, so the panel scopes it to the current
 * session's root (walking `parentID` ancestry), shows the open generation
 * first with closed history collapsed behind a switcher, and refreshes on
 * `team.board.updated` SSE events (throttled, never starved) plus a slow
 * poll so claim expiry ages even when nothing happens. Errors, an
 * unavailable endpoint and a genuinely empty team are three different
 * states, and the live dot only claims "live" when a load actually worked.
 */
import { useNavigate } from "@tanstack/react-router";
import { useEffect, useMemo, useRef, useState } from "react";

import { getSession, type SessionInfo } from "../lib/api";
import { formatAbsoluteTime, formatRelativeTime } from "../lib/format";
import { useRemote, useServerEvents } from "../lib/hooks";
import {
  EMPTY_TEAM_VIEW,
  claimState,
  dependencyState,
  expiryLabel,
  isNavigableSessionId,
  isTeamBoardEvent,
  loadTeamView,
  middleTruncate,
  resolveRootSessionId,
  scopeTeamToRoot,
  shortId,
  summarizeBoard,
  type FactoryClaim,
  type FactoryTask,
  type TeamBoardData,
  type TeamClaim,
  type TeamReview,
  type TeamTask,
} from "../lib/team";
import { Icon } from "./icons";

const STATUS_RANK: Record<string, number> = { in_progress: 0, pending: 1, complete: 2, deleted: 3 };

const STATUS_TONES: Record<string, string> = {
  in_progress: "border-accent/40 bg-accent/10 text-accent",
  pending: "border-border bg-canvas text-muted",
  complete: "border-success/40 bg-success/10 text-success",
  // An open board is running, not finished: accent, never the complete green.
  open: "border-accent/40 bg-accent/10 text-accent",
  closed: "border-border bg-canvas text-muted",
  deleted: "border-danger/40 bg-danger/10 text-danger line-through",
};

function StatusChip({ status }: { status: string }) {
  const label = status ? status.replaceAll("_", " ") : "unknown";
  return (
    <span
      className={`inline-flex shrink-0 items-center rounded-sm border px-1.5 py-px text-3xs font-medium ${
        STATUS_TONES[status] ?? "border-border bg-raised text-muted"
      }`}
    >
      {label}
    </span>
  );
}

const REVIEW_TONES: Record<string, string> = {
  approved: "border-success/40 bg-success/10 text-success",
  changes_requested: "border-warning/40 bg-warning/10 text-warning",
  blocked: "border-danger/40 bg-danger/10 text-danger",
};

const SEVERITY_TONES: Record<string, string> = {
  critical: "text-danger",
  high: "text-danger",
  medium: "text-warning",
  low: "text-muted",
};

function ReviewBlock({
  review,
  onOpen,
}: {
  review: TeamReview;
  onOpen: (id: string) => void;
}) {
  const tone = REVIEW_TONES[review.status] ?? "border-border bg-raised text-muted";
  const label = review.status ? review.status.replaceAll("_", " ") : "reviewed";
  return (
    <div className="mt-1.5 rounded-md border border-border/70 bg-canvas/60 px-2 py-1.5">
      <div className="flex flex-wrap items-center gap-1.5">
        <span className={`inline-flex shrink-0 items-center rounded-sm border px-1.5 py-px text-3xs font-medium ${tone}`}>
          review: {label}
        </span>
        {review.findings.length > 0 && (
          <span className="text-3xs tabular-nums text-muted">
            {review.findings.length} finding{review.findings.length === 1 ? "" : "s"}
          </span>
        )}
      </div>
      {review.findings.length > 0 && (
        <ul className="mt-1.5 space-y-1.5">
          {review.findings.map((finding, index) => (
            <li key={finding.id || index} className="text-3xs leading-relaxed">
              <span className={`font-medium uppercase tracking-wide ${SEVERITY_TONES[finding.severity] ?? "text-muted"}`}>
                {finding.severity || "finding"}
              </span>
              {finding.status && <span className="text-muted"> · {finding.status.replaceAll("_", " ")}</span>}
              {finding.path && (
                <span className="font-mono text-muted" title={finding.path}>
                  {" "}
                  {middleTruncate(finding.path, 40)}
                  {finding.line ? `:${finding.line}` : ""}
                </span>
              )}
              {finding.summary && <span className="block text-foreground/90">{finding.summary}</span>}
              {isNavigableSessionId(finding.reviewerSessionID) && (
                <span className="text-muted">
                  reviewer <SessionLink id={finding.reviewerSessionID} onOpen={onOpen} />
                </span>
              )}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** A thread id as a short clickable token — only when it can name a thread. */
function SessionLink({ id, onOpen }: { id: string; onOpen: (id: string) => void }) {
  if (!isNavigableSessionId(id)) {
    return (
      <span className="min-w-0 truncate font-mono text-3xs text-muted" title={id}>
        {shortId(id)}
      </span>
    );
  }
  return (
    <button
      type="button"
      title={`Open thread ${id}`}
      onClick={(event) => {
        event.stopPropagation();
        onOpen(id);
      }}
      className="min-w-0 max-w-full truncate rounded-sm font-mono text-3xs text-accent outline-none hover:underline"
    >
      {shortId(id)}
    </button>
  );
}

/** An owner name, linked to its thread when the id is navigable. */
function OwnerLink({
  name,
  sessionID,
  onOpen,
}: {
  name?: string;
  sessionID?: string;
  onOpen: (id: string) => void;
}) {
  const label = name?.trim() || (sessionID ? shortId(sessionID) : "unowned");
  if (!isNavigableSessionId(sessionID)) {
    return (
      <span className="min-w-0 truncate text-3xs text-muted" title={sessionID || label}>
        {label}
      </span>
    );
  }
  return (
    <button
      type="button"
      title={`Open ${label}'s thread (${sessionID})`}
      onClick={(event) => {
        event.stopPropagation();
        onOpen(sessionID);
      }}
      className="min-w-0 truncate rounded-sm text-3xs text-accent outline-none hover:underline"
    >
      {label}
    </button>
  );
}

function ClaimRow({
  claim,
  now,
  onOpen,
  onJumpToTask,
}: {
  claim: TeamClaim | FactoryClaim;
  now: number;
  onOpen: (id: string) => void;
  onJumpToTask?: (taskId: number) => void;
}) {
  const state = claimState(claim.expires, now);
  const taskId = "taskId" in claim ? claim.taskId : undefined;
  return (
    <li className="flex items-center gap-2 py-0.5">
      <span className="flex max-w-[7rem] shrink-0 items-center">
        <OwnerLink name={claim.owner} sessionID={claim.sessionID} onOpen={onOpen} />
      </span>
      <span className="min-w-0 flex-1 truncate font-mono text-3xs text-muted" title={claim.path}>
        {middleTruncate(claim.path, 48)}
      </span>
      {taskId !== undefined && onJumpToTask && (
        <button
          type="button"
          title={`Jump to task #${taskId}`}
          onClick={() => onJumpToTask(taskId)}
          className="shrink-0 rounded-sm text-3xs tabular-nums text-accent outline-none hover:underline"
        >
          #{taskId}
        </button>
      )}
      <span
        className={`shrink-0 text-3xs tabular-nums ${state === "expired" ? "text-danger" : "text-muted"}`}
        title={state === "live" ? formatAbsoluteTime(claim.expires) : undefined}
      >
        {expiryLabel(claim.expires, now)}
      </span>
    </li>
  );
}

function TaskRow({
  task,
  tasksById,
  anchorId,
  onOpen,
  onJumpToTask,
}: {
  task: TeamTask;
  tasksById: ReadonlyMap<number, TeamTask>;
  anchorId: string;
  onOpen: (id: string) => void;
  onJumpToTask: (taskId: number) => void;
}) {
  const deps = dependencyState(task, tasksById);
  const blocked = deps.blockedBy.length > 0 && task.status !== "complete" && task.status !== "deleted";
  return (
    <li id={anchorId} className="scroll-mt-2 py-1.5">
      <div className="flex items-center gap-1.5">
        <span className="min-w-0 flex-1 truncate text-xs text-foreground" title={task.title}>
          <span className="tabular-nums text-muted">#{task.id}</span> {task.title || "Untitled task"}
        </span>
        {blocked && (
          <span className="inline-flex shrink-0 items-center gap-1 rounded-sm border border-warning/40 bg-warning/10 px-1.5 py-px text-3xs font-medium text-warning">
            <Icon name="alertTriangle" className="size-3" />
            blocked
          </span>
        )}
        <StatusChip status={task.status} />
      </div>
      <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-3xs text-muted">
        <OwnerLink name={task.owner} sessionID={task.ownerSessionID} onOpen={onOpen} />
        <span className="tabular-nums">rev {task.revision}</span>
      </div>
      {task.dependsOn.length > 0 && (
        <div className="mt-1 flex flex-wrap items-center gap-1 text-3xs text-muted">
          <span>depends on</span>
          {task.dependsOn.map((id) => {
            const dependency = tasksById.get(id);
            const satisfied = dependency?.status === "complete";
            return (
              <button
                key={id}
                type="button"
                title={
                  dependency
                    ? `#${id} ${dependency.title} — ${dependency.status.replaceAll("_", " ")}`
                    : `#${id} — not on this board`
                }
                onClick={() => onJumpToTask(id)}
                className={`rounded-sm border px-1 py-px tabular-nums outline-none hover:underline ${
                  satisfied
                    ? "border-success/40 bg-success/10 text-success"
                    : "border-warning/40 bg-warning/10 text-warning"
                }`}
              >
                #{id}
                {dependency ? "" : " ?"}
              </button>
            );
          })}
        </div>
      )}
      {task.writeScopes.length > 0 && (
        <ul className="mt-1 space-y-0.5">
          {task.writeScopes.map((scope) => (
            <li key={scope} className="truncate font-mono text-3xs text-muted" title={scope}>
              <span className="text-muted/70">scope </span>
              {middleTruncate(scope, 56)}
            </li>
          ))}
        </ul>
      )}
      {task.review && <ReviewBlock review={task.review} onOpen={onOpen} />}
    </li>
  );
}

function BoardCard({
  board,
  now,
  onOpen,
}: {
  board: TeamBoardData;
  now: number;
  onOpen: (id: string) => void;
}) {
  const tasks = [...board.tasks].sort(
    (a, b) => (STATUS_RANK[a.status] ?? 4) - (STATUS_RANK[b.status] ?? 4) || a.id - b.id,
  );
  const tasksById = useMemo(() => new Map(board.tasks.map((task) => [task.id, task])), [board.tasks]);
  const anchorFor = (taskId: number) => `team-task-${board.generationId}-${taskId}`;
  const jumpToTask = (taskId: number) => {
    document.getElementById(anchorFor(taskId))?.scrollIntoView({ block: "center", behavior: "smooth" });
  };
  const delivered = board.messages.filter((message) => message.state === "delivered").length;
  const queued = board.messages.length - delivered;
  return (
    <section className="overflow-hidden rounded-lg border border-border bg-surface">
      <header className="flex items-center gap-2 border-b border-border px-3 py-1.5">
        <StatusChip status={board.status} />
        <span className="text-3xs tabular-nums text-muted">rev {board.revision}</span>
        <span className="ml-auto truncate font-mono text-3xs text-muted" title={board.generationId}>
          gen {shortId(board.generationId)}
        </span>
      </header>
      <div className="px-3 py-2">
        <div className="flex items-center gap-1.5 text-3xs text-muted">
          <span>root thread</span>
          <SessionLink id={board.rootSessionId} onOpen={onOpen} />
        </div>
        {tasks.length === 0 ? (
          <p className="py-1 text-2xs text-muted">No tasks on this board.</p>
        ) : (
          <ul className="mt-1 divide-y divide-border/60">
            {tasks.map((task) => (
              <TaskRow
                key={task.id}
                task={task}
                tasksById={tasksById}
                anchorId={anchorFor(task.id)}
                onOpen={onOpen}
                onJumpToTask={jumpToTask}
              />
            ))}
          </ul>
        )}
        {board.claims.length > 0 && (
          <div className="mt-2 border-t border-border pt-1.5">
            <p className="text-3xs font-medium uppercase tracking-wide text-muted">Claims</p>
            <ul className="mt-0.5">
              {board.claims.map((claim, index) => (
                <ClaimRow
                  key={`${claim.path}:${index}`}
                  claim={claim}
                  now={now}
                  onOpen={onOpen}
                  onJumpToTask={jumpToTask}
                />
              ))}
            </ul>
          </div>
        )}
        <p className="mt-2 border-t border-border pt-1.5 text-3xs tabular-nums text-muted">
          {board.messages.length} messages · {delivered} delivered
          {queued > 0 ? ` · ${queued} in flight` : ""}
        </p>
      </div>
    </section>
  );
}

function FactoryWorktrees({ tasks, onOpen }: { tasks: FactoryTask[]; onOpen: (id: string) => void }) {
  return (
    <section className="overflow-hidden rounded-lg border border-border bg-surface">
      <header className="border-b border-border px-3 py-1.5 text-3xs font-medium uppercase tracking-wide text-muted">
        Worktrees
      </header>
      <ul className="divide-y divide-border/60 px-3">
        {tasks.map((task) => (
          <li key={task.key} className="py-1.5">
            <div className="flex items-center gap-1.5">
              <span className="min-w-0 flex-1 truncate text-xs text-foreground" title={task.slug}>
                {task.slug}
              </span>
              {task.created > 0 && (
                <span
                  className="shrink-0 text-3xs tabular-nums text-muted"
                  title={formatAbsoluteTime(task.created)}
                >
                  {formatRelativeTime(task.created)}
                </span>
              )}
            </div>
            <div className="mt-0.5 flex flex-wrap items-center gap-x-2 text-3xs text-muted">
              {task.branch && (
                <span className="truncate font-mono" title={task.branch}>
                  {task.branch}
                </span>
              )}
              <span className="min-w-0 truncate font-mono" title={task.directory}>
                {middleTruncate(task.directory, 40)}
              </span>
              {task.createdBy && (
                <span className="flex items-center gap-1">
                  by <SessionLink id={task.createdBy} onOpen={onOpen} />
                </span>
              )}
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}

function FactoryClaims({
  claims,
  now,
  onOpen,
}: {
  claims: FactoryClaim[];
  now: number;
  onOpen: (id: string) => void;
}) {
  return (
    <section className="overflow-hidden rounded-lg border border-border bg-surface">
      <header className="border-b border-border px-3 py-1.5 text-3xs font-medium uppercase tracking-wide text-muted">
        Other claims
      </header>
      <ul className="px-3 py-1">
        {claims.map((claim, index) => (
          <ClaimRow key={`${claim.key}:${index}`} claim={claim} now={now} onOpen={onOpen} />
        ))}
      </ul>
    </section>
  );
}

function Stat({ label, value, title }: { label: string; value: number; title?: string }) {
  return (
    <div className="flex min-w-0 flex-col items-center rounded-md bg-canvas px-1 py-1" title={title}>
      <span className="text-xs font-medium tabular-nums text-foreground">{value}</span>
      <span className="w-full truncate text-center text-3xs text-muted">{label}</span>
    </div>
  );
}

export function TeamBoard({ session }: { session?: SessionInfo }) {
  const navigate = useNavigate();
  const { data, loading, error, reload } = useRemote(loadTeamView, EMPTY_TEAM_VIEW, []);
  const [rootId, setRootId] = useState<string | null>(null);
  const [resolvingRoot, setResolvingRoot] = useState(false);
  const [showHistory, setShowHistory] = useState(false);
  const [selectedClosed, setSelectedClosed] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const [everLoaded, setEverLoaded] = useState(false);

  // Scope to this thread's root: a subagent thread shows its lead's board.
  useEffect(() => {
    let cancelled = false;
    if (!session) {
      setRootId(null);
      setResolvingRoot(false);
      return;
    }
    setResolvingRoot(true);
    void resolveRootSessionId(session, getSession).then((root) => {
      if (!cancelled) {
        setRootId(root);
        setResolvingRoot(false);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [session]);

  useEffect(() => {
    if (!loading && !error) setEverLoaded(true);
  }, [loading, error]);

  // Refresh on team events only, throttled with a leading edge: a burst
  // reloads at most every 600ms and can never starve the panel the way a
  // trailing debounce on every SSE event did.
  const reloadRef = useRef(reload);
  reloadRef.current = reload;
  const lastRefresh = useRef(0);
  const pendingRefresh = useRef<number | undefined>(undefined);
  useServerEvents(({ type, data: eventData }) => {
    if (!isTeamBoardEvent(type, eventData, rootId)) return;
    const elapsed = Date.now() - lastRefresh.current;
    if (elapsed >= 600) {
      lastRefresh.current = Date.now();
      reloadRef.current();
    } else if (pendingRefresh.current === undefined) {
      pendingRefresh.current = window.setTimeout(() => {
        pendingRefresh.current = undefined;
        lastRefresh.current = Date.now();
        reloadRef.current();
      }, 600 - elapsed);
    }
  });
  useEffect(() => () => window.clearTimeout(pendingRefresh.current), []);

  // Slow poll + clock tick: claim expiry ages and missed events heal.
  useEffect(() => {
    const timer = window.setInterval(() => {
      setNow(Date.now());
      if (!document.hidden) reloadRef.current();
    }, 30_000);
    return () => window.clearInterval(timer);
  }, []);

  const scoped = useMemo(
    () => (rootId ? scopeTeamToRoot(data.snapshot, rootId) : null),
    [data.snapshot, rootId],
  );
  const openBoard = scoped?.openBoards[0] ?? null;
  const summary = summarizeBoard(openBoard, scoped?.factoryClaims ?? [], now);
  const closedBoard =
    scoped?.closedBoards.find((board) => board.generationId === selectedClosed) ??
    scoped?.closedBoards[0] ??
    null;

  const open = (id: string) => {
    if (isNavigableSessionId(id)) void navigate({ to: "/thread/$id", params: { id } });
  };

  const liveState = error
    ? { dot: "bg-danger", label: "error" }
    : data.unavailable
      ? { dot: "bg-muted", label: "unavailable" }
      : loading && !everLoaded
        ? { dot: "bg-muted", label: "loading" }
        : { dot: "bg-success", label: "live" };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <header className="flex h-10 shrink-0 items-center gap-2 border-b border-border px-4">
        <h2 className="text-sm font-medium text-foreground">Team</h2>
        <span className="flex items-center gap-1 text-3xs text-muted">
          <span className={`size-1.5 rounded-full ${liveState.dot}`} />
          {liveState.label}
        </span>
        <button
          type="button"
          aria-label="Refresh team"
          title="Refresh team"
          onClick={reload}
          disabled={loading}
          className="ml-auto grid size-6 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground disabled:opacity-50"
        >
          <Icon name="refresh" className={`size-3.5 ${loading ? "animate-spin" : ""}`} />
        </button>
      </header>
      <div className="min-h-0 flex-1 space-y-3 overflow-y-auto p-3">
        {!session ? (
          <p className="px-1 py-6 text-center text-2xs text-muted">
            Open a thread to see its team board.
          </p>
        ) : resolvingRoot || (loading && !everLoaded) ? (
          <p className="px-1 py-6 text-center text-2xs text-muted">Loading team…</p>
        ) : error && (!everLoaded || !scoped || scoped.empty) ? (
          <div className="px-1 py-6 text-center">
            <Icon name="alertTriangle" className="mx-auto size-5 text-danger" />
            <p className="mt-2 text-2xs text-foreground">Couldn’t load the team board.</p>
            <p className="mt-1 truncate text-3xs text-muted" title={error}>
              {error}
            </p>
            <button
              type="button"
              onClick={reload}
              className="mt-3 rounded-md border border-border px-2.5 py-1 text-xs text-foreground outline-none hover:bg-canvas"
            >
              Retry
            </button>
          </div>
        ) : data.unavailable ? (
          <p className="px-1 py-6 text-center text-2xs text-muted">
            This server doesn’t expose a team view.
          </p>
        ) : !scoped || scoped.empty ? (
          <p className="px-1 py-6 text-center text-2xs text-muted">
            No team running for this thread.
          </p>
        ) : (
          <>
            {error && (
              <p className="rounded-md border border-danger/40 bg-danger/10 px-2 py-1.5 text-3xs text-danger" title={error}>
                Refresh failed — this board may be out of date.
              </p>
            )}
            {openBoard && (
              <>
                <div className="grid grid-cols-6 gap-1 rounded-lg border border-border bg-surface p-1">
                  <Stat label="tasks" value={summary.tasks} title="Tasks on the open board (deleted excluded)" />
                  <Stat label="in prog" value={summary.inProgress} title="In progress" />
                  <Stat label="pending" value={summary.pending} />
                  <Stat label="blocked" value={summary.blocked} title="Waiting on an incomplete dependency" />
                  <Stat label="complete" value={summary.complete} />
                  <Stat label="claims" value={summary.claims} title="Live and held claims" />
                </div>
                {scoped.openBoards.map((board) => (
                  <BoardCard key={board.generationId} board={board} now={now} onOpen={open} />
                ))}
              </>
            )}
            {scoped.worktrees.length > 0 && (
              <FactoryWorktrees tasks={scoped.worktrees} onOpen={open} />
            )}
            {scoped.factoryClaims.length > 0 && (
              <FactoryClaims claims={scoped.factoryClaims} now={now} onOpen={open} />
            )}
            {scoped.closedBoards.length > 0 && (
              <section className="overflow-hidden rounded-lg border border-border bg-surface">
                <button
                  type="button"
                  aria-expanded={showHistory}
                  onClick={() => setShowHistory((value) => !value)}
                  className="flex w-full items-center gap-1.5 px-3 py-2 text-left text-2xs text-muted outline-none hover:text-foreground"
                >
                  <Icon name={showHistory ? "chevronDown" : "chevronRight"} className="size-3.5 shrink-0" />
                  <span className="tabular-nums">
                    {scoped.closedBoards.length} closed generation
                    {scoped.closedBoards.length === 1 ? "" : "s"}
                  </span>
                </button>
                {showHistory && (
                  <div className="space-y-2 px-2 pb-2">
                    {scoped.closedBoards.length > 1 && (
                      <div className="flex flex-wrap gap-1 px-1">
                        {scoped.closedBoards.map((board) => (
                          <button
                            key={board.generationId}
                            type="button"
                            title={board.generationId}
                            aria-pressed={closedBoard?.generationId === board.generationId}
                            onClick={() => setSelectedClosed(board.generationId)}
                            className={`rounded-sm border px-1.5 py-0.5 font-mono text-3xs outline-none ${
                              closedBoard?.generationId === board.generationId
                                ? "border-accent/40 bg-accent/10 text-accent"
                                : "border-border text-muted hover:text-foreground"
                            }`}
                          >
                            gen {shortId(board.generationId)}
                          </button>
                        ))}
                      </div>
                    )}
                    {closedBoard && <BoardCard board={closedBoard} now={now} onOpen={open} />}
                  </div>
                )}
              </section>
            )}
          </>
        )}
      </div>
    </div>
  );
}
