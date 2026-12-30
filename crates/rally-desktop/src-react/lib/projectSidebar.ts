/**
 * Pure sidebar logic for archived projects and thread ownership.
 *
 * Archiving a project is a device-local presentation choice (localStorage),
 * never a server state. It used to be keyed by project id only, which broke
 * in the wild: de-duplication can change which row wins for a folder (a
 * legacy local entry vs the server row, a fresh `git init` folder later
 * gaining a remote), so the archived id stopped matching the visible row
 * and the project reappeared — while its threads kept showing in
 * Pinned/Recents and the "Show archived (n)" count included stale ids.
 *
 * The fix keys an archive by id **and** folder path, counts only projects
 * that actually exist, and hides an archived project's threads everywhere
 * the project itself is hidden. Ownership mirrors the backend's
 * `DELETE /api/rally/project/{id}`: the longest containing folder wins,
 * else the project id recorded on the session.
 */
import { projectPathKey, type ProjectInfo, type SessionInfo } from "./api";

/** Prefix for path keys inside the archived set, so they can never collide
 *  with a project id stored beside them. */
const PATH_KEY_PREFIX = "path:";

/** The folder a project row is keyed by, if it has one. */
export function projectFolder(project: ProjectInfo): string | undefined {
  return project.worktree ?? project.canonical;
}

/** Every key one project archives under: its id and its folder path. */
export function archivedKeysFor(project: ProjectInfo): string[] {
  const folder = projectFolder(project);
  return folder
    ? [project.id, `${PATH_KEY_PREFIX}${projectPathKey(folder)}`]
    : [project.id];
}

/** Is this project archived, by id or by folder? (Legacy sets hold ids only.) */
export function isProjectArchived(
  project: ProjectInfo,
  archived: ReadonlySet<string>,
): boolean {
  return archivedKeysFor(project).some((key) => archived.has(key));
}

/**
 * Archive or unarchive one project, storing/removing **both** keys so the
 * state survives the row's id changing under de-duplication.
 */
export function withProjectArchived(
  archived: ReadonlySet<string>,
  project: ProjectInfo,
  next: boolean,
): Set<string> {
  const result = new Set(archived);
  for (const key of archivedKeysFor(project)) {
    if (next) result.add(key);
    else result.delete(key);
  }
  return result;
}

/** The projects that are actually archived — the honest toggle count. */
export function archivedProjects(
  projects: readonly ProjectInfo[],
  archived: ReadonlySet<string>,
): ProjectInfo[] {
  return projects.filter((project) => isProjectArchived(project, archived));
}

/** Ids of the actually-archived projects (for sorting archived last). */
export function archivedProjectIds(
  projects: readonly ProjectInfo[],
  archived: ReadonlySet<string>,
): Set<string> {
  return new Set(archivedProjects(projects, archived).map((project) => project.id));
}

/** Separator-unified, trailing-separator-free path for containment checks. */
function normalizedPath(path: string): string {
  const unified = path.replace(/\\/g, "/");
  const trimmed = unified.replace(/\/+$/, "");
  return trimmed === "" && unified.startsWith("/") ? "/" : trimmed;
}

/** Does `root` contain `directory` (itself or a folder under it)? */
export function containsDirectory(root: string, directory: string): boolean {
  const normalizedRoot = normalizedPath(root);
  const normalizedDirectory = normalizedPath(directory);
  if (!normalizedRoot || !normalizedDirectory) return false;
  return (
    normalizedDirectory === normalizedRoot ||
    normalizedRoot === "/" ||
    normalizedDirectory.startsWith(`${normalizedRoot}/`)
  );
}

/**
 * Which project owns one session: the project whose folder most
 * specifically contains the session's directory, else the recorded
 * project id. Undefined when neither names a known project — such a
 * thread is never hidden by archiving, because it cannot be attributed.
 */
export function owningProject(
  session: Pick<SessionInfo, "projectID" | "location">,
  projects: readonly ProjectInfo[],
): ProjectInfo | undefined {
  const directory = session.location?.directory;
  const byDirectory = directory
    ? projects
        .filter((project) => {
          const folder = projectFolder(project);
          return Boolean(folder && containsDirectory(folder, directory));
        })
        .sort(
          (a, b) =>
            normalizedPath(projectFolder(b) ?? "").length -
            normalizedPath(projectFolder(a) ?? "").length,
        )[0]
    : undefined;
  return (
    byDirectory ??
    (session.projectID
      ? projects.find((project) => project.id === session.projectID)
      : undefined)
  );
}

/**
 * Drop the threads of archived projects (Pinned/Recents/Hidden lists and
 * their counts) unless archived projects are being shown.
 */
export function withoutArchivedProjectThreads<T extends SessionInfo>(
  sessions: readonly T[],
  projects: readonly ProjectInfo[],
  archived: ReadonlySet<string>,
  showArchived: boolean,
): T[] {
  if (showArchived) return [...sessions];
  const archivedIds = archivedProjectIds(projects, archived);
  if (archivedIds.size === 0) return [...sessions];
  return sessions.filter((session) => {
    const owner = owningProject(session, projects);
    return !owner || !archivedIds.has(owner.id);
  });
}

export interface ProjectThreadCounts {
  /** Root threads the project owns — what delete removes and counts. */
  threads: number;
  /** Subagent threads under those roots; they cascade with their parent. */
  subagents: number;
  /** Every session id that deleting the project would remove. */
  sessionIds: Set<string>;
  /** The root thread ids, for deleting them one by one (children cascade). */
  rootIds: string[];
}

/**
 * What deleting `project` would remove, from the sessions the GUI knows.
 * Roots are sessions whose parent is not in the list (orphan children
 * count, matching the backend); subagents are their listed descendants.
 */
export function projectThreadCounts(
  project: ProjectInfo,
  projects: readonly ProjectInfo[],
  sessions: readonly SessionInfo[],
): ProjectThreadCounts {
  const ids = new Set(sessions.map((session) => session.id));
  const roots = sessions.filter(
    (session) =>
      (!session.parentID || !ids.has(session.parentID)) &&
      owningProject(session, projects)?.id === project.id,
  );
  const childrenByParent = new Map<string, SessionInfo[]>();
  for (const session of sessions) {
    if (!session.parentID) continue;
    const siblings = childrenByParent.get(session.parentID) ?? [];
    siblings.push(session);
    childrenByParent.set(session.parentID, siblings);
  }
  const sessionIds = new Set<string>();
  const visit = (session: SessionInfo) => {
    if (sessionIds.has(session.id)) return;
    sessionIds.add(session.id);
    for (const child of childrenByParent.get(session.id) ?? []) visit(child);
  };
  for (const root of roots) visit(root);
  return {
    threads: roots.length,
    subagents: sessionIds.size - roots.length,
    sessionIds,
    rootIds: roots.map((root) => root.id),
  };
}
