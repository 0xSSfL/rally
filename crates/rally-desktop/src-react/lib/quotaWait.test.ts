import { describe, expect, it } from "vitest";

import {
  cancelQueueVisible,
  composerOwnsSession,
  countdownLabel,
  failoverIsRecent,
  healthRowMatchesWait,
  isLimitKind,
  parseRetryScheduled,
  shouldShowHealthLimit,
  waitEndedBy,
  waitReasonLabel,
  type QuotaWait,
} from "./quotaWait";

const NOW = 1_700_000_000_000;

describe("parseRetryScheduled", () => {
  it("parses a queued-until-reset wait", () => {
    const wait = parseRetryScheduled({
      sessionID: "ses_1",
      assistantMessageID: "msg_1",
      attempt: 2,
      at: NOW + 42 * 60_000,
      error: { type: "provider.quota", message: "queued until cooldown ends" },
    });
    expect(wait?.limit).toBe(true);
    expect(wait?.at).toBe(NOW + 42 * 60_000);
    expect(wait?.attempt).toBe(2);
  });

  it("classifies plain backoff as not a limit, and drops malformed payloads", () => {
    expect(
      parseRetryScheduled({
        sessionID: "ses_1",
        at: NOW + 2_000,
        error: { type: "provider.overloaded", message: "busy" },
      })?.limit,
    ).toBe(false);
    expect(parseRetryScheduled({ at: NOW })).toBeNull();
    expect(parseRetryScheduled({ sessionID: "ses_1" })).toBeNull();
    expect(parseRetryScheduled({ sessionID: "ses_1", at: "soon" })).toBeNull();
  });

  it("knows the legitimate limit kinds", () => {
    for (const kind of [
      "provider.quota",
      "provider.free-limit",
      "provider.rate-limit",
      "provider.budget-limit",
      "provider.chatgpt-limit",
      "provider.go-limit",
    ]) {
      expect(isLimitKind(kind)).toBe(true);
    }
    expect(isLimitKind("provider.auth")).toBe(false);
  });
});

describe("countdownLabel", () => {
  it("ticks in seconds and floors at now", () => {
    expect(countdownLabel(NOW + 42 * 60_000 + 17_000, NOW)).toBe("42:17");
    expect(countdownLabel(NOW + 3_723_000, NOW)).toBe("1:02:03");
    expect(countdownLabel(NOW + 7_000, NOW)).toBe("0:07");
    expect(countdownLabel(NOW - 1, NOW)).toBe("now");
  });
});

describe("waitEndedBy", () => {
  it("ends on resume/finish/cancel, not on unrelated events", () => {
    expect(waitEndedBy("session.text.started")).toBe(true);
    expect(waitEndedBy("session.execution.interrupted")).toBe(true);
    expect(waitEndedBy("session.inbox.enqueued")).toBe(false);
    expect(waitEndedBy("session.retry.scheduled")).toBe(false);
  });

  it("ends on every resume signal, not just text/tool-call", () => {
    // A turn can resume into a step, reasoning, tool input, or
    // compaction without ever emitting text first; the banner must
    // not linger over a running turn.
    for (const type of [
      "session.step.started",
      "session.reasoning.started",
      "session.tool.input.started",
      "session.compaction.started",
      "session.compaction.ended",
      "session.compaction.failed",
    ]) {
      expect(waitEndedBy(type)).toBe(true);
    }
  });
});

const WAIT: QuotaWait = {
  sessionId: "ses_1",
  attempt: 1,
  at: NOW + 42 * 60_000,
  errorKind: "provider.quota",
  message: "queued",
  limit: true,
};

describe("banner gating", () => {
  it("renders only in the composer that owns the session", () => {
    expect(composerOwnsSession("ses_1", "ses_1")).toBe(true);
    expect(composerOwnsSession("ses_2", "ses_1")).toBe(false);
    expect(composerOwnsSession("home", "ses_1")).toBe(false);
    expect(composerOwnsSession(undefined, "ses_1")).toBe(false);
    expect(composerOwnsSession("ses_1", undefined)).toBe(false);
  });

  it("health-only banner needs a running turn and a pending limit cooldown", () => {
    const row = { state: "quota_exhausted", available: false, retryAt: NOW + 60_000 };
    expect(shouldShowHealthLimit(true, row, NOW)).toBe(true);
    expect(shouldShowHealthLimit(false, row, NOW)).toBe(false);
    expect(shouldShowHealthLimit(true, { ...row, available: true }, NOW)).toBe(false);
    expect(shouldShowHealthLimit(true, { ...row, state: "overloaded" }, NOW)).toBe(false);
    expect(shouldShowHealthLimit(true, { ...row, retryAt: NOW - 1 }, NOW)).toBe(false);
    expect(shouldShowHealthLimit(true, undefined, NOW)).toBe(false);
  });

  it("cancel disappears once the reset instant passes", () => {
    expect(cancelQueueVisible(WAIT, NOW)).toBe(true);
    expect(cancelQueueVisible(WAIT, WAIT.at)).toBe(false);
    expect(cancelQueueVisible(WAIT, WAIT.at + 1)).toBe(false);
  });
});

describe("misattribution guards", () => {
  it("names a health row only in a limit state matching this wait", () => {
    const row = {
      state: "quota_exhausted",
      available: false,
      retryAt: WAIT.at,
      errorKind: "provider.quota",
    };
    expect(healthRowMatchesWait(row, WAIT)).toBe(true);
    // Selected model changed mid-wait: different cooldown / kind.
    expect(healthRowMatchesWait({ ...row, retryAt: WAIT.at + 3_600_000 }, WAIT)).toBe(false);
    expect(healthRowMatchesWait({ ...row, errorKind: "provider.rate-limit" }, WAIT)).toBe(false);
    // Not actually limited.
    expect(healthRowMatchesWait({ ...row, state: "ok", available: true }, WAIT)).toBe(false);
    expect(healthRowMatchesWait({ ...row, state: "overloaded" }, WAIT)).toBe(false);
    expect(healthRowMatchesWait(undefined, WAIT)).toBe(false);
  });

  it("shows a failover line only while it is recent", () => {
    expect(failoverIsRecent({ at: NOW - 60_000 }, NOW)).toBe(true);
    expect(failoverIsRecent({ at: NOW - 16 * 60_000 }, NOW)).toBe(false);
    expect(failoverIsRecent({ at: 0 }, NOW)).toBe(false);
    expect(failoverIsRecent(undefined, NOW)).toBe(false);
  });
});

describe("waitReasonLabel", () => {
  it("distinguishes limits from transient connection faults", () => {
    expect(waitReasonLabel("provider.quota")).toBe("Usage limit reached");
    expect(waitReasonLabel("provider.free-limit")).toBe("Usage limit reached");
    expect(waitReasonLabel("provider.rate-limit")).toBe("Rate limited");
    expect(waitReasonLabel("provider.transport")).toContain("reconnecting");
    expect(waitReasonLabel("provider.timeout")).toContain("timed out");
    expect(waitReasonLabel("provider.internal")).toContain("overloaded");
    expect(waitReasonLabel("provider.auth")).toBe("Authentication failed");
    expect(waitReasonLabel("something.else")).toBe("Waiting to retry");
  });
});
