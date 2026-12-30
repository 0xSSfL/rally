import { describe, expect, it } from "vitest";

import type { ProjectInfo, SessionInfo } from "./api";
import {
  archivedProjectIds,
  archivedProjects,
  containsDirectory,
  isProjectArchived,
  owningProject,
  projectThreadCounts,
  withProjectArchived,
  withoutArchivedProjectThreads,
} from "./projectSidebar";

const project = (id: string, worktree?: string): ProjectInfo => ({
  id,
  ...(worktree ? { worktree, canonical: worktree } : {}),
});

const session = (
  id: string,
  projectID: string | undefined,
  directory: string | undefined,
  parentID?: string,
): SessionInfo => ({
  id,
  ...(projectID ? { projectID } : {}),
  ...(parentID ? { parentID } : {}),
  ...(directory ? { location: { directory } } : {}),
  time: { created: 1, updated: 2 },
});

const outer = project("outer", "/home/me/app");
const inner = project("inner", "/home/me/app/nested");
const other = project("other", "/home/me/other");
const projects = [outer, inner, other];

describe("archived matching by id and path", () => {
  it("archives under both keys and unarchives both", () => {
    const archived = withProjectArchived(new Set(), inner, true);
    expect(isProjectArchived(inner, archived)).toBe(true);
    // The same folder under a different id (de-duplication changed the
    // winning row) is still archived — the reported reappearing project.
    expect(isProjectArchived(project("renamed", "/home/me/app/nested/"), archived)).toBe(true);
    const restored = withProjectArchived(archived, project("renamed", "/home/me/app/nested"), false);
    // Both keys of the visible row are gone, so the folder is unarchived.
    // The old id may linger as a stale entry; it matches no existing row
    // (one row per folder) and is harmless — the shell never prunes keys
    // for unlisted projects, because a partial list must not silently
    // unarchive a project that is merely missing right now.
    expect(isProjectArchived(project("renamed", "/home/me/app/nested"), restored)).toBe(false);
    expect(archivedProjects([project("renamed", "/home/me/app/nested")], restored)).toEqual([]);
  });

  it("still honours legacy id-only archive sets", () => {
    expect(isProjectArchived(inner, new Set(["inner"]))).toBe(true);
    expect(isProjectArchived(outer, new Set(["inner"]))).toBe(false);
  });

  it("counts only projects that actually exist, never stale ids", () => {
    const archived = new Set(["inner", "path:/home/me/app/nested", "gone-1", "gone-2"]);
    expect(archivedProjects(projects, archived).map((p) => p.id)).toEqual(["inner"]);
    expect(archivedProjectIds(projects, archived)).toEqual(new Set(["inner"]));
  });
});

describe("thread ownership", () => {
  it("prefers the longest containing folder over the recorded id", () => {
    expect(
      owningProject(session("s1", "global", "/home/me/app/nested/src"), projects)?.id,
    ).toBe("inner");
    expect(owningProject(session("s2", "inner", "/home/me/app"), projects)?.id).toBe("outer");
  });

  it("falls back to the recorded project id outside every folder", () => {
    expect(owningProject(session("s3", "inner", "/elsewhere"), projects)?.id).toBe("inner");
    expect(owningProject(session("s4", "missing", "/elsewhere"), projects)).toBeUndefined();
    expect(owningProject(session("s5", undefined, undefined), projects)).toBeUndefined();
  });

  it("does not treat a name-prefix sibling as contained", () => {
    expect(containsDirectory("/home/me/app", "/home/me/app-other")).toBe(false);
    expect(containsDirectory("/home/me/app/", "/home/me/app")).toBe(true);
    expect(containsDirectory("/", "/home/me/app")).toBe(true);
    expect(containsDirectory("/home/me/app", "")).toBe(false);
  });
});

describe("archived project threads leave Pinned/Recents/Hidden", () => {
  const sessions = [
    session("s-inner", "global", "/home/me/app/nested"),
    session("s-outer", "outer", "/home/me/app"),
    session("s-other", "other", "/home/me/other"),
    session("s-unknown", "missing", "/elsewhere"),
  ];

  it("hides them unless archived projects are shown", () => {
    const archived = withProjectArchived(new Set(), inner, true);
    expect(
      withoutArchivedProjectThreads(sessions, projects, archived, false).map((s) => s.id),
    ).toEqual(["s-outer", "s-other", "s-unknown"]);
    expect(
      withoutArchivedProjectThreads(sessions, projects, archived, true).map((s) => s.id),
    ).toEqual(["s-inner", "s-outer", "s-other", "s-unknown"]);
  });

  it("keeps everything when nothing existing is archived", () => {
    expect(
      withoutArchivedProjectThreads(sessions, projects, new Set(["gone"]), false),
    ).toHaveLength(4);
  });
});

describe("delete thread counts", () => {
  it("counts roots, cascaded subagents and orphans honestly", () => {
    const sessions = [
      session("root", "global", "/home/me/app/nested"),
      session("child", "inner", "/home/me/app/nested", "root"),
      session("grandchild", "inner", "/home/me/app/nested", "child"),
      session("orphan", "inner", "/home/me/app/nested", "gone"),
      session("outer-root", "outer", "/home/me/app"),
    ];
    const counts = projectThreadCounts(inner, projects, sessions);
    expect(counts.threads).toBe(2);
    expect(counts.subagents).toBe(2);
    expect(counts.sessionIds).toEqual(new Set(["root", "child", "grandchild", "orphan"]));
  });
});
