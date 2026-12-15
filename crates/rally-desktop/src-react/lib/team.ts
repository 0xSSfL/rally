/**
 * Team view types and loading for `GET /api/rally/factory/snapshot`.
 *
 * The server projects only allowlisted fields from rally's own database; every
 * collection is normalized here so an older or partially-populated server can
 * never crash the panel.
 */
import { ApiError, api } from "./api";

export interface TeamReviewFinding {
  id?: string;
  severity?: string;
  status?: string;
  path?: string;
  line?: number;
  summary?: string;
  reviewerSessionID?: string;
}

export interface TeamReview {
  status: string;
  findings?: TeamReviewFinding[];
}

export interface TeamTask {
  id: number;
  title: string;
  status: string;
  owner?: string;
  ownerSessionID?: string;
  dependsOn?: number[];
  writeScopes?: string[];
  revision: number;
  review?: TeamReview;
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

function normalize(raw: Partial<FactorySnapshot> | null | undefined): FactorySnapshot {
  return {
    tasks: raw?.tasks ?? [],
    claims: raw?.claims ?? [],
    teamBoards: (raw?.teamBoards ?? []).map((board) => ({
      ...board,
      tasks: (board.tasks ?? []).map((task) => ({
        ...task,
        dependsOn: task.dependsOn ?? [],
        writeScopes: task.writeScopes ?? [],
      })),
      claims: board.claims ?? [],
      messages: board.messages ?? [],
    })),
  };
}

/**
 * Load the team snapshot. A server without the route is a quiet empty view, not
 * an error; every other failure propagates to `useRemote`'s fallback.
 */
export async function loadTeamView(): Promise<TeamView> {
  try {
    const snapshot = await api<Partial<FactorySnapshot> | null>("/rally/factory/snapshot");
    return { unavailable: false, snapshot: normalize(snapshot) };
  } catch (cause) {
    if (cause instanceof ApiError && (cause.status === 404 || cause.status === 501)) {
      return { unavailable: true, snapshot: EMPTY_FACTORY_SNAPSHOT };
    }
    throw cause;
  }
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

/** "expires in 4m" / "expires in 1h 5m" / "expired", from epoch-ms `expires`. */
export function expiryLabel(expires: number, now: number): string {
  const remaining = expires - now;
  if (remaining <= 0) return "expired";
  const minutes = Math.max(1, Math.ceil(remaining / 60_000));
  if (minutes < 60) return `expires in ${minutes}m`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest === 0 ? `expires in ${hours}h` : `expires in ${hours}h ${rest}m`;
}
