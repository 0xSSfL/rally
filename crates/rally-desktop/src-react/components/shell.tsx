/** App chrome: the left thread sidebar and the top breadcrumb row. The
 * unified Search dialog lives in SearchDialog.tsx and is re-exported at
 * the bottom under its old CommandPalette name for the root layout. */
import { Link, useLocation, useNavigate } from "@tanstack/react-router";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";

import {
  announceProjectsChanged,
  ApiError,
  clearActiveProject,
  dedupeProjects,
  deleteProject,
  deleteSession,
  errorMessage,
  getActiveProjectId,
  listLocalProjects,
  listPermissions,
  moveSessionToProject,
  openProjectDialog,
  pruneLocalProjects,
  removeLocalProject,
  setActiveProjectId,
  type LocalProject,
  type PermissionInfo,
  type ProjectInfo,
  type SessionInfo,
} from "../lib/api";
import {
  archivedProjectIds,
  isProjectArchived,
  owningProject,
  projectFolder,
  projectThreadCounts,
  withProjectArchived,
  withoutArchivedProjectThreads,
} from "../lib/projectSidebar";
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
import {
  clampSidebarWidth,
  persistSidebarWidth,
  sidebarCssWidth,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  SIDEBAR_TRANSITION_VAR,
  SIDEBAR_WIDTH_VAR,
  storedSidebarWidth,
} from "../lib/sidebarWidth";
import { setPref, usePrefs } from "../lib/prefs";
import {
  createSection,
  deleteSection,
  groupProjectsBySection,
  isSectionVisible,
  matchesSidebarFilter,
  moveProjectToSection,
  newSectionId,
  renameSection,
  sectionNameError,
  setSectionVisible,
  setShowProjects,
  setShowRecents,
  setSidebarFilter,
  sortProjects,
  useSidebarOrganize,
  type SidebarFilter,
  type SidebarSort,
  type SidebarStatus,
} from "../lib/sidebarOrganize";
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
import { requestNewThread } from "../lib/newThread";
import { SubagentStatusChip } from "./SubagentStatus";
import WorktreeDialog from "./WorktreeDialog";

// ---------------------------------------------------------------------------
// Sidebar
// ---------------------------------------------------------------------------

const INITIAL_COLORS = [
  "bg-accent/20 text-accent",
  "bg-accent/15 text-accent-text",
  "bg-emerald-500/15 text-emerald-800 dark:text-emerald-300",
  "bg-violet-500/15 text-violet-800 dark:text-violet-300",
  "bg-warning/15 text-warning",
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
  /** Recents rows sit muted until hovered/active; Pinned/project rows don't. */
  muted?: boolean;
  /** Honest child status (lib/subagentPanel); child rows only. */
  childStatus?: ChildStatus;
  selectable?: boolean;
  selected?: boolean;
  onToggleSelect?: (session: SessionInfo, shiftKey: boolean) => void;
  onTogglePin?: (session: SessionInfo) => void;
  onToggleHide?: (session: SessionInfo) => void;
  /** Projects the thread can move to; with onMoveToProject, the row gets a
   *  "…" menu (move picker, pin, archive) and can be dragged onto a project. */
  moveTargets?: ProjectInfo[];
  /** Project that owns the thread now, checked in the move picker. */
  currentProjectId?: string;
  onMoveToProject?: (session: SessionInfo, project: ProjectInfo) => void;
}

/** Drag payload type for dragging a thread row onto a project row. */
const THREAD_DRAG_TYPE = "application/x-rally-thread";

/** One thread row, shared by Pinned, Recents, Hidden and project chat lists. */
function ThreadRow({
  session,
  active,
  projectName,
  pinned = false,
  hidden = false,
  needsYou = false,
  isChild = false,
  muted = false,
  childStatus,
  selectable = false,
  selected = false,
  onToggleSelect,
  onTogglePin,
  onToggleHide,
  moveTargets,
  currentProjectId,
  onMoveToProject,
}: ThreadRowProps) {
  const [menuOpen, setMenuOpen] = useState(false);
  const [menuUp, setMenuUp] = useState(false);
  const [moveExpanded, setMoveExpanded] = useState(false);
  const hasMenu = Boolean(onMoveToProject && moveTargets);
  const closeMenu = () => {
    setMenuOpen(false);
    setMoveExpanded(false);
  };
  useEffect(() => {
    if (!menuOpen) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") closeMenu();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // closeMenu only touches state setters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [menuOpen]);
  const running = isTurnRunning(session.time);
  const title = session.title?.trim() || "Untitled thread";
  const when = formatRelativeTime(session.time?.updated ?? 0);
  const agentName =
    typeof session.metadata?.agentName === "string" ? session.metadata.agentName : session.agent;
  // flex-1 inside the full-width row wrapper: the active pill always spans
  // the whole sidebar column (minus the child indent / select checkbox).
  const rowClass = `flex ${isChild ? "min-h-[40px]" : "h-[28px]"} min-w-0 flex-1 items-center gap-1.5 rounded-md px-2 pr-10 text-xs leading-none outline-none hover:bg-sidebar-row-hover focus-visible:ring-2 focus-visible:ring-accent ${
    active
      ? "bg-sidebar-row-hover text-foreground"
      : muted
        ? "text-sidebar-muted-foreground hover:text-sidebar-foreground"
        : "text-sidebar-foreground/90"
  } ${hidden ? "opacity-55" : ""}`;
  const whenLabel = when && (
    <span
      className="shrink-0 text-3xs tabular-nums text-sidebar-muted-foreground/80 transition-opacity group-hover/row:opacity-0 group-focus-within/row:opacity-0"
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
      <span className="min-w-0 flex-1 truncate text-left">{title}</span>
      {needsYou && (
        <span
          role="img"
          aria-label="Needs you"
          title="Needs you"
          className="shrink-0 text-warning"
        >
          <Icon name="bell" className="size-3" />
        </span>
      )}
      {pinned && !selectable && (
        <Icon name="pin" className="size-3 shrink-0 text-sidebar-muted-foreground" />
      )}
      {running && (
        <span role="img" aria-label="Running" title="Running" className="shrink-0 text-accent">
          <Icon name="loader" className="size-3.5 animate-spin" />
        </span>
      )}
    </>
  );
  return (
    <div
      draggable={hasMenu && !selectable && !isChild}
      onDragStart={(event) => {
        event.dataTransfer.setData(THREAD_DRAG_TYPE, session.id);
        event.dataTransfer.setData("text/plain", session.id);
        event.dataTransfer.effectAllowed = "move";
      }}
      className={`group/row relative flex items-center ${isChild ? "ml-3" : ""}`}
    >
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
          draggable={false}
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
        <span className="absolute right-1 top-1/2 flex -translate-y-1/2 items-center opacity-0 transition-opacity focus-within:opacity-100 group-hover/row:opacity-100">
          <button
            type="button"
            title={`Open ${title} in a tile beside the main thread`}
            aria-label={`Open ${title} in a tile`}
            onClick={() => requestOpenThreadTile(session.id)}
            className="grid size-6 place-items-center rounded text-sidebar-muted-foreground outline-none hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
          >
            <Icon name="split" className="size-4" />
          </button>
          {!hasMenu && onTogglePin && (
            <button
              type="button"
              title={pinned ? "Unpin thread" : "Pin thread"}
              aria-label={pinned ? `Unpin ${title}` : `Pin ${title}`}
              onClick={() => onTogglePin(session)}
              className="grid size-6 place-items-center rounded text-sidebar-muted-foreground outline-none hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
            >
              <Icon name="pin" className={`size-4 ${pinned ? "text-accent" : ""}`} />
            </button>
          )}
          {!hasMenu && onToggleHide && (
            <button
              type="button"
              title={hidden ? "Unarchive thread" : "Archive thread"}
              aria-label={hidden ? `Unarchive ${title}` : `Archive ${title}`}
              onClick={() => onToggleHide(session)}
              className="grid size-6 place-items-center rounded text-sidebar-muted-foreground outline-none hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
            >
              <Icon name="archive" className="size-4" />
            </button>
          )}
          {hasMenu && (
            <button
              type="button"
              title="Thread actions"
              aria-label={`Actions for ${title}`}
              aria-haspopup="menu"
              aria-expanded={menuOpen}
              onClick={(event) => {
                const rect = event.currentTarget.getBoundingClientRect();
                setMenuUp(rect.bottom + 340 > window.innerHeight);
                setMoveExpanded(false);
                setMenuOpen((value) => !value);
              }}
              className={`grid size-6 place-items-center rounded text-sidebar-muted-foreground outline-none hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent ${menuOpen ? "opacity-100" : ""}`}
            >
              <Icon name="more" className="size-4" />
            </button>
          )}
        </span>
      )}
      {hasMenu && menuOpen && (
        <>
          <div className="fixed inset-0 z-20" onClick={closeMenu} />
          <div
            role="menu"
            aria-label={`Actions for ${title}`}
            className={`absolute right-1 z-30 max-h-[calc(100dvh-1rem)] w-56 overflow-y-auto rounded-lg border border-border bg-raised p-1 shadow-xl ${menuUp ? "bottom-full mb-0.5" : "top-full mt-0.5"}`}
          >
            {onTogglePin && (
              <MenuItem
                icon="pin"
                label={pinned ? "Unpin thread" : "Pin thread"}
                onClick={() => {
                  onTogglePin(session);
                  closeMenu();
                }}
              />
            )}
            {onToggleHide && (
              <MenuItem
                icon="archive"
                label={hidden ? "Unarchive thread" : "Archive thread"}
                onClick={() => {
                  onToggleHide(session);
                  closeMenu();
                }}
              />
            )}
            <button
              type="button"
              role="menuitem"
              aria-expanded={moveExpanded}
              onClick={() => setMoveExpanded((value) => !value)}
              className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground outline-none hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent"
            >
              <Icon name="folder" className="size-3.5 shrink-0 opacity-70" />
              <span className="min-w-0 flex-1 truncate">Move to project</span>
              <Icon
                name={moveExpanded ? "chevronDown" : "chevronRight"}
                className="size-3 shrink-0 opacity-70"
              />
            </button>
            {moveExpanded && (
              <div className="ml-3 border-l border-border pl-1">
                {(moveTargets ?? []).map((project) => (
                  <MenuItem
                    key={project.id}
                    icon="folder"
                    label={project.name ?? project.id}
                    checked={project.id === currentProjectId}
                    onClick={() => {
                      closeMenu();
                      if (project.id !== currentProjectId) {
                        onMoveToProject?.(session, project);
                      }
                    }}
                  />
                ))}
                {(moveTargets ?? []).length === 0 && (
                  <p className="px-2 py-1.5 text-xs text-sidebar-muted-foreground">
                    No projects yet.
                  </p>
                )}
              </div>
            )}
          </div>
        </>
      )}
    </div>
  );
}

function MenuItem({
  icon,
  label,
  onClick,
  checked,
  checkRole,
  danger = false,
}: {
  icon: IconName;
  label: string;
  onClick: () => void;
  danger?: boolean;
  /** When set, renders a trailing check and menuitemradio/checkbox role. */
  checked?: boolean;
  checkRole?: "menuitemradio" | "menuitemcheckbox";
}) {
  return (
    <button
      type="button"
      role={checked === undefined ? "menuitem" : (checkRole ?? "menuitemradio")}
      aria-checked={checked}
      onClick={onClick}
      className={`flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs outline-none hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent ${danger ? "text-danger" : "text-foreground"}`}
    >
      <Icon name={icon} className="size-3.5 shrink-0 opacity-70" />
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {checked && <Icon name="check" className="size-3.5 shrink-0 text-accent" />}
    </button>
  );
}

/** Small caps heading inside the Organize sidebar menu. */
function MenuLabel({ children }: { children: ReactNode }) {
  return (
    <p className="px-2 pb-0.5 pt-2 text-3xs font-medium uppercase tracking-wide text-sidebar-muted-foreground">
      {children}
    </p>
  );
}

export function Sidebar({
  projects,
  sessions = [],
  loading,
  collapsed = false,
  onOpenPalette,
  onToggleSidebar,
  preview = false,
}: {
  projects: ProjectInfo[];
  /** Chat threads, grouped under the project that owns them. */
  sessions?: SessionInfo[];
  loading: boolean;
  collapsed?: boolean;
  onOpenPalette?: () => void;
  onToggleSidebar?: () => void;
  /** Hover-preview instance: no global dialogs/pollers of its own. */
  preview?: boolean;
}) {
  const pathname = useLocation({ select: (location) => location.pathname });
  /** Thread open in the main pane, highlighted in its project's list. */
  const openThread = pathname.startsWith("/thread/") ? pathname.slice("/thread/".length) : undefined;
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set());
  const [showAllChats, setShowAllChats] = useState<Set<string>>(() => new Set());
  const navigate = useNavigate();
  /** Project whose "…" menu is open. */
  const [menuFor, setMenuFor] = useState<string | null>(null);
  /** Project menu opens upward near the viewport bottom (no clipping). */
  const [menuUp, setMenuUp] = useState(false);
  /** "Move to section" submenu expanded inside the project menu. */
  const [moveExpanded, setMoveExpanded] = useState(false);
  /** Draft name for create-and-move inside the project menu; null = closed. */
  const [moveNewSection, setMoveNewSection] = useState<string | null>(null);
  /** Organize sidebar state: sections, visibility, filter (persisted). */
  const [organize, updateOrganize] = useSidebarOrganize();
  const [organizeOpen, setOrganizeOpen] = useState(false);
  /** Draft name for New section in the organize menu; null = closed. */
  const [newSectionDraft, setNewSectionDraft] = useState<string | null>(null);
  /** Custom section being renamed inline, with its draft name. */
  const [editingSection, setEditingSection] = useState<string | null>(null);
  const [sectionDraft, setSectionDraft] = useState("");
  /** Custom section awaiting delete confirmation in its header. */
  const [pendingDeleteSection, setPendingDeleteSection] = useState<string | null>(null);
  const [worktreeProject, setWorktreeProject] = useState<ProjectInfo | null>(null);
  const [showArchived, setShowArchived] = useState(false);
  /** Project awaiting delete confirmation; null = dialog closed. */
  const [deleteTarget, setDeleteTarget] = useState<ProjectInfo | null>(null);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const deleteDialogRef = useRef<HTMLDivElement>(null);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  /** Transient success line (move queued, project deleted) above the lists. */
  const [notice, setNotice] = useState<string | null>(null);
  /** Honest failure line for move/delete actions outside the dialog. */
  const [actionError, setActionError] = useState<string | null>(null);
  /** Project row a dragged thread is hovering, for the drop highlight. */
  const [dragOverProject, setDragOverProject] = useState<string | null>(null);
  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), 6000);
    return () => window.clearTimeout(timer);
  }, [notice]);
  /** "More" nav flyout (to the right of the sidebar, not inline expansion). */
  const [moreNavOpen, setMoreNavOpen] = useState(false);
  /** Collapsed-rail hover preview: full sidebar floats over content. */
  const [hoverPreview, setHoverPreview] = useState(false);
  const hoverTimer = useRef<number | undefined>(undefined);
  const showHoverPreview = () => {
    window.clearTimeout(hoverTimer.current);
    hoverTimer.current = window.setTimeout(() => setHoverPreview(true), 350);
  };
  const hideHoverPreview = (delay = 250) => {
    window.clearTimeout(hoverTimer.current);
    hoverTimer.current = window.setTimeout(() => setHoverPreview(false), delay);
  };
  useEffect(() => {
    if (!hoverPreview) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setHoverPreview(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [hoverPreview]);
  const moreButtonRef = useRef<HTMLButtonElement>(null);
  /** Pinned/Projects/custom-section groups collapsed via their header chevron. */
  const [collapsedGroups, setCollapsedGroups] = useState<ReadonlySet<string>>(() => new Set());
  const toggleGroup = (key: string) =>
    setCollapsedGroups((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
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
  /** Bulk multi-select over the Pinned/Recents/Hidden thread lists. */
  const [selectMode, setSelectMode] = useState(false);
  const [selected, setSelected] = useState<ReadonlySet<string>>(() => new Set());
  const lastSelectedIndex = useRef<number | null>(null);
  /** Drag/keyboard-resizable sidebar width, persisted (lib/sidebarWidth). */
  const [sidebarWidth, setSidebarWidth] = useState(() => storedSidebarWidth());
  const [sidebarDragging, setSidebarDragging] = useState(false);
  const sidebarDrag = useRef<{ startX: number; startWidth: number } | null>(null);
  const applySidebarWidth = (value: number, persist = false) => {
    const next = clampSidebarWidth(value);
    setSidebarWidth(next);
    if (persist) persistSidebarWidth(next);
  };
  // Publish the effective width so fixed chrome docked against the
  // sidebar (the terminal drawer) tracks resize/collapse/70vw instead
  // of assuming 240px expanded / 56px collapsed from a breakpoint —
  // the mismatch left the drawer floating over, or gapped from, the
  // sidebar whenever the real width differed.
  useLayoutEffect(() => {
    // The collapsed-rail hover preview is a floating overlay instance of
    // this component: it must never publish (its expanded width would
    // shove docked chrome right) nor clean up (removing the real
    // sidebar's value, which would not republish until the next
    // collapse/resize and would strand the drawer at its fallback).
    if (preview) return;
    const root = document.documentElement;
    root.style.setProperty(SIDEBAR_WIDTH_VAR, sidebarCssWidth(collapsed, sidebarWidth));
    root.style.setProperty(
      SIDEBAR_TRANSITION_VAR,
      sidebarDragging ? "0ms" : "var(--panel-animation-ms, 150ms)",
    );
    return () => {
      root.style.removeProperty(SIDEBAR_WIDTH_VAR);
      root.style.removeProperty(SIDEBAR_TRANSITION_VAR);
    };
  }, [collapsed, sidebarWidth, sidebarDragging, preview]);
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
  /** New thread scoped to this project: blank composer, no form. */
  const newThreadInProject = (project: ProjectInfo) => {
    setActiveProjectId(project.id, project.worktree ?? project.canonical);
    setActiveId(project.id);
    setExpanded((current) => new Set(current).add(project.id));
    requestNewThread();
    void navigate({ to: "/" });
  };
  const newThread = () => {
    requestNewThread();
    void navigate({ to: "/" });
  };
  useEffect(() => {
    if (!menuFor && !organizeOpen) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setMenuFor(null);
        setOrganizeOpen(false);
        setNewSectionDraft(null);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [menuFor, organizeOpen]);
  // More flyout: Escape closes and returns focus to the More button;
  // navigating away or collapsing the sidebar closes it too. Outside
  // clicks close via the backdrop rendered with the flyout.
  useEffect(() => {
    if (!moreNavOpen) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setMoreNavOpen(false);
        moreButtonRef.current?.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [moreNavOpen]);
  useEffect(() => {
    setMoreNavOpen(false);
  }, [pathname, collapsed]);
  const { request, dismiss } = useProjectDialogRequest();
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
  /** Actually-archived projects: matched by id or folder, stale ids ignored. */
  const archivedIds = useMemo(
    () => archivedProjectIds(allProjects, archived),
    [allProjects, archived],
  );
  const archivedCount = archivedIds.size;

  // Chat threads per project, newest first. A session names its project when the
  // server knows it; older rows only carry the folder, so they fall back to the
  // project whose worktree contains that directory.
  const chatsByProject = useMemo(() => {
    const map = new Map<string, SessionInfo[]>();
    const sorted = threadSessions(sessions).sort(
      (a, b) => (b.time?.updated ?? 0) - (a.time?.updated ?? 0),
    );
    for (const session of sorted) {
      // Subagent children belong to their parent thread (as in Recents),
      // not as standalone chats under the project. Hidden threads leave
      // this list too; Search and the Hidden section still find them.
      if (session.parentID || sessionPrefs.hidden.has(session.id)) continue;
      // Folder containment wins over the recorded project id: a fresh git
      // project's sessions resolve to the shared "global" identity until it
      // has a remote/root commit, and a second clone shares its remote's id.
      // The longest containing folder is the project the thread belongs to
      // (lib/projectSidebar, mirrored by the backend's project delete).
      const owner = owningProject(session, allProjects);
      if (!owner) continue;
      const chats = map.get(owner.id) ?? [];
      if (chats.length < 20) chats.push(session);
      map.set(owner.id, chats);
    }
    return map;
  }, [sessions, allProjects, sessionPrefs.hidden]);

  // Projects lead the sidebar; threads live inside their expanded project.
  // The Pinned/Recents lists below are hidden until shown from Organize
  // sidebar → Show sections. Subagent children (session.parentID) group
  // under their parent instead of flooding the list; pin/hide partition
  // the roots into Pinned / Recents / Hidden (lib/sessionPrefs).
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
  // An archived project's threads leave Pinned/Recents/Hidden (and their
  // counts) with the project, unless archived projects are being shown.
  const visibleRoots = useMemo(
    () => withoutArchivedProjectThreads(sortedRoots, allProjects, archived, showArchived),
    [sortedRoots, allProjects, archived, showArchived],
  );
  const partition = useMemo(
    () => partitionSessions(visibleRoots, sessionPrefs),
    [visibleRoots, sessionPrefs],
  );
  const runningCount = useMemo(
    () => visibleRoots.filter((session) => isTurnRunning(session.time)).length,
    [visibleRoots],
  );
  const projectNameById = useMemo(
    () => new Map(allProjects.map((project) => [project.id, project.name ?? project.id])),
    [allProjects],
  );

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

  // Archived projects leave the list unless revealed. Sort/filter/section
  // grouping happens below, once needs-you status is known.
  const baseProjects = useMemo(
    () =>
      showArchived
        ? allProjects
        : allProjects.filter((project) => !isProjectArchived(project, archived)),
    [allProjects, archived, showArchived],
  );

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

  // -- Organize: sort, filter, sections ------------------------------------
  // Sort shares lib/prefs threadSort with Settings (recent/name here;
  // the Settings-only "status" order sorts projects by activity).
  const sidebarSort: SidebarSort = threadSort === "name" ? "name" : "recent";
  /** Real status of one root thread, including its subagent children. */
  const threadStatus = useCallback(
    (session: SessionInfo): SidebarStatus => {
      const children = childrenByParent.get(session.id) ?? [];
      return {
        running:
          isTurnRunning(session.time) ||
          children.some((child) => isTurnRunning(child.time)),
        needsAttention:
          needsYouIds.has(session.id) ||
          children.some((child) => needsYouIds.has(child.id)),
      };
    },
    [childrenByParent, needsYouIds],
  );
  /** Per-project recent activity + status, from its (visible) threads. */
  const { projectActivity, projectStatus } = useMemo(() => {
    const activity = new Map<string, number>();
    const status = new Map<string, SidebarStatus>();
    for (const [projectId, chats] of chatsByProject) {
      activity.set(
        projectId,
        chats.reduce((max, chat) => Math.max(max, chat.time?.updated ?? 0), 0),
      );
      status.set(projectId, {
        running: chats.some((chat) => threadStatus(chat).running),
        needsAttention: chats.some((chat) => threadStatus(chat).needsAttention),
      });
    }
    return { projectActivity: activity, projectStatus: status };
  }, [chatsByProject, threadStatus]);
  const idleStatus: SidebarStatus = { running: false, needsAttention: false };
  const visibleProjects = useMemo(
    () =>
      sortProjects(
        baseProjects.filter((project) =>
          matchesSidebarFilter(projectStatus.get(project.id) ?? idleStatus, organize.filter),
        ),
        sidebarSort,
        projectActivity,
        pinned,
        archivedIds,
      ),
    // idleStatus is a constant shape; projectStatus carries the real data.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [baseProjects, projectStatus, organize.filter, sidebarSort, projectActivity, pinned, archivedIds],
  );
  const pinnedProjects = useMemo(
    () => visibleProjects.filter((project) => pinned.has(project.id)),
    [visibleProjects, pinned],
  );
  const sectionGroups = useMemo(
    () =>
      groupProjectsBySection(
        visibleProjects.filter((project) => !pinned.has(project.id)),
        organize,
      ),
    [visibleProjects, organize, pinned],
  );
  const visibleSections = organize.sections.filter((section) =>
    isSectionVisible(organize, section.id),
  );
  /** Pinned/Recents/Hidden after the organize filter. */
  const filteredPartition = useMemo(
    () => ({
      pinned: partition.pinned.filter((session) =>
        matchesSidebarFilter(threadStatus(session), organize.filter),
      ),
      recent: partition.recent.filter((session) =>
        matchesSidebarFilter(threadStatus(session), organize.filter),
      ),
      hidden: partition.hidden.filter((session) =>
        matchesSidebarFilter(threadStatus(session), organize.filter),
      ),
    }),
    [partition, threadStatus, organize.filter],
  );
  const visibleRecent = showAllRecent
    ? filteredPartition.recent
    : filteredPartition.recent.slice(0, 8);

  /** Archive/unarchive a project under both its id and folder keys.
   *  Keys for projects not in the current list are kept, never pruned:
   *  the list can be partial (server unreachable, local entries not yet
   *  loaded, a project temporarily missing), and pruning would silently
   *  unarchive a project the user archived. Stale keys are harmless —
   *  counts and matching only consider projects that exist. */
  const toggleArchiveProject = (project: ProjectInfo) => {
    setArchived((current) => {
      const next = withProjectArchived(
        current,
        project,
        !isProjectArchived(project, current),
      );
      writeIdSet(ARCHIVED_KEY, next);
      return next;
    });
  };

  /** Move one thread to another project (menu picker and drag-and-drop). */
  const moveThread = async (session: SessionInfo, project: ProjectInfo) => {
    const title = session.title?.trim() || "Untitled thread";
    const name = project.name ?? project.id;
    if (project.id === "global") {
      // `global` is the shared identity for folders without their own
      // project yet, not a destination: moving there would scope the
      // thread to whatever folder global currently names.
      setActionError(
        `Could not move “${title}” to ${name}: the global project is a shared placeholder, not a folder. Pick a real project.`,
      );
      return;
    }
    const directory = projectFolder(project);
    if (!directory) {
      setActionError(`Could not move “${title}” to ${name}: that project has no folder.`);
      return;
    }
    setActionError(null);
    try {
      await moveSessionToProject(session.id, directory);
      setExpanded((current) => new Set(current).add(project.id));
      announceProjectsChanged();
      // The move is queued on the session's inbox and lands at its next
      // drain point (`session.moved`); refresh again shortly after so an
      // idle thread's move shows even if that event is missed.
      window.setTimeout(announceProjectsChanged, 1500);
      setNotice(`Moving “${title}” to ${name} — it will appear under that project.`);
    } catch (cause) {
      setActionError(`Could not move “${title}” to ${name}: ${errorMessage(cause)}`);
    }
  };

  /** Delete threads one by one (local-only project / server 404 fallback). */
  const deleteThreadsDirectly = async (rootIds: string[]): Promise<void> => {
    let deleted = 0;
    let failure: unknown;
    for (const id of rootIds) {
      try {
        await deleteSession(id);
        deleted += 1;
      } catch (cause) {
        failure ??= cause;
      }
    }
    if (failure) {
      throw new Error(
        `Deleted ${deleted} of ${rootIds.length} threads. The rest could not be deleted: ${errorMessage(failure)} The project was kept — try again.`,
      );
    }
  };

  /**
   * Delete the confirmed project with all its threads. Server projects go
   * through `DELETE /api/rally/project/{id}`; a legacy local-only project
   * (or one the server no longer knows, 404) deletes its threads directly
   * and drops the local entry. Files on disk are never touched.
   */
  const confirmDeleteProject = async () => {
    const project = deleteTarget;
    if (!project || deleteBusy) return;
    const name = project.name ?? project.id;
    const counts = projectThreadCounts(project, allProjects, sessions);
    setDeleteBusy(true);
    setDeleteError(null);
    try {
      const isLocal = (project as LocalProject).local === true;
      let serverMissed = false;
      let serverDeleted: number | null = null;
      if (isLocal) {
        await deleteThreadsDirectly(counts.rootIds);
      } else {
        try {
          // Local-only projects nested in the target keep their threads:
          // the dialog counted them under the local project, so the
          // backend must be told those folders are not the target's.
          const excludeFolders = allProjects
            .filter(
              (entry) =>
                (entry as LocalProject).local === true && entry.id !== project.id,
            )
            .map((entry) => projectFolder(entry))
            .filter((folder): folder is string => Boolean(folder));
          serverDeleted = (await deleteProject(project.id, excludeFolders)).deletedSessions;
        } catch (cause) {
          if (cause instanceof ApiError && cause.status === 404) {
            serverMissed = true;
            await deleteThreadsDirectly(counts.rootIds);
          } else {
            throw cause;
          }
        }
      }
      // Local cleanup: pins, archive keys, section assignment, expansion,
      // the legacy local entry and the active-project pointer.
      setPinned((current) => {
        const next = new Set(current);
        next.delete(project.id);
        writeIdSet(PINNED_KEY, next);
        return next;
      });
      setArchived((current) => {
        const next = withProjectArchived(current, project, false);
        writeIdSet(ARCHIVED_KEY, next);
        return next;
      });
      updateOrganize((state) => moveProjectToSection(state, project.id, null));
      setExpanded((current) => {
        const next = new Set(current);
        next.delete(project.id);
        return next;
      });
      setShowAllChats((current) => {
        const next = new Set(current);
        next.delete(project.id);
        return next;
      });
      removeLocalProject(project.id);
      pruneLocalProjects([projectFolder(project)]);
      setLocalProjects(listLocalProjects());
      if (activeId === project.id) {
        clearActiveProject();
        setActiveId(null);
      }
      setMenuFor(null);
      setDeleteTarget(null);
      announceProjectsChanged();
      // The server's count wins when it deleted (it sees every thread,
      // the GUI list is capped at the newest 100 sessions); the direct
      // fallback only removed the threads the GUI knew, so say so when
      // the cap may have hidden older ones.
      const capped = sessions.length >= 100;
      setNotice(
        serverDeleted !== null
          ? `Deleted project “${name}” and its ${serverDeleted} thread${serverDeleted === 1 ? "" : "s"}. Files on disk were not touched.`
          : `Deleted “${name}” and its ${counts.threads} known thread${counts.threads === 1 ? "" : "s"} directly${serverMissed ? " — the server no longer knew this project" : ""}.${capped ? " The thread list only shows the newest 100 sessions, so older threads belonging to it may remain." : ""} Files on disk were not touched.`,
      );
      if (openThread && counts.sessionIds.has(openThread)) {
        void navigate({ to: "/" });
      }
    } catch (cause) {
      setDeleteError(errorMessage(cause));
    } finally {
      setDeleteBusy(false);
    }
  };
  // Delete dialog keyboard contract: Escape cancels (never while a
  // delete is running), Tab stays inside the dialog.
  useEffect(() => {
    if (!deleteTarget || preview) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !deleteBusy) {
        setDeleteTarget(null);
        return;
      }
      if (event.key !== "Tab") return;
      const dialog = deleteDialogRef.current;
      if (!dialog) return;
      const focusable = dialog.querySelectorAll<HTMLElement>(
        'button:not([disabled]), [href], input:not([disabled]), [tabindex]:not([tabindex="-1"])',
      );
      if (focusable.length === 0) return;
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last?.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first?.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [deleteTarget, deleteBusy, preview]);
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
      className="flex shrink-0 items-center gap-1 rounded-full border border-warning/40 bg-warning/10 px-1.5 py-0.5 text-3xs font-medium tabular-nums text-warning outline-none hover:bg-warning/20 focus-visible:ring-2 focus-visible:ring-accent disabled:cursor-default"
    >
      <Icon name="bell" className="size-3" />
      {needsYou.length}
    </button>
  );

  // -- Bulk multi-select ----------------------------------------------------
  const selectableIds = useMemo(
    () =>
      organize.showRecents
        ? [
            ...filteredPartition.pinned.map((session) => session.id),
            ...visibleRecent.map((session) => session.id),
            ...(showHidden ? filteredPartition.hidden.map((session) => session.id) : []),
          ]
        : [],
    [organize.showRecents, filteredPartition, visibleRecent, showHidden],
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
    options: { selectable?: boolean; showChildren?: boolean; muted?: boolean } = {},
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
          muted={options.muted}
          selectable={options.selectable}
          selected={selected.has(session.id)}
          onToggleSelect={toggleSelect}
          onTogglePin={(target) =>
            updateSessionPrefs((prefs) => togglePinned(prefs, target.id))
          }
          onToggleHide={(target) =>
            updateSessionPrefs((prefs) => toggleHidden(prefs, target.id))
          }
          moveTargets={allProjects.filter(
            (project) =>
              project.id !== "global" &&
              (showArchived || !isProjectArchived(project, archived)),
          )}
          currentProjectId={owningProject(session, allProjects)?.id}
          onMoveToProject={(target, project) => void moveThread(target, project)}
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
                          ? "text-danger"
                          : part.key === "waiting"
                            ? "text-warning"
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
                  muted={options.muted}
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

  const commitSectionRename = (sectionId: string) => {
    if (sectionNameError(organize, sectionDraft, sectionId)) return;
    updateOrganize((state) => renameSection(state, sectionId, sectionDraft));
    setEditingSection(null);
  };

  const addAction = (
    <button
      type="button"
      onClick={() => openProjectDialog("create")}
      title="Create project"
      aria-label="Create project"
      className="grid size-6 shrink-0 place-items-center rounded text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
    >
      <Icon name="plus" className="size-3.5" />
    </button>
  );

  /**
   * One project group: the built-in Projects list or a custom section.
   * Custom sections render even when empty (with a hint) so they can be
   * renamed/deleted; deleting one returns its projects to Projects.
   */
  const group = (
    label: string,
    items: ProjectInfo[],
    options: { action?: ReactNode; sectionId?: string; emptyHint?: string } = {},
  ) => {
    const { action, sectionId, emptyHint } = options;
    if (items.length === 0 && (collapsed || (!sectionId && !emptyHint))) return null;
    const groupKey = sectionId ?? label;
    const groupCollapsed = collapsedGroups.has(groupKey);
    // The collapsed rail has no headers, so it always shows the items;
    // header collapse only applies to the expanded sidebar.
    const bodyVisible = collapsed || !groupCollapsed;
    const bodyId = `sidebar-group-${groupKey}`;
    return (
      <div key={groupKey} className="mb-1">
        {!collapsed && (
          <div className="group/section flex h-[22px] items-center justify-between gap-1 px-2">
            {sectionId && editingSection === sectionId ? (
              <input
                autoFocus
                value={sectionDraft}
                aria-label={`Rename section ${label}`}
                onChange={(event) => setSectionDraft(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") commitSectionRename(sectionId);
                  if (event.key === "Escape") {
                    event.stopPropagation();
                    setEditingSection(null);
                  }
                }}
                onBlur={() => commitSectionRename(sectionId)}
                className="min-w-0 flex-1 rounded border border-sidebar-border bg-canvas px-1.5 py-0.5 text-sm text-sidebar-foreground outline-none focus-visible:ring-2 focus-visible:ring-accent"
              />
            ) : (
              <h3 className="min-w-0 flex-1 text-sm font-medium text-sidebar-muted-foreground">
                <button
                  type="button"
                  aria-expanded={!groupCollapsed}
                  aria-controls={bodyId}
                  aria-label={`${groupCollapsed ? "Expand" : "Collapse"} ${label}`}
                  onClick={() => toggleGroup(groupKey)}
                  className="flex h-[22px] w-full min-w-0 items-center gap-1 rounded-md text-left outline-none hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
                >
                  <Icon
                    name={groupCollapsed ? "chevronRight" : "chevronDown"}
                    className="size-3.5 shrink-0"
                  />
                  <span className="min-w-0 truncate">{label}</span>
                  <span className="shrink-0 tabular-nums text-sidebar-muted-foreground/70">
                    {items.length}
                  </span>
                </button>
              </h3>
            )}
            <span className="flex shrink-0 items-center gap-0.5">
              {action}
              {sectionId && pendingDeleteSection === sectionId ? (
                <>
                  <button
                    type="button"
                    onClick={() => {
                      updateOrganize((state) => deleteSection(state, sectionId));
                      setPendingDeleteSection(null);
                    }}
                    title="Delete this section — its projects return to Projects"
                    className="rounded px-1.5 py-0.5 text-3xs font-medium text-danger outline-none hover:bg-sidebar-row-hover focus-visible:ring-2 focus-visible:ring-accent"
                  >
                    Delete section?
                  </button>
                  <button
                    type="button"
                    onClick={() => setPendingDeleteSection(null)}
                    className="rounded px-1 py-0.5 text-3xs text-sidebar-muted-foreground outline-none hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
                  >
                    Cancel
                  </button>
                </>
              ) : (
                sectionId &&
                editingSection !== sectionId && (
                  <>
                    <button
                      type="button"
                      aria-label={`Rename section ${label}`}
                      title="Rename section"
                      onClick={() => {
                        setSectionDraft(label);
                        setEditingSection(sectionId);
                      }}
                      className="grid size-6 place-items-center rounded text-sidebar-muted-foreground opacity-0 outline-none transition-opacity hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:opacity-100 group-hover/section:opacity-100"
                    >
                      <Icon name="edit" className="size-3.5" />
                    </button>
                    <button
                      type="button"
                      aria-label={`Delete section ${label}`}
                      title="Delete section — its projects return to Projects"
                      onClick={() => setPendingDeleteSection(sectionId)}
                      className="grid size-6 place-items-center rounded text-sidebar-muted-foreground opacity-0 outline-none transition-opacity hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:opacity-100 group-hover/section:opacity-100"
                    >
                      <Icon name="trash" className="size-3.5" />
                    </button>
                  </>
                )
              )}
            </span>
          </div>
        )}
        {items.length === 0 && !collapsed && bodyVisible && (
          <p className="px-2 py-1 text-xs text-sidebar-muted-foreground">
            {emptyHint ?? "No projects here yet — move one from its … menu."}
          </p>
        )}
        <div id={bodyId} className={`${bodyVisible ? "flex" : "hidden"} flex-col gap-px`}>
          {items.map((project) => {
            const allChats = chatsByProject.get(project.id) ?? [];
            // The organize filter applies inside expanded projects too.
            const chats =
              organize.filter === "all"
                ? allChats
                : allChats.filter((chat) =>
                    matchesSidebarFilter(threadStatus(chat), organize.filter),
                  );
            const open = expanded.has(project.id);
            const status = projectStatus.get(project.id);
            const statusDot = status?.needsAttention ? (
              <span
                role="img"
                aria-label="Needs attention"
                title="A thread here needs you"
                className="size-1.5 shrink-0 rounded-full bg-warning"
              />
            ) : status?.running ? (
              <span
                role="img"
                aria-label="Running"
                title="A thread here is running"
                className="size-1.5 shrink-0 animate-pulse rounded-full bg-accent"
              />
            ) : null;
            return (
              <div key={project.id} className="group flex flex-col">
                <div
                  onDragOver={(event) => {
                    if (!event.dataTransfer.types.includes(THREAD_DRAG_TYPE)) return;
                    event.preventDefault();
                    event.dataTransfer.dropEffect = "move";
                    setDragOverProject(project.id);
                  }}
                  onDragLeave={() =>
                    setDragOverProject((current) =>
                      current === project.id ? null : current,
                    )
                  }
                  onDrop={(event) => {
                    const sessionId = event.dataTransfer.getData(THREAD_DRAG_TYPE);
                    setDragOverProject(null);
                    if (!sessionId) return;
                    event.preventDefault();
                    const session = sessions.find((entry) => entry.id === sessionId);
                    if (session && owningProject(session, allProjects)?.id !== project.id) {
                      void moveThread(session, project);
                    }
                  }}
                  className={`group/project relative flex h-[30px] items-center rounded-md ${
                    dragOverProject === project.id
                      ? "bg-sidebar-row-hover ring-1 ring-inset ring-accent"
                      : activeId === project.id
                        ? "bg-sidebar-row-hover"
                        : "hover:bg-sidebar-row-hover"
                  }`}
                >
                  <button
                    type="button"
                    onClick={() => toggleProject(project)}
                    title={project.worktree ?? project.id}
                    aria-expanded={open}
                    aria-controls={`project-chats-${project.id}`}
                    className={`flex h-[30px] min-w-0 flex-1 items-center gap-2 rounded-md px-2 pr-16 text-sm leading-none outline-none ${
                      collapsed ? "justify-center px-0" : ""
                    }`}
                  >
                    <span className={`relative grid size-6 shrink-0 place-items-center rounded-md text-[13px] font-semibold ${colorFor(project.id)}`}>
                      {initials(project.name ?? project.id)}
                      {collapsed && statusDot && (
                        <span className="absolute -right-0.5 -top-0.5">{statusDot}</span>
                      )}
                    </span>
                    {!collapsed && (
                      <>
                        <span className="min-w-0 flex-1 truncate text-left text-sidebar-foreground">
                          {project.name ?? project.id}
                        </span>
                        {pinned.has(project.id) && (
                          <Icon name="pin" className="size-3 shrink-0 text-sidebar-muted-foreground" />
                        )}
                        {isProjectArchived(project, archived) && (
                          <span className="shrink-0 text-3xs uppercase tracking-wide text-sidebar-muted-foreground">
                            archived
                          </span>
                        )}
                        {statusDot}
                      </>
                    )}
                  </button>
                  {!collapsed && (
                    <div className={`absolute right-1 top-1/2 flex -translate-y-1/2 items-center gap-0.5 ${menuFor === project.id ? "z-30" : ""}`}>
                      <button
                        type="button"
                        aria-label={`New thread in ${project.name ?? project.id}`}
                        title="New thread in this project"
                        onClick={() => newThreadInProject(project)}
                        className="grid size-7 shrink-0 place-items-center rounded text-sidebar-muted-foreground opacity-0 outline-none transition-opacity hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:opacity-100 group-hover/project:opacity-100 group-focus-within/project:opacity-100"
                      >
                        <Icon name="plus" className="size-[18px]" />
                      </button>
                      <button
                        type="button"
                        aria-label="Project actions"
                        aria-haspopup="menu"
                        aria-expanded={menuFor === project.id}
                        onClick={(event) => {
                          const rect = event.currentTarget.getBoundingClientRect();
                          setMenuUp(rect.bottom + 320 > window.innerHeight);
                          setMoveExpanded(false);
                          setMoveNewSection(null);
                          setMenuFor(menuFor === project.id ? null : project.id);
                        }}
                        className={`grid size-7 place-items-center rounded text-sidebar-muted-foreground outline-none hover:text-sidebar-foreground ${
                          menuFor === project.id ? "opacity-100" : "opacity-0 group-hover/project:opacity-100 group-focus-within/project:opacity-100 focus-visible:opacity-100"
                        }`}
                      >
                        <Icon name="more" className="size-[18px]" />
                      </button>
                      {menuFor === project.id && (
                        <>
                          <div className="fixed inset-0 z-10" onClick={() => setMenuFor(null)} />
                          <div
                            role="menu"
                            className={`absolute right-0 z-20 max-h-[calc(100dvh-1rem)] w-52 overflow-y-auto rounded-lg border border-border bg-raised p-1 shadow-xl ${menuUp ? "bottom-full mb-0.5" : "top-full mt-0.5"}`}
                          >
                            <MenuItem
                              icon="plus"
                              label="New thread"
                              onClick={() => {
                                setMenuFor(null);
                                newThreadInProject(project);
                              }}
                            />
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
                              danger={!isProjectArchived(project, archived)}
                              label={isProjectArchived(project, archived) ? "Unarchive project" : "Archive project"}
                              onClick={() => {
                                toggleArchiveProject(project);
                                setMenuFor(null);
                              }}
                            />
                            <button
                              type="button"
                              role="menuitem"
                              aria-expanded={moveExpanded}
                              onClick={() => setMoveExpanded((value) => !value)}
                              className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground outline-none hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent"
                            >
                              <Icon name="layers" className="size-3.5 shrink-0 opacity-70" />
                              <span className="min-w-0 flex-1 truncate">Move to section</span>
                              <Icon
                                name={moveExpanded ? "chevronDown" : "chevronRight"}
                                className="size-3 shrink-0 opacity-70"
                              />
                            </button>
                            {moveExpanded && (
                              <div className="ml-3 border-l border-border pl-1">
                                <MenuItem
                                  icon="folder"
                                  label="Projects"
                                  checked={!organize.assignments[project.id]}
                                  onClick={() => {
                                    updateOrganize((state) =>
                                      moveProjectToSection(state, project.id, null),
                                    );
                                    setMenuFor(null);
                                  }}
                                />
                                {organize.sections.map((section) => (
                                  <MenuItem
                                    key={section.id}
                                    icon="layers"
                                    label={section.name}
                                    checked={organize.assignments[project.id] === section.id}
                                    onClick={() => {
                                      updateOrganize((state) =>
                                        moveProjectToSection(state, project.id, section.id),
                                      );
                                      setMenuFor(null);
                                    }}
                                  />
                                ))}
                                {moveNewSection === null ? (
                                  <MenuItem
                                    icon="plus"
                                    label="New section…"
                                    onClick={() => setMoveNewSection("")}
                                  />
                                ) : (
                                  <div className="flex items-center gap-1 px-1 py-1">
                                    <input
                                      autoFocus
                                      value={moveNewSection}
                                      placeholder="Section name"
                                      aria-label="New section name"
                                      onChange={(event) => setMoveNewSection(event.target.value)}
                                      onKeyDown={(event) => {
                                        if (event.key === "Enter" && !sectionNameError(organize, moveNewSection)) {
                                          const id = newSectionId();
                                          updateOrganize((state) =>
                                            moveProjectToSection(
                                              createSection(state, moveNewSection, id),
                                              project.id,
                                              id,
                                            ),
                                          );
                                          setMenuFor(null);
                                        }
                                        if (event.key === "Escape") {
                                          event.stopPropagation();
                                          setMoveNewSection(null);
                                        }
                                      }}
                                      className="min-w-0 flex-1 rounded border border-border bg-canvas px-1.5 py-1 text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-accent"
                                    />
                                    <button
                                      type="button"
                                      disabled={Boolean(sectionNameError(organize, moveNewSection))}
                                      onClick={() => {
                                        const id = newSectionId();
                                        updateOrganize((state) =>
                                          moveProjectToSection(
                                            createSection(state, moveNewSection, id),
                                            project.id,
                                            id,
                                          ),
                                        );
                                        setMenuFor(null);
                                      }}
                                      className="shrink-0 rounded bg-accent px-1.5 py-1 text-3xs font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-40"
                                    >
                                      Create
                                    </button>
                                  </div>
                                )}
                                {moveNewSection !== null &&
                                  moveNewSection.trim() &&
                                  sectionNameError(organize, moveNewSection) && (
                                    <p className="px-2 pb-1 text-3xs text-warning">
                                      {sectionNameError(organize, moveNewSection)}
                                    </p>
                                  )}
                              </div>
                            )}
                            <MenuItem
                              icon="settings"
                              label="Project settings"
                              onClick={() => {
                                setActiveProjectId(project.id, project.worktree ?? project.canonical);
                                setActiveId(project.id);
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
                            {project.id !== "global" && (
                              <>
                                <div className="my-1 border-t border-border" />
                                <MenuItem
                                  icon="trash"
                                  danger
                                  label="Delete project…"
                                  onClick={() => {
                                    setDeleteError(null);
                                    setDeleteTarget(project);
                                    setMenuFor(null);
                                  }}
                                />
                              </>
                            )}
                          </div>
                        </>
                      )}
                    </div>
                  )}
                </div>
                {!collapsed && open && (
                  <div
                    id={`project-chats-${project.id}`}
                    className="ml-4 mt-px flex flex-col gap-px border-l border-sidebar-border/60 pl-2"
                  >
                    {chats.length === 0 ? (
                      <span className="px-2 py-1 text-xs text-sidebar-muted-foreground">
                        {organize.filter === "all" ? "No chats yet" : "No matching chats"}
                      </span>
                    ) : (
                      // Subagent children live under the parent in
                      // Recents/Pinned only — not duplicated here.
                      <>
                        {(showAllChats.has(project.id) ? chats : chats.slice(0, 8)).map((chat) => renderSession(chat, { showChildren: false }))}
                        {chats.length > 8 && (
                          <button type="button" onClick={() => setShowAllChats((cur) => { const next = new Set(cur); if (next.has(project.id)) next.delete(project.id); else next.add(project.id); return next; })} className="flex h-[28px] items-center rounded-md px-2 text-xs text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground">
                            {showAllChats.has(project.id) ? "Show less" : `Show all ${chats.length} threads`}
                          </button>
                        )}
                      </>
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      </div>
    );
  };

  /**
   * Organize sidebar menu: sort, filter, show sections, new section.
   * Lives in the sidebar header (and the collapsed rail) so it stays
   * reachable even when every section is hidden. Toggles keep the menu
   * open; backdrop click or Escape closes it.
   */
  const organizeButton = (align: "left" | "right") => (
    <div className="relative shrink-0">
      <button
        type="button"
        aria-label="Organize sidebar"
        aria-haspopup="menu"
        aria-expanded={organizeOpen}
        title="Organize sidebar"
        onClick={() => {
          setNewSectionDraft(null);
          setOrganizeOpen((value) => !value);
        }}
        className={`grid size-7 place-items-center rounded-md outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent ${
          organizeOpen || organize.filter !== "all"
            ? "text-accent"
            : "text-sidebar-muted-foreground"
        }`}
      >
        <Icon name="sliders" className="size-[18px]" />
      </button>
      {organizeOpen && (
        <>
          <div
            className="fixed inset-0 z-20"
            onClick={() => {
              setOrganizeOpen(false);
              setNewSectionDraft(null);
            }}
          />
          <div
            role="menu"
            aria-label="Organize sidebar"
            className={`absolute top-full z-30 mt-1 max-h-[calc(100dvh-4rem)] w-60 overflow-y-auto rounded-lg border border-border bg-raised p-1 shadow-xl ${
              align === "right" ? "right-0" : "left-0"
            }`}
          >
            <p className="px-2 pb-0.5 pt-1.5 text-xs font-medium text-foreground">
              Organize sidebar
            </p>
            <MenuLabel>Sort by</MenuLabel>
            <MenuItem
              icon="clock"
              label="Recent activity"
              checked={sidebarSort === "recent"}
              onClick={() => setPref("threadSort", "recent")}
            />
            <MenuItem
              icon="edit"
              label="Name"
              checked={sidebarSort === "name"}
              onClick={() => setPref("threadSort", "name")}
            />
            <MenuLabel>Filter by</MenuLabel>
            {(
              [
                ["all", "All", "circle"],
                ["running", "Running", "bolt"],
                ["needs-attention", "Needs attention", "bell"],
              ] as Array<[SidebarFilter, string, IconName]>
            ).map(([value, label, icon]) => (
              <MenuItem
                key={value}
                icon={icon}
                label={label}
                checked={organize.filter === value}
                onClick={() => {
                  updateOrganize((state) => setSidebarFilter(state, value));
                  exitSelectMode();
                }}
              />
            ))}
            <MenuLabel>Show sections</MenuLabel>
            <MenuItem
              icon="folder"
              label="Projects"
              checked={organize.showProjects}
              checkRole="menuitemcheckbox"
              onClick={() =>
                updateOrganize((state) => setShowProjects(state, !state.showProjects))
              }
            />
            <MenuItem
              icon="clock"
              label="Recents"
              checked={organize.showRecents}
              checkRole="menuitemcheckbox"
              onClick={() => {
                if (organize.showRecents) exitSelectMode();
                updateOrganize((state) => setShowRecents(state, !state.showRecents));
              }}
            />
            {organize.sections.map((section) => (
              <MenuItem
                key={section.id}
                icon="layers"
                label={section.name}
                checked={isSectionVisible(organize, section.id)}
                checkRole="menuitemcheckbox"
                onClick={() =>
                  updateOrganize((state) =>
                    setSectionVisible(state, section.id, !isSectionVisible(state, section.id)),
                  )
                }
              />
            ))}
            <div className="my-1 border-t border-border" />
            {newSectionDraft === null ? (
              <MenuItem
                icon="plus"
                label="New section"
                onClick={() => setNewSectionDraft("")}
              />
            ) : (
              <div className="px-1 py-1">
                <div className="flex items-center gap-1">
                  <input
                    autoFocus
                    value={newSectionDraft}
                    placeholder="Section name"
                    aria-label="New section name"
                    onChange={(event) => setNewSectionDraft(event.target.value)}
                    onKeyDown={(event) => {
                      if (
                        event.key === "Enter" &&
                        !sectionNameError(organize, newSectionDraft)
                      ) {
                        const id = newSectionId();
                        updateOrganize((state) => createSection(state, newSectionDraft, id));
                        setNewSectionDraft(null);
                        setOrganizeOpen(false);
                      }
                      if (event.key === "Escape") {
                        event.stopPropagation();
                        setNewSectionDraft(null);
                      }
                    }}
                    className="min-w-0 flex-1 rounded border border-border bg-canvas px-1.5 py-1 text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-accent"
                  />
                  <button
                    type="button"
                    disabled={Boolean(sectionNameError(organize, newSectionDraft))}
                    onClick={() => {
                      const id = newSectionId();
                      updateOrganize((state) => createSection(state, newSectionDraft, id));
                      setNewSectionDraft(null);
                      setOrganizeOpen(false);
                    }}
                    className="shrink-0 rounded bg-accent px-1.5 py-1 text-3xs font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-40"
                  >
                    Create
                  </button>
                </div>
                {newSectionDraft.trim() && sectionNameError(organize, newSectionDraft) && (
                  <p className="px-1 pt-1 text-3xs text-warning">
                    {sectionNameError(organize, newSectionDraft)}
                  </p>
                )}
              </div>
            )}
            <MenuItem
              icon="plus"
              label="Create project"
              onClick={() => {
                setOrganizeOpen(false);
                openProjectDialog("create");
              }}
            />
            {!organize.showProjects && (
              <MenuItem
                icon="folder"
                label="Add project"
                onClick={() => {
                  setOrganizeOpen(false);
                  openProjectDialog("open");
                }}
              />
            )}
          </div>
        </>
      )}
    </div>
  );

  return (
    <>
    <aside
      style={{
        width: sidebarCssWidth(collapsed, sidebarWidth),
        // Local dragging state, not only the published var: the hover
        // preview never publishes, so its own drag would otherwise lag.
        transitionDuration: sidebarDragging
          ? "0ms"
          : `var(${SIDEBAR_TRANSITION_VAR}, var(--panel-animation-ms, 150ms))`,
      }}
      className="relative flex shrink-0 flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground transition-[width] motion-reduce:transition-none"
    >
      <div
        onMouseEnter={collapsed ? showHoverPreview : undefined}
        onMouseLeave={collapsed ? () => hideHoverPreview() : undefined}
        className={`flex h-12 shrink-0 items-center border-b border-sidebar-border ${collapsed ? "justify-center" : "px-3"}`}
      >
        {collapsed ? (
          <button
            type="button"
            onClick={onToggleSidebar}
            onMouseEnter={showHoverPreview}
            onMouseLeave={() => hideHoverPreview()}
            onFocus={showHoverPreview}
            onBlur={() => hideHoverPreview()}
            aria-label="Expand sidebar"
            title={`Expand sidebar (${formatChord(chordFor("toggle-sidebar") ?? "unbound")})`}
            className="grid size-10 shrink-0 place-items-center rounded-lg text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
          >
            <Icon name="panelLeft" className="size-5" />
          </button>
        ) : (
          <Link to="/" aria-label="Rally home" className="flex min-w-0 items-center gap-2 rounded-md px-1 py-1 text-sidebar-foreground outline-none hover:bg-sidebar-row-hover">
            <RallyLogo className="size-5 shrink-0" />
            <span className="truncate text-[15px] font-semibold">Rally</span>
            <Icon name="chevronDown" className="size-3.5 shrink-0 text-sidebar-muted-foreground" />
          </Link>
        )}
        {!collapsed && (
          <span className="ml-auto flex items-center gap-0.5">
            {needsYouBadge}
            {organizeButton("right")}
            {onOpenPalette && (
              <button type="button" onClick={onOpenPalette} aria-label="Search commands, projects, or threads" title={`Search (${formatChord(chordFor("command-palette") ?? "unbound")})`} className="grid size-7 place-items-center rounded-md text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent">
                <Icon name="search" className="size-[18px]" />
              </button>
            )}
          </span>
        )}
      </div>

      {/* Search is the magnifier in the sidebar header (Ctrl/Cmd+K too);
          no fake filter input above the thread list. */}
      {/* Collapsed rail, ChatGPT-clean: expand (header), new thread,
          search, projects — nothing else. No project letter list, no
          organize/filter clutter; expanding restores the full sidebar. */}
      {collapsed && (
        <div
          onMouseEnter={showHoverPreview}
          onMouseLeave={() => hideHoverPreview()}
          className="mt-2 flex shrink-0 flex-col items-center gap-1 px-1"
        >
          {needsYouBadge}
          <button
            type="button"
            onClick={newThread}
            title="New thread"
            aria-label="New thread"
            className="grid size-10 shrink-0 place-items-center rounded-lg text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
          >
            <Icon name="plus" className="size-5" />
          </button>
          {onOpenPalette && (
            <button type="button" onClick={onOpenPalette} aria-label="Search commands, projects, or threads" title={`Search (${formatChord(chordFor("command-palette") ?? "unbound")})`} className="grid size-10 shrink-0 place-items-center rounded-lg text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent">
              <Icon name="search" className="size-5" />
            </button>
          )}
          <button
            type="button"
            onClick={onToggleSidebar}
            title="Projects"
            aria-label="Projects — expand sidebar"
            className="grid size-10 shrink-0 place-items-center rounded-lg text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
          >
            <Icon name="folder" className="size-5" />
          </button>
        </div>
      )}

      {!collapsed && (
        <div className="mx-2 mt-1.5 flex shrink-0 flex-col gap-px">
          <button
            type="button"
            onClick={newThread}
            className="inline-flex h-[30px] w-full items-center justify-start gap-2 whitespace-nowrap rounded-lg px-2.5 text-sm font-medium leading-none text-sidebar-foreground outline-none hover:bg-sidebar-row-hover"
          >
            <Icon name="plus" className="size-[18px]" />
            New thread
          </button>
          {import.meta.env.DEV && (
            <button
              type="button"
              onClick={() => void navigate({ to: "/bots" })}
              className="inline-flex h-[30px] w-full items-center justify-start gap-2 whitespace-nowrap rounded-lg px-2.5 text-sm leading-none text-sidebar-foreground/90 outline-none hover:bg-sidebar-row-hover focus-visible:ring-2 focus-visible:ring-accent"
            >
              <Icon name="bot" className="size-[18px]" />
              Bots
            </button>
          )}
          {(
            [
              ["Scheduled", "calendar", "scheduler"],
              ["Plugins", "plug", "plugins"],
            ] as Array<[string, IconName, string]>
          ).map(([label, icon, section]) => (
            <button
              key={section}
              type="button"
              onClick={() => void navigate({ to: "/settings/$section", params: { section } })}
              className="inline-flex h-[30px] w-full items-center justify-start gap-2 whitespace-nowrap rounded-lg px-2.5 text-sm leading-none text-sidebar-foreground/90 outline-none hover:bg-sidebar-row-hover focus-visible:ring-2 focus-visible:ring-accent"
            >
              <Icon name={icon} className="size-[18px]" />
              {label}
            </button>
          ))}
          {/* More opens a flyout to the right of the sidebar instead of
              expanding inline and pushing Pinned/Projects/Recents down.
              Only real routes: the three settings sections, then Settings. */}
          <div className="relative">
            <button
              ref={moreButtonRef}
              type="button"
              aria-haspopup="menu"
              aria-expanded={moreNavOpen}
              aria-controls="sidebar-more-menu"
              onClick={() => setMoreNavOpen((value) => !value)}
              className={`inline-flex h-[30px] w-full items-center justify-start gap-2 whitespace-nowrap rounded-lg px-2.5 text-sm leading-none text-sidebar-foreground/90 outline-none hover:bg-sidebar-row-hover focus-visible:ring-2 focus-visible:ring-accent ${
                moreNavOpen ? "bg-sidebar-row-hover text-sidebar-foreground" : ""
              }`}
            >
              <Icon name="more" className="size-[18px]" />
              More
              <Icon name="chevronRight" className="ml-auto size-4 text-sidebar-muted-foreground" />
            </button>
            {moreNavOpen && (
              <>
                <div
                  className="fixed inset-0 z-30"
                  onClick={() => setMoreNavOpen(false)}
                />
                <div
                  id="sidebar-more-menu"
                  role="menu"
                  aria-label="More"
                  onKeyDown={(event) => {
                    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
                    event.preventDefault();
                    const items = [
                      ...event.currentTarget.querySelectorAll<HTMLElement>('[role="menuitem"]'),
                    ];
                    if (items.length === 0) return;
                    const index = items.indexOf(document.activeElement as HTMLElement);
                    const next =
                      event.key === "Home"
                        ? items[0]
                        : event.key === "End"
                          ? items[items.length - 1]
                          : items[
                              (index + (event.key === "ArrowDown" ? 1 : -1) + items.length) %
                                items.length
                            ];
                    next?.focus();
                  }}
                  style={{
                    maxWidth: `calc(100dvw - min(${sidebarWidth}px, 70vw) - 1rem)`,
                  }}
                  className="absolute left-[calc(100%+1rem)] top-0 z-40 w-52 rounded-lg border border-border bg-raised p-1 shadow-xl"
                >
                  {(
                    [
                      ["Skills", "spark", "skills"],
                      ["Environments", "globe", "environments"],
                      ["Memory", "book", "memory"],
                    ] as Array<[string, IconName, string]>
                  ).map(([label, icon, section]) => (
                    <MenuItem
                      key={section}
                      icon={icon}
                      label={label}
                      onClick={() => {
                        setMoreNavOpen(false);
                        void navigate({ to: "/settings/$section", params: { section } });
                      }}
                    />
                  ))}
                  <div className="my-1 border-t border-border" />
                  <MenuItem
                    icon="settings"
                    label="Settings"
                    onClick={() => {
                      setMoreNavOpen(false);
                      void navigate({ to: "/settings" });
                    }}
                  />
                </div>
              </>
            )}
          </div>
        </div>
      )}

      <div className={`mt-1 min-h-0 flex-1 overflow-y-auto px-2 pb-2 ${collapsed ? "hidden" : ""}`}>
        {!collapsed && notice && (
          <p role="status" className="mx-2 mb-2 rounded-lg border border-sidebar-border bg-canvas/40 px-2 py-1.5 text-xs text-sidebar-foreground">
            {notice}
          </p>
        )}
        {!collapsed && actionError && (
          <p role="alert" className="mx-2 mb-2 flex items-start gap-1 rounded-lg border border-danger/40 px-2 py-1.5 text-xs text-danger">
            <span className="min-w-0 flex-1">{actionError}</span>
            <button
              type="button"
              aria-label="Dismiss error"
              onClick={() => setActionError(null)}
              className="shrink-0 rounded outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
            >
              <Icon name="x" className="size-3.5" />
            </button>
          </p>
        )}
        {!collapsed && organize.filter !== "all" && (
          <div className="mb-2 flex items-center gap-2 px-2 text-xs text-sidebar-muted-foreground">
            <span>
              Showing {organize.filter === "running" ? "running" : "needs attention"} only
            </span>
            <button
              type="button"
              onClick={() => updateOrganize((state) => setSidebarFilter(state, "all"))}
              className="rounded px-1 font-medium text-accent outline-none hover:bg-sidebar-row-hover focus-visible:ring-2 focus-visible:ring-accent"
            >
              Clear
            </button>
          </div>
        )}
        {loading && allProjects.length === 0 ? (
          !collapsed && organize.showProjects && (
            <p className="px-2 py-2 text-sm text-muted">Loading projects…</p>
          )
        ) : allProjects.length === 0 ? (
          !collapsed &&
          organize.showProjects && (
            <div className="flex items-center justify-between px-2 py-2">
              <span className="text-sm text-muted">{offline ? "Server unreachable." : "No projects yet."}</span>
              {addAction}
            </div>
          )
        ) : (
          <>
            {organize.showProjects &&
              pinnedProjects.length > 0 &&
              group("Pinned", pinnedProjects)}
            {organize.showProjects &&
              group("Projects", sectionGroups.unassigned, {
                action: addAction,
                emptyHint:
                  organize.filter === "running"
                    ? "No running projects."
                    : organize.filter === "needs-attention"
                      ? "No projects need your attention."
                      : undefined,
              })}
          </>
        )}
        {visibleSections.map((section) =>
          group(section.name, sectionGroups.bySection.get(section.id) ?? [], {
            sectionId: section.id,
            emptyHint:
              organize.filter === "running"
                ? "No running projects in this section."
                : organize.filter === "needs-attention"
                  ? "Nothing in this section needs your attention."
                  : undefined,
          }),
        )}
        {!collapsed && archivedCount > 0 && (organize.showProjects || visibleSections.length > 0 || organize.showRecents) && (
          <button
            type="button"
            aria-expanded={showArchived}
            onClick={() => setShowArchived((value) => !value)}
            className="mx-2 mb-2 flex items-center gap-1.5 rounded-md px-2 py-1 text-xs text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground"
          >
            <Icon
              name={showArchived ? "chevronDown" : "chevronRight"}
              className="size-3 shrink-0"
            />
            {showArchived ? "Hide archived" : `Show archived (${archivedCount})`}
          </button>
        )}
        {!collapsed && organize.showRecents && (
          <div className={`mb-1 ${organize.showProjects || visibleSections.length > 0 ? "border-t border-sidebar-border/60 pt-1" : ""}`}>
            {filteredPartition.pinned.length > 0 && (
              <div className="mb-2">
                <div className="flex h-[22px] items-center justify-between px-2">
                  <h3 className="min-w-0 flex-1 text-sm font-medium text-sidebar-muted-foreground">
                    <button
                      type="button"
                      aria-expanded={!collapsedGroups.has("pinned-threads")}
                      aria-controls="sidebar-group-pinned-threads"
                      aria-label={`${collapsedGroups.has("pinned-threads") ? "Expand" : "Collapse"} Pinned threads`}
                      onClick={() => toggleGroup("pinned-threads")}
                      className="flex h-[22px] w-full min-w-0 items-center gap-1 rounded-md text-left outline-none hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
                    >
                      <Icon
                        name={collapsedGroups.has("pinned-threads") ? "chevronRight" : "chevronDown"}
                        className="size-3.5 shrink-0"
                      />
                      <span className="min-w-0 truncate">Pinned threads</span>
                      <span className="shrink-0 tabular-nums text-sidebar-muted-foreground/70">
                        {filteredPartition.pinned.length}
                      </span>
                    </button>
                  </h3>
                </div>
                <div
                  id="sidebar-group-pinned-threads"
                  className={`${collapsedGroups.has("pinned-threads") ? "hidden" : "flex"} flex-col gap-px`}
                >
                  {filteredPartition.pinned.map((session) =>
                    renderSession(session, { selectable: selectMode }),
                  )}
                </div>
              </div>
            )}
            <div className="flex h-[22px] items-center justify-between px-2">
              <h3 className="min-w-0 text-sm font-medium text-sidebar-muted-foreground">
                <button
                  type="button"
                  aria-expanded={!collapsedGroups.has("recents")}
                  aria-controls="sidebar-group-recents"
                  aria-label={`${collapsedGroups.has("recents") ? "Expand" : "Collapse"} Recents`}
                  onClick={() => toggleGroup("recents")}
                  className="flex h-[22px] min-w-0 items-center gap-1 rounded-md text-left outline-none hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
                >
                  <Icon
                    name={collapsedGroups.has("recents") ? "chevronRight" : "chevronDown"}
                    className="size-3.5 shrink-0"
                  />
                  <span className="min-w-0 truncate">Recents</span>
                  <span className="shrink-0 tabular-nums text-sidebar-muted-foreground/70">
                    {filteredPartition.recent.length}
                  </span>
                </button>
              </h3>
              <span className="flex items-center gap-2">
                {runningCount > 0 && (
                  <span className="flex items-center gap-1.5 text-3xs text-sidebar-muted-foreground">
                    <span className="size-1.5 animate-pulse rounded-full bg-accent" />
                    <span className="tabular-nums">{runningCount}</span> running
                  </span>
                )}
                {visibleRoots.length > 0 && (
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
            {!collapsedGroups.has("recents") && selectMode && (
              <div className="mx-1 mb-1.5 flex flex-wrap items-center gap-1 rounded-lg border border-sidebar-border bg-canvas/40 px-2 py-1.5 text-3xs">
                <span className="tabular-nums text-sidebar-muted-foreground">
                  {selected.size} selected
                </span>
                {(
                  [
                    ["pin", "Pin"],
                    ["unpin", "Unpin"],
                    ["hide", "Archive"],
                    ["unhide", "Unarchive"],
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
            {collapsedGroups.has("recents") ? null : loading && visibleRoots.length === 0 ? (
              <p className="px-2 py-1 text-xs text-sidebar-muted-foreground">Loading threads…</p>
            ) : visibleRoots.length === 0 ? (
              <p className="px-2 py-1 text-xs text-sidebar-muted-foreground">
                {offline
                  ? "Server unreachable — threads will reappear on reconnect."
                  : archivedCount > 0 && !showArchived
                    ? "No threads here — they are in archived projects. Use “Show archived” above."
                    : "No threads yet. Start a new thread above."}
              </p>
            ) : (
              <div id="sidebar-group-recents" className="flex flex-col gap-px">
                {visibleRecent.map((session) =>
                  renderSession(session, { selectable: selectMode, muted: true }),
                )}
                {filteredPartition.recent.length === 0 && (
                  <p className="px-2 py-1 text-xs text-sidebar-muted-foreground">
                    {organize.filter === "running"
                      ? "No running threads."
                      : organize.filter === "needs-attention"
                        ? "Nothing needs your attention."
                        : "Nothing here — threads are pinned or hidden."}
                  </p>
                )}
                {filteredPartition.recent.length > 8 && (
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
                      : `Show more (${filteredPartition.recent.length - 8} more)`}
                  </button>
                )}
                {filteredPartition.hidden.length > 0 && (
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
                      Archived threads ({filteredPartition.hidden.length})
                    </button>
                    {showHidden &&
                      filteredPartition.hidden.map((session) =>
                        renderSession(session, { selectable: selectMode }),
                      )}
                  </>
                )}
              </div>
            )}
          </div>
        )}

        {!collapsed &&
          !organize.showProjects &&
          visibleSections.length === 0 &&
          !organize.showRecents && (
            <div className="px-2 py-2 text-xs text-sidebar-muted-foreground">
              <p>All sections are hidden.</p>
              <button
                type="button"
                onClick={() => setOrganizeOpen(true)}
                className="mt-1 rounded px-1 font-medium text-accent outline-none hover:bg-sidebar-row-hover focus-visible:ring-2 focus-visible:ring-accent"
              >
                Organize sidebar
              </button>
            </div>
          )}

      </div>

      <div
        className={`flex shrink-0 items-center gap-0.5 border-t border-border p-2 ${
          collapsed ? "mt-auto flex-col" : ""
        }`}
      >
        <SidebarRailLink to="/settings" icon="settings" label="Settings" large={collapsed} />
        {!collapsed && <SidebarRailLink to="/pull-requests" icon="branch" label="Branches & threads" />}
        {!collapsed && <SidebarRailLink to="/usage" icon="chart" label="Usage" />}
        {!collapsed && <SidebarRailLink to="/factory" icon="layers" label="Factory" />}
      </div>
      {!collapsed && (
        <div
          role="separator"
          aria-orientation="vertical"
          aria-label="Resize sidebar"
          aria-valuenow={Math.min(sidebarWidth, Math.round(window.innerWidth * 0.7))}
          aria-valuemin={SIDEBAR_MIN_WIDTH}
          aria-valuemax={SIDEBAR_MAX_WIDTH}
          tabIndex={0}
          onPointerDown={(event) => {
            event.preventDefault();
            event.currentTarget.setPointerCapture(event.pointerId);
            sidebarDrag.current = { startX: event.clientX, startWidth: sidebarWidth };
            setSidebarDragging(true);
          }}
          onPointerMove={(event) => {
            const drag = sidebarDrag.current;
            if (drag) applySidebarWidth(drag.startWidth + event.clientX - drag.startX);
          }}
          onPointerUp={(event) => {
            const drag = sidebarDrag.current;
            if (!drag) return;
            sidebarDrag.current = null;
            setSidebarDragging(false);
            const finalWidth = clampSidebarWidth(drag.startWidth + event.clientX - drag.startX);
            setSidebarWidth(finalWidth);
            if (event.currentTarget.hasPointerCapture(event.pointerId)) {
              event.currentTarget.releasePointerCapture(event.pointerId);
            }
            persistSidebarWidth(finalWidth);
          }}
          onPointerCancel={(event) => { const drag = sidebarDrag.current; sidebarDrag.current = null; setSidebarDragging(false); if (drag) applySidebarWidth(drag.startWidth + event.clientX - drag.startX, true); }}
          onDoubleClick={() => applySidebarWidth(240, true)}
          onKeyDown={(event) => {
            const step = event.shiftKey ? 24 : 8;
            if (event.key === "ArrowLeft") { event.preventDefault(); applySidebarWidth(sidebarWidth - step, true); }
            else if (event.key === "ArrowRight") { event.preventDefault(); applySidebarWidth(sidebarWidth + step, true); }
            else if (event.key === "Home") { event.preventDefault(); applySidebarWidth(SIDEBAR_MIN_WIDTH, true); }
            else if (event.key === "End") { event.preventDefault(); applySidebarWidth(SIDEBAR_MAX_WIDTH, true); }
          }}
          className="absolute inset-y-0 right-0 z-10 w-1.5 cursor-col-resize touch-none outline-none transition-colors hover:bg-accent/40 focus-visible:bg-accent/60"
        />
      )}
    </aside>
    {collapsed && hoverPreview && (
      <div
        role="dialog"
        aria-label="Sidebar preview"
        onMouseEnter={() => window.clearTimeout(hoverTimer.current)}
        onMouseLeave={() => hideHoverPreview()}
        onKeyDown={(event) => {
          if (event.key === "Escape") setHoverPreview(false);
        }}
        className="fixed bottom-2 left-2 top-2 z-50 flex overflow-hidden rounded-2xl border border-sidebar-border shadow-2xl"
      >
        <button
          type="button"
          aria-label="Pin sidebar open"
          title="Pin sidebar open"
          onClick={() => {
            setHoverPreview(false);
            onToggleSidebar?.();
          }}
          className="absolute right-2 top-2.5 z-10 grid size-7 place-items-center rounded-md text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent"
        >
          <Icon name="pin" className="size-4" />
        </button>
        <Sidebar
          projects={projects}
          sessions={sessions}
          loading={loading}
          collapsed={false}
          preview
          onOpenPalette={onOpenPalette}
          onToggleSidebar={() => {
            setHoverPreview(false);
            onToggleSidebar?.();
          }}
        />
      </div>
    )}
    {/* Global, non-modal: sandbox network denials surface after the turn.
        The hover preview must not duplicate these globals. */}
    {!preview && <SandboxDenialCard />}
    {!preview && <AddProjectDialog request={request} onClose={dismiss} />}
    {worktreeProject && (
      <WorktreeDialog project={worktreeProject} onClose={() => setWorktreeProject(null)} />
    )}
    {deleteTarget && !preview && (
      <div className="fixed inset-0 z-50">
        <div
          aria-hidden="true"
          className="absolute inset-0 bg-black/60 backdrop-blur-sm"
          onMouseDown={(event) => {
            if (event.target === event.currentTarget && !deleteBusy) setDeleteTarget(null);
          }}
        />
        <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-4">
          <div
            ref={deleteDialogRef}
            role="alertdialog"
            aria-modal="true"
            aria-label={`Delete project ${deleteTarget.name ?? deleteTarget.id}`}
            className="pointer-events-auto w-full max-w-md rounded-2xl border border-border bg-canvas p-5 shadow-2xl"
          >
            <div className="flex items-start gap-3">
              <span className="grid size-8 shrink-0 place-items-center rounded-lg border border-danger/40 bg-danger/10 text-danger">
                <Icon name="trash" className="size-4" />
              </span>
              <div className="min-w-0 flex-1">
                <h2 className="truncate text-base font-semibold text-foreground">
                  Delete project “{deleteTarget.name ?? deleteTarget.id}”?
                </h2>
                {projectFolder(deleteTarget) && (
                  <p dir="ltr" className="bidi-isolate mt-0.5 truncate font-mono text-xs text-muted">
                    {projectFolder(deleteTarget)}
                  </p>
                )}
              </div>
            </div>
            {(() => {
              const counts = projectThreadCounts(deleteTarget, allProjects, sessions);
              return (
                <p className="mt-3 text-sm text-muted">
                  The project and its {sessions.length >= 100 ? "at least " : ""}
                  {counts.threads} thread{counts.threads === 1 ? "" : "s"}
                  {counts.subagents > 0 &&
                    ` (including ${counts.subagents} subagent thread${counts.subagents === 1 ? "" : "s"})`}{" "}
                  will be deleted. This cannot be undone. Files on disk are not touched — the
                  folder and everything in it stay exactly as they are. Saved permission
                  approvals for this project are removed with it.
                  {(deleteTarget as LocalProject).local === true && sessions.length >= 100
                    ? " Only the threads listed here can be removed for a local-only project, and the list shows the newest 100 sessions — older threads belonging to it may remain."
                    : ""}
                </p>
              );
            })()}
            {deleteError && (
              <p role="alert" className="mt-3 rounded-lg border border-danger/40 px-3 py-2 text-sm text-danger">
                {deleteError}
              </p>
            )}
            <div className="mt-5 flex justify-end gap-2">
              <button
                type="button"
                autoFocus
                disabled={deleteBusy}
                onClick={() => setDeleteTarget(null)}
                className="h-9 rounded-md border border-border px-3 text-sm text-foreground outline-none hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-40"
              >
                Cancel
              </button>
              <button
                type="button"
                disabled={deleteBusy}
                onClick={() => void confirmDeleteProject()}
                className="h-9 rounded-md bg-danger-fill px-3 text-sm font-medium text-white outline-none hover:opacity-90 focus-visible:ring-2 focus-visible:ring-accent disabled:cursor-wait disabled:opacity-60"
              >
                {deleteBusy ? "Deleting…" : "Delete project"}
              </button>
            </div>
          </div>
        </div>
      </div>
    )}
    </>
  );
}

function SidebarRailLink({ to, icon, label, large = false }: { to: string; icon: IconName; label: string; large?: boolean }) {
  return (
    <Link
      to={to as "/settings" | "/pull-requests" | "/usage" | "/factory"}
      title={label}
      aria-label={label}
      className={`grid place-items-center rounded-lg text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-accent ${large ? "size-10" : "size-9"}`}
    >
      <Icon name={icon} className={large ? "size-5" : "size-[18px]"} />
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
  "/bots",
  "/projects",
  "/usage",
  "/mcp",
  "/about",
  "/issues",
  "/pull-requests",
  "/factory",
]);

export function Topbar({
  breadcrumb,
  onToggleSidebar,
}: {
  breadcrumb: string;
  onOpenPalette?: () => void;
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
    </header>
  );
}

// ---------------------------------------------------------------------------
// Search dialog
// ---------------------------------------------------------------------------

/** Unified Search (Ctrl/Cmd+K); kept under the old name for the root layout. */
export { SearchDialog as CommandPalette } from "./SearchDialog";
