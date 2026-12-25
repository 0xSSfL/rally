import { describe, expect, it } from "vitest";

import {
  buildSelectionInsertion,
  clampMenuPosition,
  clampToolbarPosition,
  formatQuote,
  isUsableSelectionText,
} from "./selectionToolbar";

const ARABIC = "كيفاش المغرب كيستخرج الما من الضباب؟";

describe("isUsableSelectionText", () => {
  it("rejects empty, whitespace and single-character selections", () => {
    expect(isUsableSelectionText("")).toBe(false);
    expect(isUsableSelectionText("  \n ")).toBe(false);
    expect(isUsableSelectionText("a")).toBe(false);
    expect(isUsableSelectionText(" a ")).toBe(false);
  });

  it("accepts real selections, Arabic included", () => {
    expect(isUsableSelectionText("ab")).toBe(true);
    expect(isUsableSelectionText(ARABIC)).toBe(true);
  });
});

describe("formatQuote", () => {
  it("quotes every line and trims the edges", () => {
    expect(formatQuote("  first\nsecond  ")).toBe("> first\n> second");
    expect(formatQuote("a\n\nb")).toBe("> a\n>\n> b");
  });

  it("keeps Arabic text intact", () => {
    expect(formatQuote(ARABIC)).toBe(`> ${ARABIC}`);
  });
});

describe("buildSelectionInsertion", () => {
  it("ask appends quote plus a blank line, caret at the end", () => {
    const inserted = buildSelectionInsertion("", ARABIC, "ask");
    expect(inserted.text).toBe(`> ${ARABIC}\n\n`);
    expect(inserted.caret).toBe(inserted.text.length);
  });

  it("quote appends the blockquote only", () => {
    expect(buildSelectionInsertion("", "hello", "quote").text).toBe("> hello\n");
  });

  it("never clobbers an existing draft", () => {
    expect(buildSelectionInsertion("draft", "hello", "ask").text).toBe(
      "draft\n\n> hello\n\n",
    );
    expect(buildSelectionInsertion("draft\n", "hello", "quote").text).toBe(
      "draft\n\n> hello\n",
    );
    expect(buildSelectionInsertion("draft\n\n", "hello", "quote").text).toBe(
      "draft\n\n> hello\n",
    );
  });
});

describe("clampToolbarPosition", () => {
  const toolbar = { width: 220, height: 40 };
  const viewport = { width: 1000, height: 800 };

  it("centers above the selection", () => {
    const pos = clampToolbarPosition(
      { left: 400, right: 600, top: 300, bottom: 320, width: 200 },
      toolbar,
      viewport,
    );
    expect(pos).toEqual({ left: 390, top: 252, placement: "above" });
  });

  it("flips below when there is no room above", () => {
    const pos = clampToolbarPosition(
      { left: 400, right: 600, top: 20, bottom: 40, width: 200 },
      toolbar,
      viewport,
    );
    expect(pos.placement).toBe("below");
    expect(pos.top).toBe(48);
  });

  it("clamps to the viewport edges (RTL selections hug the right)", () => {
    const right = clampToolbarPosition(
      { left: 900, right: 990, top: 300, bottom: 320, width: 90 },
      toolbar,
      viewport,
    );
    expect(right.left).toBe(1000 - 220 - 8);
    const left = clampToolbarPosition(
      { left: 5, right: 60, top: 300, bottom: 320, width: 55 },
      toolbar,
      viewport,
    );
    expect(left.left).toBe(8);
  });
});

describe("clampMenuPosition", () => {
  it("keeps the menu inside the viewport", () => {
    expect(
      clampMenuPosition({ x: 990, y: 790 }, { width: 208, height: 120 }, { width: 1000, height: 800 }),
    ).toEqual({ left: 784, top: 672 });
    expect(
      clampMenuPosition({ x: 100, y: 100 }, { width: 208, height: 120 }, { width: 1000, height: 800 }),
    ).toEqual({ left: 100, top: 100 });
  });
});
