import { describe, expect, it } from "vitest";

import {
  createTerminalRecency,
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

describe("createTerminalRecency", () => {
  it("stamps the outgoing group on tab switch, not just the incoming", () => {
    let now = 1_000;
    const recency = createTerminalRecency(() => now);
    recency.stamp(["a1", "a2"]); // tab A selected at t=1000
    now = 3_601_000; // an hour in tab A, then switch to B
    recency.switchTo(["a1", "a2"], ["b1"]);
    // A was in use until the switch: freshly used, not idle an hour.
    expect(recency.get("a1")).toBe(3_601_000);
    expect(recency.get("a2")).toBe(3_601_000);
    expect(recency.get("b1")).toBe(3_601_000);
    now = 3_662_000;
    recency.switchTo(["b1"], ["a1", "a2"]); // switch back
    expect(recency.get("b1")).toBe(3_662_000);
    expect(recency.get("a1")).toBe(3_662_000);
  });

  it("sweep-tick stamps keep the active group most-recently-used", () => {
    let now = 0;
    const recency = createTerminalRecency(() => now);
    recency.stamp(["old1"], 0);
    recency.switchTo(["old1"], ["active1"], 60_000);
    // Each sweep tick while the drawer is open restamps the active
    // group; the hidden group keeps its switch-time stamp.
    for (const tick of [120_000, 180_000, 240_000]) {
      now = tick;
      recency.stamp(["active1"]);
    }
    expect(recency.get("active1")).toBe(240_000);
    expect(recency.get("old1")).toBe(60_000);
    expect(recency.get("active1")).toBeGreaterThan(recency.get("old1"));
  });

  it("unknown panes read 0; delete and clear forget stamps", () => {
    const recency = createTerminalRecency(() => 5_000);
    expect(recency.get("never")).toBe(0);
    recency.switchTo(undefined, ["b1"]); // no outgoing group
    expect(recency.get("b1")).toBe(5_000);
    recency.delete("b1");
    expect(recency.get("b1")).toBe(0);
    recency.stamp(["c1"]);
    recency.clear();
    expect(recency.get("c1")).toBe(0);
  });
});
