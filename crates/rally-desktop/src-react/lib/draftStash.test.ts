import { describe, expect, it } from "vitest";

import {
  addStashEntry,
  DRAFT_CHAR_LIMIT,
  DRAFT_LIMIT,
  DRAFT_TTL_MS,
  parseDrafts,
  parseStash,
  readDraft,
  readStash,
  removeStashEntry,
  stashPreview,
  upsertDraft,
  writeDraft,
  writeStash,
  type DraftStorage,
} from "./draftStash";

function memoryStorage(): DraftStorage {
  const map = new Map<string, string>();
  return {
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => void map.set(key, value),
    removeItem: (key) => void map.delete(key),
  };
}

const NOW = 1_800_000_000_000;

describe("drafts", () => {
  it("round-trips per thread key and clears on empty", () => {
    const storage = memoryStorage();
    writeDraft("ses_1", "hello Darija draft", storage, NOW);
    writeDraft("home", "home draft", storage, NOW);
    expect(readDraft("ses_1", storage, NOW)).toBe("hello Darija draft");
    expect(readDraft("home", storage, NOW)).toBe("home draft");
    writeDraft("ses_1", "  ", storage, NOW);
    expect(readDraft("ses_1", storage, NOW)).toBe("");
    expect(readDraft("home", storage, NOW)).toBe("home draft");
  });

  it("expires old drafts and ignores malformed storage", () => {
    const raw = JSON.stringify({
      fresh: { text: "keep", updatedAt: NOW },
      stale: { text: "drop", updatedAt: NOW - DRAFT_TTL_MS - 1 },
      bad: { text: 42, updatedAt: NOW },
    });
    expect(Object.keys(parseDrafts(raw, NOW))).toEqual(["fresh"]);
    expect(parseDrafts("not json", NOW)).toEqual({});
    expect(parseDrafts(null, NOW)).toEqual({});
  });

  it("caps draft length and count, newest first", () => {
    const long = upsertDraft({}, "a", "x".repeat(DRAFT_CHAR_LIMIT + 10), NOW);
    expect(long.a.text).toHaveLength(DRAFT_CHAR_LIMIT);
    let drafts: Record<string, { text: string; updatedAt: number }> = {};
    for (let i = 0; i < DRAFT_LIMIT + 5; i += 1) {
      drafts = upsertDraft(drafts, `k${i}`, `draft ${i}`, NOW + i);
    }
    expect(Object.keys(drafts)).toHaveLength(DRAFT_LIMIT);
    expect(drafts[`k${DRAFT_LIMIT + 4}`]).toBeDefined();
    expect(drafts.k0).toBeUndefined();
  });
});

describe("stash", () => {
  it("parks newest first, collapses duplicates and caps the list", () => {
    let stash = addStashEntry([], "first", NOW, "a");
    stash = addStashEntry(stash, "second", NOW + 1, "b");
    stash = addStashEntry(stash, "first", NOW + 2, "c");
    expect(stash.map((entry) => entry.text)).toEqual(["first", "second"]);
    expect(addStashEntry(stash, "  ", NOW + 3)).toEqual(stash);
    for (let i = 0; i < 30; i += 1) stash = addStashEntry(stash, `p${i}`, NOW + 10 + i);
    expect(stash).toHaveLength(20);
  });

  it("round-trips through storage and removes by id", () => {
    const storage = memoryStorage();
    const stash = addStashEntry([], "parked prompt", NOW, "x");
    writeStash(stash, storage);
    expect(readStash(storage)).toEqual(stash);
    writeStash(removeStashEntry(stash, "x"), storage);
    expect(readStash(storage)).toEqual([]);
    expect(parseStash("nope")).toEqual([]);
  });

  it("previews on one line", () => {
    expect(stashPreview("a\n  b\tc")).toBe("a b c");
    expect(stashPreview("x".repeat(200))).toHaveLength(90);
  });
});
