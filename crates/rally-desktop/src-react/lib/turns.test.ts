import { describe, expect, it } from "vitest";

import type { MessageInfo } from "./api";
import { deriveTurns, mergeTurnEdits, toolPartEdits } from "./turns";

const user = (id: string, text: string): MessageInfo => ({
  id,
  type: "user",
  text,
  time: { created: 1000 },
});

const assistant = (id: string, content: MessageInfo["content"]): MessageInfo => ({
  id,
  type: "assistant",
  content,
  time: { created: 2000, completed: 3000 },
});

describe("deriveTurns", () => {
  it("groups assistant edits under the user message that opened the turn", () => {
    const turns = deriveTurns([
      user("msg_1", "fix the parser"),
      assistant("msg_2", [
        {
          type: "tool",
          name: "edit",
          state: {
            status: "completed",
            input: { path: "src/parse.ts" },
            metadata: {
              files: [
                { file: "src/parse.ts", status: "modified", additions: 4, deletions: 2, patch: "@@ -1 +1 @@" },
              ],
            },
          },
        },
        { type: "text", text: "done" },
      ]),
      user("msg_3", "now the tests"),
      assistant("msg_4", [{ type: "text", text: "no edits here" }]),
    ]);
    expect(turns).toHaveLength(2);
    expect(turns[0].userMessageId).toBe("msg_1");
    expect(turns[0].edits).toHaveLength(1);
    expect(turns[0].additions).toBe(4);
    expect(turns[0].deletions).toBe(2);
    expect(turns[0].totalsPartial).toBe(false);
    expect(turns[1].edits).toHaveLength(0);
  });

  it("synthetic messages do not open turns and pre-turn assistants are ignored", () => {
    const turns = deriveTurns([
      assistant("msg_0", [{ type: "text", text: "orphan" }]),
      { id: "msg_s", type: "synthetic", text: "<subagent>report</subagent>" },
      user("msg_1", "go"),
    ]);
    expect(turns).toHaveLength(1);
    expect(turns[0].assistantMessages).toBe(0);
  });

  it("falls back to the edit tool's input path and marks totals partial", () => {
    const turns = deriveTurns([
      user("msg_1", "write it"),
      assistant("msg_2", [
        { type: "tool", name: "write", state: { status: "completed", input: { path: "src/new.ts" } } },
        // A failed edit may not have landed; it must not be claimed.
        { type: "tool", name: "edit", state: { status: "error", input: { path: "src/bad.ts" } } },
        // Shell changes are invisible to derivation — never invented.
        { type: "tool", name: "shell", state: { status: "completed", input: { command: "sed -i s/a/b/ x" } } },
      ]),
    ]);
    expect(turns[0].edits).toEqual([{ file: "src/new.ts", tool: "write" }]);
    expect(turns[0].totalsPartial).toBe(true);
  });
});

describe("toolPartEdits", () => {
  it("prefers recorded metadata files over the input path", () => {
    const edits = toolPartEdits({
      name: "patch",
      state: {
        status: "completed",
        input: { path: "ignored.ts" },
        metadata: { files: [{ path: "a.ts", additions: 1 }, { file: "b.ts", deletions: 3 }] },
      },
    });
    expect(edits.map((e) => e.file)).toEqual(["a.ts", "b.ts"]);
  });

  it("returns nothing for non-edit tools without metadata", () => {
    expect(
      toolPartEdits({ name: "read", state: { status: "completed", input: { path: "a.ts" } } }),
    ).toEqual([]);
  });
});

describe("mergeTurnEdits", () => {
  it("merges per file, sums counts, keeps the last patch", () => {
    const merged = mergeTurnEdits([
      { file: "b.ts", tool: "edit", additions: 1, deletions: 0, patch: "first" },
      { file: "a.ts", tool: "write" },
      { file: "b.ts", tool: "edit", additions: 2, deletions: 1, patch: "second" },
    ]);
    expect(merged.map((e) => e.file)).toEqual(["a.ts", "b.ts"]);
    expect(merged[1]).toMatchObject({ additions: 3, deletions: 1, patch: "second" });
    expect(merged[0].additions).toBeUndefined();
  });
});
