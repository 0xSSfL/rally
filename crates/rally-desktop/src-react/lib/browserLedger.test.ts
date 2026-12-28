import { describe, expect, it, vi } from "vitest";

import type { BrowserCommandObservation } from "./browserAgent";
import {
  BrowserLedger,
  buildLedgerEntry,
  estimateResultBytes,
} from "./browserLedger";

function observation(
  overrides: Partial<BrowserCommandObservation> = {},
): BrowserCommandObservation {
  return {
    time: 1_000_000,
    op: "click",
    source: "codemode",
    durationMs: 42,
    ref: "e7",
    beforeUrl: "https://example.com/home",
    beforeTitle: "Home",
    beforeGeneration: 3,
    afterUrl: "https://example.com/home",
    afterTitle: "Home",
    outcome: {
      type: "success",
      value: { changed: ['[ref=e8] status "Saved"'], removed: 2 },
    },
    ...overrides,
  };
}

describe("buildLedgerEntry", () => {
  it("records op/ref/duration/diff shape without retaining content", () => {
    const entry = buildLedgerEntry(observation(), 1);
    expect(entry).toMatchObject({
      id: 1,
      op: "click",
      source: "codemode",
      status: "success",
      durationMs: 42,
      ref: "e7",
      changedCount: 1,
      removedCount: 2,
      url: "https://example.com/home",
      title: "Home",
      flags: [],
    });
    expect(entry.diffBytes).toBeGreaterThan(0);
    expect(JSON.stringify(entry)).not.toContain("Saved");
  });

  it("scrubs secrets from url/title and caps them", () => {
    const entry = buildLedgerEntry(
      observation({
        afterUrl:
          "https://user:hunter2@example.com/cb?token=abc123secret&next=/home",
        afterTitle: "Bearer abcdefghijklmnop session page",
      }),
      1,
    );
    const serialized = JSON.stringify(entry);
    expect(serialized).not.toContain("hunter2");
    expect(serialized).not.toContain("abc123secret");
    expect(serialized).not.toContain("abcdefghijklmnop");
    expect(entry.url).toContain("next=/home");
  });

  it("drops a ref that is not ref-shaped (never stores raw input)", () => {
    const entry = buildLedgerEntry(
      observation({ op: "fill", ref: "my password is hunter2" }),
      1,
    );
    expect(entry.ref).toBeUndefined();
    expect(JSON.stringify(entry)).not.toContain("hunter2");
  });

  it("flags failure + stale generation with retry guidance", () => {
    const entry = buildLedgerEntry(
      observation({
        outcome: { type: "failure", code: "stale_generation" },
        commandGeneration: 2,
      }),
      1,
    );
    expect(entry.status).toBe("failure");
    expect(entry.errorCode).toBe("stale_generation");
    expect(entry.flags).toContain("failed");
    expect(entry.flags).toContain("stale_generation");
    expect(entry.guidance).toMatch(/fresh snapshot/i);
  });

  it("flags page change on url or title change", () => {
    const byUrl = buildLedgerEntry(
      observation({ afterUrl: "https://example.com/done", afterTitle: "Done" }),
      1,
    );
    expect(byUrl.flags).toContain("page_changed");
    const byTitle = buildLedgerEntry(
      observation({ afterTitle: "Home (1 new)" }),
      2,
    );
    expect(byTitle.flags).toContain("page_changed");
  });

  it("flags a repeated identical action inside the window, not after", () => {
    const ledger = new BrowserLedger();
    ledger.record(observation({ op: "snapshot", ref: undefined }));
    const repeat = ledger.record(
      observation({ op: "snapshot", ref: undefined, time: 1_002_000 }),
    );
    expect(repeat.flags).toContain("repeated_action");
    expect(repeat.guidance).toMatch(/reuse the previous/i);
    const later = ledger.record(
      observation({ op: "snapshot", ref: undefined, time: 1_030_000 }),
    );
    expect(later.flags).not.toContain("repeated_action");
  });

  it("does not flag a different ref as a repeat", () => {
    const ledger = new BrowserLedger();
    ledger.record(observation({ ref: "e7" }));
    const next = ledger.record(observation({ ref: "e9", time: 1_001_000 }));
    expect(next.flags).not.toContain("repeated_action");
  });

  it("marks suppressed results and unknown error codes safely", () => {
    const entry = buildLedgerEntry(
      observation({
        resultSuppressed: true,
        outcome: { type: "failure", code: "weird code with spaces" },
      }),
      1,
    );
    expect(entry.flags).toContain("result_suppressed");
    expect(entry.errorCode).toBe("desktop_error");
  });
});

describe("BrowserLedger", () => {
  it("caps entries, dropping the oldest", () => {
    const ledger = new BrowserLedger(3);
    for (let i = 0; i < 5; i++) {
      ledger.record(
        observation({ time: 1_000_000 + i * 10_000, ref: `e${i}` }),
      );
    }
    expect(ledger.entries()).toHaveLength(3);
    expect(ledger.entries().map((entry) => entry.id)).toEqual([3, 4, 5]);
  });

  it("clear empties and notifies; export is scrubbed JSON", () => {
    const ledger = new BrowserLedger();
    const listener = vi.fn();
    ledger.subscribe(listener);
    ledger.record(
      observation({
        afterUrl: "https://example.com/?session=supersecretvalue",
      }),
    );
    const exported = ledger.exportJson(new Date("2026-12-28T00:00:00Z"));
    expect(exported).not.toContain("supersecretvalue");
    expect(JSON.parse(exported)).toMatchObject({ count: 1 });
    ledger.clear();
    expect(ledger.entries()).toHaveLength(0);
    expect(listener).toHaveBeenCalledTimes(2);
  });
});

describe("estimateResultBytes", () => {
  it("estimates without serializing and caps huge payloads", () => {
    expect(
      estimateResultBytes({ content: "x".repeat(100) }).bytes,
    ).toBeGreaterThan(100);
    const huge = estimateResultBytes({ data: "A".repeat(5_000_000) });
    expect(huge.capped).toBe(true);
    expect(huge.bytes).toBeLessThanOrEqual(262_144);
  });
});
