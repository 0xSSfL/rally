import { beforeEach, describe, expect, it } from "vitest";

import {
  canRestoreThreadScroll,
  canSaveThreadScroll,
  parseThreadScroll,
  readThreadScroll,
  resetThreadScrollMemory,
  resolveThreadScrollRestore,
  THREAD_SCROLL_LIMIT,
  upsertThreadScroll,
  writeThreadScroll,
  type ScrollStorage,
  type ThreadScrollMap,
} from "./threadScroll";

function memoryStorage(): ScrollStorage {
  const map = new Map<string, string>();
  return {
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => void map.set(key, value),
    removeItem: (key) => void map.delete(key),
  };
}

const NOW = 1_800_000_000_000;

beforeEach(() => {
  resetThreadScrollMemory();
});

describe("thread scroll store", () => {
  it("round-trips a scrolled-up position per session", () => {
    const storage = memoryStorage();
    writeThreadScroll("ses_1", { top: 0, atBottom: false }, storage, NOW);
    writeThreadScroll("ses_2", { top: 4200, atBottom: true }, storage, NOW);
    expect(readThreadScroll("ses_1", storage)).toEqual({
      top: 0,
      atBottom: false,
      updatedAt: NOW,
    });
    expect(readThreadScroll("ses_2", storage)?.atBottom).toBe(true);
    expect(readThreadScroll("ses_missing", storage)).toBeNull();
  });

  it("survives a reload through storage when memory is cold", () => {
    const storage = memoryStorage();
    writeThreadScroll("ses_1", { top: 1234, atBottom: false }, storage, NOW);
    resetThreadScrollMemory();
    expect(readThreadScroll("ses_1", storage)?.top).toBe(1234);
  });

  it("restores the offset only when the reader had scrolled up", () => {
    // Scrolled to the very top: stays at the top on return.
    expect(
      resolveThreadScrollRestore({ top: 0, atBottom: false, updatedAt: NOW }),
    ).toEqual({ kind: "offset", top: 0 });
    expect(
      resolveThreadScrollRestore({ top: 900, atBottom: false, updatedAt: NOW }),
    ).toEqual({ kind: "offset", top: 900 });
    // Following the bottom: keep following, wherever the bottom now is.
    expect(
      resolveThreadScrollRestore({ top: 900, atBottom: true, updatedAt: NOW }),
    ).toEqual({ kind: "bottom" });
    // Never visited: land at the bottom, as before.
    expect(resolveThreadScrollRestore(null)).toEqual({ kind: "bottom" });
    expect(resolveThreadScrollRestore(undefined)).toEqual({ kind: "bottom" });
  });

  it("caps the store, dropping the least recently updated sessions", () => {
    let map: ThreadScrollMap = {};
    for (let index = 0; index < THREAD_SCROLL_LIMIT + 5; index += 1) {
      map = upsertThreadScroll(
        map,
        `ses_${index}`,
        { top: index, atBottom: false },
        NOW + index,
      );
    }
    expect(Object.keys(map)).toHaveLength(THREAD_SCROLL_LIMIT);
    expect(map.ses_0).toBeUndefined();
    expect(map[`ses_${THREAD_SCROLL_LIMIT + 4}`]?.top).toBe(THREAD_SCROLL_LIMIT + 4);
  });

  it("ignores malformed storage and invalid writes", () => {
    expect(parseThreadScroll(null)).toEqual({});
    expect(parseThreadScroll("not json")).toEqual({});
    expect(parseThreadScroll("[1,2]")).toEqual({});
    expect(
      parseThreadScroll(
        JSON.stringify({
          good: { top: 10, atBottom: false, updatedAt: NOW },
          badTop: { top: "10", atBottom: false, updatedAt: NOW },
          negative: { top: -5, atBottom: false, updatedAt: NOW },
        }),
      ),
    ).toEqual({ good: { top: 10, atBottom: false, updatedAt: NOW } });

    const storage = memoryStorage();
    writeThreadScroll("", { top: 10, atBottom: false }, storage, NOW);
    writeThreadScroll("ses_1", { top: Number.NaN, atBottom: false }, storage, NOW);
    expect(readThreadScroll("ses_1", storage)).toBeNull();
    // Negative offsets clamp to the top rather than being stored raw.
    writeThreadScroll("ses_1", { top: -20, atBottom: false }, storage, NOW);
    expect(readThreadScroll("ses_1", storage)?.top).toBe(0);
  });
});

describe("thread switch gates", () => {
  it("restores once per session, only with messages on screen", () => {
    expect(canRestoreThreadScroll("ses_1", null, 3)).toBe(true);
    expect(canRestoreThreadScroll("ses_1", "ses_1", 3)).toBe(false);
    expect(canRestoreThreadScroll("ses_2", "ses_1", 3)).toBe(true);
    // Messages not loaded yet: restoring now would land at a clamped
    // offset and never retry.
    expect(canRestoreThreadScroll("ses_1", null, 0)).toBe(false);
    expect(canRestoreThreadScroll(undefined, null, 3)).toBe(false);
  });

  it("never saves one thread's offset under another thread's id", () => {
    expect(canSaveThreadScroll("ses_1", "ses_1", 2000, 500)).toBe(true);
    // Cleanup after a switch: the offset on screen is ses_2's now.
    expect(canSaveThreadScroll("ses_1", "ses_2", 2000, 500)).toBe(false);
    expect(canSaveThreadScroll(undefined, "ses_1", 2000, 500)).toBe(false);
    // Empty/shrunk transcript: the clamped offset is not the reader's place.
    expect(canSaveThreadScroll("ses_1", "ses_1", 500, 500)).toBe(false);
    expect(canSaveThreadScroll("ses_1", "ses_1", 400, 500)).toBe(false);
  });
});
