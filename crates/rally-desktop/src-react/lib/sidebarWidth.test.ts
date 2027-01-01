import { describe, expect, it } from "vitest";

import {
  clampSidebarWidth,
  sidebarCssWidth,
  SIDEBAR_COLLAPSED_WIDTH,
  SIDEBAR_DEFAULT_WIDTH,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
} from "./sidebarWidth";

describe("clampSidebarWidth", () => {
  it("clamps to the resize bounds and rounds", () => {
    expect(clampSidebarWidth(100)).toBe(SIDEBAR_MIN_WIDTH);
    expect(clampSidebarWidth(999)).toBe(SIDEBAR_MAX_WIDTH);
    expect(clampSidebarWidth(260.6)).toBe(261);
  });

  it("falls back to the default for non-finite input", () => {
    expect(clampSidebarWidth(Number.NaN)).toBe(SIDEBAR_DEFAULT_WIDTH);
  });
});

describe("sidebarCssWidth", () => {
  it("is the rem-based rail width when collapsed, whatever was persisted", () => {
    // Literal, not the constant: w-14 at a 13px root font size is
    // 45.5px, so a px value here would strand docked chrome 10.5px off.
    expect(SIDEBAR_COLLAPSED_WIDTH).toBe("calc(var(--spacing) * 14)");
    expect(sidebarCssWidth(true, 420)).toBe("calc(var(--spacing) * 14)");
  });

  it("mirrors the aside's min(width, 70vw) when expanded", () => {
    expect(sidebarCssWidth(false, 320)).toBe("min(320px, 70vw)");
    expect(sidebarCssWidth(false, 999)).toBe(`min(${SIDEBAR_MAX_WIDTH}px, 70vw)`);
    expect(sidebarCssWidth(false, Number.NaN)).toBe(
      `min(${SIDEBAR_DEFAULT_WIDTH}px, 70vw)`,
    );
  });
});
