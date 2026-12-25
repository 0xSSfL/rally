import { afterEach, describe, expect, it, vi } from "vitest";

import {
  createMaxWaitDebouncer,
  eventPayload,
  isEventForSession,
  parseServerEvent,
  reconnectDelayMs,
} from "./hooks";

describe("reconnectDelayMs", () => {
  it("backs off exponentially with equal jitter", () => {
    // random() = 0 gives the fixed half; random() = 1 the full delay.
    expect(reconnectDelayMs(0, () => 0)).toBe(500);
    expect(reconnectDelayMs(0, () => 1)).toBe(1_000);
    expect(reconnectDelayMs(1, () => 0)).toBe(1_000);
    expect(reconnectDelayMs(2, () => 1)).toBe(4_000);
    expect(reconnectDelayMs(3, () => 0.5)).toBe(6_000);
  });

  it("caps the delay and never collapses to a hot loop", () => {
    expect(reconnectDelayMs(20, () => 1)).toBe(30_000);
    expect(reconnectDelayMs(20, () => 0)).toBe(15_000);
    expect(reconnectDelayMs(-1, () => 0)).toBe(500);
  });

  it("stays within [half, full] of the capped exponential for any roll", () => {
    for (const attempt of [0, 1, 2, 4, 8]) {
      const full = Math.min(30_000, 1_000 * 2 ** attempt);
      for (const roll of [0, 0.25, 0.5, 0.75, 1]) {
        const delay = reconnectDelayMs(attempt, () => roll);
        expect(delay).toBeGreaterThanOrEqual(full / 2);
        expect(delay).toBeLessThanOrEqual(full);
      }
    }
  });
});

describe("parseServerEvent", () => {
  it("parses a typed JSON event", () => {
    const event = parseServerEvent('{"type":"session.idle","data":{"sessionID":"s1"}}');
    expect(event?.type).toBe("session.idle");
    expect(event?.data).toEqual({ type: "session.idle", data: { sessionID: "s1" } });
  });

  it("rejects non-JSON, untyped and non-object payloads", () => {
    expect(parseServerEvent("not json")).toBeNull();
    expect(parseServerEvent('{"data":{}}')).toBeNull();
    expect(parseServerEvent('{"type":42}')).toBeNull();
    expect(parseServerEvent("42")).toBeNull();
    expect(parseServerEvent("null")).toBeNull();
    expect(parseServerEvent("[1,2]")).toBeNull();
  });
});

describe("createMaxWaitDebouncer", () => {
  afterEach(() => vi.useRealTimers());

  it("coalesces a burst into one trailing call", () => {
    vi.useFakeTimers();
    const invoke = vi.fn();
    const debouncer = createMaxWaitDebouncer(invoke, 180, 1_000);
    debouncer.trigger();
    vi.advanceTimersByTime(100);
    debouncer.trigger();
    vi.advanceTimersByTime(179);
    expect(invoke).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it("does not starve under a continuous stream: max wait forces a call", () => {
    vi.useFakeTimers();
    const invoke = vi.fn();
    const debouncer = createMaxWaitDebouncer(invoke, 180, 1_000);
    // Events every 100ms would push a plain trailing debounce forever.
    for (let i = 0; i < 10; i += 1) {
      debouncer.trigger();
      vi.advanceTimersByTime(100);
    }
    expect(invoke).toHaveBeenCalledTimes(1);
    // The stream continues: a fresh burst gets its own max-wait window.
    for (let i = 0; i < 10; i += 1) {
      debouncer.trigger();
      vi.advanceTimersByTime(100);
    }
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it("dispose cancels a pending call", () => {
    vi.useFakeTimers();
    const invoke = vi.fn();
    const debouncer = createMaxWaitDebouncer(invoke, 180, 1_000);
    debouncer.trigger();
    debouncer.dispose();
    vi.advanceTimersByTime(2_000);
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("eventPayload / isEventForSession", () => {
  const event = parseServerEvent(
    '{"id":"e1","type":"session.tool.called","data":{"sessionID":"ses_1","name":"grep"}}',
  )!;

  it("unwraps the envelope payload", () => {
    expect(eventPayload(event)).toEqual({ sessionID: "ses_1", name: "grep" });
  });

  it("matches the owning session and children spawned from it", () => {
    expect(isEventForSession(event, "ses_1")).toBe(true);
    expect(isEventForSession(event, "ses_2")).toBe(false);
    const created = parseServerEvent(
      '{"type":"session.created","data":{"sessionID":"ses_child","parentID":"ses_1"}}',
    )!;
    expect(isEventForSession(created, "ses_1")).toBe(true);
  });

  it("treats unattributable events as relevant rather than dropping them", () => {
    const bare = parseServerEvent('{"type":"server.heartbeat","data":{}}')!;
    expect(isEventForSession(bare, "ses_1")).toBe(true);
  });
});
