/**
 * React bindings for the rally terminal tabs (T3-style).
 *
 * A tab is a group of one or more split panes; every pane is its own
 * server-owned persistent PTY with its own scrollback and size. Switching
 * tabs only moves xterm surfaces in/out of the drawer — sockets and shells
 * keep running. The server keeps PTYs alive across drawer close, reload and
 * app restart; the next `open` adopts them back, and the persisted layout
 * (localStorage, per session) restores tab order, grouping, split direction,
 * custom labels and the active tab. Renames also go to the server as the
 * PTY's user title, so they survive in every client.
 *
 * Sessions are module-level singletons: hiding the drawer, unmounting the
 * dock or React StrictMode's double effects never tear them down. Panes are
 * only disposed by an explicit close/dispose (or the page going away), or
 * hibernated by the dormant sweep (xterm dropped, PTY kept, reattach on
 * reopen — see hibernateTerminalPanes). A
 * shell that exits while the drawer is open leaves an exited tab (status
 * dot + Restart + Close) so its final output stays readable; reopening the
 * drawer revives exited/error panes into fresh live shells, and exited
 * server terminals are never adopted as dead tabs.
 */
import { useEffect, useRef, useSyncExternalStore } from "react";

import { activeProjectDirectory, getServerUrl } from "../lib/api";
import {
  adoptableTerminals,
  createTerminal,
  listTerminals,
  paneNeedsReviveOnOpen,
  removeEphemeralTerminal,
  removeTerminal,
  renameTerminal,
  startTerminalSession,
  type TerminalInfo,
  type TerminalSession,
  type TerminalStatus,
} from "../lib/terminal";
import {
  createTerminalRecency,
  cycleIndex,
  directoryLabel,
  layoutKey,
  parseTerminalLayout,
  reorderIds,
  terminalTabLabel,
  type SplitDirection,
  type TerminalLayout,
} from "../lib/terminalTabs";

export type { SplitDirection };
type Status = TerminalStatus | "idle";

export interface TerminalPaneState {
  /** Local, stable pane id (`term-1`): mounts and React keys use this. */
  id: string;
  /** Server-side PTY id; null while a pane has none yet. */
  terminalId: string | null;
  /** Throwaway `/api/pty` pane (no session): close/remove must use that API. */
  ephemeral: boolean;
  label: string;
  cwd: string;
  command: string;
  foregroundProcess: string | null;
  session: TerminalSession | null;
  status: Status;
  errorMessage?: string;
}

export interface TerminalGroupState {
  id: string;
  label: string;
  customLabel: boolean;
  paneIds: string[];
  activePaneId: string;
  splitDirection: SplitDirection;
}

interface ManagerState {
  panes: TerminalPaneState[];
  groups: TerminalGroupState[];
  activeGroupId: string | null;
  sessionId?: string;
  directory?: string;
}

/** Split panes per tab. */
export const MAX_TERMINALS_PER_GROUP = 4;
/** Tabs (Alt+1..9 addresses the first nine). */
export const MAX_TERMINAL_TABS = 9;
const STARTING_SIZE = { cols: 80, rows: 24 } as const;
const closingIds = new Set<string>();

let state: ManagerState = { panes: [], groups: [], activeGroupId: null };
const subscribers = new Set<() => void>();
const emit = () => {
  for (const listener of subscribers) listener();
};
const patch = (next: Partial<ManagerState>) => {
  state = { ...state, ...next };
  emit();
  saveLayout();
};
const subscribe = (listener: () => void) => {
  subscribers.add(listener);
  return () => {
    subscribers.delete(listener);
  };
};
const snapshot = () => state;

const connecting = new Map<string, Promise<void>>();
const statusUnsubs = new Map<string, () => void>();
const mounts = new Map<string, HTMLElement>();
const epochs = new Map<string, number>();
/**
 * Last time each pane was the shown/used terminal (ms epoch), for the
 * dormant sweep's LRU cap (lib/dormant.ts): stamped on creation/adoption,
 * tab/pane activation, reconnect and drawer reopen of the active tab.
 * Switching tabs also stamps the OUTGOING group at switch time, and
 * each dormant-sweep tick stamps the active group while the drawer is
 * open (stampActiveTerminalGroup), so a long session in one tab never
 * reads as idle since first selection. Background output does not
 * stamp — LRU here is user recency, and the PTY keeps running
 * server-side either way.
 */
const recency = createTerminalRecency();
const stampActive = (paneId: string) => recency.stamp([paneId]);
const stampGroupActive = (group: TerminalGroupState | undefined) => {
  recency.stamp(group?.paneIds ?? []);
};
/** Tab switch: outgoing group was in use until now, incoming from now. */
const stampGroupSwitch = (
  outgoing: TerminalGroupState | undefined,
  incoming: TerminalGroupState,
) => recency.switchTo(outgoing?.paneIds, incoming.paneIds);
let bindGeneration = 0;
let groupSeq = 0;

const messageOf = (error: unknown) => (error instanceof Error ? error.message : String(error));
const findPane = (id: string) => state.panes.find((pane) => pane.id === id);
const findGroup = (id: string | null) => state.groups.find((group) => group.id === id);
const epochOf = (id: string) => epochs.get(id) ?? 0;
const bumpEpoch = (id: string) => epochs.set(id, epochOf(id) + 1);

/** Persist tab order/grouping/labels/active tab for reload adoption. */
function saveLayout(): void {
  if (!state.sessionId && !state.directory) return;
  if (state.groups.length === 0) return;
  const layout: TerminalLayout = {
    groups: state.groups.map((group) => ({
      label: group.label,
      customLabel: group.customLabel,
      splitDirection: group.splitDirection,
      terminalIds: group.paneIds
        .map((paneId) => findPane(paneId)?.terminalId)
        .filter((id): id is string => Boolean(id)),
    })),
    activeGroupIndex: Math.max(
      0,
      state.groups.findIndex((group) => group.id === state.activeGroupId),
    ),
  };
  try {
    localStorage.setItem(layoutKey(state.sessionId, state.directory), JSON.stringify(layout));
  } catch {
    // Layout just will not persist; server adoption still restores the tabs.
  }
}

function loadLayout(sessionId?: string, directory?: string): TerminalLayout | null {
  try {
    return parseTerminalLayout(localStorage.getItem(layoutKey(sessionId, directory)));
  } catch {
    return null;
  }
}

function patchPane(id: string, changes: Partial<TerminalPaneState>, session?: TerminalSession): void {
  let changed = false;
  const panes = state.panes.map((pane) => {
    // A pane with no session yet must accept its first session; the guard only
    // rejects patches from a stale session after a reconnect replaced it.
    if (pane.id !== id || (session !== undefined && pane.session !== null && pane.session !== session))
      return pane;
    changed = true;
    return { ...pane, ...changes };
  });
  if (changed) patch({ panes });
}

function patchGroup(id: string, changes: Partial<TerminalGroupState>): void {
  patch({ groups: state.groups.map((g) => (g.id === id ? { ...g, ...changes } : g)) });
}

/** Duplicate cwd/process names get a numeric suffix so tabs stay distinct. */
function uniqueLabel(label: string, excludeGroupId?: string): string {
  // Compare normalised names too: "project" and "bash · project" are the same
  // tab name before/after the process relabel, so they must not coexist.
  const normalize = (value: string) =>
    (value.split(" · ").pop() ?? value).replace(/ \d+$/, "");
  const taken = new Set(
    state.groups.filter((g) => g.id !== excludeGroupId).map((g) => g.label),
  );
  const takenNormalized = new Set([...taken].map(normalize));
  if (!taken.has(label) && !takenNormalized.has(normalize(label))) return label;
  for (let n = 2; ; n += 1) {
    const candidate = `${label} ${n}`;
    const suffixUsed = [...taken].some(
      (value) => normalize(value) === normalize(label) && value.endsWith(` ${n}`),
    );
    if (!taken.has(candidate) && !suffixUsed) return candidate;
  }
}

/** Non-custom tab labels follow their active pane (process · cwd). */
function relabelGroup(groupId: string): void {
  const group = findGroup(groupId);
  if (!group || group.customLabel) return;
  const pane = findPane(group.activePaneId) ?? findPane(group.paneIds[0] ?? "");
  if (!pane) return;
  const label = terminalTabLabel(
    {
      userTitle: null,
      foregroundProcess: pane.foregroundProcess,
      cwd: pane.cwd,
      command: pane.command,
    },
    pane.label,
  );
  // Keep an existing dedupe suffix (bash · project 2) instead of renumbering
  // on every refresh.
  if (group.label === label || group.label.startsWith(`${label} `)) return;
  patchGroup(groupId, { label: uniqueLabel(label, groupId) });
}

function applyInfo(paneId: string, info: TerminalInfo): void {
  patchPane(paneId, {
    terminalId: info.id,
    ephemeral: false,
    cwd: info.cwd,
    command: info.command,
    foregroundProcess: info.foregroundProcess ?? null,
    label: terminalTabLabel(info, findPane(paneId)?.label ?? "Terminal"),
  });
  const group = state.groups.find((g) => g.paneIds.includes(paneId));
  if (group) {
    if (info.userTitle?.trim() && !group.customLabel) {
      patchGroup(group.id, { label: info.userTitle.trim(), customLabel: true });
    } else {
      relabelGroup(group.id);
    }
  }
}

function removeRemote(pane: Pick<TerminalPaneState, "terminalId" | "ephemeral">): void {
  if (!pane.terminalId) return;
  const terminalId = pane.terminalId;
  if (pane.ephemeral) {
    // Ephemeral PTYs die through /api/pty; the persistent endpoint 404s
    // and would leak the running shell.
    void removeEphemeralTerminal(terminalId, state.directory);
    return;
  }
  void getServerUrl().then((serverUrl) => removeTerminal(serverUrl, terminalId, state.sessionId));
}

function disconnectPane(id: string): void {
  bumpEpoch(id);
  connecting.delete(id);
  statusUnsubs.get(id)?.();
  statusUnsubs.delete(id);
  findPane(id)?.session?.dispose();
}

async function attachPane(id: string, options: { takeover?: boolean } = {}): Promise<void> {
  const pending = connecting.get(id);
  if (pending) return pending;
  const pane = findPane(id);
  if (!pane) return;
  const epoch = epochOf(id);
  const sessionId = state.sessionId;
  const directory = state.directory;
  patchPane(id, { status: "connecting", errorMessage: undefined });

  const task = (async () => {
    try {
      const serverUrl = await getServerUrl();
      if (!findPane(id) || epochOf(id) !== epoch) return;
      let terminalId = pane.terminalId;
      if (!terminalId && sessionId) {
        const info = await createTerminal(serverUrl, sessionId, {
          directory,
          cols: STARTING_SIZE.cols,
          rows: STARTING_SIZE.rows,
        });
        if (!findPane(id) || epochOf(id) !== epoch) {
          void removeTerminal(serverUrl, info.id, sessionId);
          return;
        }
        terminalId = info.id;
        applyInfo(id, info);
      }
      const session = startTerminalSession({
        serverUrl,
        ...(sessionId ? { sessionId } : {}),
        ...(directory ? { directory } : {}),
        ...(terminalId ? { ptyId: terminalId } : {}),
        ...(options.takeover ? { takeover: true } : {}),
      });
      statusUnsubs.set(
        id,
        session.onStatusChange((status, message) => {
          patchPane(
            id,
            {
              status,
              errorMessage: message,
              ...(session.ptyId ? { terminalId: session.ptyId } : {}),
            },
            session,
          );
          // Shell exited: keep the tab as exited (dot + Restart), final
          // output readable. Only an explicit close removes it.
          if (status === "closed") saveLayout();
        }),
      );
      patchPane(id, { session, status: session.status }, session);
      const mount = mounts.get(id);
      if (mount) {
        session.attach(mount);
        // A keyboard-created tab/pane must own the keyboard immediately:
        // focus the active pane as soon as its surface exists, instead of
        // leaving focus on the previous (now hidden) pane's textarea.
        const group = findGroup(state.activeGroupId);
        if (group?.activePaneId === id && drawerOwnsKeyboard()) {
          session.fit();
          session.focus();
        }
      }
    } catch (error) {
      if (epochOf(id) === epoch) {
        patchPane(id, { status: "error", errorMessage: messageOf(error) });
      }
    }
  })();

  connecting.set(id, task);
  const clear = () => {
    if (connecting.get(id) === task) connecting.delete(id);
  };
  void task.then(clear, clear);
  return task;
}

function nextPaneId(): string {
  let number = 1;
  let id = `term-${number}`;
  while (findPane(id) || closingIds.has(id)) {
    number += 1;
    id = `term-${number}`;
  }
  return id;
}

function makePane(terminalId: string | null, label: string, info?: TerminalInfo): TerminalPaneState {
  const id = nextPaneId();
  stampActive(id);
  return {
    id,
    terminalId,
    ephemeral: !info && !state.sessionId,
    label: info ? terminalTabLabel(info, label) : label,
    cwd: info?.cwd ?? state.directory ?? "",
    command: info?.command ?? "",
    foregroundProcess: info?.foregroundProcess ?? null,
    session: null,
    status: info?.status === "exited" ? "closed" : "connecting",
  };
}

/** New tab with one fresh terminal, scoped to the session/worktree/env cwd. */
function newTerminal(): void {
  if (state.groups.length >= MAX_TERMINAL_TABS) return;
  // Creating a tab switches away from the current one: it was in use
  // until now, so its recency restarts here, not at its selection.
  stampGroupActive(findGroup(state.activeGroupId));
  const fallback = `Terminal ${state.groups.length + 1}`;
  const pane = makePane(null, directoryLabel(state.directory, fallback));
  const group: TerminalGroupState = {
    id: `tab-${++groupSeq}`,
    label: uniqueLabel(pane.label),
    customLabel: false,
    paneIds: [pane.id],
    activePaneId: pane.id,
    splitDirection: "horizontal",
  };
  patch({
    panes: [...state.panes, pane],
    groups: [...state.groups, group],
    activeGroupId: group.id,
  });
  void attachPane(pane.id).catch(() => undefined);
}

/** Split the active tab: another pane (own PTY) inside the same tab. */
function splitTerminal(direction: SplitDirection): void {
  const group = findGroup(state.activeGroupId);
  if (!group) {
    newTerminal();
    return;
  }
  if (group.paneIds.length >= MAX_TERMINALS_PER_GROUP) return;
  const pane = makePane(null, directoryLabel(state.directory, group.label));
  patch({
    panes: [...state.panes, pane],
    groups: state.groups.map((g) =>
      g.id === group.id
        ? { ...g, paneIds: [...g.paneIds, pane.id], activePaneId: pane.id, splitDirection: direction }
        : g,
    ),
  });
  void attachPane(pane.id).catch(() => undefined);
}

/** Remove one pane and kill only its PTY. Empty tabs disappear with it. */
function closeTerminal(paneId: string): void {
  const pane = findPane(paneId);
  if (!pane) return;
  closingIds.add(paneId);
  disconnectPane(paneId);
  mounts.delete(paneId);
  recency.delete(paneId);
  closingIds.delete(paneId);
  const panes = state.panes.filter((entry) => entry.id !== paneId);
  let groups = state.groups
    .map((group) => {
      if (!group.paneIds.includes(paneId)) return group;
      const paneIds = group.paneIds.filter((id) => id !== paneId);
      return {
        ...group,
        paneIds,
        activePaneId:
          group.activePaneId === paneId ? (paneIds[paneIds.length - 1] ?? "") : group.activePaneId,
      };
    })
    .filter((group) => group.paneIds.length > 0);
  let activeGroupId = state.activeGroupId;
  if (!groups.some((group) => group.id === activeGroupId)) {
    activeGroupId = groups[groups.length - 1]?.id ?? null;
  }
  patch({ panes, groups, activeGroupId });
  // An error pane may be a live PTY held by another window: closing this
  // tab must not kill that shell. Every other state owns its PTY.
  if (pane.terminalId && pane.status !== "error") {
    removeRemote(pane);
  }
}

/** Close a whole tab: kills its panes' PTYs, other tabs untouched. */
function closeGroup(groupId: string): void {
  const group = findGroup(groupId);
  if (!group) return;
  for (const paneId of [...group.paneIds]) closeTerminal(paneId);
}

function setActiveGroup(groupId: string): void {
  const group = findGroup(groupId);
  if (!group) return;
  const outgoing = findGroup(state.activeGroupId);
  patch({ activeGroupId: groupId });
  // Stamp the outgoing group too: it was shown until this switch, so
  // the LRU cap must not evict it as if idle since first selection.
  stampGroupSwitch(outgoing, group);
  // A tab the dormant sweep hibernated wakes on select (reattach +
  // scrollback replay); exited panes keep their final output readable.
  wakeGroup(group);
  relabelGroup(groupId);
  findPane(group.activePaneId)?.session?.fit();
  findPane(group.activePaneId)?.session?.focus();
}

function setActiveTerminal(paneId: string): void {
  const group = state.groups.find((g) => g.paneIds.includes(paneId));
  if (!group) return;
  const outgoing = findGroup(state.activeGroupId);
  patch({
    activeGroupId: group.id,
    groups: state.groups.map((g) => (g.id === group.id ? { ...g, activePaneId: paneId } : g)),
  });
  // Same outgoing stamp as a tab switch when the pane lives in
  // another group; within one group this just restamps it.
  stampGroupSwitch(outgoing, group);
  wakeGroup(group);
  relabelGroup(group.id);
}

function cycleGroup(delta: number): void {
  const index = state.groups.findIndex((g) => g.id === state.activeGroupId);
  const next = cycleIndex(index < 0 ? 0 : index, state.groups.length, delta);
  const group = state.groups[next];
  if (group) setActiveGroup(group.id);
}

/** Cycle the split panes inside the active tab (keyboard pane navigation). */
function cyclePane(delta: number): void {
  const group = findGroup(state.activeGroupId);
  if (!group || group.paneIds.length < 2) return;
  const index = group.paneIds.indexOf(group.activePaneId);
  const next = cycleIndex(index < 0 ? 0 : index, group.paneIds.length, delta);
  const paneId = group.paneIds[next];
  if (!paneId) return;
  setActiveTerminal(paneId);
  findPane(paneId)?.session?.fit();
  findPane(paneId)?.session?.focus();
}

function activateGroupIndex(index: number): void {
  const group = state.groups[index];
  if (group) setActiveGroup(group.id);
}

function reorderGroup(groupId: string, toIndex: number): void {
  const ids = reorderIds(
    state.groups.map((g) => g.id),
    groupId,
    toIndex,
  );
  patch({
    groups: ids
      .map((id) => findGroup(id))
      .filter((g): g is TerminalGroupState => Boolean(g)),
  });
}

function renameGroup(groupId: string, label: string): void {
  const group = findGroup(groupId);
  const clean = label.trim();
  if (!group || !clean) return;
  patchGroup(groupId, { label: clean, customLabel: true });
  // Server user title on every pane, so the name survives reload/clients.
  for (const paneId of group.paneIds) {
    const terminalId = findPane(paneId)?.terminalId;
    if (terminalId) void renameTerminal(terminalId, clean);
  }
  saveLayout();
}

function reconnect(paneId?: string): void {
  if (state.panes.length === 0) {
    newTerminal();
    return;
  }
  const group = findGroup(state.activeGroupId);
  const target = paneId ?? group?.activePaneId ?? state.panes[0]!.id;
  const pane = findPane(target);
  if (!pane) return;
  stampActive(target);
  disconnectPane(target);
  // Restarting an exited shell spawns a fresh PTY in the same tab/pane;
  // reconnecting a live one reattaches the same PTY (takeover). An errored
  // ephemeral pane's PTY is gone or unreachable with no takeover semantics,
  // so it also starts fresh instead of bouncing through another dead state.
  const fresh = pane.status === "closed" || (pane.status === "error" && pane.ephemeral);
  patchPane(target, {
    session: null,
    status: "connecting",
    errorMessage: undefined,
    ...(fresh ? { terminalId: null } : {}),
  });
  void attachPane(target, { takeover: !fresh }).catch(() => undefined);
}

/**
 * Wake a tab's hibernated panes (dormant sweep dropped their xterm, see
 * hibernateTerminalPanes): reattach to the same server PTY, which
 * replays its buffered output. Exited/error panes are left alone —
 * their final output stays readable until an explicit Restart or a
 * drawer reopen with that tab active.
 */
function wakeGroup(group: TerminalGroupState | undefined): void {
  for (const paneId of group?.paneIds ?? []) {
    const pane = findPane(paneId);
    if (
      pane?.status === "idle" &&
      !pane.session &&
      pane.terminalId &&
      !pane.ephemeral
    ) {
      void attachPane(pane.id).catch(() => undefined);
    }
  }
}

/**
 * Drawer (re)open: the active tab's exited panes revive into live
 * shells in place — reopening must never present the dead exited
 * drawer — and its hibernated panes reattach.
 * Hidden tabs stay as they are (hibernated ones wake on select, exited
 * ones keep their final output): reopening the drawer must not rewarm
 * every terminal past the dormant sweep's LRU cap.
 */
function reviveOnOpen(): void {
  const group = findGroup(state.activeGroupId);
  stampGroupActive(group);
  for (const paneId of group?.paneIds ?? []) {
    const pane = findPane(paneId);
    if (pane && paneNeedsReviveOnOpen(pane.status)) reconnect(pane.id);
  }
  wakeGroup(group);
}

/** Panes the dormant sweep may hibernate: live persistent PTYs only. */
function hibernatablePanes(): TerminalPaneState[] {
  return state.panes.filter(
    (pane) =>
      pane.session !== null &&
      pane.terminalId !== null &&
      // Ephemeral /api/pty shells have no owner and no replay guarantee:
      // dropping their socket could kill the shell, so they stay resident.
      !pane.ephemeral &&
      // Exited/error panes hold their final output in the xterm surface;
      // hibernating would destroy the readable end state.
      pane.status !== "closed" &&
      pane.status !== "error",
  );
}

/** One warm terminal surface, as the dormant sweep sees it. */
export interface TerminalWarmPane {
  id: string;
  /** Last shown/used (ms epoch); 0 = unknown. */
  lastActiveAt: number;
  /** In the active tab (shown whenever the drawer is open). */
  activeGroup: boolean;
  /**
   * False for warm-but-never-hibernatable panes (ephemeral, exited,
   * error): they count toward the LRU cap but are never evicted by it.
   */
  hibernatable: boolean;
}

/**
 * Dormant-sweep tick: stamp the active group as used now. The sweep
 * owner (components/details.tsx) calls this each tick while the
 * drawer is open, before planning, so a tab shown for a long session
 * ranks most-recently-used for the LRU cap instead of idle since it
 * was selected. Never call it for a closed drawer — a hidden tab's
 * idle clock must keep running.
 */
export function stampActiveTerminalGroup(): void {
  stampGroupActive(findGroup(state.activeGroupId));
}

/** Every pane holding a live xterm surface + socket right now. */
export function terminalWarmPanes(): TerminalWarmPane[] {
  const hibernatable = new Set(hibernatablePanes().map((pane) => pane.id));
  const active = findGroup(state.activeGroupId);
  return state.panes
    .filter((pane) => pane.session !== null)
    .map((pane) => ({
      id: pane.id,
      lastActiveAt: recency.get(pane.id),
      activeGroup: Boolean(active?.paneIds.includes(pane.id)),
      hibernatable: hibernatable.has(pane.id),
    }));
}

/**
 * Dormant sweep: dispose the xterm surface + WebSocket of the named
 * hibernatable panes (all of them when `ids` is absent), keeping
 * tab/group state and the server PTY id. The shell and its foreground
 * process keep running server-side; selecting the tab (or reopening the
 * drawer with it active) reattaches and the server replays scrollback.
 * Returns the ids actually hibernated.
 */
export function hibernateTerminalPanes(
  ids?: readonly string[],
): string[] {
  const wanted = ids ? new Set(ids) : null;
  const panes = hibernatablePanes().filter(
    (pane) => !wanted || wanted.has(pane.id),
  );
  for (const pane of panes) {
    disconnectPane(pane.id);
    patchPane(pane.id, {
      session: null,
      status: "idle",
      errorMessage: undefined,
    });
  }
  return panes.map((pane) => pane.id);
}

function disposeAll(): void {
  bindGeneration += 1;
  for (const pane of [...state.panes]) closeTerminal(pane.id);
  statusUnsubs.clear();
  connecting.clear();
  mounts.clear();
  recency.clear();
  patch({ panes: [], groups: [], activeGroupId: null });
}

/** Focus may only move into a pane when the drawer already owns the
 * keyboard — never steal from the chat composer, and never from a bare
 * body focus (mounts also register while the drawer is closed/hidden on
 * page load; the drawer's open/connect effect owns the body case). */
function drawerOwnsKeyboard(): boolean {
  const active = document.activeElement;
  if (!active || active === document.body) return false;
  if (active.classList?.contains("xterm-helper-textarea")) return true;
  const drawer = document.querySelector("[data-thread-terminal-drawer]");
  return Boolean(drawer?.contains(active));
}

function registerMount(id: string, element: HTMLElement | null): void {
  if (element) {
    mounts.set(id, element);
    const session = findPane(id)?.session;
    session?.attach(element);
    session?.fit();
    const group = findGroup(state.activeGroupId);
    if (group?.activePaneId === id && drawerOwnsKeyboard()) session?.focus();
    return;
  }
  mounts.delete(id);
  findPane(id)?.session?.detach();
}

/** Refresh cwd/process/status labels from the server (tab naming). */
async function refreshInfo(): Promise<void> {
  if (!state.sessionId || state.panes.length === 0) return;
  try {
    const serverUrl = await getServerUrl();
    const terminals = await listTerminals(serverUrl, state.sessionId);
    for (const info of terminals) {
      const pane = state.panes.find((entry) => entry.terminalId === info.id);
      if (!pane) continue;
      applyInfo(pane.id, info);
      if (info.status === "exited" && pane.status === "connected") {
        patchPane(pane.id, { status: "closed" });
      }
    }
  } catch {
    // Labels stay as they are; the terminals themselves are unaffected.
  }
}

/**
 * Adopt the session's server terminals into tabs, restoring the persisted
 * grouping/order/labels where terminal ids still match; leftovers get their
 * own tabs. Exited terminals are cleaned up, never adopted as dead tabs —
 * reopening always lands on a live shell (the caller spawns one when
 * nothing live remains).
 */
function adopt(allTerminals: TerminalInfo[]): void {
  const terminals = adoptableTerminals(allTerminals);
  for (const info of allTerminals) {
    if (info.status === "exited") {
      removeRemote({ terminalId: info.id, ephemeral: false });
    }
  }
  const layout = loadLayout(state.sessionId, state.directory);
  const byId = new Map(terminals.map((info) => [info.id, info]));
  const held = new Set(state.panes.map((pane) => pane.terminalId).filter(Boolean));
  const panes: TerminalPaneState[] = [...state.panes];
  const groups: TerminalGroupState[] = [...state.groups];
  const used = new Set<string>(held as Set<string>);

  const addGroup = (
    infos: TerminalInfo[],
    label: string,
    customLabel: boolean,
    splitDirection: SplitDirection,
  ): TerminalGroupState | null => {
    const fresh = infos.filter((info) => !used.has(info.id));
    if (fresh.length === 0 || groups.length >= MAX_TERMINAL_TABS) return null;
    const made = fresh.slice(0, MAX_TERMINALS_PER_GROUP).map((info) => {
      used.add(info.id);
      // makePane reads state.panes for ids; reserve by pushing as we go.
      const pane = makePane(info.id, label, info);
      panes.push(pane);
      state = { ...state, panes };
      return pane;
    });
    const baseLabel = customLabel ? label : terminalTabLabel(fresh[0]!, label);
    const takenLabels = new Set(groups.map((g) => g.label));
    let unique = baseLabel;
    for (let n = 2; takenLabels.has(unique); n += 1) unique = `${baseLabel} ${n}`;
    const group: TerminalGroupState = {
      id: `tab-${++groupSeq}`,
      label: unique,
      customLabel,
      paneIds: made.map((pane) => pane.id),
      activePaneId: made[0]!.id,
      splitDirection,
    };
    groups.push(group);
    return group;
  };

  if (layout) {
    for (const saved of layout.groups) {
      const infos = saved.terminalIds
        .map((id) => byId.get(id))
        .filter((info): info is TerminalInfo => Boolean(info));
      addGroup(infos, saved.label, saved.customLabel, saved.splitDirection);
    }
  }
  for (const info of terminals) {
    addGroup([info], "Terminal", Boolean(info.userTitle?.trim()), "horizontal");
  }
  if (groups.length === state.groups.length) return;
  const active =
    state.activeGroupId ??
    groups[Math.min(layout?.activeGroupIndex ?? 0, groups.length - 1)]?.id ??
    null;
  patch({ panes, groups, activeGroupId: active });
  for (const pane of panes) {
    if (pane.status !== "closed" && !pane.session) {
      void attachPane(pane.id).catch(() => undefined);
    }
  }
}

function resetTabs(sessionId?: string, directory?: string): void {
  for (const pane of state.panes) {
    // Persistent PTYs belong to their session and survive for re-adoption;
    // ephemeral PTYs have no owner to return to, so kill them instead of
    // leaking a running shell on every session switch.
    if (pane.ephemeral && pane.status !== "error") removeRemote(pane);
    disconnectPane(pane.id);
  }
  mounts.clear();
  recency.clear();
  patch({ panes: [], groups: [], activeGroupId: null, sessionId, directory });
}

async function bindSession(sessionId?: string, directory?: string): Promise<void> {
  const generation = ++bindGeneration;
  // No session location (new thread / home): the selected project's folder
  // is the terminal cwd, never the server's working directory by accident.
  const resolvedDirectory =
    directory ??
    (!sessionId ? await activeProjectDirectory().catch(() => undefined) : undefined);
  if (generation !== bindGeneration) return;
  if (state.sessionId === sessionId) {
    if (state.directory !== resolvedDirectory) patch({ directory: resolvedDirectory });
    if (state.groups.length > 0) {
      reviveOnOpen();
      void refreshInfo();
      return;
    }
  }
  if (!sessionId) {
    resetTabs(sessionId, resolvedDirectory);
    newTerminal();
    return;
  }
  try {
    const serverUrl = await getServerUrl();
    const terminals = await listTerminals(serverUrl, sessionId);
    if (generation !== bindGeneration) return;
    if (state.sessionId === sessionId && state.groups.length > 0) {
      reviveOnOpen();
      return;
    }
    resetTabs(sessionId, resolvedDirectory);
    adopt(terminals.slice(0, MAX_TERMINAL_TABS * MAX_TERMINALS_PER_GROUP));
    // Nothing live to adopt (none, or only exited): spawn a fresh shell
    // instead of presenting an empty/dead drawer.
    if (state.groups.length === 0) newTerminal();
  } catch {
    if (generation !== bindGeneration) return;
    if (state.sessionId === sessionId && state.groups.length > 0) {
      reviveOnOpen();
      return;
    }
    resetTabs(sessionId, resolvedDirectory);
    newTerminal();
  }
}

export interface TerminalController {
  state: ManagerState;
  panes: TerminalPaneState[];
  groups: TerminalGroupState[];
  activeGroup: TerminalGroupState | null;
  activePane: TerminalPaneState | null;
  /** Pane ids of the active tab (split grid). */
  terminalIds: string[];
  activeTerminalId: string;
  splitDirection: SplitDirection;
  hasReachedSplitLimit: boolean;
  hasReachedTabLimit: boolean;
  registerMount: (id: string, element: HTMLElement | null) => void;
  newTerminal: () => void;
  splitTerminal: (direction: SplitDirection) => void;
  closeTerminal: (paneId: string) => void;
  closeGroup: (groupId: string) => void;
  setActiveTerminal: (paneId: string) => void;
  setActiveGroup: (groupId: string) => void;
  cycleGroup: (delta: number) => void;
  cyclePane: (delta: number) => void;
  activateGroupIndex: (index: number) => void;
  reorderGroup: (groupId: string, toIndex: number) => void;
  renameGroup: (groupId: string, label: string) => void;
  refreshInfo: () => Promise<void>;
  reconnect: (paneId?: string) => void;
  dispose: () => void;
}

export function useTerminalSession(
  open: boolean,
  sessionId?: string,
  directory?: string,
): TerminalController {
  const current = useSyncExternalStore(subscribe, snapshot, snapshot);
  const latest = useRef(current);
  latest.current = current;

  // Closing the drawer restarts the shown tab's idle clock: a long
  // typing session must not read as idle the moment the drawer closes.
  useEffect(() => {
    if (open) return;
    const group = latest.current.groups.find(
      (g) => g.id === latest.current.activeGroupId,
    );
    stampGroupActive(group);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    void bindSession(sessionId, directory).catch(() => undefined);
  }, [open, sessionId, directory]);

  // Keep tab names (foreground process · cwd) honest while the drawer is open.
  useEffect(() => {
    if (!open) return;
    const timer = window.setInterval(() => void refreshInfo(), 5000);
    return () => window.clearInterval(timer);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const frame = window.requestAnimationFrame(() => {
      const next = latest.current;
      const group = next.groups.find((g) => g.id === next.activeGroupId);
      for (const paneId of group?.paneIds ?? []) {
        next.panes.find((pane) => pane.id === paneId)?.session?.fit();
      }
      next.panes.find((pane) => pane.id === group?.activePaneId)?.session?.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [open]);

  const activeGroup = current.groups.find((g) => g.id === current.activeGroupId) ?? null;
  const activePane =
    current.panes.find((pane) => pane.id === activeGroup?.activePaneId) ?? null;

  return {
    state: current,
    panes: current.panes,
    groups: current.groups,
    activeGroup,
    activePane,
    terminalIds: activeGroup?.paneIds ?? [],
    activeTerminalId: activeGroup?.activePaneId ?? "",
    splitDirection: activeGroup?.splitDirection ?? "horizontal",
    hasReachedSplitLimit: (activeGroup?.paneIds.length ?? 0) >= MAX_TERMINALS_PER_GROUP,
    hasReachedTabLimit: current.groups.length >= MAX_TERMINAL_TABS,
    registerMount,
    newTerminal,
    splitTerminal,
    closeTerminal,
    closeGroup,
    setActiveTerminal,
    setActiveGroup,
    cycleGroup,
    cyclePane,
    activateGroupIndex,
    reorderGroup,
    renameGroup,
    refreshInfo,
    reconnect,
    dispose: disposeAll,
  };
}
