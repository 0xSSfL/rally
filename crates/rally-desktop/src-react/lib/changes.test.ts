import { describe, expect, it } from "vitest";

import {
  CHANGES_POLL_MS,
  changesFingerprint,
  parsePatch,
  patchTooLarge,
  skipPatch,
  type ChangesResult,
} from "./changes";

const base: ChangesResult = {
  branch: "main",
  files: [{ file: "src/app.ts", additions: 1, deletions: 1, status: "modified" }],
  diffs: [
    {
      file: "src/app.ts",
      additions: 1,
      deletions: 1,
      status: "modified",
      patch: "@@ -1,3 +1,3 @@\n a\n-b\n+c\n",
    },
  ],
};

describe("changesFingerprint", () => {
  it("is stable for identical results (silent poll can drop them)", () => {
    expect(changesFingerprint(base)).toBe(changesFingerprint(structuredClone(base)));
  });

  it("changes when a patch changes with identical +/- counts", () => {
    const edited = structuredClone(base);
    edited.diffs[0]!.patch = "@@ -1,3 +1,3 @@\n a\n-b\n+d\n";
    expect(changesFingerprint(edited)).not.toBe(changesFingerprint(base));
  });

  it("changes on branch switch and on new files", () => {
    expect(changesFingerprint({ ...base, branch: "feature" })).not.toBe(
      changesFingerprint(base),
    );
    const added = structuredClone(base);
    added.files.push({ file: "new.txt", additions: 2, deletions: 0, status: "added" });
    expect(changesFingerprint(added)).not.toBe(changesFingerprint(base));
  });

  it("polls at a live but not hammering interval", () => {
    expect(CHANGES_POLL_MS).toBeGreaterThanOrEqual(1000);
    expect(CHANGES_POLL_MS).toBeLessThanOrEqual(5000);
  });
});

describe("parsePatch", () => {
  it("types +/-/context lines with old/new numbers", () => {
    const lines = parsePatch(
      "diff --git a/a.ts b/a.ts\n--- a/a.ts\n+++ b/a.ts\n@@ -2,3 +2,3 @@\n ctx\n-old\n+new\n",
    );
    expect(lines.filter((l) => l.kind === "del")).toEqual([
      { kind: "del", text: "-old", oldLine: 3 },
    ]);
    expect(lines.filter((l) => l.kind === "add")).toEqual([
      { kind: "add", text: "+new", newLine: 3 },
    ]);
  });

  it("keeps binary patches as meta lines, never +/-", () => {
    const lines = parsePatch(
      "diff --git a/b.bin b/b.bin\nindex 1..2 100644\nBinary files a/b.bin and b/b.bin differ\n",
    );
    expect(lines.every((l) => l.kind === "meta")).toBe(true);
    expect(lines.some((l) => l.text.includes("Binary files"))).toBe(true);
  });

  it("parses a 600-line diff fully", () => {
    const body = Array.from({ length: 600 }, (_, i) => `+line ${i + 1}`).join("\n");
    const lines = parsePatch(`@@ -0,0 +1,600 @@\n${body}\n`);
    expect(lines.filter((l) => l.kind === "add")).toHaveLength(600);
    expect(lines.at(-1)?.newLine).toBe(600);
  });
});

describe("patch caps", () => {
  it("flags oversized patches and files past the count cap", () => {
    expect(patchTooLarge("x".repeat(300 * 1024))).toBe(true);
    expect(patchTooLarge("+small\n")).toBe(false);
    expect(skipPatch(100, "+small\n")).toBe(true);
    expect(skipPatch(0, "+small\n")).toBe(false);
  });
});
