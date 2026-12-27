/**
 * Sidebar organization: which sections show, custom project sections,
 * sort and filter (the "Organize sidebar" menu in components/shell.tsx).
 *
 * Presentation only, persisted in localStorage: hiding a section or
 * deleting a custom section never deletes a project or thread, and the
 * Search dialog keeps finding everything. Recents are hidden by default
 * (projects lead the sidebar; threads live inside their project) and are
 * shown again from Organize sidebar → Show sections.
 *
 * Sort order itself lives in lib/prefs (`threadSort`, shared with
 * Settings) so the menu and Settings can never disagree; this module
 * owns the section/filter state plus the pure sort/filter/group logic.
 */
import { useCallback, useEffect, useRef, useState } from "react";

export const SIDEBAR_ORGANIZE_KEY = "rally.sidebar-organize.v1";
/** Fired on `window` after any save, so other surfaces stay in sync. */
export const SIDEBAR_ORGANIZE_EVENT = "rally:sidebar-organize";

export type SidebarSort = "recent" | "name";
/** Only states the sidebar data really carries: a running turn, or a
 *  session blocked on the user (pending permission). */
export type SidebarFilter = "all" | "running" | "needs-attention";

export interface SidebarSection {
  id: string;
  name: string;
}

export interface SidebarOrganizeState {
  /** The built-in Projects group (projects not in a custom section). */
  showProjects: boolean;
  /** Pinned + Recents + Hidden thread lists below the projects. */
  showRecents: boolean;
  /** Custom sections, in creation order. */
  sections: SidebarSection[];
  /** projectId → sectionId. Absent means the built-in Projects group. */
  assignments: Record<string, string>;
  /** Custom section ids hidden via Show sections. */
  hiddenSections: string[];
  filter: SidebarFilter;
}

export const DEFAULT_SIDEBAR_ORGANIZE: SidebarOrganizeState = {
  showProjects: true,
  // Owner direction (video reference): Pinned/Projects/Recents all visible.
  showRecents: true,
  sections: [],
  assignments: {},
  hiddenSections: [],
  filter: "all",
};

const FILTERS: readonly SidebarFilter[] = ["all", "running", "needs-attention"];
export const SECTION_NAME_MAX = 40;

function cleanSectionName(name: string): string {
  return name.trim().replace(/\s+/g, " ").slice(0, SECTION_NAME_MAX).trim();
}

/**
 * Validate an untrusted stored value. Unknown keys drop, wrong types fall
 * back to defaults, assignments/hidden ids pointing at sections that no
 * longer exist are discarded (their projects return to Projects), and
 * duplicate section ids/names keep only the first.
 */
export function parseSidebarOrganize(raw: unknown): SidebarOrganizeState {
  const source =
    raw !== null && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  const sections: SidebarSection[] = [];
  const seenIds = new Set<string>();
  const seenNames = new Set<string>();
  if (Array.isArray(source.sections)) {
    for (const entry of source.sections) {
      if (entry === null || typeof entry !== "object") continue;
      const { id, name } = entry as Record<string, unknown>;
      if (typeof id !== "string" || id.length === 0 || typeof name !== "string") continue;
      const cleaned = cleanSectionName(name);
      if (!cleaned || seenIds.has(id) || seenNames.has(cleaned.toLowerCase())) continue;
      seenIds.add(id);
      seenNames.add(cleaned.toLowerCase());
      sections.push({ id, name: cleaned });
    }
  }
  const assignments: Record<string, string> = {};
  if (source.assignments !== null && typeof source.assignments === "object") {
    for (const [projectId, sectionId] of Object.entries(
      source.assignments as Record<string, unknown>,
    )) {
      if (projectId && typeof sectionId === "string" && seenIds.has(sectionId)) {
        assignments[projectId] = sectionId;
      }
    }
  }
  const hiddenSections = Array.isArray(source.hiddenSections)
    ? [
        ...new Set(
          source.hiddenSections.filter(
            (id): id is string => typeof id === "string" && seenIds.has(id),
          ),
        ),
      ]
    : [];
  return {
    showProjects:
      typeof source.showProjects === "boolean"
        ? source.showProjects
        : DEFAULT_SIDEBAR_ORGANIZE.showProjects,
    showRecents:
      typeof source.showRecents === "boolean"
        ? source.showRecents
        : DEFAULT_SIDEBAR_ORGANIZE.showRecents,
    sections,
    assignments,
    hiddenSections,
    filter: FILTERS.includes(source.filter as SidebarFilter)
      ? (source.filter as SidebarFilter)
      : DEFAULT_SIDEBAR_ORGANIZE.filter,
  };
}

// ---------------------------------------------------------------------------
// Section operations (all pure; no-ops return the input state)
// ---------------------------------------------------------------------------

/** Why a name cannot become a section, or null when it can. */
export function sectionNameError(
  state: SidebarOrganizeState,
  name: string,
  exceptSectionId?: string,
): string | null {
  const cleaned = cleanSectionName(name);
  if (!cleaned) return "Give the section a name.";
  const duplicate = state.sections.some(
    (section) =>
      section.id !== exceptSectionId &&
      section.name.toLowerCase() === cleaned.toLowerCase(),
  );
  return duplicate ? "A section with that name already exists." : null;
}

export function createSection(
  state: SidebarOrganizeState,
  name: string,
  id: string,
): SidebarOrganizeState {
  if (!id || state.sections.some((section) => section.id === id)) return state;
  if (sectionNameError(state, name)) return state;
  return {
    ...state,
    sections: [...state.sections, { id, name: cleanSectionName(name) }],
  };
}

export function renameSection(
  state: SidebarOrganizeState,
  sectionId: string,
  name: string,
): SidebarOrganizeState {
  if (sectionNameError(state, name, sectionId)) return state;
  if (!state.sections.some((section) => section.id === sectionId)) return state;
  return {
    ...state,
    sections: state.sections.map((section) =>
      section.id === sectionId ? { ...section, name: cleanSectionName(name) } : section,
    ),
  };
}

/**
 * Delete a custom section. Its projects return to the built-in Projects
 * group — projects and threads themselves are never touched.
 */
export function deleteSection(
  state: SidebarOrganizeState,
  sectionId: string,
): SidebarOrganizeState {
  if (!state.sections.some((section) => section.id === sectionId)) return state;
  const assignments = Object.fromEntries(
    Object.entries(state.assignments).filter(([, assigned]) => assigned !== sectionId),
  );
  return {
    ...state,
    sections: state.sections.filter((section) => section.id !== sectionId),
    assignments,
    hiddenSections: state.hiddenSections.filter((id) => id !== sectionId),
  };
}

/** Assign a project to a section, or back to Projects with `null`. */
export function moveProjectToSection(
  state: SidebarOrganizeState,
  projectId: string,
  sectionId: string | null,
): SidebarOrganizeState {
  if (sectionId !== null && !state.sections.some((section) => section.id === sectionId)) {
    return state;
  }
  if ((state.assignments[projectId] ?? null) === sectionId) return state;
  const assignments = { ...state.assignments };
  if (sectionId === null) delete assignments[projectId];
  else assignments[projectId] = sectionId;
  return { ...state, assignments };
}

export function setShowProjects(
  state: SidebarOrganizeState,
  show: boolean,
): SidebarOrganizeState {
  return state.showProjects === show ? state : { ...state, showProjects: show };
}

export function setShowRecents(
  state: SidebarOrganizeState,
  show: boolean,
): SidebarOrganizeState {
  return state.showRecents === show ? state : { ...state, showRecents: show };
}

export function setSectionVisible(
  state: SidebarOrganizeState,
  sectionId: string,
  visible: boolean,
): SidebarOrganizeState {
  if (!state.sections.some((section) => section.id === sectionId)) return state;
  const hidden = state.hiddenSections.includes(sectionId);
  if (visible === !hidden) return state;
  return {
    ...state,
    hiddenSections: visible
      ? state.hiddenSections.filter((id) => id !== sectionId)
      : [...state.hiddenSections, sectionId],
  };
}

export function setSidebarFilter(
  state: SidebarOrganizeState,
  filter: SidebarFilter,
): SidebarOrganizeState {
  return state.filter === filter ? state : { ...state, filter };
}

export function isSectionVisible(state: SidebarOrganizeState, sectionId: string): boolean {
  return !state.hiddenSections.includes(sectionId);
}

/** Fresh section id; injectable in tests via createSection's `id` argument. */
export function newSectionId(): string {
  try {
    return `section-${crypto.randomUUID()}`;
  } catch {
    return `section-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  }
}

// ---------------------------------------------------------------------------
// Grouping, sorting, filtering
// ---------------------------------------------------------------------------

export interface ProjectLike {
  id: string;
  name?: string;
}

export interface SectionGroups<T extends ProjectLike> {
  /** Projects in the built-in Projects group, input order preserved. */
  unassigned: T[];
  /** sectionId → its projects, input order preserved. Every known
   *  section is present, even when empty, so it can still be managed. */
  bySection: Map<string, T[]>;
}

/** Split projects into Projects + custom sections. Assignments to a
 *  section that no longer exists fall back to Projects. */
export function groupProjectsBySection<T extends ProjectLike>(
  projects: readonly T[],
  state: SidebarOrganizeState,
): SectionGroups<T> {
  const bySection = new Map<string, T[]>(
    state.sections.map((section) => [section.id, []]),
  );
  const unassigned: T[] = [];
  for (const project of projects) {
    const sectionId = state.assignments[project.id];
    const bucket = sectionId ? bySection.get(sectionId) : undefined;
    if (bucket) bucket.push(project);
    else unassigned.push(project);
  }
  return { unassigned, bySection };
}

/**
 * Order projects for display: pinned first, archived last (both existing
 * sidebar rules), then the organize sort — most recent thread activity,
 * or name. Ties break deterministically so rows never jitter.
 */
export function sortProjects<T extends ProjectLike>(
  projects: readonly T[],
  sort: SidebarSort,
  activity: ReadonlyMap<string, number>,
  pinned: ReadonlySet<string> = new Set(),
  archived: ReadonlySet<string> = new Set(),
): T[] {
  const nameOf = (project: T) => project.name ?? project.id;
  return [...projects].sort((a, b) => {
    const pinnedDelta = Number(pinned.has(b.id)) - Number(pinned.has(a.id));
    if (pinnedDelta !== 0) return pinnedDelta;
    const archivedDelta = Number(archived.has(a.id)) - Number(archived.has(b.id));
    if (archivedDelta !== 0) return archivedDelta;
    if (sort === "name") {
      const byName = nameOf(a).localeCompare(nameOf(b), undefined, { sensitivity: "base" });
      if (byName !== 0) return byName;
    }
    const byActivity = (activity.get(b.id) ?? 0) - (activity.get(a.id) ?? 0);
    if (byActivity !== 0) return byActivity;
    return nameOf(a).localeCompare(nameOf(b), undefined, { sensitivity: "base" });
  });
}

export interface SidebarStatus {
  running: boolean;
  needsAttention: boolean;
}

/** Does a project/thread with this real status pass the filter? */
export function matchesSidebarFilter(status: SidebarStatus, filter: SidebarFilter): boolean {
  if (filter === "running") return status.running;
  if (filter === "needs-attention") return status.needsAttention;
  return true;
}

// ---------------------------------------------------------------------------
// Persistence + React hook
// ---------------------------------------------------------------------------

export interface SidebarOrganizeStorage {
  getItem: (key: string) => string | null;
  setItem: (key: string, value: string) => void;
}

function browserStorage(): SidebarOrganizeStorage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

export function loadSidebarOrganize(
  storage: SidebarOrganizeStorage | null = browserStorage(),
): SidebarOrganizeState {
  if (!storage) return { ...DEFAULT_SIDEBAR_ORGANIZE };
  try {
    const raw = storage.getItem(SIDEBAR_ORGANIZE_KEY);
    return parseSidebarOrganize(raw ? (JSON.parse(raw) as unknown) : null);
  } catch {
    return { ...DEFAULT_SIDEBAR_ORGANIZE };
  }
}

export function saveSidebarOrganize(
  state: SidebarOrganizeState,
  storage: SidebarOrganizeStorage | null = browserStorage(),
): void {
  if (storage) {
    try {
      storage.setItem(SIDEBAR_ORGANIZE_KEY, JSON.stringify(state));
    } catch {
      // Storage can be unavailable; the in-memory state still applies.
    }
  }
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(SIDEBAR_ORGANIZE_EVENT));
  }
}

/**
 * Live organize state: loads from localStorage, persists every update,
 * and re-reads when another surface/tab changes it.
 */
export function useSidebarOrganize(): [
  SidebarOrganizeState,
  (update: (state: SidebarOrganizeState) => SidebarOrganizeState) => void,
] {
  const [state, setState] = useState<SidebarOrganizeState>(() => loadSidebarOrganize());

  useEffect(() => {
    const reload = () => {
      if (browserStorage()) setState(loadSidebarOrganize());
    };
    const onStorage = (event: StorageEvent) => {
      if (event.key === SIDEBAR_ORGANIZE_KEY) reload();
    };
    window.addEventListener(SIDEBAR_ORGANIZE_EVENT, reload);
    window.addEventListener("storage", onStorage);
    return () => {
      window.removeEventListener(SIDEBAR_ORGANIZE_EVENT, reload);
      window.removeEventListener("storage", onStorage);
    };
  }, []);

  const latest = useRef(state);
  latest.current = state;
  const update = useCallback(
    (fn: (current: SidebarOrganizeState) => SidebarOrganizeState) => {
      // Persist outside a state updater: saving fires a window event
      // other hook instances listen to (same pattern as sessionPrefs).
      const next = fn(latest.current);
      if (next === latest.current) return;
      latest.current = next;
      setState(next);
      saveSidebarOrganize(next);
    },
    [],
  );

  return [state, update];
}
