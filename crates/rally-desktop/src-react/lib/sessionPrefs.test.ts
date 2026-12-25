import { describe, expect, it } from "vitest";

import {
  applyBulk,
  EMPTY_SESSION_PREFS,
  groupSessions,
  HIDDEN_SESSIONS_KEY,
  isThreadSession,
  loadSessionPrefs,
  needsYouSessions,
  parseIdSet,
  partitionSessions,
  PINNED_SESSIONS_KEY,
  rankMatches,
  saveSessionPrefs,
  scoreMatch,
  threadSessions,
  toggleExpandedParent,
  toggleHidden,
  togglePinned,
  type SessionPrefs,
  type SessionPrefsStorage,
} from "./sessionPrefs";

function memoryStorage(initial: Record<string, string> = {}): SessionPrefsStorage & {
  data: Map<string, string>;
} {
  const data = new Map(Object.entries(initial));
  return {
    data,
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => void data.set(key, value),
  };
}

const prefs = (partial: Partial<SessionPrefs>): SessionPrefs => ({
  ...EMPTY_SESSION_PREFS,
  ...partial,
});

describe("parseIdSet / persistence", () => {
  it("degrades malformed input to empty", () => {
    expect(parseIdSet(null)).toEqual(new Set());
    expect(parseIdSet("not json")).toEqual(new Set());
    expect(parseIdSet('{"a":1}')).toEqual(new Set());
    expect(parseIdSet('["a", 2, "", "b"]')).toEqual(new Set(["a", "b"]));
  });

  it("round-trips through storage under the documented keys", () => {
    const storage = memoryStorage();
    saveSessionPrefs(
      prefs({
        pinned: new Set(["s1"]),
        hidden: new Set(["s2"]),
        expandedParents: new Set(["s3"]),
      }),
      storage,
    );
    expect(storage.data.get(PINNED_SESSIONS_KEY)).toBe('["s1"]');
    expect(storage.data.get(HIDDEN_SESSIONS_KEY)).toBe('["s2"]');
    const loaded = loadSessionPrefs(storage);
    expect(loaded.pinned).toEqual(new Set(["s1"]));
    expect(loaded.hidden).toEqual(new Set(["s2"]));
    expect(loaded.expandedParents).toEqual(new Set(["s3"]));
  });

  it("loads empty prefs when storage is unavailable", () => {
    expect(loadSessionPrefs(null)).toEqual(EMPTY_SESSION_PREFS);
  });
});

describe("toggles and bulk actions", () => {
  it("toggles pin/hide/expanded without mutating the input", () => {
    const start = prefs({});
    const pinned = togglePinned(start, "a");
    expect(pinned.pinned).toEqual(new Set(["a"]));
    expect(start.pinned).toEqual(new Set());
    expect(togglePinned(pinned, "a").pinned).toEqual(new Set());
    expect(toggleHidden(start, "a").hidden).toEqual(new Set(["a"]));
    expect(toggleExpandedParent(start, "a").expandedParents).toEqual(new Set(["a"]));
  });

  it("applies bulk pin/hide/unhide to many ids", () => {
    const start = prefs({ hidden: new Set(["x"]) });
    const hidden = applyBulk(start, ["a", "b"], "hide");
    expect(hidden.hidden).toEqual(new Set(["x", "a", "b"]));
    expect(applyBulk(hidden, ["x", "a"], "unhide").hidden).toEqual(new Set(["b"]));
    expect(applyBulk(start, ["a", "b"], "pin").pinned).toEqual(new Set(["a", "b"]));
    expect(applyBulk(prefs({ pinned: new Set(["a", "b"]) }), ["a"], "unpin").pinned).toEqual(
      new Set(["b"]),
    );
  });
});

describe("isThreadSession / threadSessions", () => {
  it("never treats a terminal PTY as a thread", () => {
    expect(isThreadSession({ id: "ses_abc" })).toBe(true);
    expect(isThreadSession({ id: "legacy-id" })).toBe(true);
    expect(isThreadSession({ id: "pty_abc" })).toBe(false);
    expect(isThreadSession({ id: "sh_abc" })).toBe(false);
    expect(isThreadSession({ id: "ses_x", kind: "terminal" })).toBe(false);
    expect(isThreadSession({ id: "ses_x", metadata: { type: "PTY" } })).toBe(false);
    expect(
      threadSessions([{ id: "ses_a" }, { id: "pty_b" }, { id: "ses_c" }]).map((s) => s.id),
    ).toEqual(["ses_a", "ses_c"]);
  });

  it("groupSessions and needsYouSessions drop leaked terminals", () => {
    const { roots } = groupSessions([{ id: "ses_a" }, { id: "pty_b" }]);
    expect(roots.map((s) => s.id)).toEqual(["ses_a"]);
    expect(
      needsYouSessions([
        { id: "p1", sessionID: "pty_b" },
        { id: "p2", sessionID: "ses_a" },
      ]),
    ).toEqual(["ses_a"]);
  });
});

describe("groupSessions", () => {
  it("groups children under their parent and keeps orphans as roots", () => {
    const sessions = [
      { id: "p1" },
      { id: "c1", parentID: "p1" },
      { id: "c2", parentID: "p1" },
      { id: "orphan", parentID: "missing" },
      { id: "p2", parentID: null },
    ];
    const { roots, childrenByParent } = groupSessions(sessions);
    expect(roots.map((s) => s.id)).toEqual(["p1", "orphan", "p2"]);
    expect(childrenByParent.get("p1")?.map((s) => s.id)).toEqual(["c1", "c2"]);
  });
});

describe("partitionSessions", () => {
  it("hidden wins over pinned; order preserved", () => {
    const roots = [{ id: "a" }, { id: "b" }, { id: "c" }, { id: "d" }];
    const result = partitionSessions(
      roots,
      prefs({ pinned: new Set(["b", "c"]), hidden: new Set(["c"]) }),
    );
    expect(result.pinned.map((s) => s.id)).toEqual(["b"]);
    expect(result.recent.map((s) => s.id)).toEqual(["a", "d"]);
    expect(result.hidden.map((s) => s.id)).toEqual(["c"]);
  });
});

describe("scoreMatch / rankMatches", () => {
  it("ranks title hits above secondary hits, prefix above substring", () => {
    const items = [
      { title: "Weekly notes", secondary: "rally project" },
      { title: "Fix rally sidebar", secondary: "" },
      { title: "Rally GUI audit", secondary: "" },
      { title: "Unrelated", secondary: "" },
    ];
    const ranked = rankMatches(items, "rally", (i) => i.title, (i) => i.secondary);
    expect(ranked.map((i) => i.title)).toEqual([
      "Rally GUI audit",
      "Fix rally sidebar",
      "Weekly notes",
    ]);
  });

  it("matches multi-token queries in any order, all tokens required", () => {
    expect(scoreMatch("GPT-5 mini", "openai", "mini gpt")).toBeGreaterThan(0);
    expect(scoreMatch("GPT-5 mini", "openai", "mini claude")).toBe(-1);
    expect(scoreMatch("Anything", "", "")).toBe(0);
  });

  it("keeps input order for an empty query", () => {
    const items = [{ title: "b" }, { title: "a" }];
    expect(rankMatches(items, "  ", (i) => i.title)).toEqual(items);
  });
});

describe("needsYouSessions", () => {
  it("dedupes by session, keeps order, counts session-less requests", () => {
    expect(
      needsYouSessions([
        { id: "p1", sessionID: "s1" },
        { id: "p2", sessionID: "s1" },
        { id: "p3", sessionID: "s2" },
        { id: "p4" },
      ]),
    ).toEqual(["s1", "s2", null]);
    expect(needsYouSessions([])).toEqual([]);
  });
});
