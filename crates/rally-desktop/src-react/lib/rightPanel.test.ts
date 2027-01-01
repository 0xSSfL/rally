import { describe, expect, it } from "vitest";

import {
  DEFAULT_RIGHT_PANEL_TAB,
  isRightPanelTab,
  parseRightPanelRecord,
  persistRightPanelTab,
  RIGHT_PANEL_MAX_SESSIONS,
  RIGHT_PANEL_TAB_KEY,
  storedRightPanelTab,
  storedRightPanelTabForSession,
  type RightPanelStorage,
} from "./rightPanel";

function memoryStorage(initial: Record<string, string> = {}): RightPanelStorage & {
  data: Map<string, string>;
} {
  const data = new Map(Object.entries(initial));
  return {
    data,
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => {
      data.set(key, value);
    },
  };
}

describe("isRightPanelTab", () => {
  it("accepts every panel tab and rejects anything else", () => {
    for (const tab of ["details", "browser", "team", "files", "changes", "github"]) {
      expect(isRightPanelTab(tab)).toBe(true);
    }
    for (const value of ["terminal", "", "Changes", null, undefined, 3, {}]) {
      expect(isRightPanelTab(value)).toBe(false);
    }
  });
});

describe("storedRightPanelTab", () => {
  it("defaults only when nothing was ever stored", () => {
    const storage = memoryStorage();
    expect(storedRightPanelTab("session-a", storage)).toBe(DEFAULT_RIGHT_PANEL_TAB);
    expect(storedRightPanelTab(undefined, storage)).toBe(DEFAULT_RIGHT_PANEL_TAB);
    expect(storedRightPanelTab("session-a", null)).toBe(DEFAULT_RIGHT_PANEL_TAB);
  });

  it("remembers the tab per thread across close/reopen", () => {
    const storage = memoryStorage();
    persistRightPanelTab("changes", "session-a", storage);
    persistRightPanelTab("browser", "session-b", storage);

    expect(storedRightPanelTab("session-a", storage)).toBe("changes");
    expect(storedRightPanelTab("session-b", storage)).toBe("browser");
    expect(storedRightPanelTabForSession("session-a", storage)).toBe("changes");
  });

  it("falls back to the last selected tab for a new thread", () => {
    const storage = memoryStorage();
    persistRightPanelTab("files", "session-a", storage);

    expect(storedRightPanelTabForSession("brand-new", storage)).toBeNull();
    expect(storedRightPanelTab("brand-new", storage)).toBe("files");
    expect(storedRightPanelTab(undefined, storage)).toBe("files");
    expect(storedRightPanelTab(null, storage)).toBe("files");
  });

  it("updates the global fallback on every explicit selection", () => {
    const storage = memoryStorage();
    persistRightPanelTab("changes", "session-a", storage);
    persistRightPanelTab("github", undefined, storage);

    // The thread keeps its own tab; new threads get the latest selection.
    expect(storedRightPanelTab("session-a", storage)).toBe("changes");
    expect(storedRightPanelTab("brand-new", storage)).toBe("github");
  });

  it("ignores invalid tabs in storage and on persist", () => {
    const storage = memoryStorage({
      [RIGHT_PANEL_TAB_KEY]: JSON.stringify({
        global: "terminal",
        sessions: { "session-a": "nope", "session-b": "team" },
      }),
    });
    expect(storedRightPanelTab("session-a", storage)).toBe(DEFAULT_RIGHT_PANEL_TAB);
    expect(storedRightPanelTab("session-b", storage)).toBe("team");

    persistRightPanelTab("terminal" as never, "session-a", storage);
    expect(storedRightPanelTabForSession("session-a", storage)).toBeNull();
  });

  it("degrades to the default for malformed storage", () => {
    for (const raw of ["{not json", "[]", '"changes"', "42", "null"]) {
      const storage = memoryStorage({ [RIGHT_PANEL_TAB_KEY]: raw });
      expect(storedRightPanelTab("session-a", storage)).toBe(DEFAULT_RIGHT_PANEL_TAB);
      expect(parseRightPanelRecord(raw)).toEqual({ sessions: {} });
    }
    expect(parseRightPanelRecord(null)).toEqual({ sessions: {} });
    expect(parseRightPanelRecord(undefined)).toEqual({ sessions: {} });
  });

  it("survives storage that throws", () => {
    const storage: RightPanelStorage = {
      getItem: () => {
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("denied");
      },
    };
    expect(storedRightPanelTab("session-a", storage)).toBe(DEFAULT_RIGHT_PANEL_TAB);
    expect(() => persistRightPanelTab("changes", "session-a", storage)).not.toThrow();
  });

  it("caps the session map, pruning the oldest threads first", () => {
    const storage = memoryStorage();
    for (let index = 0; index < RIGHT_PANEL_MAX_SESSIONS + 5; index += 1) {
      persistRightPanelTab("changes", `session-${index}`, storage);
    }
    expect(storedRightPanelTabForSession("session-0", storage)).toBeNull();
    expect(storedRightPanelTabForSession("session-4", storage)).toBeNull();
    expect(
      storedRightPanelTabForSession(`session-${RIGHT_PANEL_MAX_SESSIONS + 4}`, storage),
    ).toBe("changes");
    // Pruned threads still get the global fallback, not the default.
    expect(storedRightPanelTab("session-0", storage)).toBe("changes");
  });

  it("keeps a re-selected thread from being pruned", () => {
    const storage = memoryStorage();
    persistRightPanelTab("browser", "session-old", storage);
    for (let index = 0; index < RIGHT_PANEL_MAX_SESSIONS; index += 1) {
      persistRightPanelTab("changes", `session-${index}`, storage);
    }
    persistRightPanelTab("browser", "session-old", storage);
    persistRightPanelTab("files", "session-new", storage);

    expect(storedRightPanelTabForSession("session-old", storage)).toBe("browser");
    expect(storedRightPanelTabForSession("session-new", storage)).toBe("files");
  });
});
