/**
 * Pure presentation logic for subagents in the left panel and on a child
 * thread page: honest per-child status, the live summary on the expand
 * button, and when children auto-expand. No React, no fetching.
 *
 * Status honesty: a child is "working" only while its turn is running
 * (`time.busy > time.idle`, the same rule the TUI uses), "waiting" only
 * while a permission request blocks it, and done/failed/cancelled only
 * from the server-reported `outcome`. With no signal the answer stays
 * "unknown" — never a guessed success.
 */
import { isTurnRunning } from "./format";
import { deriveChildStatus, type ChildStatus } from "./toolpart";

export type { ChildStatus };

export interface ChildSessionLike {
  id: string;
  time?: { busy?: number; idle?: number } | null;
  outcome?: string;
}

/**
 * Status of one subagent child as the sidebar can know it: the session
 * row itself (turn running? terminal outcome?) plus whether a pending
 * permission request blocks it. Waiting wins over working — a blocked
 * child needs the user, not a spinner.
 */
export function sidebarChildStatus(
  session: Pick<ChildSessionLike, "time" | "outcome">,
  needsYou: boolean,
): ChildStatus {
  if (needsYou) return "waiting";
  if (isTurnRunning(session.time)) return "working";
  return deriveChildStatus({ outcome: session.outcome });
}

export interface ChildrenSummary {
  total: number;
  working: number;
  waiting: number;
  done: number;
  failed: number;
  cancelled: number;
  unknown: number;
}

/** Live counts over a parent's children, for the expand-button label. */
export function childrenSummary(
  children: readonly ChildSessionLike[],
  needsYouIds: ReadonlySet<string> | readonly string[],
): ChildrenSummary {
  const needsYou = needsYouIds instanceof Set ? needsYouIds : new Set(needsYouIds);
  const summary: ChildrenSummary = {
    total: children.length,
    working: 0,
    waiting: 0,
    done: 0,
    failed: 0,
    cancelled: 0,
    unknown: 0,
  };
  for (const child of children) {
    summary[sidebarChildStatus(child, needsYou.has(child.id))] += 1;
  }
  return summary;
}

export interface ChildrenSummaryPart {
  key: "total" | "working" | "waiting" | "done" | "failed" | "cancelled";
  text: string;
}

/**
 * Label parts for the expand button, e.g. `3 subagents · 1 working ·
 * 2 done`. Zero parts are omitted (unknown children are not counted in
 * the label at all — the total already includes them, and inventing a
 * word for "no signal" would read as a state we do not know). Parts are
 * returned separately so the UI can colour `failed` and pulse `working`.
 */
export function childrenSummaryParts(summary: ChildrenSummary): ChildrenSummaryPart[] {
  const parts: ChildrenSummaryPart[] = [
    { key: "total", text: `${summary.total} subagent${summary.total === 1 ? "" : "s"}` },
  ];
  if (summary.working > 0) parts.push({ key: "working", text: `${summary.working} working` });
  if (summary.waiting > 0) parts.push({ key: "waiting", text: `${summary.waiting} waiting` });
  if (summary.done > 0) parts.push({ key: "done", text: `${summary.done} done` });
  if (summary.failed > 0) parts.push({ key: "failed", text: `${summary.failed} failed` });
  if (summary.cancelled > 0) {
    parts.push({ key: "cancelled", text: `${summary.cancelled} cancelled` });
  }
  return parts;
}

export function childrenSummaryLabel(summary: ChildrenSummary): string {
  return childrenSummaryParts(summary)
    .map((part) => part.text)
    .join(" · ");
}

/**
 * Children expand on their own when they are relevant right now: the
 * open thread is the parent or one of its children, or any child is
 * working / waiting on the user. Finished, quiet children stay behind
 * the count button (the anti-flood default) unless the user expanded
 * them (persisted preference) or overrides below.
 */
export function autoExpandChildren(input: {
  parentId: string;
  openThreadId?: string | null;
  children: readonly { id: string; status: ChildStatus }[];
}): boolean {
  const { parentId, openThreadId, children } = input;
  if (openThreadId && (openThreadId === parentId || children.some((c) => c.id === openThreadId))) {
    return true;
  }
  return children.some((child) => child.status === "working" || child.status === "waiting");
}

export type ChildrenOpenOverride = "open" | "closed";

/**
 * Effective expansion: an explicit manual toggle this session wins over
 * both the persisted preference and auto-expansion, so the user can
 * collapse a working child's list (and re-open a quiet one) and have it
 * stick while they look at it.
 */
export function effectiveChildrenOpen(input: {
  prefOpen: boolean;
  autoOpen: boolean;
  override?: ChildrenOpenOverride;
}): boolean {
  if (input.override) return input.override === "open";
  return input.prefOpen || input.autoOpen;
}

/** Hint line under the subagent banner on a child thread page. */
export function subagentBannerHint(status: ChildStatus): string {
  switch (status) {
    case "working":
    case "waiting":
      return "Live — this transcript updates as it works.";
    case "done":
    case "failed":
    case "cancelled":
      return "Finished — full work below.";
    default:
      return "Transcript below.";
  }
}
