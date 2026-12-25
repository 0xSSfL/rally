/**
 * Team view types, normalization and scoping for
 * `GET /api/rally/factory/snapshot`.
 *
 * The snapshot is global (every root, every generation, all history); the
 * panel is per-thread, so everything here exists to cut it down honestly:
 * normalize whatever the server sent, scope to the current thread's root,
 * keep the open generation primary, and never render a write-scope claim's
 * `u64::MAX` expiry as a date thousands of years out.
 */
import { ApiError, api } from "./api";

export interface TeamReviewFinding {
  id: string;
  severity: string;
  status: string;
  path?: string;
  line?: number;
  summary: string;
  reviewerSessionID?: string;
}

export interface TeamReview {
  status: string;
  findings: TeamReviewFinding[];
}

export interface TeamTask {
  id: number;
  title: string;
  status: string;
  owner?: string;
  ownerSessionID?: string;
  dependsOn: number[];
  writeScopes: string[];
  revision: number;
  review: TeamReview | null;
}

export interface TeamClaim {
  path: string;
  owner: string;
  sessionID: string;
  expires: number;
  taskId?: number;
}

export interface TeamMessage {
  id: string;
  senderSessionID: string;
  targetSessionID: string;
  state: string;
  created: number;
}

/** One collaboration generation: its board, claims and message evidence. */
export interface TeamBoardData {
  rootSessionId: string;
  generationId: string;
  status: string;
  revision: number;
  tasks: TeamTask[];
  claims: TeamClaim[];
  messages: TeamMessage[];
}

/** One subagent task worktree from the factory floor. */
export interface FactoryTask {
  key: string;
  root: string;
  slug: string;
  directory: string;
  branch: string;
  created: number;
  createdBy: string;
  teamTasks: TeamTask[];
}

/** One live path claim from the factory floor. */
export interface FactoryClaim {
  key: string;
  root: string;
  path: string;
  owner: string;
  sessionID: string;
  expires: number;
}

export interface FactorySnapshot {
  tasks: FactoryTask[];
  claims: FactoryClaim[];
  teamBoards: TeamBoardData[];
}

export interface TeamView {
  /** True when the server answered 404/501: it has no team endpoint at all. */
  unavailable: boolean;
  snapshot: FactorySnapshot;
}

export const EMPTY_FACTORY_SNAPSHOT: FactorySnapshot = { tasks: [], claims: [], teamBoards: [] };

export const EMPTY_TEAM_VIEW: TeamView = { unavailable: false, snapshot: EMPTY_FACTORY_SNAPSHOT };

// ---------------------------------------------------------------------------
// Normalization — the wire is untrusted: older/partial servers, redacted
// fields and null reviews must never crash or mislead the panel.
// ---------------------------------------------------------------------------

function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function list(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}

function text(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function optionalText(value: unknown): string | undefined {
  const trimmed = text(value).trim();
  return trimmed ? trimmed : undefined;
}

function count(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}

function normalizeFinding(raw: unknown): TeamReviewFinding {
  const finding = record(raw);
  return {
    id: text(finding.id),
    severity: text(finding.severity),
    status: text(finding.status),
    path: optionalText(finding.path),
    line: typeof finding.line === "number" && finding.line > 0 ? finding.line : undefined,
    summary: text(finding.summary),
    reviewerSessionID: optionalText(finding.reviewerSessionID),
  };
}

function normalizeReview(raw: unknown): TeamReview | null {
  if (raw === null || raw === undefined) return null;
  const review = record(raw);
  const status = text(review.status);
  const findings = list(review.findings).map(normalizeFinding);
  if (!status && findings.length === 0) return null;
  return { status, findings };
}

function normalizeTask(raw: unknown): TeamTask {
  const task = record(raw);
  return {
    id: count(task.id),
    title: text(task.title),
    status: text(task.status) || "pending",
    owner: optionalText(task.owner),
    ownerSessionID: optionalText(task.ownerSessionID),
    dependsOn: list(task.dependsOn).filter(
      (value): value is number => typeof value === "number" && Number.isFinite(value),
    ),
    writeScopes: list(task.writeScopes).filter(
      (value): value is string => typeof value === "string" && value.length > 0,
    ),
    revision: count(task.revision),
    review: normalizeReview(task.review),
  };
}

function normalizeTeamClaim(raw: unknown): TeamClaim {
  const claim = record(raw);
  return {
    path: text(claim.path),
    owner: text(claim.owner),
    sessionID: text(claim.sessionID),
    expires: count(claim.expires),
    taskId:
      typeof claim.taskId === "number" && Number.isFinite(claim.taskId) ? claim.taskId : undefined,
  };
}

function normalizeBoard(raw: unknown): TeamBoardData {
  const board = record(raw);
  return {
    rootSessionId: text(board.rootSessionId),
    generationId: text(board.generationId),
    status: text(board.status) || "closed",
    revision: count(board.revision),
    tasks: list(board.tasks).map(normalizeTask),
    claims: list(board.claims).map(normalizeTeamClaim),
    messages: list(board.messages).map((rawMessage) => {
      const message = record(rawMessage);
      return {
        id: text(message.id),
        senderSessionID: text(message.senderSessionID),
        targetSessionID: text(message.targetSessionID),
        state: text(message.state),
        created: count(message.created),
      };
    }),
  };
}

/** Coerce any snapshot payload into the full shape the panel renders. */
export function normalizeFactorySnapshot(raw: unknown): FactorySnapshot {
  const snapshot = record(raw);
  return {
    tasks: list(snapshot.tasks).map((rawTask) => {
      const task = record(rawTask);
      return {
        key: text(task.key),
        root: text(task.root),
        slug: text(task.slug),
        directory: text(task.directory),
        branch: text(task.branch),
        created: count(task.created),
        createdBy: text(task.createdBy),
        teamTasks: list(task.teamTasks).map(normalizeTask),
      };
    }),
    claims: list(snapshot.claims).map((rawClaim) => {
      const claim = record(rawClaim);
      return {
        key: text(claim.key),
        root: text(claim.root),
        path: text(claim.path),
        owner: text(claim.owner),
        sessionID: text(claim.sessionID),
        expires: count(claim.expires),
      };
    }),
    teamBoards: list(snapshot.teamBoards).map(normalizeBoard),
  };
}

/**
 * Load the team snapshot. A server without the route is `unavailable`, a
 * distinct state from both "empty" and "error"; every other failure
 * propagates so the panel can show it instead of claiming no team exists.
 */
export async function loadTeamView(): Promise<TeamView> {
  try {
    const snapshot = await api<unknown>("/rally/factory/snapshot");
    return { unavailable: false, snapshot: normalizeFactorySnapshot(snapshot) };
  } catch (cause) {
    if (cause instanceof ApiError && (cause.status === 404 || cause.status === 501)) {
      return { unavailable: true, snapshot: EMPTY_FACTORY_SNAPSHOT };
    }
    throw cause;
  }
}

// ---------------------------------------------------------------------------
// Session ids — the server redacts suspicious fields to "[redacted]"; a
// redacted (or otherwise malformed) id must never become a thread link.
// ---------------------------------------------------------------------------

/** True only for an id that can plausibly name a thread (`ses_…`). */
export function isNavigableSessionId(id: string | undefined | null): id is string {
  return typeof id === "string" && /^ses_[A-Za-z0-9][A-Za-z0-9_-]*$/.test(id);
}

/** First `max` characters of an id, with an ellipsis when it was longer. */
export function shortId(id: string, max = 12): string {
  if (id.length <= max) return id;
  return `${id.slice(0, Math.max(1, max - 1))}…`;
}

/** Keep both ends of a long path: `src/…/lib.rs`. */
export function middleTruncate(value: string, max = 40): string {
  if (value.length <= max) return value;
  const head = Math.ceil((max - 1) / 2);
  const tail = Math.floor((max - 1) / 2);
  return `${value.slice(0, head)}…${value.slice(-tail)}`;
}

/**
 * Walk `parentID` ancestry to the root thread. `fetchParent` resolves one
 * hop (the panel passes `getSession`); cycles and runaway chains stop at
 * the last id seen instead of looping.
 */
export async function resolveRootSessionId(
  session: { id: string; parentID?: string | null },
  fetchParent: (id: string) => Promise<{ id: string; parentID?: string | null } | null>,
): Promise<string> {
  let current = session;
  const seen = new Set([current.id]);
  for (let depth = 0; depth < 32; depth += 1) {
    const parentID = current.parentID;
    if (!parentID || seen.has(parentID)) return current.id;
    const parent = await fetchParent(parentID).catch(() => null);
    if (!parent) return parentID;
    seen.add(parent.id);
    current = parent;
  }
  return current.id;
}

// ---------------------------------------------------------------------------
// Claim expiry — write-scope claims are held with `expires = u64::MAX`,
// which arrives as ~1.8e19. Anything absurdly far out is "held, no expiry",
// never a countdown.
// ---------------------------------------------------------------------------

const HELD_HORIZON_MS = 5 * 365 * 24 * 60 * 60 * 1000;

export type ClaimState = "held" | "live" | "expired";

export function claimState(expires: number, now: number): ClaimState {
  if (!Number.isFinite(expires) || expires > now + HELD_HORIZON_MS) return "held";
  return expires > now ? "live" : "expired";
}

/** "held · no expiry" / "expires in 4m" / "expires in 2d" / "expired". */
export function expiryLabel(expires: number, now: number): string {
  const state = claimState(expires, now);
  if (state === "held") return "held · no expiry";
  if (state === "expired") return "expired";
  const minutes = Math.max(1, Math.ceil((expires - now) / 60_000));
  if (minutes < 60) return `expires in ${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) {
    const rest = minutes % 60;
    return rest === 0 ? `expires in ${hours}h` : `expires in ${hours}h ${rest}m`;
  }
  return `expires in ${Math.round(hours / 24)}d`;
}

// ---------------------------------------------------------------------------
// Scoping — cut the global snapshot down to one root thread.
// ---------------------------------------------------------------------------

export interface ScopedTeam {
  /** Boards for this root, open generation(s) first. */
  boards: TeamBoardData[];
  openBoards: TeamBoardData[];
  closedBoards: TeamBoardData[];
  /** Factory worktrees for this root (independent of any board). */
  worktrees: FactoryTask[];
  /**
   * Factory claims for this root that no shown board already lists, so the
   * same claim never renders twice.
   */
  factoryClaims: FactoryClaim[];
  /** True when this root has no board, worktree or claim at all. */
  empty: boolean;
}

function claimKey(path: string, sessionID: string): string {
  return `${path}\n${sessionID}`;
}

export function scopeTeamToRoot(snapshot: FactorySnapshot, rootSessionId: string): ScopedTeam {
  const boards = snapshot.teamBoards
    .filter((board) => board.rootSessionId === rootSessionId)
    .sort((a, b) => Number(b.status === "open") - Number(a.status === "open") || b.revision - a.revision);
  const openBoards = boards.filter((board) => board.status === "open");
  const closedBoards = boards.filter((board) => board.status !== "open");

  const worktreeKeys = new Set<string>();
  const worktrees = snapshot.tasks.filter((task) => {
    if (task.root !== rootSessionId || worktreeKeys.has(task.key)) return false;
    worktreeKeys.add(task.key);
    return true;
  });

  const boardClaimKeys = new Set(
    boards.flatMap((board) => board.claims.map((claim) => claimKey(claim.path, claim.sessionID))),
  );
  const factoryKeys = new Set<string>();
  const factoryClaims = snapshot.claims.filter((claim) => {
    if (claim.root !== rootSessionId) return false;
    const key = claimKey(claim.path, claim.sessionID);
    if (boardClaimKeys.has(key) || factoryKeys.has(key)) return false;
    factoryKeys.add(key);
    return true;
  });

  return {
    boards,
    openBoards,
    closedBoards,
    worktrees,
    factoryClaims,
    empty: boards.length === 0 && worktrees.length === 0 && factoryClaims.length === 0,
  };
}

export interface BoardSummary {
  tasks: number;
  inProgress: number;
  pending: number;
  complete: number;
  blocked: number;
  claims: number;
}

/**
 * Counts for the open board only (never mixed with closed history), with
 * deleted tasks excluded and held claims counted as live.
 */
export function summarizeBoard(
  board: TeamBoardData | null,
  extraClaims: ReadonlyArray<{ expires: number }> = [],
  now: number = Date.now(),
): BoardSummary {
  const tasks = (board?.tasks ?? []).filter((task) => task.status !== "deleted");
  const byId = new Map(tasks.map((task) => [task.id, task]));
  const claims = [...(board?.claims ?? []), ...extraClaims].filter(
    (claim) => claimState(claim.expires, now) !== "expired",
  ).length;
  return {
    tasks: tasks.length,
    inProgress: tasks.filter((task) => task.status === "in_progress").length,
    pending: tasks.filter((task) => task.status === "pending").length,
    complete: tasks.filter((task) => task.status === "complete").length,
    blocked: tasks.filter((task) => dependencyState(task, byId).blockedBy.length > 0).length,
    claims,
  };
}

export interface DependencyState {
  /** Dependency ids that are missing or not complete yet. */
  blockedBy: number[];
  /** Dependency ids already complete. */
  satisfied: number[];
}

export function dependencyState(
  task: TeamTask,
  tasksById: ReadonlyMap<number, TeamTask>,
): DependencyState {
  const blockedBy: number[] = [];
  const satisfied: number[] = [];
  for (const id of task.dependsOn) {
    const dependency = tasksById.get(id);
    if (dependency && dependency.status === "complete") satisfied.push(id);
    else blockedBy.push(id);
  }
  return { blockedBy, satisfied };
}

/** Whether an SSE event should refresh the team panel for this root. */
export function isTeamBoardEvent(
  type: string,
  data: Record<string, unknown>,
  rootSessionId: string | null,
): boolean {
  if (type !== "team.board.updated") return false;
  if (!rootSessionId) return true;
  const payload = (data.data ?? data) as Record<string, unknown>;
  const root = payload.rootSessionID;
  return typeof root !== "string" || root === rootSessionId;
}
