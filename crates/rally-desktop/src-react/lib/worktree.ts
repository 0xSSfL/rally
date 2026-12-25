/** Pure helpers for the worktree dialog (unit-tested). */

export interface WorktreeEntry {
  directory: string;
  strategy?: string;
}

/** Display name: last path segment, trailing slashes ignored. */
export function worktreeName(directory: string): string {
  const trimmed = directory.replace(/[\\/]+$/, "");
  const segment = trimmed.split(/[\\/]/).pop();
  return segment && segment.length > 0 ? segment : directory;
}

/**
 * Branch name from a free-text worktree name: lowercase, runs of
 * non-alphanumerics become one dash, no leading/trailing dash/dot.
 * Empty input stays empty (server picks its own name then).
 */
export function slugifyBranch(name: string): string {
  return name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._/-]+/g, "-")
    .replace(/\/{2,}/g, "/")
    .replace(/^[-./]+|[-./]+$/g, "")
    .replace(/\.\./g, ".");
}

/** True when a directory is the project's own checkout (not removable). */
export function isMainCheckout(directory: string, projectWorktree?: string): boolean {
  if (!projectWorktree) return false;
  const norm = (path: string) => path.replace(/[\\/]+$/, "");
  return norm(directory) === norm(projectWorktree);
}
