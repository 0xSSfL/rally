/**
 * React bindings for the rally terminal tabs.
 *
 * Tabs are views on server-owned persistent PTYs: each tab remembers the remote
 * `terminalId` for its whole life, so a reconnect attaches to the same shell and
 * its replayed screen instead of spawning a new one. The server keeps the PTY
 * alive when the drawer closes, the page reloads or the app restarts, and the
 * next `open` adopts that session's running terminals back into tabs.
 *
 * Sessions are module-level singletons: hiding the drawer, unmounting the dock
 * (e.g. on a standalone route) or React StrictMode's double effects never tear
 * them down. Tabs are only disposed by an explicit close/dispose action (or the
 * page going away). The hook owns no DOM: each tab's surface element is attached
 * to the mount point the drawer registers for it, so a stacked or side-by-side
 * split can keep several PTYs alive at once.
 */
import { useEffect, useRef, useSyncExternalStore } from "react";

import { getServerUrl } from "../lib/api";
import {
  createTerminal,
  listTerminals,
  removeTerminal,
  startTerminalSession,
  type TerminalInfo,
  type TerminalSession,
  type TerminalStatus,
} from "../lib/terminal";

type Status = TerminalStatus | "idle";
export type SplitDirection = "horizontal" | "vertical";

interface TerminalTabState {
  /** Local, stable tab id (`term-1`): mounts and React keys use this. */
  id: string;
  /** Server-side persistent PTY id; null while a tab has none (ephemeral). */
  terminalId: string | null;
  label: string;
  session: TerminalSession | null;
  status: Status;
  errorMessage?: string;
}

interface ManagerState {
  tabs: TerminalTabState[];
  activeId: string | null;
  splitDirection: SplitDirection;
  /** The session the tabs belong to; undefined falls back to throwaway PTYs. */
  sessionId?: string;
  directory?: string;
}

/** Mirrors the reference's MAX_TERMINALS_PER_GROUP. */
export const MAX_TERMINALS_PER_GROUP = 4;
const GROUP_ID = "group-terminals";
/** Used only for a persistent terminal whose real size is measured on attach. */
const STARTING_SIZE = { cols: 80, rows: 24 } as const;
/** IDs held while a terminal closes, so a new one cannot reuse them (ported idea). */
const closingIds = new Set<string>();

let state: ManagerState = { tabs: [], activeId: null, splitDirection: "vertical" };
const subscribers = new Set<() => void>();

const emit = () => {
  for (const listener of subscribers) listener();
};
const patch = (next: Partial<ManagerState>) => {
  state = { ...state, ...next };
  emit();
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
/**
 * Per-tab generation. Closing or reconnecting a tab bumps it, so an attach that
 * is still waiting on the network can tell that its tab moved on and stop.
 */
const epochs = new Map<string, number>();
/** Only the newest session bind may adopt; older ones stop after their await. */
let bindGeneration = 0;

const messageOf = (error: unknown) => (error instanceof Error ? error.message : String(error));
const findTab = (id: string) => state.tabs.find((tab) => tab.id === id);
const epochOf = (id: string) => epochs.get(id) ?? 0;

function bumpEpoch(id: string): void {
  epochs.set(id, epochOf(id) + 1);
}

function patchTab(id: string, changes: Partial<TerminalTabState>, session?: TerminalSession): void {
  let changed = false;
  const tabs = state.tabs.map((tab) => {
    if (tab.id !== id || (session !== undefined && tab.session !== session)) return tab;
    changed = true;
    return { ...tab, ...changes };
  });
  if (changed) patch({ tabs });
}

/** Display label for a server terminal: a user title wins over its title. */
function labelOf(info: TerminalInfo): string {
  const title = info.userTitle?.trim() || info.title.trim();
  return title.length > 0 ? title : "Terminal";
}

/** Best-effort server-side cleanup; it must never surface in the UI. */
function removeRemote(terminalId: string, sessionId?: string): void {
  void getServerUrl().then((serverUrl) => removeTerminal(serverUrl, terminalId, sessionId));
}

/** Drop a tab's socket and listeners, keeping its remote PTY and its epoch. */
function disconnectTab(id: string): void {
  bumpEpoch(id);
  connecting.delete(id);
  statusUnsubs.get(id)?.();
  statusUnsubs.delete(id);
  findTab(id)?.session?.dispose();
}

/**
 * Give a tab a live terminal. It reuses the tab's `terminalId` when there is one
 * (the reattach path), otherwise creates a persistent terminal for the bound
 * session — or a throwaway one when the drawer has no session. Every await is
 * followed by an epoch check so a tab closed meanwhile never resurrects.
 */
async function attachTab(id: string, options: { takeover?: boolean } = {}): Promise<void> {
  const pending = connecting.get(id);
  if (pending) return pending;
  const tab = findTab(id);
  if (!tab) return;

  const epoch = epochOf(id);
  const sessionId = state.sessionId;
  const directory = state.directory;
  patchTab(id, { status: "connecting", errorMessage: undefined });

  const task = (async () => {
    try {
      const serverUrl = await getServerUrl();
      if (!findTab(id) || epochOf(id) !== epoch) return;

      let terminalId = tab.terminalId;
      if (!terminalId && sessionId) {
        const info = await createTerminal(serverUrl, sessionId, {
          directory,
          cols: STARTING_SIZE.cols,
          rows: STARTING_SIZE.rows,
        });
        // The tab may have been closed or rebound while the shell spawned:
        // delete what we just created instead of leaking an orphan.
        if (!findTab(id) || epochOf(id) !== epoch) {
          void removeTerminal(serverUrl, info.id, sessionId);
          return;
        }
        terminalId = info.id;
        patchTab(id, { terminalId });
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
          patchTab(id, { status, errorMessage: message }, session);
          // A closed terminal means the shell ended (`exit`, Ctrl+D) or the
          // server dropped it. The drawer closes that tab instead of leaving a
          // dead pane behind, and the drawer itself closes when it was the last.
          if (status === "closed") dropTab(id, { remove: true });
        }),
      );
      patchTab(id, { session, status: session.status }, session);
      const mount = mounts.get(id);
      if (mount) session.attach(mount);
    } catch (error) {
      // A reconnect or a session switch may have taken the tab over while this
      // attach was failing; only report it if the tab still belongs to it.
      if (epochOf(id) === epoch) {
        patchTab(id, { status: "error", errorMessage: messageOf(error) });
      }
    }
  })();

  connecting.set(id, task);
  // Clear only our own slot: a reconnect can already have queued a new task.
  const clear = () => {
    if (connecting.get(id) === task) connecting.delete(id);
  };
  void task.then(clear, clear);
  return task;
}

function nextTabId(): string | null {
  if (state.tabs.length >= MAX_TERMINALS_PER_GROUP) return null;
  let number = state.tabs.length + 1;
  let id = `term-${number}`;
  while (findTab(id) || closingIds.has(id)) {
    number += 1;
    id = `term-${number}`;
  }
  return id;
}

/** Add a tab (once) and attach it to a new terminal. */
function newTerminal(): void {
  const id = nextTabId();
  if (!id) return;
  const suffix = id.split("-")[1] ?? String(state.tabs.length + 1);
  patch({
    tabs: [
      ...state.tabs,
      {
        id,
        terminalId: null,
        label: `Terminal ${suffix}`,
        session: null,
        status: "connecting",
      },
    ],
    activeId: id,
  });
  void attachTab(id).catch(() => undefined);
}

/** Remove a tab, its socket and (optionally) its server-side terminal. */
function dropTab(id: string, options: { remove: boolean }): void {
  const index = state.tabs.findIndex((tab) => tab.id === id);
  if (index < 0) return;
  const tab = state.tabs[index]!;
  closingIds.add(id);
  disconnectTab(id);
  mounts.delete(id);
  closingIds.delete(id);
  const tabs = state.tabs.filter((entry) => entry.id !== id);
  const activeId =
    state.activeId === id ? (tabs[Math.min(index, tabs.length - 1)]?.id ?? null) : state.activeId;
  patch({ tabs, activeId });
  // A detached socket leaves a persistent PTY running, so an explicit close has
  // to delete it or the shell would outlive the tab forever. A tab that errored
  // (e.g. refused because another window holds the terminal) never deletes it:
  // the PTY is alive somewhere else.
  if (options.remove && tab.terminalId && tab.status !== "error") {
    removeRemote(tab.terminalId, state.sessionId);
  }
}

function splitTerminal(direction: SplitDirection): void {
  newTerminal();
  patch({ splitDirection: direction });
}

function closeTerminal(id: string): void {
  dropTab(id, { remove: true });
}

function setActiveTerminal(id: string): void {
  if (findTab(id)) patch({ activeId: id });
}

function reconnect(id?: string): void {
  if (state.tabs.length === 0) {
    newTerminal();
    return;
  }
  const target = id ?? state.activeId ?? state.tabs[0]!.id;
  if (!findTab(target)) return;
  // Same remote PTY, fresh socket: the server's replay restores the screen.
  // An explicit reconnect may take the terminal over from another window.
  disconnectTab(target);
  patchTab(target, { session: null, status: "connecting", errorMessage: undefined });
  void attachTab(target, { takeover: true }).catch(() => undefined);
}

/** Detach every tab and delete its server-side terminal (the Dispose action). */
function disposeAll(): void {
  bindGeneration += 1; // a bind still listing must not adopt after this
  for (const tab of [...state.tabs]) dropTab(tab.id, { remove: true });
  statusUnsubs.clear();
  connecting.clear();
  mounts.clear();
  patch({ tabs: [], activeId: null });
}

function registerMount(id: string, element: HTMLElement | null): void {
  if (element) {
    mounts.set(id, element);
    findTab(id)?.session?.attach(element);
    return;
  }
  mounts.delete(id);
  findTab(id)?.session?.detach();
}

/**
 * Turn the session's running server terminals into tabs, keeping their ids and
 * their scrollback. Exited ones are deleted: their shell is already gone, so a
 * tab would only show a dead screen.
 */
function adopt(terminals: TerminalInfo[]): void {
  const existing = new Set(state.tabs.map((tab) => tab.id));
  const taken = new Set(state.tabs.map((tab) => tab.label));
  // One attachment per remote PTY: adopting the same terminal twice (a
  // concurrent bind, a stale list) would make the two sockets fight.
  const held = new Set(state.tabs.map((tab) => tab.terminalId).filter(Boolean));
  const added: TerminalTabState[] = [];
  let number = 1;
  for (const info of terminals) {
    if (state.tabs.length + added.length >= MAX_TERMINALS_PER_GROUP) break;
    if (held.has(info.id)) continue;
    held.add(info.id);
    let id = `term-${number}`;
    while (existing.has(id) || closingIds.has(id)) {
      number += 1;
      id = `term-${number}`;
    }
    existing.add(id);
    number += 1;
    const base = labelOf(info);
    let label = base;
    for (let n = 2; taken.has(label); n += 1) label = `${base} ${n}`;
    taken.add(label);
    added.push({ id, terminalId: info.id, label, session: null, status: "connecting" });
  }
  if (added.length === 0) return;
  patch({ tabs: [...state.tabs, ...added], activeId: state.activeId ?? added[0]!.id });
  for (const tab of added) void attachTab(tab.id).catch(() => undefined);
}

/**
 * Drop every tab locally and rebind the manager to another session. The remote
 * PTYs are left running: going back to that session reattaches the same screens.
 */
function resetTabs(sessionId?: string, directory?: string): void {
  for (const tab of state.tabs) disconnectTab(tab.id);
  mounts.clear();
  patch({ tabs: [], activeId: null, sessionId, directory });
}

/**
 * Point the tab strip at a session. A switch lists the new session's terminals
 * while the old tabs are still on screen, then swaps them in one step: the strip
 * is never briefly empty, which would make the drawer think the shell exited and
 * close itself. The list is one call, never a poll.
 */
async function bindSession(sessionId?: string, directory?: string): Promise<void> {
  const generation = ++bindGeneration;

  if (state.sessionId === sessionId) {
    if (state.directory !== directory) patch({ directory });
    if (state.tabs.length > 0) return;
  }

  if (!sessionId) {
    // No session: keep today's throwaway PTY behaviour.
    resetTabs(sessionId, directory);
    newTerminal();
    return;
  }

  try {
    const serverUrl = await getServerUrl();
    const terminals = await listTerminals(serverUrl, sessionId);
    // A newer bind (StrictMode, a route change) owns the tab strip now.
    if (generation !== bindGeneration) return;
    // Tabs appeared while listing (the user pressed New Terminal): keep them.
    if (state.sessionId === sessionId && state.tabs.length > 0) return;

    for (const info of terminals) {
      if (info.status === "exited") void removeTerminal(serverUrl, info.id, sessionId);
    }
    const running = terminals
      .filter((info) => info.status === "running")
      .slice(0, MAX_TERMINALS_PER_GROUP);
    resetTabs(sessionId, directory);
    if (running.length === 0) {
      newTerminal();
      return;
    }
    adopt(running);
  } catch {
    // Listing is one attempt: a server hiccup still gives the user a shell.
    if (generation !== bindGeneration) return;
    if (state.sessionId === sessionId && state.tabs.length > 0) return;
    resetTabs(sessionId, directory);
    newTerminal();
  }
}

export interface TerminalController {
  state: ManagerState;
  /** Reference-shaped view of the terminals: one group holding every pane. */
  terminalIds: string[];
  activeTerminalId: string;
  terminalGroups: Array<{
    id: string;
    terminalIds: string[];
    splitDirection: SplitDirection;
  }>;
  activeTerminalGroupId: string;
  splitDirection: SplitDirection;
  hasReachedSplitLimit: boolean;
  hasTerminalSidebar: boolean;
  /** Ref callback for a tab's xterm mount point. */
  registerMount: (id: string, element: HTMLElement | null) => void;
  newTerminal: () => void;
  splitTerminal: (direction: SplitDirection) => void;
  closeTerminal: (id: string) => void;
  setActiveTerminal: (id: string) => void;
  reconnect: (id?: string) => void;
  dispose: () => void;
}

/**
 * @param open Whether the drawer is visible (drives reveal / fit / focus).
 * @param sessionId Session that owns the persistent terminals.
 * @param directory Working directory for terminals this hook has to spawn.
 */
export function useTerminalSession(
  open: boolean,
  sessionId?: string,
  directory?: string,
): TerminalController {
  const current = useSyncExternalStore(subscribe, snapshot, snapshot);
  const latest = useRef(current);
  latest.current = current;

  // Bind on open and whenever the session changes. Nothing is preconnected:
  // a terminal created while the drawer is closed would show up as a ghost in
  // the session's terminal list.
  useEffect(() => {
    if (!open) return;
    void bindSession(sessionId, directory).catch(() => undefined);
  }, [open, sessionId, directory]);

  // Every open is instant: fit all panes and focus the active one once the
  // drawer is laid out.
  useEffect(() => {
    if (!open) return;
    const frame = window.requestAnimationFrame(() => {
      const next = latest.current;
      for (const tab of next.tabs) tab.session?.fit();
      const active = next.tabs.find((tab) => tab.id === next.activeId);
      active?.session?.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [open]);

  const terminalIds = current.tabs.map((tab) => tab.id);
  const activeTerminalId = current.activeId ?? terminalIds[0] ?? "";

  return {
    state: current,
    terminalIds,
    activeTerminalId,
    terminalGroups: [
      { id: GROUP_ID, terminalIds, splitDirection: current.splitDirection },
    ],
    activeTerminalGroupId: GROUP_ID,
    splitDirection: current.splitDirection,
    hasReachedSplitLimit: terminalIds.length >= MAX_TERMINALS_PER_GROUP,
    hasTerminalSidebar: terminalIds.length > 1,
    registerMount,
    newTerminal,
    splitTerminal,
    closeTerminal,
    setActiveTerminal,
    reconnect,
    dispose: disposeAll,
  };
}
