/** App chrome: the left thread sidebar, the top breadcrumb row and the command palette. */
import { Link, useLocation, useNavigate } from "@tanstack/react-router";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from "react";

import {
  getActiveProjectId,
  listLocalProjects,
  openProjectDialog,
  setActiveProjectId,
  type LocalProject,
  type ProjectInfo,
  type SessionInfo,
} from "../lib/api";
import { applyFontSize, FONT_SIZES } from "../lib/fontSize";
import { copyText } from "../lib/clipboard";
import { formatChord, KEYMAP } from "../lib/keymap";
import { applyTheme, cycleTheme, THEMES } from "../lib/theme";
import { SETTINGS_SECTIONS } from "../lib/settings";
import AddProjectDialog, { useProjectDialogRequest, useProjectsChanged } from "./AddProjectDialog";
import { Icon, RallyLogo, type IconName } from "./icons";
import NewTaskDialog, { openNewTaskDialog, useNewTaskDialogRequest } from "./NewTaskDialog";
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
  const [showArchived, setShowArchived] = useState(false);
  const [pinned, setPinned] = useState<Set<string>>(() => readIdSet(PINNED_KEY));
  const [archived, setArchived] = useState<Set<string>>(() => readIdSet(ARCHIVED_KEY));
  const toggleProject = (id: string) => {
    setActiveProjectId(id);
    setExpanded((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };
  const { request, dismiss } = useProjectDialogRequest();
  const newTask = useNewTaskDialogRequest();
  const [localProjects, setLocalProjects] = useState<LocalProject[]>(() => listLocalProjects());
  const [activeId, setActiveId] = useState<string | null>(() => getActiveProjectId());
  useProjectsChanged(() => {
    setLocalProjects(listLocalProjects());
    setActiveId(getActiveProjectId());
  });

  // Show locally-added projects alongside the ones detected by the server,
  // de-duplicated by folder path so the same workspace appears only once.
  const allProjects = useMemo(() => {
    const byPath = new Map<string, ProjectInfo>();
    for (const project of [...projects, ...localProjects]) {
      const key = (project.worktree ?? project.id).replace(/[\\/]+$/, "").toLowerCase();
      if (!byPath.has(key)) byPath.set(key, project);
    }
    return [...byPath.values()];
  }, [projects, localProjects]);

  // Chat threads per project, newest first. A session names its project when the
  // server knows it; older rows only carry the folder, so they fall back to the
  // project whose worktree contains that directory.
  const chatsByProject = useMemo(() => {
    const map = new Map<string, SessionInfo[]>();
    const sorted = [...sessions].sort(
      (a, b) => (b.time?.updated ?? 0) - (a.time?.updated ?? 0),
    );
    for (const session of sorted) {
      const directory = session.location?.directory;
      const owner = session.projectID
        ? allProjects.find((project) => project.id === session.projectID)
        : allProjects.find((project) => {
            const root = project.worktree?.replace(/[\\/]+$/, "");
            return Boolean(
              root && directory && (directory === root || directory.startsWith(`${root}/`)),
            );
          });
      if (!owner) continue;
      const chats = map.get(owner.id) ?? [];
      if (chats.length < 20) chats.push(session);
      map.set(owner.id, chats);
    }
    return map;
  }, [sessions, allProjects]);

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
              {label} <span className="text-sidebar-muted-foreground/70">{items.length}</span>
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
                    onClick={() => toggleProject(project.id)}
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
                      chats.map((chat) => (
                        <Link
                          key={chat.id}
                          to="/thread/$id"
                          params={{ id: chat.id }}
                          title={chat.title ?? chat.id}
                          className={`flex min-h-7 items-center gap-1.5 rounded-md px-2 text-xs outline-none hover:bg-sidebar-row-hover ${
                            openThread === chat.id
                              ? "bg-accent/15 text-foreground"
                              : "text-sidebar-foreground/90"
                          }`}
                        >
                          <Icon name="chat" className="size-3 shrink-0 opacity-70" />
                          <span className="min-w-0 flex-1 truncate">
                            {chat.title?.trim() || "Untitled chat"}
                          </span>
                        </Link>
                      ))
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
      className={`flex shrink-0 flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground transition-[width] duration-100 ${
        collapsed ? "w-14" : "w-60"
      }`}
    >
      <div className={`flex h-12 shrink-0 items-center border-b border-sidebar-border ${collapsed ? "justify-center" : "px-3"}`}>
        <Link to="/" aria-label="Rally" className="flex items-center gap-2 text-sidebar-foreground outline-none">
          <RallyLogo className="size-5 shrink-0" />
        </Link>
      </div>

      <div className={`mt-3 flex shrink-0 items-center gap-1 ${collapsed ? "justify-center px-1" : "mx-2"}`}>
        {!collapsed ? (
          <>
            <button type="button" title="Filter" aria-label="Filter" className="grid size-8 shrink-0 place-items-center rounded-md text-sidebar-muted-foreground hover:bg-sidebar-row-hover hover:text-sidebar-foreground">
              <Icon name="sliders" className="size-4" />
            </button>
            <button
              type="button"
              onClick={() => openProjectDialog("open")}
              title="Add project"
              aria-label="Add project"
              className="grid size-8 shrink-0 place-items-center rounded-md text-sidebar-muted-foreground hover:bg-sidebar-row-hover hover:text-sidebar-foreground"
            >
              <Icon name="plus" className="size-4" />
            </button>
            <Link to="/" title="Compose" aria-label="Compose" className="grid size-8 shrink-0 place-items-center rounded-md text-sidebar-muted-foreground hover:bg-sidebar-row-hover hover:text-sidebar-foreground">
              <Icon name="chat" className="size-4" />
            </Link>
          </>
        ) : (
          <button
            type="button"
            onClick={() => openProjectDialog("open")}
            title="Add project"
            aria-label="Add project"
            className="grid size-8 shrink-0 place-items-center rounded-md text-sidebar-muted-foreground hover:bg-sidebar-row-hover hover:text-sidebar-foreground"
          >
            <Icon name="plus" className="size-4" />
          </button>
        )}
      </div>

      {!collapsed && (
        <div className="mx-2 mt-3 flex shrink-0 flex-col gap-1.5">
          <button
            type="button"
            onClick={() => openNewTaskDialog()}
            className="inline-flex h-8 w-full items-center justify-start gap-2 whitespace-nowrap rounded-lg bg-accent px-2.5 text-sm font-medium text-onaccent outline-none hover:opacity-90"
          >
            <Icon name="plus" className="size-3.5" />
            New task
          </button>
          <button
            type="button"
            onClick={() => openNewTaskDialog()}
            className="inline-flex h-8 w-full items-center justify-start gap-2 whitespace-nowrap rounded-lg border border-border px-2.5 text-sm font-medium text-foreground outline-none hover:bg-surface"
          >
            <Icon name="chat" className="size-3.5" />
            New chat
          </button>
        </div>
      )}

      <div className="mt-4 min-h-0 flex-1 overflow-y-auto px-2 pb-2">
        {loading && allProjects.length === 0 ? (
          !collapsed && <p className="px-2 py-2 text-sm text-muted">Loading projects…</p>
        ) : allProjects.length === 0 ? (
          !collapsed && (
            <div className="flex items-center justify-between px-2 py-2">
              <span className="text-sm text-muted">No projects yet.</span>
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
        <button
          type="button"
          onClick={() => openNewTaskDialog()}
          title="New task"
          aria-label="New task"
          className={`grid size-8 place-items-center rounded-full bg-accent text-onaccent outline-none hover:opacity-90 ${collapsed ? "" : "ml-auto"}`}
        >
          <Icon name="plus" className="size-4" />
        </button>
      </div>
    </aside>
    <AddProjectDialog request={request} onClose={dismiss} />
    {newTask.open && <NewTaskDialog onClose={newTask.dismiss} />}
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

export function Topbar({
  breadcrumb,
  onToggleSidebar,
}: {
  breadcrumb: string;
  /** Kept in the API for the keyboard-only palette; the button was removed. */
  onOpenPalette: () => void;
  onToggleSidebar: () => void;
}) {
  return (
    <header className="flex h-12 shrink-0 items-center gap-3 border-b border-border bg-canvas px-4">
      <button
        type="button"
        onClick={onToggleSidebar}
        aria-label="Toggle main sidebar"
        title={`Toggle main sidebar (${formatChord("mod+b")})`}
        className="grid size-7 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground"
      >
        <Icon name="panelLeft" className="size-4" />
      </button>
      <nav aria-label="Breadcrumb" className="min-w-0 truncate text-sm text-muted">
        {breadcrumb}
      </nav>
    </header>
  );
}

// ---------------------------------------------------------------------------
// Command palette
// ---------------------------------------------------------------------------

interface PaletteCommand {
  id: string;
  label: string;
  group: string;
  icon: IconName;
  hint?: string;
  run: () => void;
}

const GROUP_ORDER = [
  "Suggestions",
  "Views",
  "Actions",
  "Threads",
  "Projects",
  "Settings",
  "Change theme",
  "Change font size",
] as const;

/** A command's chord hint, when the keymap registers one for it. */
function chordHint(id: string): string | undefined {
  const binding = KEYMAP.find((entry) => entry.id === id);
  return binding ? formatChord(binding.chord) : undefined;
}

export function CommandPalette({
  open,
  onClose,
  sessions,
  projects,
  onRefresh,
}: {
  open: boolean;
  onClose: () => void;
  sessions: SessionInfo[];
  projects: ProjectInfo[];
  onRefresh: () => void;
}) {
  const navigate = useNavigate();
  const [query, setQuery] = useState("");
  const [highlight, setHighlight] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setHighlight(0);
    const frame = requestAnimationFrame(() => inputRef.current?.focus());
    return () => cancelAnimationFrame(frame);
  }, [open]);

  const commands = useMemo<PaletteCommand[]>(() => {
    const list: PaletteCommand[] = [
      { id: "new-task", label: "New task", group: "Suggestions", icon: "plus", hint: "create session", run: () => openNewTaskDialog() },
      { id: "new-chat", label: "New chat", group: "Suggestions", icon: "chat", run: () => openNewTaskDialog() },
      { id: "search", label: "Search", group: "Suggestions", icon: "search", hint: chordHint("command-palette"), run: () => inputRef.current?.focus() },

      { id: "view-conversation", label: "Conversation", group: "Views", icon: "chat", run: () => navigate({ to: "/" }) },
      { id: "view-usage", label: "Usage", group: "Views", icon: "chart", run: () => navigate({ to: "/usage" }) },
      { id: "view-pulls", label: "Pull requests", group: "Views", icon: "pull", run: () => navigate({ to: "/pull-requests" }) },
      { id: "view-issues", label: "Issues", group: "Views", icon: "info", run: () => navigate({ to: "/issues" }) },
      { id: "view-models", label: "Models", group: "Views", icon: "cube", run: () => navigate({ to: "/models" }) },
      { id: "view-agents", label: "Agents", group: "Views", icon: "bot", run: () => navigate({ to: "/agents" }) },
      { id: "view-mcp", label: "MCP", group: "Views", icon: "plug", run: () => navigate({ to: "/mcp" }) },
      { id: "view-projects", label: "Projects", group: "Views", icon: "folder", run: () => navigate({ to: "/projects" }) },
      { id: "view-about", label: "About", group: "Views", icon: "info", run: () => navigate({ to: "/about" }) },

      {
        id: "refresh",
        label: "Refresh sessions",
        group: "Actions",
        icon: "refresh",
        run: () => {
          onRefresh();
          onClose();
        },
      },
      {
        id: "theme",
        label: "Toggle theme",
        group: "Actions",
        icon: "sun",
        run: () => {
          cycleTheme();
          onClose();
        },
      },
      {
        id: "settings",
        label: "Open settings",
        group: "Actions",
        icon: "settings",
        run: () => navigate({ to: "/settings" }),
      },
    ];

    for (const session of sessions) {
      list.push({
        id: `thread-${session.id}`,
        label: session.title?.trim() || "Untitled thread",
        group: "Threads",
        icon: "chat",
        run: () => {
          void navigate({ to: "/thread/$id", params: { id: session.id } });
          onClose();
        },
      });
    }

    for (const project of projects) {
      list.push({
        id: `project-${project.id}`,
        label: project.name ?? project.worktree ?? project.id,
        group: "Projects",
        icon: "folder",
        run: () => {
          void navigate({ to: "/projects" });
          onClose();
        },
      });
    }

    for (const section of SETTINGS_SECTIONS) {
      list.push({
        id: `settings-${section.slug}`,
        label: section.label,
        group: "Settings",
        icon: section.icon,
        run: () => {
          void navigate({ to: "/settings/$section", params: { section: section.slug } });
          onClose();
        },
      });
    }

    list.push({
      id: "keyboard-shortcuts",
      label: "Show keyboard shortcuts",
      group: "Settings",
      icon: "command",
      run: () => {
        void navigate({ to: "/settings/$section", params: { section: "keybindings" } });
      },
    });

    for (const theme of THEMES) {
      list.push({
        id: `theme-${theme}`,
        label: theme.charAt(0).toUpperCase() + theme.slice(1),
        group: "Change theme",
        icon: theme === "dark" ? "moon" : "sun",
        run: () => {
          applyTheme(theme);
          onClose();
        },
      });
    }

    for (const size of FONT_SIZES) {
      list.push({
        id: `font-size-${size.value}`,
        label: `App zoom: ${size.label}`,
        group: "Change app zoom",
        icon: "sliders",
        run: () => {
          applyFontSize(size.value);
          onClose();
        },
      });
    }

    return list;
  }, [navigate, onClose, onRefresh, projects, sessions]);

  const filtered = useMemo(() => {
    const needle = query.trim().toLowerCase();
    const matches = needle.length === 0
      ? commands
      : commands.filter(
          (command) =>
            command.label.toLowerCase().includes(needle) ||
            command.group.toLowerCase().includes(needle) ||
            (command.hint ?? "").toLowerCase().includes(needle),
        );
    return GROUP_ORDER.flatMap((group) => matches.filter((command) => command.group === group));
  }, [commands, query]);

  useEffect(() => {
    setHighlight((value) => Math.min(value, Math.max(filtered.length - 1, 0)));
  }, [filtered.length]);

  if (!open) return null;

  const execute = (command: PaletteCommand | undefined) => {
    if (!command) return;
    onClose();
    command.run();
  };

  const onKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      onClose();
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      setHighlight((value) => (filtered.length === 0 ? 0 : (value + 1) % filtered.length));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setHighlight((value) =>
        filtered.length === 0 ? 0 : (value - 1 + filtered.length) % filtered.length,
      );
    } else if (event.key === "Enter") {
      event.preventDefault();
      execute(filtered[highlight]);
    }
  };

  let lastGroup = "";

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/60 pt-[12vh]"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        className="w-full max-w-xl overflow-hidden rounded-xl border border-border bg-surface shadow-2xl"
      >
        <div className="flex items-center gap-2 border-b border-border px-3">
          <Icon name="search" className="size-4 shrink-0 text-muted" />
          <input
            ref={inputRef}
            value={query}
            onChange={(event) => {
              setQuery(event.currentTarget.value);
              setHighlight(0);
            }}
            onKeyDown={onKeyDown}
            placeholder="Search commands, projects, or threads"
            aria-label="Search commands"
            className="h-11 min-w-0 flex-1 bg-transparent text-sm text-foreground outline-none placeholder:text-muted"
          />
          <Kbd>esc</Kbd>
        </div>

        <div className="max-h-[52vh] overflow-y-auto p-1">
          {filtered.length === 0 ? (
            <div className="py-10 text-center text-sm text-muted">
              No matching commands, projects, or threads.
            </div>
          ) : (
            filtered.map((command, index) => {
              const showGroup = command.group !== lastGroup;
              lastGroup = command.group;
              return (
                <div key={command.id}>
                  {showGroup && (
                    <div className="px-2.5 pt-3 pb-1 text-11 font-medium uppercase tracking-wide text-muted">
                      {command.group}
                    </div>
                  )}
                  <button
                    type="button"
                    onMouseMove={() => setHighlight(index)}
                    onClick={() => execute(command)}
                    className={`flex h-9 w-full items-center gap-2.5 rounded-md px-2.5 text-left text-sm outline-none ${
                      index === highlight
                        ? "bg-canvas text-foreground"
                        : "text-muted hover:text-foreground"
                    }`}
                  >
                    <Icon name={command.icon} className="size-4 shrink-0" />
                    <span className="min-w-0 flex-1 truncate">{command.label}</span>
                    {command.hint && (
                      <span className="ml-auto text-11 text-muted">{command.hint}</span>
                    )}
                  </button>
                </div>
              );
            })
          )}
        </div>
      </div>
    </div>
  );
}
