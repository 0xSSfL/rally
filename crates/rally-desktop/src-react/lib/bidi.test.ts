import { describe, expect, it } from "vitest";

import { hasRtlScript, needsLtrIsolation, splitBidiRuns } from "./bidi";

const islands = (text: string) =>
  splitBidiRuns(text)
    .filter((run) => run.isolate)
    .map((run) => run.text);

describe("hasRtlScript", () => {
  it("detects Arabic and Hebrew, not Latin", () => {
    expect(hasRtlScript("شنو وقع؟")).toBe(true);
    expect(hasRtlScript("שלום")).toBe(true);
    expect(hasRtlScript("what happened?")).toBe(false);
  });
});

describe("needsLtrIsolation", () => {
  it("isolates Latin labels but never Arabic ones", () => {
    expect(needsLtrIsolation("src-react/components/chat.tsx")).toBe(true);
    expect(needsLtrIsolation("https://example.com/a?b=1")).toBe(true);
    expect(needsLtrIsolation("اقرا هنا")).toBe(false);
    expect(needsLtrIsolation("")).toBe(false);
  });
});

describe("splitBidiRuns", () => {
  it("leaves purely LTR text as one plain run", () => {
    expect(splitBidiRuns("see src/app.ts:12 at 10:30")).toEqual([
      { text: "see src/app.ts:12 at 10:30", isolate: false },
    ]);
  });

  it("isolates a bare path with line number inside Arabic", () => {
    const text = "شوف src-react/components/chat.tsx:1334 غادي تلقى المشكل";
    expect(islands(text)).toEqual(["src-react/components/chat.tsx:1334"]);
    // Runs reassemble into the original text, in order.
    expect(splitBidiRuns(text).map((run) => run.text).join("")).toBe(text);
  });

  it("isolates URLs and numbers inside Arabic", () => {
    const text = "دخل لـ https://example.com/docs?a=1 مع 10:30، النسبة 50% والتاريخ 2026-12-23";
    expect(islands(text)).toEqual([
      "https://example.com/docs?a=1",
      "10:30",
      "50%",
      "2026-12-23",
    ]);
  });

  it("keeps trailing sentence punctuation outside the island", () => {
    expect(islands("الملف هو src/app.ts. صافي؟")).toEqual(["src/app.ts"]);
    expect(islands("شوف (src/app.ts) دابا")).toEqual(["src/app.ts"]);
  });

  it("does not split digits glued to an Arabic word", () => {
    expect(islands("عندي كتاب2 في الدار")).toEqual([]);
  });

  it("force splits a Latin-only segment of an RTL block", () => {
    const runs = splitBidiRuns(" src/app.ts ", true);
    expect(runs.filter((run) => run.isolate).map((run) => run.text)).toEqual(["src/app.ts"]);
  });

  it("isolates a bare filename and a plain count", () => {
    expect(islands("بدّل index.css و عاود 3 مرات")).toEqual(["index.css", "3"]);
  });
});
