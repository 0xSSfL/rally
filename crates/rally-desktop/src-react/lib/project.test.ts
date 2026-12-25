import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { folderSlug, joinProjectPath } from "../components/AddProjectDialog";
import {
  activeProjectLocation,
  ApiError,
  dedupeProjects,
  errorMessage,
  getActiveProjectDirectorySnapshot,
  getActiveProjectId,
  isAbsolutePath,
  listLocalProjects,
  normalizeProject,
  projectPathKey,
  removeLocalProject,
  resolveActiveProjectDirectory,
  setActiveProjectId,
  validateProjectInput,
  type LocalProject,
  type ProjectInfo,
} from "./api";

describe("normalizeProject", () => {
  it("maps canonical to worktree and derives the display name", () => {
    const project = normalizeProject({ id: "p1", canonical: "/home/me/Work/rally" });
    expect(project.worktree).toBe("/home/me/Work/rally");
    expect(project.canonical).toBe("/home/me/Work/rally");
    expect(project.name).toBe("rally");
  });

  it("keeps a persisted name and the create-outcome flags", () => {
    const project = normalizeProject({
      id: "p1",
      name: "My App",
      canonical: "/srv/app",
      alreadyExists: true,
      directory: "/srv/app/sub",
    });
    expect(project.name).toBe("My App");
    expect(project.alreadyExists).toBe(true);
    expect(project.directory).toBe("/srv/app/sub");
  });
});

describe("projectPathKey / isAbsolutePath", () => {
  it("ignores trailing separators", () => {
    expect(projectPathKey("/home/me/app/")).toBe(projectPathKey("/home/me/app"));
  });

  it("does not fold case on POSIX paths, but does on Windows-shaped ones", () => {
    expect(projectPathKey("/home/me/App")).not.toBe(projectPathKey("/home/me/app"));
    expect(projectPathKey("C:\\Users\\Me\\App\\")).toBe(projectPathKey("c:\\users\\me\\app"));
  });

  it("recognises absolute paths and rejects relative ones", () => {
    for (const path of ["/home/me/app", "C:\\Users\\me\\app", "C:/Users/me/app", "\\\\host\\share\\app"]) {
      expect(isAbsolutePath(path), path).toBe(true);
    }
    for (const path of ["relative/app", "./app", "../app", "", "app"]) {
      expect(isAbsolutePath(path), path).toBe(false);
    }
  });
});

describe("dedupeProjects", () => {
  const server: ProjectInfo = { id: "srv", name: "App", canonical: "/home/me/app" };
  const local: LocalProject = {
    id: "local-1",
    name: "App (local)",
    worktree: "/home/me/app/",
    local: true,
  };

  it("keeps one row per folder, server beating legacy local", () => {
    const merged = dedupeProjects([server, local]);
    expect(merged).toHaveLength(1);
    expect(merged[0]?.id).toBe("srv");
    // Order does not matter: the server row still wins.
    expect(dedupeProjects([local, server])[0]?.id).toBe("srv");
  });

  it("prefers a real identity over the shared global row for the same folder", () => {
    const global: ProjectInfo = { id: "global", canonical: "/home/me/app", time: { updated: 99 } };
    const merged = dedupeProjects([global, server]);
    expect(merged).toHaveLength(1);
    expect(merged[0]?.id).toBe("srv");
  });

  it("keeps distinct folders, including case-distinct POSIX ones", () => {
    const merged = dedupeProjects([
      server,
      { id: "other", canonical: "/home/me/other" },
      { id: "case", canonical: "/home/me/App" },
    ]);
    expect(merged.map((project) => project.id)).toEqual(["srv", "other", "case"]);
  });
});

describe("resolveActiveProjectDirectory", () => {
  const server: ProjectInfo[] = [
    { id: "first", canonical: "/home/me/first" },
    { id: "second", canonical: "/home/me/second" },
  ];
  const local: LocalProject[] = [
    { id: "local-1", name: "Local", worktree: "/home/me/local", local: true },
  ];

  it("returns the active server project's folder, not the first project's", () => {
    expect(resolveActiveProjectDirectory("second", local, server)).toBe("/home/me/second");
  });

  it("returns undefined with no active project instead of guessing", () => {
    expect(resolveActiveProjectDirectory(null, local, server)).toBeUndefined();
    expect(resolveActiveProjectDirectory("gone", local, server)).toBeUndefined();
  });

  it("answers legacy local entries and the remembered snapshot", () => {
    expect(resolveActiveProjectDirectory("local-1", local, server)).toBe("/home/me/local");
    // Subfolder/second-clone: snapshot folder wins over canonical.
    expect(
      resolveActiveProjectDirectory("second", local, server, "/home/me/second-clone"),
    ).toBe("/home/me/second-clone");
  });
});

describe("validateProjectInput", () => {
  it("rejects relative and empty paths with a clear message", () => {
    expect(validateProjectInput({ path: "relative/app", mode: "existing" })).toContain(
      "absolute path",
    );
    expect(validateProjectInput({ path: "  ", mode: "create" })).toContain("full path");
    expect(validateProjectInput({ path: "/home/me/app", mode: "existing" })).toBeNull();
  });

  it("only accepts https/ssh/git clone URLs, in create mode", () => {
    const base = { path: "/home/me/app", mode: "create" as const };
    expect(validateProjectInput({ ...base, gitUrl: "https://github.com/you/app.git" })).toBeNull();
    expect(validateProjectInput({ ...base, gitUrl: "ssh://git@github.com/you/app.git" })).toBeNull();
    expect(validateProjectInput({ ...base, gitUrl: "file:///tmp/repo" })).toContain("https://");
    expect(validateProjectInput({ ...base, gitUrl: "git@github.com:you/app.git" })).toContain(
      "ssh://git@host/path",
    );
    expect(
      validateProjectInput({
        path: "/home/me/app",
        mode: "existing",
        gitUrl: "https://github.com/you/app.git",
      }),
    ).toContain("clear it");
  });
});

describe("errorMessage", () => {
  it("surfaces the server's message, never a bare status or object", () => {
    expect(errorMessage(new ApiError("Project folder does not exist: /x", 404))).toBe(
      "Project folder does not exist: /x",
    );
    expect(errorMessage({ _tag: "InvalidRequestError", message: "path must be absolute" })).toBe(
      "path must be absolute",
    );
    expect(errorMessage(new Error("boom"))).toBe("boom");
  });
});

describe("create-form path helpers", () => {
  it("joins parent and folder, and slugs the folder from the name", () => {
    expect(joinProjectPath("/home/me/projects/", "my-app")).toBe("/home/me/projects/my-app");
    expect(joinProjectPath("C:\\Users\\me\\projects", "my-app")).toBe(
      "C:\\Users\\me\\projects\\my-app",
    );
    expect(folderSlug("My App!")).toBe("my-app");
    expect(folderSlug("  Rally GUI  ")).toBe("rally-gui");
  });
});

describe("legacy local projects + active project storage", () => {
  const store = new Map<string, string>();

  beforeEach(() => {
    store.clear();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => store.set(key, value),
      removeItem: (key: string) => store.delete(key),
    });
    vi.stubGlobal("window", { dispatchEvent: vi.fn(() => true) });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("collapses duplicate local entries by folder on read", () => {
    store.set(
      "rally.local-projects",
      JSON.stringify([
        { id: "local-1", name: "App", worktree: "/home/me/app", local: true },
        { id: "local-2", name: "App", worktree: "/home/me/app/", local: true },
        { id: "local-3", name: "Other", worktree: "/home/me/other", local: true },
        { bogus: true },
      ]),
    );
    expect(listLocalProjects().map((project) => project.id)).toEqual(["local-1", "local-3"]);
  });

  it("removing the active local project clears the active project", () => {
    store.set(
      "rally.local-projects",
      JSON.stringify([{ id: "local-1", name: "App", worktree: "/home/me/app", local: true }]),
    );
    setActiveProjectId("local-1", "/home/me/app");
    expect(getActiveProjectId()).toBe("local-1");
    expect(getActiveProjectDirectorySnapshot()).toBe("/home/me/app");

    removeLocalProject("local-1");
    expect(listLocalProjects()).toEqual([]);
    expect(getActiveProjectId()).toBeNull();
    expect(getActiveProjectDirectorySnapshot()).toBeUndefined();
  });

  it("switching active id without a folder forgets the old snapshot", () => {
    setActiveProjectId("one", "/home/me/one");
    setActiveProjectId("two");
    expect(getActiveProjectId()).toBe("two");
    expect(getActiveProjectDirectorySnapshot()).toBeUndefined();
  });

  it("activeProjectLocation is undefined only with no active project", async () => {
    await expect(activeProjectLocation()).resolves.toBeUndefined();
    setActiveProjectId("one", "/home/me/one");
    await expect(activeProjectLocation()).resolves.toEqual({ directory: "/home/me/one" });
  });

  it("activeProjectLocation throws for a stale active id instead of using the server cwd", async () => {
    // Server answers with an empty project list: the active id is gone.
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response("[]", { status: 200, headers: { "Content-Type": "application/json" } })),
    );
    setActiveProjectId("gone");
    await expect(activeProjectLocation()).rejects.toThrow("active project's folder could not be found");
  });
});
