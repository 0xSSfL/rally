import { describe, expect, it } from "vitest";

import {
  addTile,
  cycleTileFocus,
  maxTilesForWidth,
  parseTileLayout,
  pruneLayout,
  renderedTileSessionIds,
  removeTile,
  sessionIsWatched,
  tileGrid,
  visibleTiles,
  widthForTiles,
  type TileLayout,
} from "./threadTiles";

const layout = (tiles: string[], focused: string | null = null): TileLayout => ({
  tiles,
  focused,
});

describe("maxTilesForWidth", () => {
  it("is 1 below 1160, 2-up at 1160, and caps at 6 however wide", () => {
    expect(maxTilesForWidth(800)).toBe(1);
    expect(maxTilesForWidth(1159)).toBe(1);
    expect(maxTilesForWidth(1160)).toBe(2);
    expect(maxTilesForWidth(1599)).toBe(2);
    expect(maxTilesForWidth(1600)).toBe(3);
    expect(maxTilesForWidth(2040)).toBe(4);
    expect(maxTilesForWidth(2480)).toBe(5);
    expect(maxTilesForWidth(2920)).toBe(6);
    expect(maxTilesForWidth(8000)).toBe(6);
  });

  it("widthForTiles is the inverse and refuses beyond the cap", () => {
    expect(widthForTiles(1)).toBe(0);
    expect(widthForTiles(2)).toBe(1160);
    expect(widthForTiles(6)).toBe(2920);
    expect(widthForTiles(7)).toBe(Number.POSITIVE_INFINITY);
    for (let count = 2; count <= 6; count += 1) {
      expect(maxTilesForWidth(widthForTiles(count))).toBe(count);
    }
  });
});

describe("tileGrid", () => {
  it("shapes 2-up, 2x2 and 3x2", () => {
    expect(tileGrid(1)).toEqual({ columns: 1, rows: 1 });
    expect(tileGrid(2)).toEqual({ columns: 2, rows: 1 });
    expect(tileGrid(3)).toEqual({ columns: 2, rows: 2 });
    expect(tileGrid(4)).toEqual({ columns: 2, rows: 2 });
    expect(tileGrid(6)).toEqual({ columns: 3, rows: 2 });
  });
});

describe("addTile", () => {
  it("adds and focuses a second thread at 1160", () => {
    const result = addTile(layout([]), "ses_b", "ses_a", 1160);
    expect(result.ok).toBe(true);
    if (result.ok) expect(result.layout).toEqual({ tiles: ["ses_b"], focused: "ses_b" });
  });

  it("refuses honestly below the cap width, with the numbers", () => {
    const result = addTile(layout([]), "ses_b", "ses_a", 1000);
    expect(result.ok).toBe(false);
    if (!result.ok) {
      expect(result.reason).toBe("cap");
      expect(result.message).toContain("1160px");
      expect(result.layout.tiles).toEqual([]);
    }
  });

  it("refuses a seventh tile even on a huge window", () => {
    const full = layout(["b", "c", "d", "e", "f"]);
    const result = addTile(full, "g", "a", 8000);
    expect(result.ok).toBe(false);
    if (!result.ok) expect(result.message).toContain("At most 6");
  });

  it("focuses instead of duplicating, and never tiles the primary", () => {
    const again = addTile(layout(["ses_b"]), "ses_b", "ses_a", 2000);
    expect(again.ok && again.alreadyOpen).toBe(true);
    const primary = addTile(layout([]), "ses_a", "ses_a", 2000);
    expect(primary.ok).toBe(false);
    if (!primary.ok) expect(primary.layout.focused).toBe("ses_a");
  });
});

describe("removeTile / pruneLayout / visibleTiles", () => {
  it("closing the focused tile returns focus to the primary", () => {
    expect(removeTile(layout(["b", "c"], "b"), "b")).toEqual({ tiles: ["c"], focused: null });
    expect(removeTile(layout(["b", "c"], "c"), "b").focused).toBe("c");
  });

  it("prunes the primary, duplicates and deleted threads", () => {
    const known = new Set(["a", "b", "c"]);
    expect(pruneLayout(layout(["a", "b", "b", "gone"], "gone"), "a", known)).toEqual({
      tiles: ["b"],
      focused: null,
    });
  });

  it("keeps overflow tiles in the layout but reports them hidden", () => {
    const wide = layout(["b", "c", "d"]);
    expect(visibleTiles(wide, 1160)).toEqual({ visible: ["b"], hidden: 2 });
    expect(visibleTiles(wide, 800)).toEqual({ visible: [], hidden: 3 });
    expect(visibleTiles(wide, 2480)).toEqual({ visible: ["b", "c", "d"], hidden: 0 });
  });
});

describe("cycleTileFocus", () => {
  it("walks primary → tiles → primary, both directions", () => {
    let current = layout(["b", "c"]);
    current = cycleTileFocus(current, "a", 2480, 1);
    expect(current.focused).toBe("b");
    current = cycleTileFocus(current, "a", 2480, 1);
    expect(current.focused).toBe("c");
    current = cycleTileFocus(current, "a", 2480, 1);
    expect(current.focused).toBe("a");
    current = cycleTileFocus(current, "a", 2480, -1);
    expect(current.focused).toBe("c");
  });

  it("skips tiles hidden by the width cap", () => {
    const current = cycleTileFocus(layout(["b", "c"], "b"), "a", 1160, 1);
    expect(current.focused).toBe("a");
  });
});

describe("parseTileLayout", () => {
  it("round-trips a persisted layout and survives garbage", () => {
    const saved = JSON.stringify({ tiles: ["b", "c"], focused: "c" });
    expect(parseTileLayout(saved)).toEqual({ tiles: ["b", "c"], focused: "c" });
    expect(parseTileLayout(null)).toEqual({ tiles: [], focused: null });
    expect(parseTileLayout("{nope")).toEqual({ tiles: [], focused: null });
    expect(parseTileLayout('{"tiles":[1,"b",null]}')).toEqual({ tiles: ["b"], focused: null });
  });
});

describe("renderedTileSessionIds / sessionIsWatched", () => {
  const tile = (id: string | null, rects = 1) => ({
    getAttribute: (name: string) => (name === "data-tile-id" ? id : null),
    getClientRects: () => ({ length: rects }),
  });
  const doc = (elements: ReturnType<typeof tile>[]) =>
    ({
      querySelectorAll: (selector: string) => {
        expect(selector).toBe("[data-tile-id]");
        return elements;
      },
    }) as never;

  it("returns rendered tile ids, skipping hidden, empty and duplicate tiles", () => {
    const ids = renderedTileSessionIds(
      doc([
        tile("primary"),
        tile("visible-tile"),
        tile("hidden-tile", 0), // display:none / not laid out
        tile(""),
        tile(null),
        tile("visible-tile"), // duplicate collapses
      ]),
    );
    expect(ids).toEqual(["primary", "visible-tile"]);
  });

  it("a session visible in a tile counts as watched, like the primary", () => {
    const rendered = ["primary", "tile-b"];
    expect(sessionIsWatched("primary", "primary", rendered)).toBe(true);
    // The background done-tone rule: watching tile-b finish is watched.
    expect(sessionIsWatched("tile-b", "primary", rendered)).toBe(true);
    // Width-hidden overflow tile (not rendered) is not watched.
    expect(sessionIsWatched("tile-c", "primary", rendered)).toBe(false);
    expect(sessionIsWatched("other", "primary", rendered)).toBe(false);
    expect(sessionIsWatched(undefined, "primary", rendered)).toBe(false);
    // No primary (home/settings): nothing rendered, nothing watched.
    expect(sessionIsWatched("tile-b", undefined, [])).toBe(false);
  });
});
