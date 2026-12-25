/** App chrome: the left thread sidebar and the top breadcrumb row. The
 * unified Search dialog lives in SearchDialog.tsx and is re-exported at
 * the bottom under its old CommandPalette name for the root layout. */
import { Link, useLocation, useNavigate } from "@tanstack/react-router";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import {
  dedupeProjects,
  getActiveProjectId,
  listLocalProjects,
  listPermissions,
  openProjectDialog,
  setActiveProjectId,
  type LocalProject,
  type PermissionInfo,
  type ProjectInfo,
  type SessionInfo,
} from "../lib/api";
import { copyText } from "../lib/clipboard";
import { formatAbsoluteTime, formatRelativeTime, isTurnRunning } from "../lib/format";
import { useConnection, useLiveRefresh } from "../lib/hooks";
import { chordFor, formatChord } from "../lib/keymap";
import {
  autoExpandChildren,
  childrenSummary,
  childrenSummaryParts,
  effectiveChildrenOpen,
  sidebarChildStatus,
  type ChildStatus,
  type ChildrenOpenOverride,
} from "../lib/subagentPanel";
import { requestOpenThreadTile } from "../lib/threadTiles";
import { usePrefs } from "../lib/prefs";
import {
  applyBulk,
  groupSessions,
  needsYouSessions,
  partitionSessions,
  threadSessions,
  toggleExpandedParent,
  toggleHidden,
  togglePinned,
  useSessionPrefs,
  type BulkAction,
} from "../lib/sessionPrefs";
import AddProjectDialog, { useProjectDialogRequest, useProjectsChanged } from "./AddProjectDialog";
import { SandboxDenialCard } from "./SandboxDenialCard";
import { Icon, RallyLogo, type IconName } from "./icons";
import NewTaskDialog, { openNewTaskDialog, useNewTaskDialogRequest } from "./NewTaskDialog";
import { SubagentStatusChip } from "./SubagentStatus";
import WorktreeDialog from "./WorktreeDialog";
import { Kbd } from "./ui";

// ---------------------------------------------------------------------------
// Sidebar
// ---------------------------------------------------------------------------

const INITIAL_COLORS = [
  "bg-accent/20 text-accent",
  "bg-sky-500/15 text-sky-300",
  "bg-emerald-500/15 text-emerald-300",
  "bg-violet-500/15 text-violet-300",
  "bg-amber-500/15 text-amber-300",
];

function initials(label: string): string {
  const word = label.trim().split(/\s+/)[0] ?? "?";
  return word.charAt(0).toUpperCase() || "?";
}

function colorFor(id: string): string {
  let hash = 0;
  for (let index = 0; index < id.length; index += 1) hash = (hash * 31 + id.charCodeAt(index)) | 0;
  return INITIAL_COLORS[Math.abs(hash) % INITIAL_COLORS.length] ?? INITIAL_COLORS[0]!;
}

const PINNED_KEY = "rally.pinned-projects";
const ARCHIVED_KEY = "rally.archived-projects";

/** Id sets persisted in localStorage: pins and archives survive restarts. */
function readIdSet(key: string): Set<string> {
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(key) ?? "[]");
    return new Set(
      Array.isArray(parsed) ? parsed.filter((value): value is string => typeof value === "string") : [],
    );
  } catch {
    return new Set();
  }
}

function writeIdSet(key: string, value: Set<string>): void {
  try {
    window.localStorage.setItem(key, JSON.stringify([...value]));
  } catch {
    // Storage can be unavailable; the current session still shows the change.
  }
}

/** Flip one id in a set and persist the result. */
function flipId(key: string, current: Set<string>, id: string): Set<string> {
  const next = new Set(current);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  writeIdSet(key, next);
  return next;
}

interface ThreadRowProps {
  session: SessionInfo;
  active: boolean;
  projectName?: string;
  pinned?: boolean;
  hidden?: boolean;
  /** Blocked on the user (pending permission): amber bell on the row. */
  needsYou?: boolean;
  /** Indented subagent child row. */
  isChild?: boolean;
  /** Honest child status (lib/subagentPanel); child rows only. */
  childStatus?: ChildStatus;
  selectable?: boolean;
  selected?: boolean;
  onToggleSelect?: (session: SessionInfo, shiftKey: boolean) => void;
  onTogglePin?: (session: SessionInfo) => void;
  onToggleHide?: (session: SessionInfo) => void;
}

/** One thread row, shared by Pinned, Recent, Hidden and project chat lists. */
function ThreadRow({
  session,
  active,
  projectName,
  pinned = false,
  hidden = false,
  needsYou = false,
  isChild = false,
  childStatus,
  selectable = false,
  selected = false,
  onToggleSelect,
  onTogglePin,
  onToggleHide,
}: ThreadRowProps) {
  const running = isTurnRunning(session.time);
  const title = session.title?.trim() || "Untitled thread";
  const when = formatRelativeTime(session.time?.updated ?? 0);
  const agentName =
    typeof session.metadata?.agentName === "string" ? session.metadata.agentName : session.agent;
  const rowClass = `flex min-h-7 min-w-0 flex-1 items-center gap-1.5 rounded-md px-2 text-xs outline-none hover:bg-sidebar-row-hover focus-visible:ring-2 focus-visible:ring-accent ${
    active ? "bg-accent/15 text-foreground" : "text-sidebar-foreground/90"
  } ${hidden ? "opacity-55" : ""}`;
  const whenLabel = when && (
    <span
      className="shrink-0 text-3xs tabular-nums text-sidebar-muted-foreground/80"
      title={formatAbsoluteTime(session.time?.updated ?? 0)}
    >
      {when}
    </span>
  );
  // Child rows are two lines (like the Herdr TUI rows): title, then the
  // honest status + relative time. The agent name lives in the row
  // tooltip and the child thread's banner — at sidebar width it only
  // truncated. The whole row is the link, so clicking a subagent opens
  // its thread — its live/finished work. An unknown-status child with
  // no timestamp gets no empty second line.
  const showChildMeta = Boolean((childStatus && childStatus !== "unknown") || when);
  const content = isChild ? (
    <span className="flex min-w-0 flex-1 flex-col gap-0.5 py-1">
      <span className="flex min-w-0 items-center gap-1.5">
        <Icon name="bot" className="size-3 shrink-0 opacity-70" />
        <span className="min-w-0 flex-1 truncate text-left">{title}</span>
      </span>
      {showChildMeta && (
        <span className="flex min-w-0 items-center gap-1.5 pl-[18px]">
          {childStatus && <SubagentStatusChip status={childStatus} compact />}
          <span className="ml-auto">{whenLabel}</span>
        </span>
      )}
    </span>
  ) : (
    <>
      <Icon name="chat" className="size-3 shrink-0 opacity-70" />
      <span className="min-w-0 flex-1 truncate text-left">{title}</span>
      {needsYou && (
        <span
          role="img"
          aria-label="Needs you"
          title="Needs you"
          className="shrink-0 text-amber-400"
        >
          <Icon name="bell" className="size-3" />
        </span>
      )}
      {pinned && !selectable && (
        <Icon name="pin" className="size-3 shrink-0 text-sidebar-muted-foreground" />
      )}
      {running && (
        <span
          role="img"
          aria-label="Running"
          title="Running"
          className="size-1.5 shrink-0 animate-pulse rounded-full bg-accent"
        />
      )}
      {whenLabel}
    </>
  );
  return (
    <div className={`group/row flex items-center ${isChild ? "ml-3" : ""}`}>
      {selectable && (
        <input
          type="checkbox"
          checked={selected}
          aria-label={`Select ${title}`}
          onChange={() => undefined}
          onClick={(event) => onToggleSelect?.(session, event.shiftKey)}
          className="ml-1 size-3.5 shrink-0"
        />
      )}
      {selectable ? (
        <button
          type="button"
          title={isChild && agentName ? `${title} — ${agentName}` : projectName ? `${title} — ${projectName}` : title}
          aria-pressed={selected}
          onClick={(event) => onToggleSelect?.(session, event.shiftKey)}
          className={rowClass}
        >
          {content}
        </button>
      ) : (
        <Link
          to="/thread/$id"
          params={{ id: session.id }}
          title={isChild && agentName ? `${title} — ${agentName}` : projectName ? `${title} — ${projectName}` : title}
          aria-current={active ? "page" : undefined}
          className={rowClass}
        >
          {content}
        </Link>
      )}
      {!selectable && (
        <span className="flex shrink-0 items-center opacity-0 transition-opacity focus-within:opacity-100 group-hover/row:opacity-100">
          <button
            type="button"
            title={`Open ${title} in a tile beside the main thread`}
            aria-label={`Open ${title} in a tile`}
            onClick={() => requestOpenThreadTile(session.id)}
            className="grid size-5 place-items-center rounded text-sidebar-muted-foreground outline-none hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
          >
            <Icon name="split" className="size-3" />
          </button>
          {onTogglePin && (
            <button
              type="button"
              title={pinned ? "Unpin thread" : "Pin thread"}
              aria-label={pinned ? `Unpin ${title}` : `Pin ${title}`}
              onClick={() => onTogglePin(session)}
              className="grid size-5 place-items-center rounded text-sidebar-muted-foreground outline-none hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
            >
              <Icon name="pin" className={`size-3 ${pinned ? "text-accent" : ""}`} />
            </button>
          )}
          {onToggleHide && (
            <button
              type="button"
              title={hidden ? "Unhide thread" : "Hide thread"}
              aria-label={hidden ? `Unhide ${title}` : `Hide ${title}`}
              onClick={() => onToggleHide(session)}
              className="grid size-5 place-items-center rounded text-sidebar-muted-foreground outline-none hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
            >
              <Icon name="archive" className="size-3" />
            </button>
          )}
        </span>
      )}
    </div>
  );
}

function MenuItem({ icon, label, onClick }: { icon: IconName; label: string; onClick: () => void }) {
  return (
    <button
      type="button"
      role="menuitem"
      onClick={onClick}
      className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground outline-none hover:bg-surface"
    >
      <Icon name={icon} className="size-3.5 shrink-0 opacity-70" />
      {label}
    </button>
  );
}

export function Sidebar({
  projects,
  sessions = [],
  loading,
  collapsed = false,
}: {
  projects: ProjectInfo[];
  /** Chat threads, grouped under the project that owns them. */
  sessions?: SessionInfo[];
  loading: boolean;
  collapsed?: boolean;
}) {
  const pathname = useLocation({ select: (location) => location.pathname });
  /** Thread open in the main pane, highlighted in its project's list. */
  const openThread = pathname.startsWith("/thread/") ? pathname.slice("/thread/".length) : undefined;
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set());
  const navigate = useNavigate();
  /** Project whose "…" menu is open. */
  const [menuFor, setMenuFor] = useState<string | null>(null);
  const [worktreeProject, setWorktreeProject] = useState<ProjectInfo | null>(null);
  const [showArchived, setShowArchived] = useState(false);
  const [showAllRecent, setShowAllRecent] = useState(false);
  const threadSort = usePrefs().threadSort;
  const offline = useConnection().status === "offline";
  const [pinned, setPinned] = useState<Set<string>>(() => readIdSet(PINNED_KEY));
  const [archived, setArchived] = useState<Set<string>>(() => readIdSet(ARCHIVED_KEY));
  /** Pin/hide/subagent-expansion for threads (lib/sessionPrefs, localStorage). */
  const [sessionPrefs, updateSessionPrefs] = useSessionPrefs();
  /**
   * Manual expand/collapse of a parent's subagent children this session.
   * Wins over auto-expansion (open parent/child, working/waiting child)
   * and the persisted preference, so collapsing a live list sticks.
   */
  const [childrenOverride, setChildrenOverride] = useState<
    ReadonlyMap<string, ChildrenOpenOverride>
  >(() => new Map());
  const [showHidden, setShowHidden] = useState(false);
  /** Bulk multi-select over the Pinned/Recent/Hidden thread lists. */
  const [selectMode, setSelectMode] = useState(false);
  const [selected, setSelected] = useState<ReadonlySet<string>>(() => new Set());
  const lastSelectedIndex = useRef<number | null>(null);
  /** Pending permission requests: sessions blocked on the user. */
  const [permissions, setPermissions] = useState<PermissionInfo[]>([]);
  const toggleProject = (project: ProjectInfo) => {
    // Remember the chosen folder beside the id so new threads scope to it
    // exactly (a subfolder/second clone shares the canonical directory).
    setActiveProjectId(project.id, project.worktree ?? project.canonical);
    const id = project.id;
    setExpanded((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };
  useEffect(() => {
    if (!menuFor) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setMenuFor(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [menuFor]);
  const { request, dismiss } = useProjectDialogRequest();
  const newTask = useNewTaskDialogRequest();
  const [localProjects, setLocalProjects] = useState<LocalProject[]>(() => listLocalProjects());
  const [activeId, setActiveId] = useState<string | null>(() => getActiveProjectId());
  useProjectsChanged(() => {
    setLocalProjects(listLocalProjects());
    setActiveId(getActiveProjectId());
  });

  // Show legacy locally-added projects alongside the server's, de-duplicated
  // by folder (server row wins) so the same workspace appears only once.
  const allProjects = useMemo(
    () => dedupeProjects([...projects, ...localProjects]),
    [projects, localProjects],
  );

  // Chat threads per project, newest first. A session names its project when the
  // server knows it; older rows only carry the folder, so they fall back to the
  // project whose worktree contains that directory.
  const chatsByProject = useMemo(() => {
    const map = new Map<string, SessionInfo[]>();
    const sorted = threadSessions(sessions).sort(
      (a, b) => (b.time?.updated ?? 0) - (a.time?.updated ?? 0),
    );
    for (const session of sorted) {
      // Subagent children belong to their parent thread (as in Recent),
      // not as standalone chats under the project. Hidden threads leave
      // this list too; Search and the Hidden section still find them.
      if (session.parentID || sessionPrefs.hidden.has(session.id)) continue;
      const directory = session.location?.directory;
      // Folder containment wins over the recorded project id: a fresh git
      // project's sessions resolve to the shared "global" identity until it
      // has a remote/root commit, and a second clone shares its remote's id.
      // The longest containing folder is the project the thread belongs to.
      const byDirectory = directory
        ? allProjects
            .filter((project) => {
              const root = project.worktree?.replace(/[\\/]+$/, "");
              return Boolean(root && (directory === root || directory.startsWith(`${root}/`)));
            })
            .sort((a, b) => (b.worktree?.length ?? 0) - (a.worktree?.length ?? 0))[0]
        : undefined;
      const owner =
        byDirectory ??
        (session.projectID
          ? allProjects.find((project) => project.id === session.projectID)
          : undefined);
      if (!owner) continue;
      const chats = map.get(owner.id) ?? [];
      if (chats.length < 20) chats.push(session);
      map.set(owner.id, chats);
    }
    return map;
  }, [sessions, allProjects, sessionPrefs.hidden]);

  // Threads lead the sidebar: the primary object of the app should not hide
  // behind expanding a project. Subagent children (session.parentID) group
  // under their parent instead of flooding the list; pin/hide partition the
  // roots into Pinned / Recent / Hidden (lib/sessionPrefs).
  const { childrenByParent, sortedRoots } = useMemo(() => {
    const groups = groupSessions(sessions);
    for (const children of groups.childrenByParent.values()) {
      children.sort((a, b) => (b.time?.updated ?? 0) - (a.time?.updated ?? 0));
    }
    const roots = [...groups.roots];
    // Settings > Thread sort order, genuinely applied here.
    if (threadSort === "name") {
      roots.sort((a, b) => (a.title ?? "").localeCompare(b.title ?? ""));
    } else if (threadSort === "status") {
      roots.sort(
        (a, b) =>
          Number(isTurnRunning(b.time)) - Number(isTurnRunning(a.time)) ||
          (b.time?.updated ?? 0) - (a.time?.updated ?? 0),
      );
    } else {
      roots.sort((a, b) => (b.time?.updated ?? 0) - (a.time?.updated ?? 0));
    }
    return { childrenByParent: groups.childrenByParent, sortedRoots: roots };
  }, [sessions, threadSort]);
  const partition = useMemo(
    () => partitionSessions(sortedRoots, sessionPrefs),
    [sortedRoots, sessionPrefs],
  );
  const runningCount = useMemo(
    () => sortedRoots.filter((session) => isTurnRunning(session.time)).length,
    [sortedRoots],
  );
  const projectNameById = useMemo(
    () => new Map(allProjects.map((project) => [project.id, project.name ?? project.id])),
    [allProjects],
  );
  const visibleRecent = showAllRecent
    ? partition.recent.slice(0, 30)
    : partition.recent.slice(0, 8);

  // Keep the open thread visible in its project's list too: expand the owning
  // project when navigation lands on a thread (the user can still collapse it).
  useEffect(() => {
    if (!openThread) return;
    for (const [projectId, chats] of chatsByProject) {
      if (chats.some((chat) => chat.id === openThread)) {
        setExpanded((current) =>
          current.has(projectId) ? current : new Set(current).add(projectId),
        );
        break;
      }
    }
  }, [openThread, chatsByProject]);

  // Pinned projects lead; archived ones leave the list unless revealed.
  const orderedProjects = useMemo(() => {
    const visible = showArchived
      ? allProjects
      : allProjects.filter((project) => !archived.has(project.id));
    return [...visible].sort((a, b) => {
      const pinnedDelta = Number(pinned.has(b.id)) - Number(pinned.has(a.id));
      if (pinnedDelta !== 0) return pinnedDelta;
      return Number(archived.has(a.id)) - Number(archived.has(b.id));
    });
  }, [allProjects, pinned, archived, showArchived]);

  // -- Needs-you badge -----------------------------------------------------
  // Pending permission requests are the sessions blocked on the user.
  // Seeded from GET /permission/request, refreshed on permission.* SSE
  // events (asked / resolved) over the shared event stream, and whenever
  // the root layout refreshes sessions — no extra polling. There is no
  // question-request endpoint in lib/api.ts; permission is the signal.
  // Count only, never message text, so it is privacy-safe by construction.
  const refreshPermissions = useCallback(() => {
    void listPermissions().then(setPermissions);
  }, []);
  useEffect(refreshPermissions, [refreshPermissions, sessions]);
  useLiveRefresh(refreshPermissions, true, {
    filter: (event) => event.type.startsWith("permission."),
  });
  const needsYou = useMemo(() => needsYouSessions(permissions), [permissions]);
  const needsYouIds = useMemo(
    () => new Set(needsYou.filter((id): id is string => id !== null)),
    [needsYou],
  );
  const firstNeedsYou = needsYou.find((id): id is string => id !== null);
  const baseTitle = useRef<string | null>(null);
  useEffect(() => {
    if (baseTitle.current === null) {
      baseTitle.current = document.title.replace(/^\(\d+\)\s*/, "") || "Rally";
    }
    document.title =
      needsYou.length > 0 ? `(${needsYou.length}) ${baseTitle.current}` : baseTitle.current;
  }, [needsYou.length]);
  const jumpToNeedsYou = () => {
    if (firstNeedsYou) void navigate({ to: "/thread/$id", params: { id: firstNeedsYou } });
  };
  const needsYouBadge = needsYou.length > 0 && (
    <button
      type="button"
      onClick={jumpToNeedsYou}
      disabled={!firstNeedsYou}
      title={
        firstNeedsYou
          ? `${needsYou.length} session${needsYou.length === 1 ? "" : "s"} need you — open the first`
          : `${needsYou.length} session${needsYou.length === 1 ? "" : "s"} need you`
      }
      aria-label={`${needsYou.length} sessions need you`}
      className="flex shrink-0 items-center gap-1 rounded-full border border-amber-400/40 bg-amber-400/10 px-1.5 py-0.5 text-3xs font-medium tabular-nums text-amber-300 outline-none hover:bg-amber-400/20 focus-visible:ring-2 focus-visible:ring-accent disabled:cursor-default"
    >
      <Icon name="bell" className="size-3" />
      {needsYou.length}
    </button>
  );

  // -- Bulk multi-select ----------------------------------------------------
  const selectableIds = useMemo(
    () => [
      ...partition.pinned.map((session) => session.id),
      ...visibleRecent.map((session) => session.id),
      ...(showHidden ? partition.hidden.map((session) => session.id) : []),
    ],
    [partition, visibleRecent, showHidden],
  );
  const toggleSelect = (session: SessionInfo, shiftKey: boolean) => {
    const index = selectableIds.indexOf(session.id);
    setSelected((current) => {
      const next = new Set(current);
      const anchor = lastSelectedIndex.current;
      if (shiftKey && anchor !== null && index >= 0) {
        // Shift-click selects the whole range from the last clicked row.
        const [from, to] = anchor < index ? [anchor, index] : [index, anchor];
        for (let i = from; i <= to; i += 1) {
          const id = selectableIds[i];
          if (id) next.add(id);
        }
      } else if (next.has(session.id)) {
        next.delete(session.id);
      } else {
        next.add(session.id);
      }
      return next;
    });
    if (index >= 0) lastSelectedIndex.current = index;
  };
  const exitSelectMode = () => {
    setSelectMode(false);
    setSelected(new Set());
    lastSelectedIndex.current = null;
  };
  const runBulk = (action: BulkAction) => {
    updateSessionPrefs((prefs) => applyBulk(prefs, selected, action));
    exitSelectMode();
  };
  useEffect(() => {
    if (!selectMode) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") exitSelectMode();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // exitSelectMode only touches state setters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectMode]);

  /**
   * One root thread with its subagent children. Quiet finished children
   * stay behind the summary button (persisted expansion); children
   * auto-expand while the parent or a child is open, or any child is
   * working/waiting — clicking a child row opens its thread, live while
   * it works and with its full work once finished. A manual toggle
   * overrides both ways for the session and updates the persisted pref.
   */
  const renderSession = (
    session: SessionInfo,
    options: { selectable?: boolean; showChildren?: boolean } = {},
  ) => {
    const children = childrenByParent.get(session.id) ?? [];
    const childStatuses = children.map((child) =>
      sidebarChildStatus(child, needsYouIds.has(child.id)),
    );
    const childrenOpen = effectiveChildrenOpen({
      prefOpen: sessionPrefs.expandedParents.has(session.id),
      autoOpen: autoExpandChildren({
        parentId: session.id,
        openThreadId: openThread,
        children: children.map((child, index) => ({
          id: child.id,
          status: childStatuses[index]!,
        })),
      }),
      override: childrenOverride.get(session.id),
    });
    const childNeedsYou = children.some((child) => needsYouIds.has(child.id));
    const summary = childrenSummary(children, needsYouIds);
    const summaryParts = childrenSummaryParts(summary);
    const summaryDetail = summaryParts
      .slice(1)
      .map((part) => part.text)
      .join(", ");
    const toggleChildren = () => {
      const next: ChildrenOpenOverride = childrenOpen ? "closed" : "open";
      setChildrenOverride((current) => new Map(current).set(session.id, next));
      // Keep the persisted preference in step: opening remembers the
      // parent as expanded, closing forgets it.
      const prefOpen = sessionPrefs.expandedParents.has(session.id);
      if ((next === "open") !== prefOpen) {
        updateSessionPrefs((prefs) => toggleExpandedParent(prefs, session.id));
      }
    };
    return (
      <div key={session.id} className="flex flex-col gap-0.5">
        <ThreadRow
          session={session}
          active={openThread === session.id}
          projectName={session.projectID ? projectNameById.get(session.projectID) : undefined}
          pinned={sessionPrefs.pinned.has(session.id)}
          hidden={sessionPrefs.hidden.has(session.id)}
          needsYou={needsYouIds.has(session.id) || (!childrenOpen && childNeedsYou)}
          selectable={options.selectable}
          selected={selected.has(session.id)}
          onToggleSelect={toggleSelect}
          onTogglePin={(target) =>
            updateSessionPrefs((prefs) => togglePinned(prefs, target.id))
          }
          onToggleHide={(target) =>
            updateSessionPrefs((prefs) => toggleHidden(prefs, target.id))
          }
        />
        {options.showChildren !== false && children.length > 0 && (
          <>
            <button
              type="button"
              aria-expanded={childrenOpen}
              aria-label={`${childrenOpen ? "Collapse" : "Expand"} ${children.length} subagent${children.length === 1 ? "" : "s"} of ${session.title?.trim() || "thread"}${summaryDetail ? `: ${summaryDetail}` : ""}`}
              onClick={toggleChildren}
              className="ml-5 flex w-fit max-w-[calc(100%-1.25rem)] flex-wrap items-center gap-x-1 gap-y-0.5 rounded-md px-1.5 py-0.5 text-left text-3xs text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
            >
              <Icon name={childrenOpen ? "chevronDown" : "chevronRight"} className="size-3 shrink-0" />
              <Icon name="bot" className="size-3 shrink-0" />
              {summaryParts.map(
                (part, index) => (
                  <span key={part.key} className="flex items-center gap-1 whitespace-nowrap">
                    {index > 0 && <span aria-hidden="true">·</span>}
                    {part.key === "working" && (
                      <span
                        className="size-1.5 animate-pulse rounded-full bg-accent"
                        aria-hidden="true"
                      />
                    )}
                    <span
                      className={`tabular-nums ${
                        part.key === "failed"
                          ? "text-red-400"
                          : part.key === "waiting"
                            ? "text-amber-400"
                            : ""
                      }`}
                    >
                      {part.text}
                    </span>
                  </span>
                ),
              )}
            </button>
            {childrenOpen &&
              children.map((child, index) => (
                <ThreadRow
                  key={child.id}
                  session={child}
                  active={openThread === child.id}
                  isChild
                  childStatus={childStatuses[index]}
                  hidden={sessionPrefs.hidden.has(child.id)}
                  needsYou={needsYouIds.has(child.id)}
                  onToggleHide={(target) =>
                    updateSessionPrefs((prefs) => toggleHidden(prefs, target.id))
                  }
                />
              ))}
          </>
        )}
      </div>
    );
  };

  const addAction = (
    <button
      type="button"
      onClick={() => openProjectDialog("open")}
      title="Add project"
      aria-label="Add project"
      className="grid size-6 shrink-0 place-items-center rounded text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
    >
      <Icon name="plus" className="size-3.5" />
    </button>
  );

  const group = (label: string, items: ProjectInfo[], action?: ReactNode) =>
    items.length > 0 ? (
      <div key={label} className="mb-3">
        {!collapsed && (
          <div className="flex items-center justify-between px-2 pb-1">
            <h3 className="text-sm font-medium text-sidebar-muted-foreground">
              {label} <span className="tabular-nums text-sidebar-muted-foreground/70">{items.length}</span>
            </h3>
            {action}
          </div>
        )}
        <div className="flex flex-col gap-0.5">
          {items.map((project) => {
            const chats = chatsByProject.get(project.id) ?? [];
            const open = expanded.has(project.id);
            return (
              <div key={project.id} className="group flex flex-col">
                <div
                  className={`flex items-center rounded-md ${
                    activeId === project.id
                      ? "bg-accent/15"
                      : "hover:bg-sidebar-row-hover"
                  }`}
                >
                  <button
                    type="button"
                    onClick={() => toggleProject(project)}
                    title={project.worktree ?? project.id}
                    aria-expanded={open}
                    aria-controls={`project-chats-${project.id}`}
                    className={`flex min-h-9 min-w-0 flex-1 items-center gap-2 rounded-md px-2 text-sm outline-none ${
                      collapsed ? "justify-center px-0" : ""
                    }`}
                  >
                    <span className={`grid size-6 shrink-0 place-items-center rounded text-xs font-semibold ${colorFor(project.id)}`}>
                      {initials(project.name ?? project.id)}
                    </span>
                    {!collapsed && (
                      <>
                        <span className="min-w-0 flex-1 truncate text-left text-sidebar-foreground">
                          {project.name ?? project.id}
                        </span>
                        {pinned.has(project.id) && (
                          <Icon name="pin" className="size-3 shrink-0 text-sidebar-muted-foreground" />
                        )}
                        {archived.has(project.id) && (
                          <span className="shrink-0 text-3xs uppercase tracking-wide text-sidebar-muted-foreground">
                            archived
                          </span>
                        )}
                        {activeId === project.id && (
                          <span className="size-1.5 shrink-0 rounded-full bg-accent" title="Active project" />
                        )}
                        <Icon
                          name={open ? "chevronDown" : "chevronRight"}
                          className="size-3 shrink-0 text-sidebar-muted-foreground/70"
                        />
                      </>
                    )}
                  </button>
                  {!collapsed && (
                    <div className="relative pr-1">
                      <button
                        type="button"
                        aria-label="Project actions"
                        aria-haspopup="menu"
                        aria-expanded={menuFor === project.id}
                        onClick={() => setMenuFor(menuFor === project.id ? null : project.id)}
                        className={`grid size-6 place-items-center rounded text-sidebar-muted-foreground outline-none hover:text-sidebar-foreground ${
                          menuFor === project.id ? "opacity-100" : "opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
                        }`}
                      >
                        <Icon name="more" className="size-3.5" />
                      </button>
                      {menuFor === project.id && (
                        <>
                          <div className="fixed inset-0 z-10" onClick={() => setMenuFor(null)} />
                          <div
                            role="menu"
                            className="absolute right-0 top-full z-20 mt-0.5 w-44 rounded-lg border border-border bg-raised p-1 shadow-xl"
                          >
                            <MenuItem
                              icon="pin"
                              label={pinned.has(project.id) ? "Unpin project" : "Pin project"}
                              onClick={() => {
                                setPinned((current) => flipId(PINNED_KEY, current, project.id));
                                setMenuFor(null);
                              }}
                            />
                            <MenuItem
                              icon="archive"
                              label={archived.has(project.id) ? "Unarchive project" : "Archive project"}
                              onClick={() => {
                                setArchived((current) => flipId(ARCHIVED_KEY, current, project.id));
                                setMenuFor(null);
                              }}
                            />
                            <MenuItem
                              icon="settings"
                              label="Project settings"
                              onClick={() => {
                                setMenuFor(null);
                                void navigate({ to: "/settings/$section", params: { section: "projects" } });
                              }}
                            />
                            <MenuItem
                              icon="branch"
                              label="Worktrees…"
                              onClick={() => {
                                setWorktreeProject(project);
                                setMenuFor(null);
                              }}
                            />
                            <MenuItem
                              icon="copy"
                              label="Copy path"
                              onClick={() => {
                                void copyText(project.worktree ?? project.id);
                                setMenuFor(null);
                              }}
                            />
                          </div>
                        </>
                      )}
                    </div>
                  )}
                </div>
                {!collapsed && open && (
                  <div
                    id={`project-chats-${project.id}`}
                    className="ml-4 mt-0.5 flex flex-col gap-0.5 border-l border-sidebar-border/60 pl-2"
                  >
                    {chats.length === 0 ? (
                      <span className="px-2 py-1 text-xs text-sidebar-muted-foreground">
                        No chats yet
                      </span>
                    ) : (
                      // Subagent children live under the parent in
                      // Recent/Pinned only — not duplicated here.
                      chats.map((chat) => renderSession(chat, { showChildren: false }))
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      </div>
    ) : null;

  return (
    <>
    <aside
      className={`flex shrink-0 flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground transition-[width] [transition-duration:var(--panel-animation-ms,150ms)] ${
        collapsed ? "w-14" : "w-60"
      }`}
    >
      <div className={`flex h-12 shrink-0 items-center border-b border-sidebar-border ${collapsed ? "justify-center" : "px-3"}`}>
        <Link to="/" aria-label="Rally" className="flex items-center gap-2 text-sidebar-foreground outline-none">
          <RallyLogo className="size-5 shrink-0" />
        </Link>
        {!collapsed && <span className="ml-auto">{needsYouBadge}</span>}
      </div>

      {/* No Search entry here: the sidebar box and the topbar button both
          opened the same unified Search dialog (Ctrl/Cmd+K) — neither
          filtered this list — so the topbar keeps the single entry point,
          visible whether the sidebar is expanded or collapsed. A fake
          input above the thread list only implied a local filter. */}
      {collapsed && (
        <div className="mt-3 flex shrink-0 flex-col items-center gap-1 px-1">
          {needsYouBadge}
          <button
            type="button"
            onClick={() => openProjectDialog("open")}
            title="Add project"
            aria-label="Add project"
            className="grid size-8 shrink-0 place-items-center rounded-md text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
          >
            <Icon name="plus" className="size-4" />
          </button>
        </div>
      )}

      {!collapsed && (
        <div className="mx-2 mt-3 flex shrink-0 flex-col gap-1.5">
          <button
            type="button"
            onClick={() => openNewTaskDialog()}
            className="inline-flex h-8 w-full items-center justify-start gap-2 whitespace-nowrap rounded-lg bg-accent px-2.5 text-sm font-medium text-onaccent outline-none hover:opacity-90"
          >
            <Icon name="plus" className="size-3.5" />
            New thread
          </button>
        </div>
      )}

      <div className="mt-4 min-h-0 flex-1 overflow-y-auto px-2 pb-2">
        {!collapsed && (
          <div className="mb-4">
            {partition.pinned.length > 0 && (
              <div className="mb-3">
                <div className="flex items-center justify-between px-2 pb-1">
                  <h3 className="text-sm font-medium text-sidebar-muted-foreground">
                    Pinned{" "}
                    <span className="tabular-nums text-sidebar-muted-foreground/70">
                      {partition.pinned.length}
                    </span>
                  </h3>
                </div>
                <div className="flex flex-col gap-0.5">
                  {partition.pinned.map((session) =>
                    renderSession(session, { selectable: selectMode }),
                  )}
                </div>
              </div>
            )}
            <div className="flex items-center justify-between px-2 pb-1">
              <h3 className="text-sm font-medium text-sidebar-muted-foreground">
                Recent{" "}
                <span className="tabular-nums text-sidebar-muted-foreground/70">
                  {partition.recent.length}
                </span>
              </h3>
              <span className="flex items-center gap-2">
                {runningCount > 0 && (
                  <span className="flex items-center gap-1.5 text-3xs text-sidebar-muted-foreground">
                    <span className="size-1.5 animate-pulse rounded-full bg-accent" />
                    <span className="tabular-nums">{runningCount}</span> running
                  </span>
                )}
                {sortedRoots.length > 0 && (
                  <button
                    type="button"
                    aria-pressed={selectMode}
                    title="Select multiple threads (shift-click for a range)"
                    onClick={() => (selectMode ? exitSelectMode() : setSelectMode(true))}
                    className="rounded px-1 text-3xs text-sidebar-muted-foreground outline-none hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
                  >
                    {selectMode ? "Done" : "Select"}
                  </button>
                )}
              </span>
            </div>
            {selectMode && (
              <div className="mx-1 mb-1.5 flex flex-wrap items-center gap-1 rounded-lg border border-sidebar-border bg-canvas/40 px-2 py-1.5 text-3xs">
                <span className="tabular-nums text-sidebar-muted-foreground">
                  {selected.size} selected
                </span>
                {(
                  [
                    ["pin", "Pin"],
                    ["unpin", "Unpin"],
                    ["hide", "Hide"],
                    ["unhide", "Unhide"],
                  ] as Array<[BulkAction, string]>
                ).map(([action, label]) => (
                  <button
                    key={action}
                    type="button"
                    disabled={selected.size === 0}
                    onClick={() => runBulk(action)}
                    className="rounded border border-sidebar-border px-1.5 py-0.5 text-sidebar-foreground outline-none hover:bg-sidebar-row-hover focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-40"
                  >
                    {label}
                  </button>
                ))}
                <button
                  type="button"
                  onClick={exitSelectMode}
                  className="ml-auto rounded px-1 py-0.5 text-sidebar-muted-foreground outline-none hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
                >
                  Cancel
                </button>
              </div>
            )}
            {loading && sortedRoots.length === 0 ? (
              <p className="px-2 py-1 text-xs text-sidebar-muted-foreground">Loading threads…</p>
            ) : sortedRoots.length === 0 ? (
              <p className="px-2 py-1 text-xs text-sidebar-muted-foreground">
                {offline
                  ? "Server unreachable — threads will reappear on reconnect."
                  : "No threads yet. Start a new thread above."}
              </p>
            ) : (
              <div className="flex flex-col gap-0.5">
                {visibleRecent.map((session) =>
                  renderSession(session, { selectable: selectMode }),
                )}
                {partition.recent.length === 0 && (
                  <p className="px-2 py-1 text-xs text-sidebar-muted-foreground">
                    Nothing here — threads are pinned or hidden.
                  </p>
                )}
                {partition.recent.length > 8 && (
                  <button
                    type="button"
                    onClick={() => setShowAllRecent((value) => !value)}
                    aria-expanded={showAllRecent}
                    className="flex items-center gap-1.5 rounded-md px-2 py-1 text-left text-xs text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
                  >
                    <Icon
                      name={showAllRecent ? "chevronDown" : "chevronRight"}
                      className="size-3 shrink-0"
                    />
                    {showAllRecent
                      ? "Show fewer"
                      : `Show more (${Math.min(partition.recent.length, 30) - 8} more)`}
                  </button>
                )}
                {partition.hidden.length > 0 && (
                  <>
                    <button
                      type="button"
                      onClick={() => setShowHidden((value) => !value)}
                      aria-expanded={showHidden}
                      className="flex items-center gap-1.5 rounded-md px-2 py-1 text-left text-xs text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
                    >
                      <Icon
                        name={showHidden ? "chevronDown" : "chevronRight"}
                        className="size-3 shrink-0"
                      />
                      Hidden ({partition.hidden.length})
                    </button>
                    {showHidden &&
                      partition.hidden.map((session) =>
                        renderSession(session, { selectable: selectMode }),
                      )}
                  </>
                )}
              </div>
            )}
          </div>
        )}

        {loading && allProjects.length === 0 ? (
          !collapsed && <p className="px-2 py-2 text-sm text-muted">Loading projects…</p>
        ) : allProjects.length === 0 ? (
          !collapsed && (
            <div className="flex items-center justify-between px-2 py-2">
              <span className="text-sm text-muted">{offline ? "Server unreachable." : "No projects yet."}</span>
              {addAction}
            </div>
          )
        ) : (
          <>
            {group("Projects", orderedProjects, addAction)}
            {!collapsed && archived.size > 0 && (
              <button
                type="button"
                onClick={() => setShowArchived((value) => !value)}
                className="mx-2 mb-2 flex items-center gap-1.5 rounded-md px-2 py-1 text-xs text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground"
              >
                <Icon
                  name={showArchived ? "chevronDown" : "chevronRight"}
                  className="size-3 shrink-0"
                />
                {showArchived ? "Hide archived" : `Show archived (${archived.size})`}
              </button>
            )}
          </>
        )}
      </div>

      <div
        className={`flex shrink-0 items-center gap-0.5 border-t border-border p-2 ${
          collapsed ? "flex-col" : ""
        }`}
      >
        <SidebarRailLink to="/settings" icon="settings" label="Settings" />
        {!collapsed && <SidebarRailLink to="/pull-requests" icon="pull" label="Pull requests" />}
        {!collapsed && <SidebarRailLink to="/usage" icon="chart" label="Usage" />}
        {/* Collapsed only: expanded, the labelled "New thread" button at the
            top of the sidebar is the single entry for the same dialog. */}
        {collapsed && (
          <button
            type="button"
            onClick={() => openNewTaskDialog()}
            title="New thread"
            aria-label="New thread"
            className="grid size-8 place-items-center rounded-full bg-accent text-onaccent outline-none hover:opacity-90"
          >
            <Icon name="plus" className="size-4" />
          </button>
        )}
      </div>
    </aside>
    {/* Global, non-modal: sandbox network denials surface after the turn. */}
    <SandboxDenialCard />
    <AddProjectDialog request={request} onClose={dismiss} />
    {newTask.open && <NewTaskDialog onClose={newTask.dismiss} />}
    {worktreeProject && (
      <WorktreeDialog project={worktreeProject} onClose={() => setWorktreeProject(null)} />
    )}
    </>
  );
}

function SidebarRailLink({ to, icon, label }: { to: string; icon: IconName; label: string }) {
  return (
    <Link
      to={to as "/settings" | "/pull-requests" | "/usage"}
      title={label}
      aria-label={label}
      className="grid size-8 place-items-center rounded-lg text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground"
    >
      <Icon name={icon} className="size-4" />
    </Link>
  );
}

// ---------------------------------------------------------------------------
// Topbar
// ---------------------------------------------------------------------------

/**
 * Catalog routes render their own page header with the same title, so the
 * topbar breadcrumb would only duplicate it ("Models" over "Models"). Those
 * routes show no breadcrumb; thread/settings crumbs stay, as they carry
 * information the page header does not.
 */
const SELF_TITLED_ROUTES = new Set([
  "/agents",
  "/projects",
  "/usage",
  "/mcp",
  "/about",
  "/issues",
  "/pull-requests",
]);

export function Topbar({
  breadcrumb,
  onOpenPalette,
  onToggleSidebar,
}: {
  breadcrumb: string;
  onOpenPalette: () => void;
  onToggleSidebar: () => void;
}) {
  const pathname = useLocation({ select: (location) => location.pathname });
  return (
    <header className="flex h-12 shrink-0 items-center gap-3 border-b border-border bg-canvas px-4">
      <button
        type="button"
        onClick={onToggleSidebar}
        aria-label="Toggle main sidebar"
        title={`Toggle main sidebar (${formatChord(chordFor("toggle-sidebar") ?? "unbound")})`}
        className="grid size-7 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
      >
        <Icon name="panelLeft" className="size-4" />
      </button>
      {!SELF_TITLED_ROUTES.has(pathname) && (
        <nav aria-label="Breadcrumb" className="min-w-0 truncate text-sm text-muted">
          {breadcrumb}
        </nav>
      )}
      {/* The one visible Search entry point (Ctrl/Cmd+K also opens it). */}
      <button
        type="button"
        onClick={onOpenPalette}
        aria-label="Search commands, projects, or threads"
        title={`Search (${formatChord(chordFor("command-palette") ?? "unbound")})`}
        className="ml-auto flex h-7 shrink-0 items-center gap-2 rounded-md px-2 text-sm text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
      >
        <Icon name="search" className="size-3.5" />
        <span className="hidden sm:inline">Search</span>
        {chordFor("command-palette") && <Kbd>{formatChord(chordFor("command-palette")!)}</Kbd>}
      </button>
    </header>
  );
}

// ---------------------------------------------------------------------------
// Search dialog
// ---------------------------------------------------------------------------

/** Unified Search (Ctrl/Cmd+K); kept under the old name for the root layout. */
export { SearchDialog as CommandPalette } from "./SearchDialog";
