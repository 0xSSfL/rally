import { describe, expect, it } from "vitest";

import {
  DEFAULT_DORMANT_PREFS,
  assessMemoryPressure,
  clampIdleMinutes,
  clampWarmCap,
  dormantEligible,
  effectiveIdleMinutes,
  mergeDormantSweep,
  parseDormantPrefs,
  parseDormantSweepRecord,
  planDormantSweep,
  type DormantCandidate,
  type DormantContext,
} from "./dormant";

const NOW = 1_800_000_000_000;
const MINUTE = 60_000;

/** A sleeping pane, idle for an hour: eligible unless a test says otherwise. */
function candidate(overrides: Partial<DormantCandidate> = {}): DormantCandidate {
  return {
    id: "changes",
    lastActiveAt: NOW - 60 * MINUTE,
    visible: false,
    focused: false,
    busy: false,
    pendingApproval: false,
    audioPlaying: false,
    ...overrides,
  };
}

function context(overrides: Partial<DormantContext> = {}): DormantContext {
  return { enabled: true, idleMinutes: 30, now: NOW, ...overrides };
}

describe("dormantEligible hard rules", () => {
  it("sweeps a pane idle past the threshold", () => {
    expect(dormantEligible(candidate(), context())).toBe(true);
  });

  it.each([
    ["visible (active pane)", { visible: true }],
    ["focused", { focused: true }],
    ["busy / running session", { busy: true }],
    ["pending permission or question", { pendingApproval: true }],
    ["audio playing", { audioPlaying: true }],
  ] as const)("never sweeps a %s surface", (_label, overrides) => {
    expect(dormantEligible(candidate(overrides), context())).toBe(false);
    // Not even on a manual "Sweep now".
    expect(
      dormantEligible(candidate(overrides), context({ force: true })),
    ).toBe(false);
  });
});

describe("dormantEligible idle threshold", () => {
  it("keeps a pane idle for less than the threshold", () => {
    expect(
      dormantEligible(candidate({ lastActiveAt: NOW - 29 * MINUTE }), context()),
    ).toBe(false);
  });

  it("sweeps exactly at the threshold", () => {
    expect(
      dormantEligible(candidate({ lastActiveAt: NOW - 30 * MINUTE }), context()),
    ).toBe(true);
  });

  it("honours a custom threshold", () => {
    const idle10 = candidate({ lastActiveAt: NOW - 10 * MINUTE });
    expect(dormantEligible(idle10, context({ idleMinutes: 5 }))).toBe(true);
    expect(dormantEligible(idle10, context({ idleMinutes: 15 }))).toBe(false);
  });

  it("fails closed on unknown or future activity timestamps", () => {
    expect(dormantEligible(candidate({ lastActiveAt: 0 }), context())).toBe(false);
    expect(
      dormantEligible(candidate({ lastActiveAt: NOW + MINUTE }), context()),
    ).toBe(false);
    expect(
      dormantEligible(candidate({ lastActiveAt: Number.NaN }), context()),
    ).toBe(false);
  });
});

describe("dormantEligible enabled / force", () => {
  it("never sweeps automatically while disabled", () => {
    expect(dormantEligible(candidate(), context({ enabled: false }))).toBe(false);
  });

  it("manual sweep bypasses disabled and the idle threshold", () => {
    const justUsed = candidate({ lastActiveAt: NOW - MINUTE });
    expect(
      dormantEligible(justUsed, context({ enabled: false, force: true })),
    ).toBe(true);
  });

  it("manualOnly surfaces (browser pane) are never swept automatically", () => {
    const browser = candidate({ id: "browser", manualOnly: true });
    expect(dormantEligible(browser, context())).toBe(false);
    expect(dormantEligible(browser, context({ enabled: false }))).toBe(false);
    // Manual Sweep now may close it, still under the hard rules.
    expect(dormantEligible(browser, context({ force: true }))).toBe(true);
    expect(
      dormantEligible(
        candidate({ id: "browser", manualOnly: true, busy: true }),
        context({ force: true }),
      ),
    ).toBe(false);
    expect(
      dormantEligible(
        candidate({ id: "browser", manualOnly: true, pendingApproval: true }),
        context({ force: true }),
      ),
    ).toBe(false);
  });
});

describe("planDormantSweep", () => {
  it("returns only the eligible ids, in order", () => {
    const plan = planDormantSweep(
      [
        candidate({ id: "details", visible: true }),
        candidate({ id: "browser", manualOnly: true }),
        candidate({ id: "team", busy: true }),
        candidate({ id: "changes" }),
        candidate({ id: "files" }),
        candidate({ id: "terminal", audioPlaying: true }),
      ],
      context(),
    );
    expect(plan).toEqual(["changes", "files"]);
    // Manual sweep includes the browser pane.
    expect(
      planDormantSweep(
        [candidate({ id: "browser", manualOnly: true })],
        context({ force: true }),
      ),
    ).toEqual(["browser"]);
  });

  it("plans nothing while disabled", () => {
    expect(planDormantSweep([candidate()], context({ enabled: false }))).toEqual(
      [],
    );
  });
});

describe("parseDormantPrefs", () => {
  it("defaults to enabled, 30 minutes, caps 3 panes / 4 terminals, pressure on", () => {
    expect(DEFAULT_DORMANT_PREFS).toEqual({
      enabled: true,
      idleMinutes: 30,
      maxWarmPanes: 3,
      maxWarmTerminals: 4,
      memoryPressureEnabled: true,
    });
    expect(parseDormantPrefs(null)).toEqual(DEFAULT_DORMANT_PREFS);
    expect(parseDormantPrefs("not json")).toEqual(DEFAULT_DORMANT_PREFS);
    expect(parseDormantPrefs("[1]")).toEqual(DEFAULT_DORMANT_PREFS);
  });

  it("migrates pre-cap stored prefs to the default caps", () => {
    expect(parseDormantPrefs('{"enabled":false,"idleMinutes":45}')).toEqual({
      ...DEFAULT_DORMANT_PREFS,
      enabled: false,
      idleMinutes: 45,
    });
  });

  it("round-trips stored prefs and clamps minutes and caps", () => {
    expect(
      parseDormantPrefs(
        '{"enabled":true,"idleMinutes":0,"maxWarmPanes":0,"maxWarmTerminals":99,"memoryPressureEnabled":false}',
      ),
    ).toEqual({
      enabled: true,
      idleMinutes: 1,
      maxWarmPanes: 1,
      maxWarmTerminals: 36,
      memoryPressureEnabled: false,
    });
    expect(
      parseDormantPrefs('{"enabled":true,"idleMinutes":99999}').idleMinutes,
    ).toBe(24 * 60);
    expect(
      parseDormantPrefs(
        '{"enabled":"yes","idleMinutes":"soon","maxWarmPanes":"many","memoryPressureEnabled":"yes"}',
      ),
    ).toEqual(DEFAULT_DORMANT_PREFS);
  });
});

describe("clampWarmCap", () => {
  it("rounds, bounds, and falls back on garbage", () => {
    expect(clampWarmCap(3.6, 3, 12)).toBe(4);
    expect(clampWarmCap(-2, 3, 12)).toBe(1);
    expect(clampWarmCap(50, 3, 12)).toBe(12);
    expect(clampWarmCap(Number.NaN, 3, 12)).toBe(3);
    expect(clampWarmCap(undefined, 4, 36)).toBe(4);
  });
});

describe("clampIdleMinutes", () => {
  it("rounds and bounds", () => {
    expect(clampIdleMinutes(30.6)).toBe(31);
    expect(clampIdleMinutes(-5)).toBe(1);
    expect(clampIdleMinutes(Number.NaN)).toBe(30);
  });
});

describe("mergeDormantSweep", () => {
  it("merges pane and terminal sweeps from the same tick", () => {
    const merged = mergeDormantSweep(
      { at: NOW, freed: ["browser", "changes"], heapBeforeBytes: 100 },
      { at: NOW + 2_000, freed: ["terminal", "browser"], heapAfterBytes: 80 },
    );
    expect(merged).toEqual({
      at: NOW + 2_000,
      freed: ["browser", "changes", "terminal"],
      heapBeforeBytes: 100,
      heapAfterBytes: 80,
    });
  });

  it("starts a fresh record after the merge window", () => {
    const next = { at: NOW + 60_000, freed: ["files"] };
    expect(mergeDormantSweep({ at: NOW, freed: ["browser"] }, next)).toEqual(next);
    expect(mergeDormantSweep(null, next)).toEqual(next);
  });
});

describe("parseDormantSweepRecord", () => {
  it("parses a stored record and rejects malformed input", () => {
    expect(
      parseDormantSweepRecord('{"at":123,"freed":["browser"],"heapAfterBytes":7}'),
    ).toEqual({ at: 123, freed: ["browser"], heapAfterBytes: 7 });
    expect(parseDormantSweepRecord(null)).toBeNull();
    expect(parseDormantSweepRecord('{"freed":[]}')).toBeNull();
    expect(parseDormantSweepRecord("nope")).toBeNull();
  });
});

describe("planDormantSweep LRU caps", () => {
  /** Warm pane used `minutesAgo` ago — inside the 30 min idle window. */
  const warmPane = (id: string, minutesAgo: number, extra = {}) =>
    candidate({ id, lastActiveAt: NOW - minutesAgo * MINUTE, ...extra });
  const warmTerminal = (id: string, minutesAgo: number, extra = {}) =>
    candidate({
      id,
      kind: "terminal" as const,
      lastActiveAt: NOW - minutesAgo * MINUTE,
      ...extra,
    });

  it("evicts least recently used panes beyond the cap, even if idle < threshold", () => {
    const plan = planDormantSweep(
      [
        warmPane("details", 1, { visible: true }),
        warmPane("files", 2),
        warmPane("changes", 5),
        warmPane("team", 9),
        warmPane("github", 20),
      ],
      context({ maxWarmPanes: 3 }),
    );
    // Keep details/files/changes (3 warmest); evict LRU-first.
    expect(plan).toEqual(["github", "team"]);
  });

  it("caps terminals separately from panes", () => {
    const plan = planDormantSweep(
      [
        warmPane("details", 1, { visible: true }),
        warmPane("files", 2),
        warmPane("changes", 3),
        warmPane("team", 4),
        warmTerminal("term-1", 1, { visible: true }),
        warmTerminal("term-2", 2),
        warmTerminal("term-3", 3),
        warmTerminal("term-4", 4),
        warmTerminal("term-5", 5),
        warmTerminal("term-6", 6),
      ],
      context({ maxWarmPanes: 3, maxWarmTerminals: 4 }),
    );
    expect(plan).toEqual(["term-6", "term-5", "team"]);
  });

  it("does nothing at or under the cap, and nothing without a cap", () => {
    const panes = [warmPane("files", 2), warmPane("changes", 5)];
    expect(planDormantSweep(panes, context({ maxWarmPanes: 3 }))).toEqual([]);
    expect(planDormantSweep(panes, context({ maxWarmPanes: 2 }))).toEqual([]);
    expect(planDormantSweep(panes, context())).toEqual([]);
  });

  it("never evicts protected surfaces for the cap; they count toward it", () => {
    const plan = planDormantSweep(
      [
        warmPane("details", 1, { visible: true }),
        warmPane("files", 2),
        warmPane("changes", 3),
        // Oldest, but the browser is never auto-swept: it stays warm
        // past the cap and the next-oldest evictable pane goes instead.
        warmPane("browser", 25, { manualOnly: true }),
        warmPane("team", 10),
      ],
      context({ maxWarmPanes: 3 }),
    );
    expect(plan).toEqual(["team"]);
  });

  it.each([
    ["visible", { visible: true }],
    ["focused", { focused: true }],
    ["busy", { busy: true }],
    ["pending permission or question", { pendingApproval: true }],
    ["audio playing", { audioPlaying: true }],
    ["exempt (ephemeral/exited terminal)", { exempt: true }],
  ] as const)("cap never evicts a %s surface", (_label, extra) => {
    const plan = planDormantSweep(
      [
        warmTerminal("term-1", 1, { visible: true }),
        warmTerminal("term-2", 2),
        warmTerminal("term-3", 3),
        warmTerminal("term-4", 4),
        // LRU beyond the cap of 4, but protected:
        warmTerminal("term-5", 20, extra),
      ],
      context({ maxWarmTerminals: 4 }),
    );
    expect(plan).toEqual([]);
  });

  it("unknown/future timestamps rank most-recent for the cap (fail closed)", () => {
    const plan = planDormantSweep(
      [
        warmPane("details", 1, { visible: true }),
        warmPane("files", 2),
        candidate({ id: "changes", lastActiveAt: 0 }),
        warmPane("team", 9),
      ],
      context({ maxWarmPanes: 3 }),
    );
    expect(plan).toEqual(["team"]);
  });

  it("never cap-evicts unknown/future/NaN timestamps, even spilling past the cap", () => {
    // Unknowns alone exceed the cap: they rank most-recent, spill
    // into the excess tail, and must still not be evicted — cap
    // eviction requires a provable timestamp.
    const unknowns = [
      candidate({ id: "a", lastActiveAt: 0 }),
      candidate({ id: "b", lastActiveAt: NOW + MINUTE }),
      candidate({ id: "c", lastActiveAt: Number.NaN }),
      candidate({ id: "d", lastActiveAt: Number.POSITIVE_INFINITY }),
    ];
    expect(planDormantSweep(unknowns, context({ maxWarmPanes: 1 }))).toEqual(
      [],
    );
    expect(
      planDormantSweep(
        unknowns.map((c) => ({ ...c, kind: "terminal" as const })),
        context({ maxWarmTerminals: 2 }),
      ),
    ).toEqual([]);
  });

  it("unknown timestamps count toward the cap; provable LRU beyond them still goes", () => {
    const plan = planDormantSweep(
      [
        candidate({ id: "unknown-1", lastActiveAt: 0 }),
        candidate({ id: "unknown-2", lastActiveAt: NOW + MINUTE }),
        warmPane("files", 2),
        warmPane("team", 9),
      ],
      context({ maxWarmPanes: 2 }),
    );
    // The two unprovable panes occupy the cap and are never evicted;
    // the provable panes beyond it are cap excess, LRU-first.
    expect(plan).toEqual(["team", "files"]);
  });

  it("cap eviction respects enabled=false; manual sweep ignores caps", () => {
    const panes = [
      warmPane("files", 2),
      warmPane("changes", 5),
      warmPane("team", 9),
      warmPane("github", 20),
    ];
    expect(
      planDormantSweep(panes, context({ enabled: false, maxWarmPanes: 3 })),
    ).toEqual([]);
    // Manual sweep frees every unprotected surface, cap or not.
    expect(
      planDormantSweep(panes, context({ force: true, maxWarmPanes: 3 })),
    ).toEqual(["github", "team", "changes", "files"]);
  });

  it("idle-eligible and cap excess union, LRU-first", () => {
    const plan = planDormantSweep(
      [
        warmPane("details", 1, { visible: true }),
        warmPane("files", 2),
        warmPane("changes", 3),
        warmPane("team", 8), // cap excess only
        candidate({ id: "github", lastActiveAt: NOW - 90 * MINUTE }), // both
      ],
      context({ maxWarmPanes: 3 }),
    );
    expect(plan).toEqual(["github", "team"]);
  });
});

describe("memory pressure tier", () => {
  it("shortens idle to 10 minutes under high pressure, never lengthens", () => {
    expect(effectiveIdleMinutes(30, true)).toBe(10);
    expect(effectiveIdleMinutes(5, true)).toBe(5);
    expect(effectiveIdleMinutes(30, false)).toBe(30);
    expect(effectiveIdleMinutes(30, undefined)).toBe(30);
  });

  it("sweeps a 12-minute-idle pane only under pressure, LRU-first", () => {
    const panes = [
      candidate({ id: "files", lastActiveAt: NOW - 12 * MINUTE }),
      candidate({ id: "changes", lastActiveAt: NOW - 20 * MINUTE }),
      candidate({ id: "team", lastActiveAt: NOW - 5 * MINUTE }),
    ];
    expect(planDormantSweep(panes, context())).toEqual([]);
    expect(planDormantSweep(panes, context({ memoryPressure: true }))).toEqual(
      ["changes", "files"],
    );
  });

  it("pressure never overrides the hard rules or the browser exemption", () => {
    const panes = [
      candidate({ id: "browser", manualOnly: true, lastActiveAt: NOW - 20 * MINUTE }),
      candidate({ id: "team", busy: true, lastActiveAt: NOW - 20 * MINUTE }),
      candidate({ id: "files", audioPlaying: true, lastActiveAt: NOW - 20 * MINUTE }),
      candidate({ id: "changes", pendingApproval: true, lastActiveAt: NOW - 20 * MINUTE }),
      candidate({ id: "details", visible: true, lastActiveAt: NOW - 20 * MINUTE }),
    ];
    expect(planDormantSweep(panes, context({ memoryPressure: true }))).toEqual(
      [],
    );
  });

  it("enters high at 75% heap, exits only below 60% (hysteresis)", () => {
    const at = (ratio: number) => ({
      heapUsedBytes: ratio * 1000,
      heapLimitBytes: 1000,
    });
    expect(assessMemoryPressure(at(0.74), "normal")).toBe("normal");
    expect(assessMemoryPressure(at(0.75), "normal")).toBe("high");
    // Hovering between the lines keeps the previous level: no flapping.
    expect(assessMemoryPressure(at(0.65), "high")).toBe("high");
    expect(assessMemoryPressure(at(0.65), "normal")).toBe("normal");
    expect(assessMemoryPressure(at(0.59), "high")).toBe("normal");
  });

  it("low device memory lowers the heap lines", () => {
    const signals = (ratio: number) => ({
      heapUsedBytes: ratio * 1000,
      heapLimitBytes: 1000,
      deviceMemoryGb: 2,
    });
    expect(assessMemoryPressure(signals(0.59), "normal")).toBe("normal");
    expect(assessMemoryPressure(signals(0.6), "normal")).toBe("high");
    expect(assessMemoryPressure(signals(0.5), "high")).toBe("high");
    expect(assessMemoryPressure(signals(0.44), "high")).toBe("normal");
    // A roomy device keeps the standard lines.
    expect(
      assessMemoryPressure({ ...signals(0.65), deviceMemoryGb: 8 }, "normal"),
    ).toBe("normal");
  });

  it("device memory alone: ≤2 GB is high, more is normal", () => {
    expect(assessMemoryPressure({ deviceMemoryGb: 2 }, "normal")).toBe("high");
    expect(assessMemoryPressure({ deviceMemoryGb: 1 }, "normal")).toBe("high");
    expect(assessMemoryPressure({ deviceMemoryGb: 4 }, "high")).toBe("normal");
  });

  it("no signals at all: normal, tier inert, never estimated", () => {
    expect(assessMemoryPressure({}, "normal")).toBe("normal");
    expect(assessMemoryPressure({}, "high")).toBe("normal");
    expect(
      assessMemoryPressure({ heapUsedBytes: 900 }, "normal"),
    ).toBe("normal");
    expect(
      assessMemoryPressure({ heapUsedBytes: 900, heapLimitBytes: 0 }, "normal"),
    ).toBe("normal");
  });
});
