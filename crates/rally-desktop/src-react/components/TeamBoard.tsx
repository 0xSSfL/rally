/**
 * Team leaderboard: the collaboration generations running on this server.
 *
 * Reads the read-only factory snapshot, refreshes over SSE (plus the manual
 * button) and renders each generation's board, claims and message evidence.
 * Every session id is a link into that thread.
 */
import { useNavigate } from "@tanstack/react-router";

import { useLiveRefresh, useRemote } from "../lib/hooks";
import {
  EMPTY_TEAM_VIEW,
  expiryLabel,
  loadTeamView,
  middleTruncate,
  shortId,
  type FactoryClaim,
  type FactoryTask,
  type TeamBoardData,
  type TeamClaim,
  type TeamReview,
  type TeamTask,
} from "../lib/team";
import { Icon } from "./icons";

const STATUS_RANK: Record<string, number> = { in_progress: 0, pending: 1, complete: 2 };

function taskRank(status: string): number {
  return STATUS_RANK[status] ?? 3;
}

const STATUS_TONES: Record<string, string> = {
  in_progress: "border-accent/40 bg-accent/10 text-accent",
  pending: "border-border bg-canvas text-muted",
  complete: "border-success/40 bg-success/10 text-success",
  open: "border-success/40 bg-success/10 text-success",
  closed: "border-border bg-canvas text-muted",
  deleted: "border-danger/40 bg-danger/10 text-danger",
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

function reviewLabel(review: TeamReview): { label: string; tone: string } {
  if (review.status === "approved") {
    return { label: "approved", tone: "border-success/40 bg-success/10 text-success" };
  }
  if (review.status === "changes_requested") {
    return { label: "changes requested", tone: "border-danger/40 bg-danger/10 text-danger" };
  }
  const findings = review.findings?.length ?? 0;
  if (findings > 0) {
    return {
      label: `${findings} finding${findings === 1 ? "" : "s"}`,
      tone: "border-warning/40 bg-warning/10 text-warning",
    };
  }
  return {
    label: review.status ? review.status.replaceAll("_", " ") : "reviewed",
    tone: "border-border bg-raised text-muted",
  };
}

function ReviewChip({ review }: { review: TeamReview }) {
  const { label, tone } = reviewLabel(review);
  return (
    <span className={`inline-flex shrink-0 items-center rounded-sm border px-1.5 py-px text-3xs font-medium ${tone}`}>
      {label}
    </span>
  );
}

/** A session id rendered as a short, clickable monospace token. */
function SessionLink({ id, onOpen }: { id: string; onOpen: (id: string) => void }) {
  if (!id) return null;
  return (
    <button
      type="button"
      title={id}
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

/** An owner name, linked to its session when the server knows one. */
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
  if (!sessionID) return <span className="min-w-0 truncate text-3xs text-muted">{label}</span>;
  return (
    <button
      type="button"
      title={sessionID}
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
}: {
  claim: TeamClaim | FactoryClaim;
  now: number;
  onOpen: (id: string) => void;
}) {
  const expired = claim.expires <= now;
  return (
    <li className="flex items-center gap-2 py-0.5">
      <span className="flex max-w-[7rem] shrink-0 items-center">
        {claim.sessionID ? (
          <OwnerLink name={claim.owner} sessionID={claim.sessionID} onOpen={onOpen} />
        ) : (
          <span className="truncate text-3xs text-muted">{claim.owner || "unowned"}</span>
        )}
      </span>
      <span className="min-w-0 flex-1 truncate font-mono text-3xs text-muted" title={claim.path}>
        {middleTruncate(claim.path, 48)}
      </span>
      <span className={`shrink-0 text-3xs tabular-nums ${expired ? "text-danger" : "text-muted"}`}>
        {expiryLabel(claim.expires, now)}
      </span>
    </li>
  );
}

function TaskRow({ task, onOpen }: { task: TeamTask; onOpen: (id: string) => void }) {
  return (
    <li className="py-1.5">
      <div className="flex items-center gap-1.5">
        <span className="min-w-0 flex-1 truncate text-xs text-foreground" title={task.title}>
          <span className="text-muted">#{task.id}</span> {task.title || "Untitled task"}
        </span>
        <StatusChip status={task.status} />
      </div>
      <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-3xs text-muted">
        <OwnerLink name={task.owner} sessionID={task.ownerSessionID} onOpen={onOpen} />
        <span>deps: {task.dependsOn?.length ?? 0}</span>
        <span>scopes: {task.writeScopes?.length ?? 0}</span>
        {task.review && <ReviewChip review={task.review} />}
      </div>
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
    (a, b) => taskRank(a.status) - taskRank(b.status) || a.id - b.id,
  );
  const delivered = board.messages.filter((message) => message.state === "delivered").length;
  return (
    <section className="overflow-hidden rounded-lg border border-border bg-surface">
      <header className="flex items-center gap-2 border-b border-border px-3 py-1.5">
        <StatusChip status={board.status} />
        <span className="text-3xs text-muted">rev {board.revision}</span>
        <span className="ml-auto truncate font-mono text-3xs text-muted" title={board.generationId}>
          gen {shortId(board.generationId)}
        </span>
      </header>
      <div className="px-3 py-2">
        <div className="flex items-center gap-1.5 text-3xs text-muted">
          <span>root</span>
          <SessionLink id={board.rootSessionId} onOpen={onOpen} />
        </div>
        {tasks.length === 0 ? (
          <p className="py-1 text-2xs text-muted">No tasks on this board.</p>
        ) : (
          <ul className="mt-1 divide-y divide-border/60">
            {tasks.map((task) => (
              <TaskRow key={task.id} task={task} onOpen={onOpen} />
            ))}
          </ul>
        )}
        {board.claims.length > 0 && (
          <div className="mt-2 border-t border-border pt-1.5">
            <p className="text-3xs font-medium uppercase tracking-wide text-muted">Claims</p>
            <ul className="mt-0.5">
              {board.claims.map((claim, index) => (
                <ClaimRow key={`${claim.path}:${index}`} claim={claim} now={now} onOpen={onOpen} />
              ))}
            </ul>
          </div>
        )}
        <p className="mt-2 border-t border-border pt-1.5 text-3xs text-muted">
          {board.messages.length} messages · {delivered} delivered
        </p>
      </div>
    </section>
  );
}

function FactoryTasks({ tasks, onOpen }: { tasks: FactoryTask[]; onOpen: (id: string) => void }) {
  return (
    <section className="overflow-hidden rounded-lg border border-border bg-surface">
      <header className="border-b border-border px-3 py-1.5 text-3xs font-medium uppercase tracking-wide text-muted">
        Tasks
      </header>
      <ul className="divide-y divide-border/60 px-3">
        {tasks.map((task) => (
          <li key={task.key} className="py-1.5">
            <div className="flex items-center gap-1.5">
              <span className="min-w-0 flex-1 truncate text-xs text-foreground">{task.slug}</span>
              <SessionLink id={task.root} onOpen={onOpen} />
            </div>
            <div className="mt-0.5 flex flex-wrap gap-x-2 text-3xs text-muted">
              {task.branch && <span className="font-mono">{task.branch}</span>}
              <span className="min-w-0 truncate" title={task.directory}>
                {middleTruncate(task.directory, 40)}
              </span>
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
        Claims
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

function Summary({ tasks, claims }: { tasks: TeamTask[]; claims: number }) {
  const inProgress = tasks.filter((task) => task.status === "in_progress").length;
  const pending = tasks.filter((task) => task.status === "pending").length;
  const complete = tasks.filter((task) => task.status === "complete").length;
  return (
    <div className="grid grid-cols-5 gap-1 rounded-lg border border-border bg-surface p-1">
      <Stat label="tasks" value={tasks.length} />
      <Stat label="in prog" value={inProgress} title="In progress" />
      <Stat label="pending" value={pending} />
      <Stat label="complete" value={complete} />
      <Stat label="claims" value={claims} title="Live claims" />
    </div>
  );
}

export function TeamBoard() {
  const navigate = useNavigate();
  const { data, loading, reload } = useRemote(loadTeamView, EMPTY_TEAM_VIEW, []);
  useLiveRefresh(reload);

  const snapshot = data.snapshot;
  const boards = snapshot.teamBoards;
  const now = Date.now();
  const boardTasks = boards.flatMap((board) => board.tasks);
  const liveClaims = [...boards.flatMap((board) => board.claims), ...snapshot.claims].filter(
    (claim) => claim.expires > now,
  ).length;
  const empty = boards.length === 0 && snapshot.tasks.length === 0 && snapshot.claims.length === 0;

  const open = (id: string) => {
    void navigate({ to: "/thread/$id", params: { id } });
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <header className="flex h-10 shrink-0 items-center gap-2 border-b border-border px-4">
        <h2 className="text-sm font-medium text-foreground">Team</h2>
        <span className="flex items-center gap-1 text-3xs text-muted">
          <span className={`size-1.5 rounded-full ${loading ? "bg-muted" : "bg-success"}`} />
          live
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
        {data.unavailable ? (
          <p className="px-1 py-6 text-center text-2xs text-muted">This server has no team view.</p>
        ) : empty && loading ? (
          <p className="px-1 py-6 text-center text-2xs text-muted">Loading team…</p>
        ) : empty ? (
          <p className="px-1 py-6 text-center text-2xs text-muted">No team running on this server.</p>
        ) : (
          <>
            {boards.length > 0 && <Summary tasks={boardTasks} claims={liveClaims} />}
            {boards.map((board) => (
              <BoardCard
                key={`${board.rootSessionId}:${board.generationId}`}
                board={board}
                now={now}
                onOpen={open}
              />
            ))}
            {boards.length === 0 && snapshot.tasks.length > 0 && (
              <FactoryTasks tasks={snapshot.tasks} onOpen={open} />
            )}
            {boards.length === 0 && snapshot.claims.length > 0 && (
              <FactoryClaims claims={snapshot.claims} now={now} onOpen={open} />
            )}
          </>
        )}
      </div>
    </div>
  );
}
