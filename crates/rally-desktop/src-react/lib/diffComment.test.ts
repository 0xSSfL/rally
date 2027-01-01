import { describe, expect, it } from "vitest";

import { parsePatch } from "./changes";
import {
  CommentDraftStore,
  commentTargetKey,
  diffFileTarget,
  diffHunkTarget,
  fenceFor,
  fileSelectionTarget,
  formatCommentForComposer,
  formatLineRange,
  groupDiffHunks,
  languageFromPath,
  selectionLineRange,
  truncateSnippet,
  wholeFileTarget,
} from "./diffComment";

const DARIJA = "علاش بدّلتي هاد السطر؟ راه غادي يهرّس الخدمة.";

describe("truncateSnippet", () => {
  it("leaves a short snippet untouched", () => {
    expect(truncateSnippet("+const a = 1;\n+const b = 2;\n")).toEqual({
      text: "+const a = 1;\n+const b = 2;",
      omittedLines: 0,
      truncated: false,
    });
  });

  it("caps by line count and reports omitted lines", () => {
    const snippet = Array.from({ length: 10 }, (_, i) => `line ${i + 1}`).join("\n");
    const result = truncateSnippet(snippet, { maxLines: 3 });
    expect(result.text).toBe("line 1\nline 2\nline 3");
    expect(result.omittedLines).toBe(7);
    expect(result.truncated).toBe(true);
  });

  it("caps by total characters", () => {
    const result = truncateSnippet("aaaa\nbbbb\ncccc", { maxChars: 9 });
    expect(result.text).toBe("aaaa\nbbbb");
    expect(result.omittedLines).toBe(1);
    expect(result.truncated).toBe(true);
  });

  it("cuts one huge line instead of returning nothing", () => {
    const result = truncateSnippet("x".repeat(500), { maxChars: 10, maxLineChars: 400 });
    expect(result.text).toBe(`${"x".repeat(9)}…`);
    expect(result.omittedLines).toBe(0);
    expect(result.truncated).toBe(true);
  });

  it("cuts over-long lines with an ellipsis but keeps the line", () => {
    const result = truncateSnippet(`+${"y".repeat(300)}\n+short`, { maxLineChars: 10 });
    expect(result.text).toBe(`+${"y".repeat(9)}…\n+short`);
    expect(result.omittedLines).toBe(0);
    expect(result.truncated).toBe(true);
  });

  it("normalizes CRLF and treats empty input as empty", () => {
    expect(truncateSnippet("a\r\nb\r\n").text).toBe("a\nb");
    expect(truncateSnippet("")).toEqual({ text: "", omittedLines: 0, truncated: false });
    expect(truncateSnippet("\n\n")).toEqual({ text: "", omittedLines: 0, truncated: false });
  });
});

describe("formatLineRange", () => {
  it("labels single lines, ranges and deleted-side ranges", () => {
    expect(formatLineRange(wholeFileTarget("a.ts"))).toBe("");
    expect(formatLineRange(fileSelectionTarget("a.ts", "x", 12, 12))).toBe("line 12");
    expect(formatLineRange(fileSelectionTarget("a.ts", "x", 12, 18))).toBe("lines 12–18");
    expect(
      formatLineRange({ scope: "changes", kind: "diff-hunk", path: "a.ts", startLine: 5, endLine: 7, lineSide: "old" }),
    ).toBe("deleted lines 5–7");
    expect(
      formatLineRange({ scope: "changes", kind: "diff-hunk", path: "a.ts", startLine: 5, endLine: 5, lineSide: "old" }),
    ).toBe("deleted line 5");
  });

  it("repairs reversed or invalid ranges", () => {
    expect(formatLineRange(fileSelectionTarget("a.ts", "x", 18, 12))).toBe("lines 12–18");
    expect(formatLineRange(fileSelectionTarget("a.ts", "x", 0, -3))).toBe("");
    expect(formatLineRange(fileSelectionTarget("a.ts", "x", Number.NaN, 4))).toBe("line 4");
  });
});

describe("formatCommentForComposer", () => {
  it("formats a hunk comment with path, range, fenced diff and comment", () => {
    const target = {
      scope: "changes" as const,
      kind: "diff-hunk" as const,
      path: "src/app.ts",
      startLine: 12,
      endLine: 14,
      snippet: "@@ -10,3 +12,3 @@\n-old\n+new",
      language: "diff",
    };
    expect(formatCommentForComposer(target, "  Why this change?  ")).toBe(
      [
        "Comment on `src/app.ts` (lines 12–14):",
        "```diff\n@@ -10,3 +12,3 @@\n-old\n+new\n```",
        "My comment:\nWhy this change?",
      ].join("\n\n"),
    );
  });

  it("preserves RTL comment text verbatim, with no bidi controls inserted", () => {
    const out = formatCommentForComposer(wholeFileTarget("notes.md"), DARIJA);
    expect(out).toBe(`Comment on \`notes.md\`:\n\nMy comment:\n${DARIJA}`);
    expect(out).not.toMatch(/[‎‏‪-‮⁦-⁩]/);
  });

  it("keeps multi-line comments intact", () => {
    const out = formatCommentForComposer(wholeFileTarget("a.ts"), "first\n\nsecond");
    expect(out.endsWith("My comment:\nfirst\n\nsecond")).toBe(true);
  });

  it("notes truncation with the omitted line count", () => {
    const patch = Array.from({ length: 60 }, (_, i) => `+line ${i}`).join("\n");
    const out = formatCommentForComposer(diffFileTarget("big.ts", patch), "too much");
    expect(out).toContain("_(snippet truncated: 20 more lines not shown)_");
    expect(out).toContain("+line 39");
    expect(out).not.toContain("+line 40");
  });

  it("uses a longer fence when the snippet contains backticks", () => {
    const target = fileSelectionTarget("doc.md", "```ts\ncode\n```", 1, 3);
    const out = formatCommentForComposer(target, "check this");
    expect(out).toContain("````md\n```ts\ncode\n```\n````");
    expect(fenceFor("no ticks")).toBe("```");
    expect(fenceFor("a ```` b")).toBe("`````");
  });

  it("masks secret assignments in the snippet before it reaches the composer", () => {
    const out = formatCommentForComposer(
      diffFileTarget("src/app.ts", '+API_KEY = "hunter2secretvalue"\n+const a = 1;'),
      "why?",
    );
    expect(out).not.toContain("hunter2secretvalue");
    expect(out).toContain('+API_KEY = "••••"');
    expect(out).toContain("+const a = 1;");
  });

  it("masks a PEM body in the snippet", () => {
    const patch = [
      "+-----BEGIN OPENSSH PRIVATE KEY-----",
      "+MIIEvQIBADANBgSECRETbody123456",
      "+-----END OPENSSH PRIVATE KEY-----",
    ].join("\n");
    const out = formatCommentForComposer(diffFileTarget("key.pem", patch), "why?");
    expect(out).not.toContain("SECRETbody");
    expect(out).toContain("••••");
  });

  it("masks before truncating, so a secret straddling the 240-char line cap cannot leak its head", () => {
    // The secret value starts at char 228 and runs past the 240 cap:
    // truncating first would keep "hunter2secre…" in the composer.
    const line = `+${"x".repeat(215)} API_KEY = "hunter2secretvalue"`;
    const out = formatCommentForComposer(diffFileTarget("src/app.ts", line), "why?");
    expect(out).not.toContain("hunter2secre");
    expect(out).toContain('API_KEY = "••••"');
  });

  it("leaves benign snippet lines byte-identical", () => {
    const out = formatCommentForComposer(
      diffFileTarget("src/app.ts", "+const tokenCount = messages.length;"),
      "why?",
    );
    expect(out).toContain("+const tokenCount = messages.length;");
  });

  it("omits the fence when there is no snippet", () => {
    expect(formatCommentForComposer(diffFileTarget("a.ts"), "hi")).toBe(
      "Comment on `a.ts`:\n\nMy comment:\nhi",
    );
    expect(formatCommentForComposer(diffFileTarget("a.ts", "   "), "hi")).not.toContain("```");
  });
});

describe("groupDiffHunks + diffHunkTarget", () => {
  const patch = [
    "diff --git a/src/app.ts b/src/app.ts",
    "index 111..222 100644",
    "--- a/src/app.ts",
    "+++ b/src/app.ts",
    "@@ -10,3 +12,4 @@ function main()",
    " context",
    "-old",
    "+new",
    "+added",
    " tail",
    "@@ -30,2 +33,0 @@",
    "-gone one",
    "-gone two",
    "\\ No newline at end of file",
  ].join("\n");

  it("groups preamble and hunks with old/new ranges", () => {
    const { preamble, hunks } = groupDiffHunks(parsePatch(patch));
    expect(preamble.map((line) => line.text)).toEqual([
      "diff --git a/src/app.ts b/src/app.ts",
      "index 111..222 100644",
      "--- a/src/app.ts",
      "+++ b/src/app.ts",
    ]);
    expect(hunks).toHaveLength(2);
    expect(hunks[0]).toMatchObject({ startLine: 12, endLine: 15, oldStartLine: 10, oldEndLine: 12 });
    expect(hunks[0]?.snippet).toContain("@@ -10,3 +12,4 @@");
    expect(hunks[0]?.snippet).toContain("+added");
    // The "\ No newline" meta line stays with its hunk.
    expect(hunks[1]?.lines.map((line) => line.text)).toContain("\\ No newline at end of file");
  });

  it("targets the new-file range, or the deleted range for pure deletions", () => {
    const { hunks } = groupDiffHunks(parsePatch(patch));
    expect(diffHunkTarget("src/app.ts", hunks[0]!)).toMatchObject({
      kind: "diff-hunk",
      startLine: 12,
      endLine: 15,
      lineSide: "new",
      language: "diff",
    });
    const deletion = diffHunkTarget("src/app.ts", hunks[1]!);
    expect(deletion).toMatchObject({ startLine: 30, endLine: 31, lineSide: "old" });
    expect(formatLineRange(deletion)).toBe("deleted lines 30–31");
  });

  it("returns no hunks for a binary patch", () => {
    const { preamble, hunks } = groupDiffHunks(
      parsePatch("diff --git a/x.png b/x.png\nBinary files a/x.png and b/x.png differ"),
    );
    expect(hunks).toEqual([]);
    expect(preamble).toHaveLength(2);
  });
});

describe("selectionLineRange", () => {
  const text = "one\ntwo\nthree\nfour";

  it("maps offsets to the lines they span", () => {
    expect(selectionLineRange(text, 0, 3)).toEqual({ startLine: 1, endLine: 1 });
    expect(selectionLineRange(text, 4, 13)).toEqual({ startLine: 2, endLine: 3 });
    expect(selectionLineRange(text, 5, 5)).toEqual({ startLine: 2, endLine: 2 });
  });

  it("does not claim the next line when the selection ends at its start", () => {
    // Selects "one\n" — the caret end sits at the start of line 2.
    expect(selectionLineRange(text, 0, 4)).toEqual({ startLine: 1, endLine: 1 });
  });

  it("clamps and orders offsets", () => {
    expect(selectionLineRange(text, 999, -5)).toEqual({ startLine: 1, endLine: 4 });
  });
});

describe("commentTargetKey + languageFromPath", () => {
  it("keys drafts by scope/kind/path/range, not snippet text", () => {
    const a = fileSelectionTarget("a.ts", "first version", 3, 5);
    const b = fileSelectionTarget("a.ts", "edited version", 3, 5);
    expect(commentTargetKey(a)).toBe(commentTargetKey(b));
    expect(commentTargetKey(a)).not.toBe(commentTargetKey(fileSelectionTarget("a.ts", "x", 3, 6)));
    expect(commentTargetKey(wholeFileTarget("a.ts"))).not.toBe(commentTargetKey(a));
  });

  it("derives fence languages from extensions", () => {
    expect(languageFromPath("src/app.tsx")).toBe("tsx");
    expect(languageFromPath("Makefile")).toBe("");
    expect(languageFromPath(".gitignore")).toBe("");
    expect(languageFromPath("dir.with.dots/file")).toBe("");
  });
});

describe("CommentDraftStore", () => {
  it("keeps drafts and open targets per pane, and clears on demand", () => {
    const store = new CommentDraftStore();
    const target = wholeFileTarget("a.ts");
    const key = commentTargetKey(target);

    expect(store.getDraft(key)).toBe("");
    store.setDraft(key, DARIJA);
    expect(store.getDraft(key)).toBe(DARIJA);
    store.setDraft(key, "");
    expect(store.getDraft(key)).toBe("");

    store.setDraft(key, "keep me");
    store.clearDraft(key);
    expect(store.getDraft(key)).toBe("");

    expect(store.getOpen("files")).toBeNull();
    store.setOpen("files", target);
    expect(store.getOpen("files")).toBe(target);
    expect(store.getOpen("changes")).toBeNull();
    store.setOpen("files", null);
    expect(store.getOpen("files")).toBeNull();
  });
});
