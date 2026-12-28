import { describe, expect, it } from "vitest";

import {
  clampIdleMinutes,
  dormantEligible,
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
  it("defaults to enabled, 30 minutes", () => {
    expect(parseDormantPrefs(null)).toEqual({ enabled: true, idleMinutes: 30 });
    expect(parseDormantPrefs("not json")).toEqual({
      enabled: true,
      idleMinutes: 30,
    });
    expect(parseDormantPrefs("[1]")).toEqual({ enabled: true, idleMinutes: 30 });
  });

  it("round-trips stored prefs and clamps the minutes", () => {
    expect(parseDormantPrefs('{"enabled":false,"idleMinutes":45}')).toEqual({
      enabled: false,
      idleMinutes: 45,
    });
    expect(parseDormantPrefs('{"enabled":true,"idleMinutes":0}').idleMinutes).toBe(1);
    expect(
      parseDormantPrefs('{"enabled":true,"idleMinutes":99999}').idleMinutes,
    ).toBe(24 * 60);
    expect(
      parseDormantPrefs('{"enabled":"yes","idleMinutes":"soon"}'),
    ).toEqual({ enabled: true, idleMinutes: 30 });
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
