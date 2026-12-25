import { describe, expect, it } from "vitest";

import {
  cycleIndex,
  directoryLabel,
  parseTerminalLayout,
  reorderIds,
  terminalTabLabel,
} from "./terminalTabs";

const info = (partial: Record<string, unknown>) =>
  ({
    userTitle: null,
    foregroundProcess: null,
    cwd: "",
    command: "",
    ...partial,
  }) as never;

describe("terminalTabLabel", () => {
  it("user title (rename) wins over everything", () => {
    expect(
      terminalTabLabel(info({ userTitle: "Build", foregroundProcess: "vim", cwd: "/a/b" }), "T"),
    ).toBe("Build");
  });
  it("foreground process plus cwd basename", () => {
    expect(terminalTabLabel(info({ foregroundProcess: "cargo", cwd: "/home/x/rally/" }), "T")).toBe(
      "cargo · rally",
    );
  });
  it("cwd basename, then shell, then fallback", () => {
    expect(terminalTabLabel(info({ cwd: "/home/x/project" }), "T")).toBe("project");
    expect(terminalTabLabel(info({ command: "/bin/zsh" }), "T")).toBe("zsh");
    expect(terminalTabLabel(info({}), "Terminal 2")).toBe("Terminal 2");
    expect(terminalTabLabel(null, "Terminal 2")).toBe("Terminal 2");
    expect(directoryLabel("/work/tree-a", "T")).toBe("tree-a");
    expect(directoryLabel(undefined, "T")).toBe("T");
  });
});

describe("reorderIds / cycleIndex", () => {
  it("drag reorder clamps and ignores unknown ids", () => {
    expect(reorderIds(["a", "b", "c"], "a", 2)).toEqual(["b", "c", "a"]);
    expect(reorderIds(["a", "b", "c"], "c", 0)).toEqual(["c", "a", "b"]);
    expect(reorderIds(["a"], "x", 0)).toEqual(["a"]);
  });
  it("cycles with wrap-around", () => {
    expect(cycleIndex(2, 3, 1)).toBe(0);
    expect(cycleIndex(0, 3, -1)).toBe(2);
    expect(cycleIndex(0, 0, 1)).toBe(-1);
  });
});

describe("parseTerminalLayout", () => {
  it("round-trips groups, order and active index", () => {
    const layout = parseTerminalLayout(
      JSON.stringify({
        groups: [
          { label: "Build", customLabel: true, splitDirection: "vertical", terminalIds: ["p1", "p2"] },
          { label: "project", customLabel: false, splitDirection: "horizontal", terminalIds: ["p3"] },
        ],
        activeGroupIndex: 1,
      }),
    );
    expect(layout?.groups.map((g) => g.terminalIds)).toEqual([["p1", "p2"], ["p3"]]);
    expect(layout?.activeGroupIndex).toBe(1);
  });
  it("rejects garbage and empty groups", () => {
    expect(parseTerminalLayout(null)).toBeNull();
    expect(parseTerminalLayout("nope")).toBeNull();
    expect(parseTerminalLayout('{"groups":[{"terminalIds":[]}]}')).toBeNull();
  });
});
