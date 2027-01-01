/**
 * Pure tab-strip logic for the terminal drawer: naming, reordering and the
 * persisted layout. A tab is a group of one or more split panes; each pane is
 * its own server PTY. The layout (tab order, grouping, split direction, custom
 * labels, active tab) persists in localStorage keyed by session, while the
 * PTYs themselves are adopted back from the server on reload.
 */
import type { TerminalInfo } from "./terminal";

export type SplitDirection = "horizontal" | "vertical";

export interface TerminalLayoutGroup {
  label: string;
  customLabel: boolean;
  splitDirection: SplitDirection;
  /** Server PTY ids of this tab's panes, in pane order. */
  terminalIds: string[];
}

export interface TerminalLayout {
  groups: TerminalLayoutGroup[];
  activeGroupIndex: number;
}

const basename = (path: string): string => {
  const clean = path.replace(/\/+$/, "");
  const name = clean.split("/").pop() ?? "";
  return name === "" && clean.startsWith("/") ? "/" : name;
};

/**
 * Tab name from what the server knows: a user title (rename) wins, then the
 * foreground process, then the working directory, then the shell command.
 * `fallback` covers a pane that has not spawned yet.
 */
export function terminalTabLabel(
  info: Pick<TerminalInfo, "userTitle" | "foregroundProcess" | "cwd" | "command"> | null,
  fallback: string,
): string {
  if (!info) return fallback;
  const user = info.userTitle?.trim();
  if (user) return user;
  const process = info.foregroundProcess?.trim();
  const cwd = basename(info.cwd ?? "");
  if (process && cwd) return `${process} · ${cwd}`;
  if (process) return process;
  if (cwd) return cwd;
  const shell = basename(info.command ?? "");
  return shell || fallback;
}

/** Label for a not-yet-spawned pane in `directory` (session/worktree scope). */
export function directoryLabel(directory: string | undefined, fallback: string): string {
  return directory ? basename(directory) || fallback : fallback;
}

/** Move `id` to `toIndex` (clamped), returning a new array. */
export function reorderIds(ids: string[], id: string, toIndex: number): string[] {
  const from = ids.indexOf(id);
  if (from < 0) return ids;
  const next = [...ids];
  next.splice(from, 1);
  next.splice(Math.min(Math.max(toIndex, 0), next.length), 0, id);
  return next;
}

/** Index after cycling by `delta` with wrap-around; -1 when empty. */
export function cycleIndex(current: number, length: number, delta: number): number {
  if (length <= 0) return -1;
  return (((current + delta) % length) + length) % length;
}

export function parseTerminalLayout(raw: string | null): TerminalLayout | null {
  if (!raw) return null;
  try {
    const value = JSON.parse(raw) as Record<string, unknown>;
    if (!Array.isArray(value.groups)) return null;
    const groups: TerminalLayoutGroup[] = [];
    for (const entry of value.groups) {
      if (entry === null || typeof entry !== "object") continue;
      const group = entry as Record<string, unknown>;
      const terminalIds = Array.isArray(group.terminalIds)
        ? group.terminalIds.filter((id): id is string => typeof id === "string" && id.length > 0)
        : [];
      if (terminalIds.length === 0) continue;
      groups.push({
        label: typeof group.label === "string" && group.label.trim() ? group.label : "Terminal",
        customLabel: group.customLabel === true,
        splitDirection: group.splitDirection === "vertical" ? "vertical" : "horizontal",
        terminalIds,
      });
    }
    if (groups.length === 0) return null;
    const active =
      typeof value.activeGroupIndex === "number" && Number.isFinite(value.activeGroupIndex)
        ? Math.min(Math.max(Math.trunc(value.activeGroupIndex), 0), groups.length - 1)
        : 0;
    return { groups, activeGroupIndex: active };
  } catch {
    return null;
  }
}

export function layoutKey(sessionId: string | undefined, directory: string | undefined): string {
  return `rally.terminal.layout.${sessionId ?? directory ?? "default"}`;
}

/**
 * Per-pane last-shown/used timestamps (ms epoch) for the dormant
 * sweep's LRU cap (lib/dormant.ts). Recency is user recency:
 * background output never stamps. Two stamps keep it honest:
 * switching tabs stamps the OUTGOING group at switch time (a tab
 * used for an hour then left is freshly used, not idle since it was
 * first selected), and the sweep tick stamps the still-active group
 * while the drawer is open (a long session in one tab ranks as most
 * recently used, so the cap evicts genuinely older hidden tabs).
 */
export interface TerminalRecency {
  /** Stamp panes as shown/used now (or at `at`). */
  stamp(paneIds: Iterable<string>, at?: number): void;
  /**
   * Tab switch: stamp the outgoing group's panes and the incoming
   * group's panes at the same instant — the outgoing tab was in use
   * until this moment, the incoming one from this moment.
   */
  switchTo(
    outgoingPaneIds: Iterable<string> | undefined,
    incomingPaneIds: Iterable<string>,
    at?: number,
  ): void;
  /** Last stamp for a pane; 0 = unknown (never stamped). */
  get(paneId: string): number;
  delete(paneId: string): void;
  clear(): void;
}

export function createTerminalRecency(
  now: () => number = Date.now,
): TerminalRecency {
  const lastActiveAt = new Map<string, number>();
  const stamp = (paneIds: Iterable<string>, at: number = now()) => {
    for (const paneId of paneIds) lastActiveAt.set(paneId, at);
  };
  return {
    stamp,
    switchTo(outgoingPaneIds, incomingPaneIds, at = now()) {
      if (outgoingPaneIds) stamp(outgoingPaneIds, at);
      stamp(incomingPaneIds, at);
    },
    get: (paneId) => lastActiveAt.get(paneId) ?? 0,
    delete: (paneId) => {
      lastActiveAt.delete(paneId);
    },
    clear: () => lastActiveAt.clear(),
  };
}
