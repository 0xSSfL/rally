import { describe, expect, it } from "vitest";

import {
  createSection,
  DEFAULT_SIDEBAR_ORGANIZE,
  deleteSection,
  groupProjectsBySection,
  isSectionVisible,
  loadSidebarOrganize,
  matchesSidebarFilter,
  moveProjectToSection,
  parseSidebarOrganize,
  renameSection,
  saveSidebarOrganize,
  sectionNameError,
  setSectionVisible,
  setShowProjects,
  setShowRecents,
  sortProjects,
  type SidebarOrganizeState,
  type SidebarOrganizeStorage,
} from "./sidebarOrganize";

const base = (): SidebarOrganizeState => ({ ...DEFAULT_SIDEBAR_ORGANIZE });
const withSection = (): SidebarOrganizeState =>
  createSection(base(), "Work", "s-work");

describe("defaults and parsing", () => {
  it("hides Recents by default and shows Projects", () => {
    const state = parseSidebarOrganize(null);
    expect(state.showProjects).toBe(true);
    expect(state.showRecents).toBe(false);
    expect(state.sections).toEqual([]);
    expect(state.filter).toBe("all");
  });

  it("survives corrupt and wrong-typed stored values", () => {
    expect(parseSidebarOrganize("junk")).toEqual(DEFAULT_SIDEBAR_ORGANIZE);
    const state = parseSidebarOrganize({
      showRecents: "yes",
      sections: [{ id: 1, name: "x" }, null, { id: "a", name: "  " }],
      assignments: "nope",
      hiddenSections: [42],
      filter: "bogus",
    });
    expect(state).toEqual(DEFAULT_SIDEBAR_ORGANIZE);
  });

  it("drops assignments and hidden ids for sections that no longer exist", () => {
    const state = parseSidebarOrganize({
      showRecents: true,
      sections: [{ id: "s1", name: "Work" }],
      assignments: { p1: "s1", p2: "gone" },
      hiddenSections: ["s1", "gone"],
      filter: "running",
    });
    expect(state.showRecents).toBe(true);
    expect(state.assignments).toEqual({ p1: "s1" });
    expect(state.hiddenSections).toEqual(["s1"]);
    expect(state.filter).toBe("running");
  });

  it("dedupes section ids and names, keeping the first", () => {
    const state = parseSidebarOrganize({
      sections: [
        { id: "s1", name: "Work" },
        { id: "s1", name: "Other" },
        { id: "s2", name: "work" },
      ],
    });
    expect(state.sections).toEqual([{ id: "s1", name: "Work" }]);
  });
});

describe("custom sections", () => {
  it("creates a trimmed section and rejects empty/duplicate names", () => {
    const state = createSection(base(), "  My   Work ", "s1");
    expect(state.sections).toEqual([{ id: "s1", name: "My Work" }]);
    expect(createSection(state, "my work", "s2")).toBe(state);
    expect(createSection(state, "   ", "s2")).toBe(state);
    expect(sectionNameError(state, "MY WORK")).toMatch(/already exists/);
    expect(sectionNameError(state, "")).toMatch(/name/);
  });

  it("renames, rejecting duplicates of other sections", () => {
    let state = createSection(withSection(), "Play", "s-play");
    state = renameSection(state, "s-play", "Side projects");
    expect(state.sections.map((s) => s.name)).toEqual(["Work", "Side projects"]);
    expect(renameSection(state, "s-play", "work")).toBe(state);
    expect(renameSection(state, "missing", "Nope")).toBe(state);
  });

  it("moves a project into a section and back to Projects", () => {
    let state = moveProjectToSection(withSection(), "p1", "s-work");
    expect(state.assignments).toEqual({ p1: "s-work" });
    expect(moveProjectToSection(state, "p1", "missing")).toBe(state);
    state = moveProjectToSection(state, "p1", null);
    expect(state.assignments).toEqual({});
  });

  it("deleting a section returns its projects to Projects, deleting nothing else", () => {
    let state = moveProjectToSection(withSection(), "p1", "s-work");
    state = setSectionVisible(state, "s-work", false);
    state = deleteSection(state, "s-work");
    expect(state.sections).toEqual([]);
    expect(state.assignments).toEqual({});
    expect(state.hiddenSections).toEqual([]);
    const groups = groupProjectsBySection([{ id: "p1", name: "One" }], state);
    expect(groups.unassigned.map((p) => p.id)).toEqual(["p1"]);
  });

  it("groups projects by section, unknown assignments fall back to Projects", () => {
    const state = {
      ...withSection(),
      assignments: { p1: "s-work", p2: "gone" },
    };
    const groups = groupProjectsBySection(
      [
        { id: "p1", name: "One" },
        { id: "p2", name: "Two" },
        { id: "p3", name: "Three" },
      ],
      state,
    );
    expect(groups.unassigned.map((p) => p.id)).toEqual(["p2", "p3"]);
    expect(groups.bySection.get("s-work")?.map((p) => p.id)).toEqual(["p1"]);
  });

  it("keeps empty sections present so they can be managed", () => {
    const groups = groupProjectsBySection([], withSection());
    expect(groups.bySection.get("s-work")).toEqual([]);
  });
});

describe("show sections toggles", () => {
  it("toggles Projects, Recents and custom section visibility", () => {
    let state = setShowRecents(base(), true);
    expect(state.showRecents).toBe(true);
    state = setShowProjects(state, false);
    expect(state.showProjects).toBe(false);
    expect(setShowProjects(state, false)).toBe(state);

    state = setSectionVisible(withSection(), "s-work", false);
    expect(isSectionVisible(state, "s-work")).toBe(false);
    state = setSectionVisible(state, "s-work", true);
    expect(isSectionVisible(state, "s-work")).toBe(true);
    expect(setSectionVisible(state, "missing", false)).toBe(state);
  });
});

describe("sortProjects", () => {
  const projects = [
    { id: "a", name: "alpha" },
    { id: "b", name: "Beta" },
    { id: "c", name: "gamma" },
  ];
  const activity = new Map([
    ["a", 100],
    ["b", 300],
    ["c", 200],
  ]);

  it("sorts by recent activity, newest first", () => {
    expect(sortProjects(projects, "recent", activity).map((p) => p.id)).toEqual([
      "b",
      "c",
      "a",
    ]);
  });

  it("sorts by name, case-insensitively", () => {
    expect(sortProjects(projects, "name", activity).map((p) => p.id)).toEqual([
      "a",
      "b",
      "c",
    ]);
  });

  it("keeps pinned first and archived last under either sort", () => {
    const pinned = new Set(["a"]);
    const archived = new Set(["b"]);
    expect(
      sortProjects(projects, "recent", activity, pinned, archived).map((p) => p.id),
    ).toEqual(["a", "c", "b"]);
    expect(
      sortProjects(projects, "name", activity, pinned, archived).map((p) => p.id),
    ).toEqual(["a", "c", "b"]);
  });

  it("treats missing activity as oldest and breaks ties by name", () => {
    const tied = [
      { id: "x", name: "zeta" },
      { id: "y", name: "Alpha" },
    ];
    expect(sortProjects(tied, "recent", new Map()).map((p) => p.id)).toEqual(["y", "x"]);
  });
});

describe("matchesSidebarFilter", () => {
  it("only passes real running / needs-attention states", () => {
    const idle = { running: false, needsAttention: false };
    const running = { running: true, needsAttention: false };
    const waiting = { running: false, needsAttention: true };
    expect(matchesSidebarFilter(idle, "all")).toBe(true);
    expect(matchesSidebarFilter(idle, "running")).toBe(false);
    expect(matchesSidebarFilter(running, "running")).toBe(true);
    expect(matchesSidebarFilter(running, "needs-attention")).toBe(false);
    expect(matchesSidebarFilter(waiting, "needs-attention")).toBe(true);
  });
});

describe("persistence", () => {
  function fakeStorage(): SidebarOrganizeStorage & { data: Map<string, string> } {
    const data = new Map<string, string>();
    return {
      data,
      getItem: (key) => data.get(key) ?? null,
      setItem: (key, value) => {
        data.set(key, value);
      },
    };
  }

  it("round-trips the full organize shape through storage", () => {
    const storage = fakeStorage();
    let state = moveProjectToSection(withSection(), "p1", "s-work");
    state = { ...setShowRecents(state, true), filter: "needs-attention" };
    saveSidebarOrganize(state, storage);
    expect(loadSidebarOrganize(storage)).toEqual(state);
  });

  it("falls back to defaults for corrupt JSON or no storage", () => {
    const storage = fakeStorage();
    storage.data.set("rally.sidebar-organize.v1", "{not json");
    expect(loadSidebarOrganize(storage)).toEqual(DEFAULT_SIDEBAR_ORGANIZE);
    expect(loadSidebarOrganize(null)).toEqual(DEFAULT_SIDEBAR_ORGANIZE);
  });
});
