import { describe, expect, it, vi } from "vitest";

import type { BrowserCommandObservation } from "./browserAgent";
import {
  BrowserLedger,
  buildLedgerEntry,
  estimateResultBytes,
  ledgerUrl,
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

  it("strips query/fragment/userinfo from the url and scrubs the title", () => {
    const entry = buildLedgerEntry(
      observation({
        afterUrl:
          "https://user:hunter2@example.com/cb?token=abc123secret&next=/home#frag-secret",
        afterTitle: "Bearer abcdefghijklmnop session page",
      }),
      1,
    );
    const serialized = JSON.stringify(entry);
    expect(serialized).not.toContain("hunter2");
    expect(serialized).not.toContain("abc123secret");
    expect(serialized).not.toContain("abcdefghijklmnop");
    expect(serialized).not.toContain("frag-secret");
    // Origin+path only: even benign query params are not recorded.
    expect(entry.url).toBe("https://example.com/cb");
  });

  it("ledgerUrl keeps origin+path, drops content-bearing schemes", () => {
    expect(ledgerUrl("https://example.com/a/b?x=1#y")).toBe(
      "https://example.com/a/b",
    );
    expect(ledgerUrl("about:blank")).toBe("about:blank");
    expect(ledgerUrl("data:text/html,secret-page")).toBeUndefined();
    expect(ledgerUrl("file:///home/user/secret.txt")).toBeUndefined();
    expect(ledgerUrl("not a url with secret")).toBeUndefined();
    expect(ledgerUrl(undefined)).toBeUndefined();
  });

  it("records only allowlisted ops; anything else becomes unknown", () => {
    for (const op of ["fill hunter2", "evil.op", "snapshot ", ""]) {
      const entry = buildLedgerEntry(observation({ op }), 1);
      expect(entry.op).toBe("unknown");
      expect(JSON.stringify(entry)).not.toContain("hunter2");
    }
    expect(buildLedgerEntry(observation({ op: "tabs.list" }), 1).op).toBe(
      "tabs.list",
    );
  });

  it("drops a ref that is not e<digits> (never stores raw input)", () => {
    for (const ref of ["my password is hunter2", "e", "e7x", "E7", "ref_e7"]) {
      const entry = buildLedgerEntry(observation({ op: "fill", ref }), 1);
      expect(entry.ref).toBeUndefined();
      expect(JSON.stringify(entry)).not.toContain("hunter2");
    }
    expect(buildLedgerEntry(observation({ ref: "e141" }), 1).ref).toBe("e141");
  });

  it("counts inline result file bytes in resultBytes, capped", () => {
    const entry = buildLedgerEntry(
      observation({ resultFileBytes: 1_000 }),
      1,
    );
    const withoutFiles = buildLedgerEntry(observation(), 2);
    expect(entry.resultBytes).toBe(withoutFiles.resultBytes + 1_000);
    const huge = buildLedgerEntry(
      observation({ resultFileBytes: 5_000_000 }),
      3,
    );
    expect(huge.resultBytes).toBe(262_144);
    expect(huge.resultBytesCapped).toBe(true);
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

  it("flags repeated tabs.list but never click/fill/find repeats", () => {
    const tabs = new BrowserLedger();
    tabs.record(observation({ op: "tabs.list", ref: undefined }));
    const tabsRepeat = tabs.record(
      observation({ op: "tabs.list", ref: undefined, time: 1_001_000 }),
    );
    expect(tabsRepeat.flags).toContain("repeated_action");

    for (const op of ["click", "fill", "find"]) {
      const ledger = new BrowserLedger();
      ledger.record(observation({ op }));
      const repeat = ledger.record(observation({ op, time: 1_001_000 }));
      expect(repeat.flags).not.toContain("repeated_action");
      expect(repeat.guidance).toBeUndefined();
    }
  });

  it("does not flag a repeat after a failed or suppressed previous", () => {
    const failed = new BrowserLedger();
    failed.record(
      observation({
        op: "snapshot",
        ref: undefined,
        outcome: { type: "failure", code: "timeout" },
      }),
    );
    const afterFailure = failed.record(
      observation({ op: "snapshot", ref: undefined, time: 1_001_000 }),
    );
    expect(afterFailure.flags).not.toContain("repeated_action");

    const suppressed = new BrowserLedger();
    suppressed.record(
      observation({ op: "snapshot", ref: undefined, resultSuppressed: true }),
    );
    const afterSuppressed = suppressed.record(
      observation({ op: "snapshot", ref: undefined, time: 1_001_000 }),
    );
    expect(afterSuppressed.flags).not.toContain("repeated_action");
  });

  it("failure/stale guidance outranks the repeat hint", () => {
    const ledger = new BrowserLedger();
    ledger.record(observation({ op: "snapshot", ref: undefined }));
    const stale = ledger.record(
      observation({
        op: "snapshot",
        ref: undefined,
        time: 1_001_000,
        outcome: { type: "failure", code: "stale_generation" },
        commandGeneration: 2,
      }),
    );
    expect(stale.flags).not.toContain("repeated_action");
    expect(stale.guidance).toMatch(/fresh snapshot/i);
    expect(stale.guidance).not.toMatch(/reuse the previous/i);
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
