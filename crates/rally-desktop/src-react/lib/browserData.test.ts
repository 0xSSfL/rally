import { describe, expect, it } from "vitest";

import {
  addBrowserProfile,
  addBrowserUserScript,
  browserHistoryStorageKey,
  browserSuggestions,
  enabledBrowserUserScripts,
  isBrowserBookmarked,
  normalizeUserScriptMatch,
  parseActiveBrowserProfile,
  parseBrowserBookmarks,
  parseBrowserDownloads,
  parseBrowserHistory,
  parseBrowserProfiles,
  parseBrowserUserScripts,
  parseUserScriptMatches,
  recordBrowserVisit,
  removeBrowserProfile,
  searchBrowserHistory,
  toggleBrowserBookmark,
  updateBrowserUserScriptMatches,
  upsertBrowserDownload,
  userScriptMatchCovers,
} from "./browserData";

describe("persisted history", () => {
  it("records newest first, dedupes and counts revisits", () => {
    let history = recordBrowserVisit([], "https://a.test/", "A", 100);
    history = recordBrowserVisit(history, "https://b.test/", "B", 200);
    history = recordBrowserVisit(history, "https://a.test/", "A again", 300);
    expect(history.map((entry) => entry.url)).toEqual(["https://a.test/", "https://b.test/"]);
    expect(history[0]).toMatchObject({ title: "A again", visitedAt: 300, visits: 2 });
  });

  it("re-reporting the current page only refreshes its title", () => {
    const history = recordBrowserVisit([], "https://a.test/", "a.test", 100);
    const titled = recordBrowserVisit(history, "https://a.test/", "Real title", 200);
    expect(titled[0]).toMatchObject({ title: "Real title", visitedAt: 100, visits: 1 });
    expect(recordBrowserVisit(titled, "https://a.test/", "Real title", 300)).toBe(titled);
  });

  it("refuses non-web URLs and searches title and URL", () => {
    const history = recordBrowserVisit([], "javascript:alert(1)", "x", 100);
    expect(history).toEqual([]);
    const entries = recordBrowserVisit([], "https://example.com/docs", "Docs", 100);
    expect(searchBrowserHistory(entries, "DOC")).toHaveLength(1);
    expect(searchBrowserHistory(entries, "example")).toHaveLength(1);
    expect(searchBrowserHistory(entries, "nope")).toHaveLength(0);
  });

  it("parses stored history defensively", () => {
    expect(parseBrowserHistory(null)).toEqual([]);
    expect(parseBrowserHistory("not json")).toEqual([]);
    expect(parseBrowserHistory('{"a":1}')).toEqual([]);
    const parsed = parseBrowserHistory(
      JSON.stringify([
        { url: "https://a.test/", title: "A", visitedAt: 5, visits: 3 },
        { url: "https://a.test/", title: "dupe" },
        { url: "file:///etc/passwd", title: "bad" },
        "junk",
      ]),
    );
    expect(parsed).toEqual([
      { url: "https://a.test/", title: "A", visitedAt: 5, visits: 3 },
    ]);
  });
});

describe("bookmarks", () => {
  it("toggles, reports and parses", () => {
    let bookmarks = toggleBrowserBookmark([], "https://a.test/", "A", 100);
    expect(isBrowserBookmarked(bookmarks, "https://a.test/")).toBe(true);
    bookmarks = toggleBrowserBookmark(bookmarks, "https://a.test/", "A", 200);
    expect(bookmarks).toEqual([]);
    expect(parseBrowserBookmarks('[{"url":"https://b.test/"}]')).toEqual([
      { url: "https://b.test/", title: "b.test", addedAt: 0 },
    ]);
  });
});

describe("address suggestions", () => {
  it("merges bookmarks and history, bookmarks first, each URL once", () => {
    const history = [
      { url: "https://example.com/a", title: "Example A", visitedAt: 10, visits: 9 },
      { url: "https://example.com/b", title: "Example B", visitedAt: 20, visits: 1 },
    ];
    const bookmarks = [{ url: "https://example.com/b", title: "Saved B", addedAt: 5 }];
    const suggestions = browserSuggestions("example", history, bookmarks);
    expect(suggestions.map((s) => s.url)).toEqual([
      "https://example.com/b",
      "https://example.com/a",
    ]);
    expect(suggestions[0]).toMatchObject({ title: "Saved B", bookmarked: true });
    expect(browserSuggestions("", history, bookmarks)).toEqual([]);
    expect(browserSuggestions("zzz", history, bookmarks)).toEqual([]);
  });
});

describe("downloads", () => {
  it("collapses duplicate events and settles started records", () => {
    let downloads = upsertBrowserDownload(
      [],
      { url: "https://a.test/f.pdf", path: "/home/me/Downloads/f.pdf", state: "started" },
      100,
    );
    downloads = upsertBrowserDownload(
      downloads,
      { url: "https://a.test/f.pdf", path: "/home/me/Downloads/f.pdf", state: "started" },
      110,
    );
    expect(downloads).toHaveLength(1);
    downloads = upsertBrowserDownload(
      downloads,
      { url: "https://a.test/f.pdf", path: "/home/me/Downloads/f.pdf", state: "finished" },
      200,
    );
    expect(downloads[0]?.state).toBe("finished");
    // A stale duplicate finish must not resurrect or duplicate the record.
    const again = upsertBrowserDownload(
      downloads,
      { url: "https://a.test/f.pdf", path: "/home/me/Downloads/f.pdf", state: "failed" },
      300,
    );
    expect(again).toBe(downloads);
  });

  it("a download left 'started' in storage reloads as failed, not running", () => {
    const parsed = parseBrowserDownloads(
      JSON.stringify([{ url: "https://a.test/f", path: "/tmp/f", state: "started", at: 1 }]),
    );
    expect(parsed[0]?.state).toBe("failed");
  });
});

describe("user scripts", () => {
  it("new scripts start disabled and only enabled, scoped scripts reach the shell", () => {
    let scripts = addBrowserUserScript([], "One", "console.log(1)", ["example.com"], 100);
    expect(scripts[0]?.enabled).toBe(false);
    expect(enabledBrowserUserScripts(scripts)).toEqual([]);
    scripts = scripts.map((script) => ({ ...script, enabled: true }));
    expect(enabledBrowserUserScripts(scripts)).toEqual([
      { code: "console.log(1)", matches: ["example.com"] },
    ]);
    expect(addBrowserUserScript(scripts, "Empty", "  ", [], 200)).toBe(scripts);
  });

  it("an enabled script with no sites is never handed to the shell", () => {
    let scripts = addBrowserUserScript([], "Unscoped", "console.log(1)", [], 100);
    scripts = scripts.map((script) => ({ ...script, enabled: true }));
    expect(enabledBrowserUserScripts(scripts)).toEqual([]);
    scripts = updateBrowserUserScriptMatches(scripts, scripts[0]!.id, ["*.example.com"]);
    expect(enabledBrowserUserScripts(scripts)).toEqual([
      { code: "console.log(1)", matches: ["*.example.com"] },
    ]);
  });

  it("parses stored scripts without resurrecting malformed enablement or scope", () => {
    const parsed = parseBrowserUserScripts(
      JSON.stringify([
        { id: "a", name: "A", code: "1", enabled: "yes" },
        { id: "b", name: "B", code: "", enabled: true },
        // Stored before origin scoping: enabled, but no matches, so the
        // empty scope stops it running everywhere.
        { id: "c", name: "C", code: "2", enabled: true },
        { id: "d", name: "D", code: "3", enabled: true, matches: ["Example.com", "bad host"] },
      ]),
    );
    expect(parsed.map((script) => script.id)).toEqual(["a", "c", "d"]);
    expect(parsed[0]?.enabled).toBe(false);
    expect(parsed[1]?.matches).toEqual([]);
    expect(parsed[2]?.matches).toEqual(["example.com"]);
    expect(enabledBrowserUserScripts(parsed)).toEqual([
      { code: "3", matches: ["example.com"] },
    ]);
  });

  it("normalizes match patterns and refuses widening ones", () => {
    expect(normalizeUserScriptMatch("*")).toBe("*");
    expect(normalizeUserScriptMatch("HTTPS://*.Example.com/*")).toBe("https://*.example.com");
    expect(normalizeUserScriptMatch("*://example.com")).toBe("example.com");
    expect(normalizeUserScriptMatch("http://localhost:3000")).toBe("http://localhost:3000");
    for (const bad of [
      "",
      "example.com/path",
      "ftp://example.com",
      "user@example.com",
      "*example.com",
      "example..com",
      "example.com:0",
      "exam ple.com",
    ]) {
      expect(normalizeUserScriptMatch(bad), bad).toBeNull();
    }
    expect(parseUserScriptMatches("example.com, *.example.com bad_host")).toEqual({
      matches: ["example.com", "*.example.com"],
      invalid: ["bad_host"],
    });
  });

  it("match patterns cover exactly their sites", () => {
    expect(userScriptMatchCovers("example.com", "https://example.com/a")).toBe(true);
    expect(userScriptMatchCovers("example.com", "https://sub.example.com/")).toBe(false);
    expect(userScriptMatchCovers("*.example.com", "https://example.com/")).toBe(true);
    expect(userScriptMatchCovers("*.example.com", "https://a.b.example.com/")).toBe(true);
    expect(userScriptMatchCovers("*.example.com", "https://notexample.com/")).toBe(false);
    expect(userScriptMatchCovers("https://example.com", "http://example.com/")).toBe(false);
    expect(userScriptMatchCovers("http://localhost:3000", "http://localhost:3000/x")).toBe(true);
    expect(userScriptMatchCovers("http://localhost:3000", "http://localhost:5173/")).toBe(false);
    expect(userScriptMatchCovers("*", "https://anything.test/")).toBe(true);
    expect(userScriptMatchCovers("*", "file:///etc/passwd")).toBe(false);
  });
});

describe("profiles", () => {
  it("always offers Default and Incognito, plus valid named profiles", () => {
    expect(parseBrowserProfiles(null).map((profile) => profile.id)).toEqual([
      "default",
      "incognito",
    ]);
    const parsed = parseBrowserProfiles(
      JSON.stringify([
        { id: "work", name: "Work" },
        { id: "default", name: "Shadow" },
        { id: "../etc", name: "Escape" },
        { id: "work", name: "Dupe" },
        { id: "noname" },
        "junk",
      ]),
    );
    expect(parsed.map((profile) => profile.id)).toEqual(["default", "incognito", "work"]);
    expect(parsed[2]).toMatchObject({ name: "Work", kind: "named" });
  });

  it("adds named profiles with unique slugs and refuses duplicates", () => {
    let profiles = parseBrowserProfiles(null);
    profiles = addBrowserProfile(profiles, "Work Stuff");
    expect(profiles[2]).toEqual({ id: "work-stuff", name: "Work Stuff", kind: "named" });
    expect(addBrowserProfile(profiles, "work stuff")).toBe(profiles);
    expect(addBrowserProfile(profiles, "  ")).toBe(profiles);
    expect(addBrowserProfile(profiles, "Default")).toBe(profiles);
    profiles = addBrowserProfile(profiles, "Work Stuff!");
    expect(profiles[3]?.id).toBe("work-stuff-2");
  });

  it("removes only named profiles and resolves the active profile", () => {
    let profiles = addBrowserProfile(parseBrowserProfiles(null), "Work");
    expect(removeBrowserProfile(profiles, "default")).toBe(profiles);
    expect(removeBrowserProfile(profiles, "incognito")).toBe(profiles);
    profiles = removeBrowserProfile(profiles, "work");
    expect(profiles.map((profile) => profile.id)).toEqual(["default", "incognito"]);
    const withWork = addBrowserProfile(profiles, "Work");
    expect(parseActiveBrowserProfile('"work"', withWork)).toBe("work");
    expect(parseActiveBrowserProfile('"gone"', withWork)).toBe("default");
    expect(parseActiveBrowserProfile(null, withWork)).toBe("default");
    expect(parseActiveBrowserProfile("incognito", withWork)).toBe("incognito");
  });

  it("history is per persistent profile and never stored for incognito", () => {
    expect(browserHistoryStorageKey("default")).toBe("rally.browser.history");
    expect(browserHistoryStorageKey("work")).toBe("rally.browser.history.work");
    expect(browserHistoryStorageKey("incognito")).toBeNull();
    expect(browserHistoryStorageKey("../etc")).toBeNull();
  });
});
