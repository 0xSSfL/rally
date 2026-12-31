/**
 * Unified Search dialog (Ctrl/Cmd+K): one surface for threads, projects,
 * models and commands — replacing the old command-palette-only list.
 *
 * Scope buttons filter the search (Tab moves through the dialog normally;
 * it is never hijacked), a project filter
 * narrows threads, and a non-empty query ranks title-first across kinds
 * (see `scoreMatch` in lib/sessionPrefs). With an empty query the All tab
 * leads with recent threads. Hidden threads stay findable here — dimmed
 * and labelled — and opening one unhides it.
 */
import { useNavigate } from "@tanstack/react-router";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";

import {
  api,
  listPluginsOrThrow,
  listSkillsOrThrow,
  openProjectDialog,
  setActiveProjectId,
  type ModelInfo,
  type PluginInfo,
  type ProjectInfo,
  type SessionInfo,
  type SkillInfo,
} from "../lib/api";
import {
  pluginDisplayName,
  pluginSourceLabel,
  pluginStatus,
  skillAutoInvoke,
  skillSourceLabel,
} from "../lib/skillsPlugins";
import { applyFontSize, FONT_SIZES } from "../lib/fontSize";
import { formatRelativeTime, isTurnRunning } from "../lib/format";
import { rankMatches, toggleHidden, useSessionPrefs } from "../lib/sessionPrefs";
import { SETTINGS_SECTIONS } from "../lib/settings";
import { requestOpenThreadTile } from "../lib/threadTiles";
import { resolvedAppearanceMode, updateAppearance } from "../lib/appearance";
import { THEMES } from "../lib/theme";
import { Icon, type IconName } from "./icons";
import { requestNewThread } from "../lib/newThread";
import { ErrorState, Kbd, Select, Skeleton } from "./ui";
import { useFocusTrap } from "../lib/useFocusTrap";

type SearchTab = "all" | "threads" | "projects" | "models" | "commands";

const TABS: ReadonlyArray<{ id: SearchTab; label: string }> = [
  { id: "all", label: "All" },
  { id: "threads", label: "Threads" },
  { id: "projects", label: "Projects" },
  { id: "models", label: "Models" },
  { id: "commands", label: "Commands" },
];

type ResultKind = "thread" | "project" | "model" | "skill" | "plugin" | "command";

interface SearchResult {
  id: string;
  kind: ResultKind;
  label: string;
  /** Secondary searchable text (project, provider, path, group…). */
  secondary: string;
  icon: IconName;
  hint?: string;
  /** Section header shown in the empty-query layout. */
  section: string;
  dimmed?: boolean;
  badges?: string[];
  running?: boolean;
  /** Present on hidden threads: unhide without navigating. */
  unhide?: () => void;
  /** Thread results: Alt+Enter opens this session as a tile instead. */
  tileSessionId?: string;
  run: () => void;
}

const KIND_LABEL: Record<ResultKind, string> = {
  thread: "Thread",
  project: "Project",
  model: "Model",
  skill: "Skill",
  plugin: "Plugin",
  command: "Command",
};

const MAX_THREAD_RESULTS = 30;
const MAX_MODEL_RESULTS = 20;
const MAX_EXTENSION_RESULTS = 20;

export function SearchDialog({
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
  const [tab, setTab] = useState<SearchTab>("all");
  const [projectFilter, setProjectFilter] = useState<string>("");
  const [highlight, setHighlight] = useState(0);
  const [models, setModels] = useState<ModelInfo[] | null>(null);
  const [skills, setSkills] = useState<SkillInfo[] | null>(null);
  const [plugins, setPlugins] = useState<PluginInfo[] | null>(null);
  // Sources that failed to load, by name. A failed source must read as
  // "results may be incomplete" with Retry — never as "no matching…".
  const [sourceErrors, setSourceErrors] = useState<ReadonlySet<string>>(new Set());
  const [loadNonce, setLoadNonce] = useState(0);
  const dialogRef = useFocusTrap<HTMLDivElement>(open);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const [sessionPrefs, updateSessionPrefs] = useSessionPrefs();

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setTab("all");
    setProjectFilter("");
    setHighlight(0);
    const frame = requestAnimationFrame(() => inputRef.current?.focus());
    return () => cancelAnimationFrame(frame);
  }, [open ]);

  const markSource = (source: string, failed: boolean) =>
    setSourceErrors((previous) => {
      if (previous.has(source) === failed) return previous;
      const next = new Set(previous);
      if (failed) next.add(source);
      else next.delete(source);
      return next;
    });

  // Models load lazily on first open and are cached for the app session.
  // listModels degrades to [] when the server cannot answer, so load
  // through api(): a failure is an error state, not "no models".
  useEffect(() => {
    if (!open || models !== null) return;
    let cancelled = false;
    void api<unknown>("/model")
      .then((value) => {
        if (cancelled) return;
        setModels(Array.isArray(value) ? (value as ModelInfo[]) : []);
        markSource("models", false);
      })
      .catch(() => {
        if (!cancelled) markSource("models", true);
      });
    return () => {
      cancelled = true;
    };
    // loadNonce is the Retry trigger: after a failure models stays null,
    // so bumping it re-runs this loader.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, models, loadNonce]);

  // Skills/plugins refetch on every open: installing, disabling or
  // updating an extension (or restarting the server) must not leave
  // Ctrl+K indexing a stale set for the rest of the app session. The
  // previous rows stay visible while the refetch is in flight; the
  // throwing helpers keep a failed load distinct from "none installed".
  // Opening one lands on its Settings section, where it can be managed.
  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    void listSkillsOrThrow()
      .then((loaded) => {
        if (cancelled) return;
        setSkills(loaded);
        markSource("skills", false);
      })
      .catch(() => {
        if (!cancelled) markSource("skills", true);
      });
    void listPluginsOrThrow()
      .then((loaded) => {
        if (cancelled) return;
        setPlugins(loaded);
        markSource("plugins", false);
      })
      .catch(() => {
        if (!cancelled) markSource("plugins", true);
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, loadNonce]);

  const retrySources = () => {
    setSourceErrors(new Set());
    setLoadNonce((value) => value + 1);
    onRefresh();
    inputRef.current?.focus();
  };

  const projectNameById = useMemo(
    () => new Map(projects.map((project) => [project.id, project.name ?? project.id])),
    [projects],
  );
  const sessionTitleById = useMemo(
    () =>
      new Map(
        sessions.map((session) => [session.id, session.title?.trim() || "Untitled thread"]),
      ),
    [sessions],
  );

  const threadResults = useMemo<SearchResult[]>(() => {
    const filterProject = projectFilter
      ? projects.find((project) => project.id === projectFilter)
      : undefined;
    const inProject = (session: SessionInfo): boolean => {
      if (!filterProject) return true;
      if (session.projectID === filterProject.id) return true;
      const root = (filterProject.worktree ?? filterProject.canonical)?.replace(/[\\/]+$/, "");
      const directory = session.location?.directory;
      return Boolean(root && directory && (directory === root || directory.startsWith(`${root}/`)));
    };
    return sessions.filter(inProject).map((session) => {
      const hidden = sessionPrefs.hidden.has(session.id);
      const pinned = sessionPrefs.pinned.has(session.id);
      const projectName = session.projectID ? projectNameById.get(session.projectID) : undefined;
      const parentTitle = session.parentID ? sessionTitleById.get(session.parentID) : undefined;
      const badges = [
        ...(hidden ? ["archived"] : []),
        ...(pinned ? ["pinned"] : []),
        ...(session.parentID ? ["subagent"] : []),
      ];
      return {
        id: `thread-${session.id}`,
        kind: "thread" as const,
        label: session.title?.trim() || "Untitled thread",
        secondary: [projectName, parentTitle, session.agent].filter(Boolean).join(" "),
        icon: "chat" as const,
        hint: [projectName, formatRelativeTime(session.time?.updated ?? 0)]
          .filter(Boolean)
          .join(" · "),
        section: "Recent threads",
        dimmed: hidden,
        badges,
        running: isTurnRunning(session.time),
        tileSessionId: session.id,
        unhide: hidden
          ? () => updateSessionPrefs((prefs) => toggleHidden(prefs, session.id))
          : undefined,
        run: () => {
          // Opening a hidden thread from search unhides it, so it is back
          // in Recent where the user now expects it.
          if (hidden) updateSessionPrefs((prefs) => toggleHidden(prefs, session.id));
          void navigate({ to: "/thread/$id", params: { id: session.id } });
        },
      };
    });
  }, [sessions, projects, projectFilter, projectNameById, sessionTitleById, sessionPrefs, updateSessionPrefs, navigate]);

  const projectResults = useMemo<SearchResult[]>(
    () =>
      projects.map((project) => ({
        id: `project-${project.id}`,
        kind: "project" as const,
        label: project.name ?? project.worktree ?? project.id,
        secondary: project.worktree ?? project.canonical ?? "",
        icon: "folder" as const,
        hint: "open project",
        section: "Projects",
        run: () => {
          setActiveProjectId(project.id, project.worktree ?? project.canonical);
          void navigate({ to: "/" });
        },
      })),
    [projects, navigate],
  );

  const modelResults = useMemo<SearchResult[]>(
    () =>
      (models ?? []).map((model) => ({
        id: `model-${model.providerID ?? ""}/${model.id}`,
        kind: "model" as const,
        label: model.name ?? model.modelID ?? model.id,
        secondary: [model.providerID, model.modelID, model.id].filter(Boolean).join(" "),
        icon: "cube" as const,
        hint: model.providerID,
        section: "Models",
        run: () => void navigate({ to: "/settings/$section", params: { section: "models" } }),
      })),
    [models, navigate],
  );

  const skillResults = useMemo<SearchResult[]>(
    () =>
      (skills ?? []).map((skill) => ({
        id: `skill-${skill.id ?? skill.name}`,
        kind: "skill" as const,
        label: skill.name,
        secondary: [skill.id, skill.description, skill.path, skillSourceLabel(skill)]
          .filter(Boolean)
          .join(" "),
        icon: "spark" as const,
        hint: skillAutoInvoke(skill) ? "auto-invoke · Settings → Skills" : "manual · Settings → Skills",
        section: "Skills",
        run: () => void navigate({ to: "/settings/$section", params: { section: "skills" } }),
      })),
    [skills, navigate],
  );

  const pluginResults = useMemo<SearchResult[]>(
    () =>
      (plugins ?? []).map((plugin) => {
        const status = pluginStatus(plugin).status;
        return {
          id: `plugin-${plugin.id ?? plugin.source.target ?? plugin.source.path ?? pluginDisplayName(plugin)}`,
          kind: "plugin" as const,
          label: pluginDisplayName(plugin),
          secondary: [
            plugin.id,
            plugin.description,
            pluginSourceLabel(plugin),
            plugin.source.target,
            plugin.source.path,
            status,
          ]
            .filter(Boolean)
            .join(" "),
          icon: "plug" as const,
          hint: `${status} · Settings → Plugins`,
          section: "Plugins",
          badges: status === "failed" ? ["failed"] : undefined,
          run: () => void navigate({ to: "/settings/$section", params: { section: "plugins" } }),
        };
      }),
    [plugins, navigate],
  );

  const commandResults = useMemo<SearchResult[]>(() => {
    const command = (
      id: string,
      label: string,
      section: string,
      icon: IconName,
      run: () => void,
    ): SearchResult => ({
      id,
      kind: "command",
      label,
      secondary: section,
      icon,
      section,
      run,
    });
    const list: SearchResult[] = [
      command("new-thread", "New thread", "Quick actions", "plus", () => { requestNewThread(); void navigate({ to: "/" }); }),
      command("create-project", "Create project", "Quick actions", "folder", () => openProjectDialog("create")),
      command("scheduled", "Scheduled", "Quick actions", "calendar", () => void navigate({ to: "/settings/$section", params: { section: "scheduler" } })),
      command("plugins", "Plugins", "Quick actions", "plug", () => void navigate({ to: "/settings/$section", params: { section: "plugins" } })),
      command("view-conversation", "Conversation", "Views", "chat", () => void navigate({ to: "/" })),
      command("view-usage", "Usage", "Views", "chart", () => void navigate({ to: "/usage" })),
      command("view-pulls", "Branches & threads", "Views", "branch", () => void navigate({ to: "/pull-requests" })),
      command("view-issues", "Working tree", "Views", "info", () => void navigate({ to: "/issues" })),
      command("view-agents", "Agents", "Views", "bot", () => void navigate({ to: "/agents" })),
      command("view-mcp", "MCP", "Views", "plug", () => void navigate({ to: "/mcp" })),
      command("view-projects", "Projects", "Views", "folder", () => void navigate({ to: "/projects" })),
      command("view-factory", "Factory", "Views", "layers", () => void navigate({ to: "/factory" })),
      command("view-about", "About", "Views", "info", () => void navigate({ to: "/settings/$section", params: { section: "about" } })),
      command("refresh", "Refresh threads", "Actions", "refresh", () => onRefresh()),
      command("theme", "Toggle theme", "Actions", "sun", () =>
        updateAppearance({ mode: resolvedAppearanceMode() === "dark" ? "light" : "dark" }),
      ),
      command("settings", "Open settings", "Actions", "settings", () => void navigate({ to: "/settings" })),
    ];
    for (const section of SETTINGS_SECTIONS) {
      list.push(
        command(`settings-${section.slug}`, section.label, "Settings", section.icon, () =>
          void navigate({ to: "/settings/$section", params: { section: section.slug } }),
        ),
      );
    }
    list.push(
      command("keyboard-shortcuts", "Show keyboard shortcuts", "Settings", "command", () =>
        void navigate({ to: "/settings/$section", params: { section: "keybindings" } }),
      ),
    );
    for (const theme of THEMES) {
      list.push(
        command(
          `theme-${theme}`,
          theme.charAt(0).toUpperCase() + theme.slice(1),
          "Change theme",
          theme === "dark" ? "moon" : "sun",
          () => updateAppearance({ mode: theme }),
        ),
      );
    }
    for (const size of FONT_SIZES) {
      list.push(
        command(`font-size-${size.value}`, `App zoom: ${size.label}`, "Change app zoom", "sliders", () =>
          applyFontSize(size.value),
        ),
      );
    }
    return list;
  }, [navigate, onRefresh]);

  const { results, truncated } = useMemo(() => {
    const byKind: Record<ResultKind, SearchResult[]> = {
      thread: threadResults,
      project: projectResults,
      model: modelResults,
      skill: skillResults,
      plugin: pluginResults,
      command: commandResults,
    };
    // Skills/plugins have no tab of their own: they ride All + Commands,
    // which is where "manage X" actions already live.
    const kinds: ResultKind[] =
      tab === "all"
        ? ["thread", "project", "model", "skill", "plugin", "command"]
        : tab === "threads"
          ? ["thread"]
          : tab === "projects"
            ? ["project"]
            : tab === "models"
              ? ["model"]
              : ["skill", "plugin", "command"];
    const needle = query.trim();

    if (!needle) {
      // Empty query: recent threads first (top-level, newest first), then
      // the other kinds in their sections.
      const recent = [...threadResults]
        .filter((result) => !result.badges?.includes("subagent"))
        .sort((a, b) => {
          const aSession = sessions.find((s) => `thread-${s.id}` === a.id);
          const bSession = sessions.find((s) => `thread-${s.id}` === b.id);
          return (bSession?.time?.updated ?? 0) - (aSession?.time?.updated ?? 0);
        })
        .slice(0, 8);
      const sections: SearchResult[] = [];
      // Quick actions lead the empty palette; they are not duplicated
      // again in the Commands section below.
      if (tab === "all") {
        sections.push(
          ...commandResults.filter((result) => result.section === "Quick actions"),
        );
      }
      for (const kind of kinds) {
        if (kind === "thread") sections.push(...recent);
        else if (kind === "model") sections.push(...modelResults.slice(0, 5));
        else if (kind === "skill") sections.push(...skillResults.slice(0, 5));
        else if (kind === "plugin") sections.push(...pluginResults.slice(0, 5));
        else if (kind === "command") sections.push(...byKind[kind].filter((result) => tab !== "all" || result.section !== "Quick actions"));
        else sections.push(...byKind[kind]);
      }
      return { results: sections, truncated: 0 };
    }

    // Non-empty query: one title-first ranked list across the tab's kinds.
    const pool = kinds.flatMap((kind) => byKind[kind]);
    const ranked = rankMatches(pool, needle, (r) => r.label, (r) => r.secondary);
    const capped: SearchResult[] = [];
    let threads = 0;
    let modelCount = 0;
    let extensionCount = 0;
    for (const result of ranked) {
      if (result.kind === "thread" && ++threads > MAX_THREAD_RESULTS) continue;
      if (result.kind === "model" && ++modelCount > MAX_MODEL_RESULTS) continue;
      if (
        (result.kind === "skill" || result.kind === "plugin") &&
        ++extensionCount > MAX_EXTENSION_RESULTS
      )
        continue;
      capped.push(result);
    }
    return { results: capped, truncated: ranked.length - capped.length };
  }, [tab, query, threadResults, projectResults, modelResults, skillResults, pluginResults, commandResults, sessions]);

  useEffect(() => {
    setHighlight((value) => Math.min(value, Math.max(results.length - 1, 0)));
  }, [results.length]);

  useEffect(() => {
    listRef.current
      ?.querySelector(`[data-search-index="${highlight}"]`)
      ?.scrollIntoView({ block: "nearest" });
  }, [highlight]);

  if (!open) return null;

  const execute = (result: SearchResult | undefined, inTile = false) => {
    if (!result) return;
    onClose();
    // Alt+Enter / Alt+click on a thread opens it as a tile beside the
    // main thread (root layout owns the tiling); plain Enter navigates.
    if (inTile && result.tileSessionId) requestOpenThreadTile(result.tileSessionId);
    else result.run();
  };

  const onKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      onClose();
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      setHighlight((value) => (results.length === 0 ? 0 : (value + 1) % results.length));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setHighlight((value) =>
        results.length === 0 ? 0 : (value - 1 + results.length) % results.length,
      );
    } else if (event.key === "Enter") {
      event.preventDefault();
      execute(results[highlight], event.altKey);
    }
    // Tab is deliberately not handled: it moves to the scope buttons,
    // project filter and row actions, trapped inside the dialog.
  };

  const showSections = !query.trim();
  const failedSources = [...sourceErrors];
  const sourcesLoading =
    (models === null && !sourceErrors.has("models")) ||
    (skills === null && !sourceErrors.has("skills")) ||
    (plugins === null && !sourceErrors.has("plugins"));
  // Group consecutive results under their section for role="group"
  // labelling; a ranked (queried) list is one flat group.
  const groups: Array<{
    section: string;
    entries: Array<{ result: SearchResult; index: number }>;
  }> = [];
  results.forEach((result, index) => {
    const section = showSections ? result.section : "";
    const last = groups[groups.length - 1];
    if (last && last.section === section) last.entries.push({ result, index });
    else groups.push({ section, entries: [{ result, index }] });
  });

  const renderRow = (result: SearchResult, index: number) => (
    <div
      key={result.id}
      onMouseMove={() => setHighlight(index)}
      className={`flex w-full items-center gap-2 rounded-md pe-1.5 ${
        index === highlight ? "bg-canvas" : ""
      }`}
    >
      {/* The option itself contains no interactive elements; Unarchive is
          a sibling button, reachable by Tab, not nested in the option. */}
      <div
        id={`search-result-${index}`}
        data-search-index={index}
        role="option"
        aria-selected={index === highlight}
        aria-label={result.dimmed ? `${result.label} (archived)` : undefined}
        onClick={(event) => execute(result, event.altKey)}
        className="flex min-h-9 min-w-0 flex-1 cursor-pointer items-center gap-2.5 px-2.5 text-start text-sm"
      >
        <Icon name={result.icon} className="size-4 shrink-0 text-muted" />
        <span
          className={`min-w-0 flex-1 truncate ${result.dimmed ? "text-muted" : "text-foreground"}`}
          title={result.label}
        >
          {result.label}
        </span>
        {result.badges?.map((badge) => (
          <span
            key={badge}
            className="shrink-0 rounded border border-border px-1 text-11 uppercase tracking-wide text-muted"
          >
            {badge}
          </span>
        ))}
        {result.running && (
          <span
            role="img"
            aria-label="Running"
            title="Running"
            className="size-1.5 shrink-0 animate-pulse rounded-full bg-accent motion-reduce:animate-none"
          />
        )}
        {!showSections && (
          <span className="shrink-0 text-11 uppercase tracking-wide text-muted">
            {KIND_LABEL[result.kind]}
          </span>
        )}
        {result.hint && (
          <span className="max-w-40 shrink-0 truncate text-11 text-muted">{result.hint}</span>
        )}
      </div>
      {result.unhide && (
        <button
          type="button"
          aria-label={`Unarchive ${result.label}`}
          onClick={() => result.unhide?.()}
          className="shrink-0 rounded border border-border px-1.5 py-0.5 text-11 text-muted outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
        >
          Unarchive
        </button>
      )}
    </div>
  );

  return (
    <div
      className="fixed inset-0 z-modal flex items-start justify-center bg-black/60 pt-[10vh]"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label="Search"
        tabIndex={-1}
        className="w-full max-w-xl overflow-hidden rounded-xl border border-border bg-surface shadow-2xl outline-none"
      >
        <div className="flex items-center gap-2 border-b border-border px-3 focus-within:ring-2 focus-within:ring-inset focus-within:ring-accent">
          <Icon name="search" className="size-4 shrink-0 text-muted" />
          <input
            ref={inputRef}
            value={query}
            onChange={(event) => {
              setQuery(event.currentTarget.value);
              setHighlight(0);
            }}
            onKeyDown={onKeyDown}
            placeholder="Search threads, projects, models, commands"
            role="combobox"
            aria-label="Search threads, projects, models, skills, plugins, or commands"
            aria-expanded={results.length > 0}
            aria-controls="search-results"
            aria-autocomplete="list"
            aria-activedescendant={results[highlight] ? `search-result-${highlight}` : undefined}
            className="h-11 min-w-0 flex-1 bg-transparent text-sm text-foreground outline-none placeholder:text-muted"
          />
          <Kbd>esc</Kbd>
        </div>

        <div className="flex items-center gap-1 border-b border-border px-2 py-1.5">
          <div role="group" aria-label="Search scope" className="flex items-center gap-1">
            {TABS.map((entry) => (
              <button
                key={entry.id}
                type="button"
                aria-pressed={tab === entry.id}
                onClick={() => {
                  setTab(entry.id);
                  setHighlight(0);
                  inputRef.current?.focus();
                }}
                className={`rounded-md px-2 py-1 text-xs outline-none focus-visible:ring-2 focus-visible:ring-accent ${
                  tab === entry.id
                    ? "bg-canvas font-medium text-foreground"
                    : "text-muted hover:text-foreground"
                }`}
              >
                {entry.label}
              </button>
            ))}
          </div>
          {(tab === "all" || tab === "threads") && projects.length > 0 && (
            <Select
              value={projectFilter}
              onChange={(event) => {
                setProjectFilter(event.currentTarget.value);
                setHighlight(0);
                inputRef.current?.focus();
              }}
              aria-label="Filter threads by project"
              className="ms-auto min-w-0 max-w-44 truncate"
            >
              <option value="">All projects</option>
              {projects.map((project) => (
                <option key={project.id} value={project.id}>
                  {project.name ?? project.id}
                </option>
              ))}
            </Select>
          )}
        </div>

        {failedSources.length > 0 && (
          <div className="border-b border-border px-2 py-2">
            <ErrorState
              compact
              title={`Could not load ${failedSources.join(", ")} — results may be incomplete.`}
              onRetry={retrySources}
            />
          </div>
        )}

        <div ref={listRef} className="max-h-[52vh] overflow-y-auto p-1" aria-busy={sourcesLoading}>
          <div id="search-results" role="listbox" aria-label="Search results">
            {groups.map((group) =>
              showSections ? (
                <div key={`${group.section}-${group.entries[0]?.index ?? 0}`} role="group" aria-label={group.section}>
                  <div
                    aria-hidden="true"
                    className="px-2.5 pt-3 pb-1 text-11 font-medium uppercase tracking-wide text-muted"
                  >
                    {group.section}
                  </div>
                  {group.entries.map(({ result, index }) => renderRow(result, index))}
                </div>
              ) : (
                group.entries.map(({ result, index }) => renderRow(result, index))
              ),
            )}
          </div>
          {results.length === 0 &&
            (sourcesLoading ? (
              <div className="space-y-1 px-1.5 py-2">
                <span role="status" className="sr-only">Loading search results…</span>
                {[0, 1, 2, 3].map((row) => (
                  <div key={row} className="flex min-h-9 items-center gap-2.5 px-1">
                    <Skeleton className="size-4 shrink-0" />
                    <Skeleton className="h-3.5 w-56 max-w-full" />
                    <Skeleton className="ms-auto h-3 w-16 shrink-0" />
                  </div>
                ))}
              </div>
            ) : (
              <p className="py-10 text-center text-sm text-muted">
                {failedSources.length > 0
                  ? "Some sources could not load, so matching results may be missing."
                  : tab === "models" && models?.length === 0
                    ? "No models reported by the server."
                    : "No matching threads, projects, models, skills, plugins, or commands."}
              </p>
            ))}
          {truncated > 0 && (
            <p className="px-2.5 py-2 text-center text-11 text-muted">
              {truncated} more — keep typing to narrow down.
            </p>
          )}
        </div>

        <div className="flex items-center gap-3 border-t border-border px-3 py-1.5 text-11 text-muted">
          <span>↑↓ navigate</span>
          <span>↵ open</span>
          <span>Alt+↵ open thread in tile</span>
        </div>
      </div>
    </div>
  );
}
