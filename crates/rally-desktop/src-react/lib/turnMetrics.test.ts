import { describe, expect, it } from "vitest";

import type { MessageInfo } from "./api";
import {
  deriveTurnMetrics,
  formatCostUsd,
  formatTurnDuration,
  turnMetricsDetails,
  turnMetricsSummary,
} from "./turnMetrics";

const msg = (partial: Partial<MessageInfo> & { id: string; type: string }): MessageInfo => partial;

describe("deriveTurnMetrics", () => {
  it("aggregates a multi-step turn like the TUI footer", () => {
    const messages = [
      msg({ id: "u1", type: "user", time: { created: 1_000 } }),
      msg({
        id: "a1",
        type: "assistant",
        agent: "build",
        model: { id: "gpt-x", providerID: "openai", variant: "high" },
        time: { created: 2_000, firstToken: 2_500, streamed: 4_500, completed: 40_000 },
        cost: 0.01,
        tokens: { input: 100, output: 300, reasoning: 100, cache: { read: 50, write: 10 } },
      }),
      msg({
        id: "a2",
        type: "assistant",
        agent: "build",
        model: { id: "gpt-x", providerID: "openai", variant: "high" },
        time: { created: 41_000, firstToken: 41_500, streamed: 43_500, completed: 100_000 },
        cost: 0.02,
        tokens: { input: 200, output: 500, reasoning: 0, cache: { read: 0, write: 0 } },
      }),
      msg({ id: "i1", type: "idle", time: { created: 100_100 } }),
    ];
    const { byMessageId, live } = deriveTurnMetrics(messages);
    const metrics = byMessageId.get("a2");
    expect(metrics).toBeDefined();
    // Same whole-turn metrics from any step of the turn.
    expect(byMessageId.get("a1")).toBe(metrics);
    expect(live).toBeUndefined();
    // Elapsed: terminal completed − first input created.
    expect(metrics?.elapsedMs).toBe(99_000);
    // tok/s: (400 + 500) decoded over (2s + 2s) streamed.
    expect(metrics?.tokensPerSecond).toBeCloseTo(225);
    expect(metrics?.tokens).toMatchObject({
      input: 300,
      output: 800,
      reasoning: 100,
      cacheRead: 50,
      cacheWrite: 10,
      partial: false,
      unknown: false,
    });
    expect(metrics?.costUsd).toBeCloseTo(0.03);
    expect(metrics?.costPartial).toBe(false);
    expect(metrics?.models).toEqual([
      { id: "gpt-x", providerID: "openai", variant: "high", agent: "build" },
    ]);
    expect(turnMetricsSummary(metrics!)).toBe("1m 39s · 225.0 tok/s");
    // The Worked-for header owns the duration; the actions row must not
    // repeat the same elapsed number next to it.
    expect(turnMetricsSummary(metrics!, { hideElapsed: true })).toBe("225.0 tok/s");
  });

  it("starts the clock at the first input since idle, including synthetic", () => {
    const messages = [
      msg({ id: "u0", type: "user", time: { created: 0 } }),
      msg({ id: "a0", type: "assistant", time: { created: 10, streamed: 20, completed: 30 } }),
      msg({ id: "i0", type: "idle", time: { created: 40 } }),
      msg({ id: "s1", type: "synthetic", time: { created: 1_000 } }),
      msg({ id: "u1", type: "user", time: { created: 5_000 } }),
      msg({ id: "a1", type: "assistant", time: { created: 6_000, streamed: 7_000, completed: 11_000 } }),
      msg({ id: "i1", type: "idle", time: { created: 11_100 } }),
    ];
    const { byMessageId } = deriveTurnMetrics(messages);
    expect(byMessageId.get("a0")?.elapsedMs).toBe(30);
    expect(byMessageId.get("a1")?.elapsedMs).toBe(10_000);
  });

  it("legacy transcripts without idle: each user message opens a turn", () => {
    const messages = [
      msg({ id: "u1", type: "user", time: { created: 1_000 } }),
      msg({ id: "a1", type: "assistant", time: { created: 2_000, completed: 6_000 } }),
      msg({ id: "u2", type: "user", time: { created: 10_000 } }),
      msg({ id: "a2", type: "assistant", time: { created: 11_000, completed: 13_000 } }),
    ];
    const { byMessageId } = deriveTurnMetrics(messages);
    expect(byMessageId.get("a1")?.elapsedMs).toBe(5_000);
    expect(byMessageId.get("a2")?.elapsedMs).toBe(3_000);
  });

  it("excludes compaction from steps, inputs and totals", () => {
    const messages = [
      msg({ id: "u1", type: "user", time: { created: 1_000 } }),
      msg({
        id: "c1",
        type: "compaction",
        time: { created: 2_000, completed: 3_000 },
        cost: 9,
        tokens: { input: 999, output: 999 },
      }),
      msg({
        id: "a1",
        type: "assistant",
        time: { created: 4_000, firstToken: 4_100, streamed: 5_100, completed: 6_000 },
        cost: 0.5,
        tokens: { input: 10, output: 100, reasoning: 0 },
      }),
      msg({ id: "i1", type: "idle", time: { created: 6_100 } }),
    ];
    const metrics = deriveTurnMetrics(messages).byMessageId.get("a1");
    expect(metrics?.steps).toBe(1);
    expect(metrics?.elapsedMs).toBe(5_000);
    expect(metrics?.tokensPerSecond).toBeCloseTo(100);
    expect(metrics?.costUsd).toBe(0.5);
    expect(metrics?.tokens.input).toBe(10);
  });

  it("hides tok/s when any step lacks streamed timing or decoded tokens", () => {
    const base = [
      msg({ id: "u1", type: "user", time: { created: 0 } }),
      msg({
        id: "a1",
        type: "assistant",
        time: { created: 100, completed: 900 },
        tokens: { output: 50 },
      }),
      msg({ id: "i1", type: "idle", time: { created: 950 } }),
    ];
    expect(deriveTurnMetrics(base).byMessageId.get("a1")?.tokensPerSecond).toBeUndefined();

    const zeroStream = [
      msg({ id: "u1", type: "user", time: { created: 0 } }),
      msg({
        id: "a1",
        type: "assistant",
        time: { created: 100, firstToken: 500, streamed: 500, completed: 900 },
        tokens: { output: 50 },
      }),
      msg({ id: "i1", type: "idle", time: { created: 950 } }),
    ];
    expect(deriveTurnMetrics(zeroStream).byMessageId.get("a1")?.tokensPerSecond).toBeUndefined();
  });

  it("falls back to created when firstToken is absent (pre-2.3.0 steps)", () => {
    const messages = [
      msg({ id: "u1", type: "user", time: { created: 0 } }),
      msg({
        id: "a1",
        type: "assistant",
        time: { created: 1_000, streamed: 3_000, completed: 4_000 },
        tokens: { output: 200, reasoning: 200 },
      }),
      msg({ id: "i1", type: "idle", time: { created: 4_100 } }),
    ];
    expect(deriveTurnMetrics(messages).byMessageId.get("a1")?.tokensPerSecond).toBeCloseTo(200);
  });

  it("marks token/cost totals partial or unknown honestly", () => {
    const messages = [
      msg({ id: "u1", type: "user", time: { created: 0 } }),
      msg({
        id: "a1",
        type: "assistant",
        time: { created: 100, streamed: 200, completed: 300 },
        tokens: { input: 10, output: 20 },
      }),
      msg({ id: "a2", type: "assistant", time: { created: 400, streamed: 500, completed: 600 } }),
      msg({ id: "i1", type: "idle", time: { created: 650 } }),
    ];
    const metrics = deriveTurnMetrics(messages).byMessageId.get("a2")!;
    expect(metrics.tokens.partial).toBe(true);
    expect(metrics.tokens.unknown).toBe(false);
    expect(metrics.costUsd).toBeUndefined();
    expect(metrics.costPartial).toBe(false);
    expect(turnMetricsSummary(metrics)).toContain("partial");
    const details = turnMetricsDetails(metrics).join("\n");
    expect(details).toContain("partial");
    expect(details).toContain("Cost: unknown");

    const unknown = deriveTurnMetrics([
      msg({ id: "u1", type: "user", time: { created: 0 } }),
      msg({ id: "a1", type: "assistant", time: { created: 100, completed: 300 } }),
      msg({ id: "i1", type: "idle", time: { created: 350 } }),
    ]).byMessageId.get("a1")!;
    expect(unknown.tokens.unknown).toBe(true);
    expect(turnMetricsDetails(unknown).join("\n")).toContain("Tokens: unknown");
  });

  it("live turn: elapsed anchor only, no exact tok/s, only when busy", () => {
    const messages = [
      msg({ id: "u1", type: "user", time: { created: 1_000 } }),
      msg({
        id: "a1",
        type: "assistant",
        time: { created: 2_000, firstToken: 2_500 },
        tokens: { output: 10 },
      }),
    ];
    const busy = deriveTurnMetrics(messages, { busy: true });
    expect(busy.live?.running).toBe(true);
    expect(busy.live?.startedAt).toBe(1_000);
    expect(busy.live?.elapsedMs).toBeUndefined();
    expect(busy.live?.tokensPerSecond).toBeUndefined();

    const idle = deriveTurnMetrics(messages, { busy: false });
    expect(idle.live).toBeUndefined();
    expect(idle.byMessageId.get("a1")?.running).toBe(false);
  });

  it("keeps distinct models when a turn switches provider mid-way", () => {
    const messages = [
      msg({ id: "u1", type: "user", time: { created: 0 } }),
      msg({
        id: "a1",
        type: "assistant",
        agent: "build",
        model: { id: "m1", providerID: "p1" },
        time: { created: 10, completed: 20 },
      }),
      msg({
        id: "a2",
        type: "assistant",
        agent: "build",
        model: "m2",
        time: { created: 30, completed: 40 },
      }),
      msg({ id: "i1", type: "idle", time: { created: 50 } }),
    ];
    const metrics = deriveTurnMetrics(messages).byMessageId.get("a2")!;
    expect(metrics.models.map((m) => m.id)).toEqual(["m1", "m2"]);
    expect(turnMetricsDetails(metrics).join("\n")).toContain("Model: p1/m1 · agent build");
  });
});

describe("formatting", () => {
  it("formats durations like the TUI", () => {
    expect(formatTurnDuration(500)).toBe("500ms");
    expect(formatTurnDuration(9_500)).toBe("9.5s");
    expect(formatTurnDuration(99_000)).toBe("1m 39s");
    expect(formatTurnDuration(3_900_000)).toBe("1h 5m");
    expect(formatTurnDuration(90_000_000)).toBe("1d 1h");
  });

  it("formats costs without hiding small amounts", () => {
    expect(formatCostUsd(0)).toBe("$0");
    expect(formatCostUsd(0.0012)).toBe("$0.0012");
    expect(formatCostUsd(0.1234)).toBe("$0.123");
    expect(formatCostUsd(1.5)).toBe("$1.50");
  });
});
