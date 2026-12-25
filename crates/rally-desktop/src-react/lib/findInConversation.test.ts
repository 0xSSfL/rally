import { describe, expect, it } from "vitest";

import {
  clampMatchIndex,
  countMatches,
  findRanges,
  splitByMatches,
  stepMatchIndex,
} from "./findInConversation";

describe("findRanges", () => {
  it("finds every occurrence, case-insensitively", () => {
    expect(findRanges("Foo foo FOO", "foo")).toEqual([
      { start: 0, end: 3 },
      { start: 4, end: 7 },
      { start: 8, end: 11 },
    ]);
  });

  it("never overlaps matches", () => {
    expect(findRanges("aaaa", "aa")).toEqual([
      { start: 0, end: 2 },
      { start: 2, end: 4 },
    ]);
    expect(findRanges("aaa", "aa")).toEqual([{ start: 0, end: 2 }]);
  });

  it("matches RTL (Arabic/Darija) text as a plain substring", () => {
    const text = "شنو وقع البارح؟ وقع مشكل كبير";
    const ranges = findRanges(text, "وقع");
    expect(ranges).toHaveLength(2);
    for (const range of ranges) {
      expect(text.slice(range.start, range.end)).toBe("وقع");
    }
  });

  it("matches mixed-direction text", () => {
    expect(findRanges("شوف src/app.ts دابا", "APP.TS")).toEqual([{ start: 8, end: 14 }]);
  });

  it("returns nothing for an empty query or empty text", () => {
    expect(findRanges("hello", "")).toEqual([]);
    expect(findRanges("", "hello")).toEqual([]);
    expect(findRanges("hello", "bye")).toEqual([]);
  });
});

describe("countMatches", () => {
  it("sums across strings without matching across boundaries", () => {
    expect(countMatches(["foo bar", "bar foo", "foobar"], "foo")).toBe(3);
    expect(countMatches(["fo", "o"], "foo")).toBe(0);
  });
});

describe("stepMatchIndex", () => {
  it("steps and wraps in both directions", () => {
    expect(stepMatchIndex(0, 3, 1)).toBe(1);
    expect(stepMatchIndex(2, 3, 1)).toBe(0);
    expect(stepMatchIndex(0, 3, -1)).toBe(2);
    expect(stepMatchIndex(1, 3, -1)).toBe(0);
  });

  it("starts at an end when nothing is selected", () => {
    expect(stepMatchIndex(-1, 3, 1)).toBe(0);
    expect(stepMatchIndex(-1, 3, -1)).toBe(2);
    expect(stepMatchIndex(9, 3, 1)).toBe(0);
  });

  it("is -1 with no matches", () => {
    expect(stepMatchIndex(0, 0, 1)).toBe(-1);
    expect(stepMatchIndex(-1, 0, -1)).toBe(-1);
  });
});

describe("clampMatchIndex", () => {
  it("keeps the index inside a shrunken match set", () => {
    expect(clampMatchIndex(5, 3)).toBe(2);
    expect(clampMatchIndex(1, 3)).toBe(1);
    expect(clampMatchIndex(-1, 3)).toBe(0);
    expect(clampMatchIndex(0, 0)).toBe(-1);
  });
});

describe("splitByMatches", () => {
  it("alternates plain and match segments that reassemble the text", () => {
    const segments = splitByMatches("a Foo b foo c", "foo");
    expect(segments.map((segment) => segment.text).join("")).toBe("a Foo b foo c");
    expect(segments.filter((segment) => segment.match).map((s) => s.text)).toEqual([
      "Foo",
      "foo",
    ]);
  });

  it("keeps unmatched text whole", () => {
    expect(splitByMatches("hello", "bye")).toEqual([{ text: "hello", match: false }]);
    expect(splitByMatches("", "x")).toEqual([]);
  });
});
