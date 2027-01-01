import { describe, expect, it } from "vitest";

import {
  formatContextTokens,
  formatRelativeTime,
  isTurnRunning,
  replyBaseline,
  replySettled,
  providerDisplayName,
} from "./format";

describe("formatContextTokens", () => {
  it("formats the audit's raw context numbers compactly", () => {
    expect(formatContextTokens(262144)).toBe("262K");
    expect(formatContextTokens(131072)).toBe("131K");
    expect(formatContextTokens(200000)).toBe("200K");
    expect(formatContextTokens(400000)).toBe("400K");
    expect(formatContextTokens(65536)).toBe("66K");
  });

  it("uses M for million-token windows, trimming a trailing .0", () => {
    expect(formatContextTokens(1048576)).toBe("1M");
    expect(formatContextTokens(1000000)).toBe("1M");
    expect(formatContextTokens(1500000)).toBe("1.5M");
    expect(formatContextTokens(2000000)).toBe("2M");
  });

  it("keeps small values raw and renders missing values as a dash", () => {
    expect(formatContextTokens(512)).toBe("512");
    expect(formatContextTokens(999)).toBe("999");
    expect(formatContextTokens(1000)).toBe("1K");
    expect(formatContextTokens(undefined)).toBe("—");
    expect(formatContextTokens(null)).toBe("—");
    expect(formatContextTokens(0)).toBe("—");
    expect(formatContextTokens(Number.NaN)).toBe("—");
  });
});

describe("providerDisplayName", () => {
  it("uses proper brand spellings for known ids", () => {
    expect(providerDisplayName("openai")).toBe("OpenAI");
    expect(providerDisplayName("anthropic")).toBe("Anthropic");
    expect(providerDisplayName("opencode")).toBe("OpenCode Zen");
    expect(providerDisplayName("xai")).toBe("xAI");
    expect(providerDisplayName("deepseek")).toBe("DeepSeek");
    expect(providerDisplayName("OpenAI")).toBe("OpenAI");
  });

  it("prefers a server-supplied name over the built-in table", () => {
    expect(providerDisplayName("local", "Local (Ollama)")).toBe("Local (Ollama)");
    expect(providerDisplayName("openai", "  ")).toBe("OpenAI");
  });

  it("title-cases unknown ids per segment, preserving capitals and digits", () => {
    expect(providerDisplayName("my-provider")).toBe("My Provider");
    expect(providerDisplayName("acme_ai")).toBe("Acme Ai");
    expect(providerDisplayName("my-v2API")).toBe("My v2API");
    expect(providerDisplayName("")).toBe("Unknown");
  });
});

describe("formatRelativeTime", () => {
  const now = new Date("2026-12-23T12:00:00").getTime();

  it("renders compact units for recent timestamps", () => {
    expect(formatRelativeTime(now - 10_000, now)).toBe("now");
    expect(formatRelativeTime(now - 5 * 60_000, now)).toBe("5m");
    expect(formatRelativeTime(now - 3 * 3_600_000, now)).toBe("3h");
    expect(formatRelativeTime(now - 2 * 86_400_000, now)).toBe("2d");
    expect(formatRelativeTime(now - 14 * 86_400_000, now)).toBe("2w");
  });

  it("falls back to a short date for old timestamps", () => {
    expect(formatRelativeTime(new Date("2026-01-12T12:00:00").getTime(), now)).toBe("12 Jan");
    expect(formatRelativeTime(new Date("2024-01-12T12:00:00").getTime(), now)).toBe(
      "12 Jan 2024",
    );
  });

  it("renders invalid timestamps as empty", () => {
    expect(formatRelativeTime(0, now)).toBe("");
    expect(formatRelativeTime(Number.NaN, now)).toBe("");
  });
});

describe("isTurnRunning", () => {
  it("is running while busy is newer than idle", () => {
    expect(isTurnRunning({ busy: 200, idle: 100 })).toBe(true);
    expect(isTurnRunning({ busy: 200 })).toBe(true);
  });

  it("is idle once idle catches up, and when never busy", () => {
    expect(isTurnRunning({ busy: 100, idle: 200 })).toBe(false);
    expect(isTurnRunning({ busy: 100, idle: 100 })).toBe(false);
    expect(isTurnRunning({ idle: 100 })).toBe(false);
    expect(isTurnRunning({})).toBe(false);
    expect(isTurnRunning(undefined)).toBe(false);
    expect(isTurnRunning(null)).toBe(false);
  });
});

describe("replySettled", () => {
  const user = { type: "user" };
  const base = { completed: 300, idle: 300 };
  it("settles when a newer assistant reply completes, same message count or not", () => {
    const messages = [user, { type: "assistant", finish: "stop", time: { completed: 500 } }];
    expect(replySettled(messages, base)).toBe(true);
  });

  it("does not settle on the previous turn's reply or a pending user message", () => {
    const old = [{ type: "assistant", finish: "stop", time: { completed: 300 } }, user];
    expect(replySettled(old, base)).toBe(false);
    expect(replySettled([user], base)).toBe(false);
    expect(replySettled([], base)).toBe(false);
  });

  it("does not settle on an intermediate tool-calls step or a streaming step", () => {
    const toolStep = [user, { type: "assistant", finish: "tool-calls", time: { completed: 500 } }];
    expect(replySettled(toolStep, base)).toBe(false);
    expect(replySettled([user, { type: "assistant", time: {} }], base)).toBe(false);
    const done = [...toolStep, { type: "assistant", finish: "stop", time: { completed: 700 } }];
    expect(replySettled(done, base)).toBe(true);
  });

  it("settles on terminal error finish and trailing synthetic rows", () => {
    const err = [user, { type: "assistant", finish: "error", time: { completed: 500 } }];
    expect(replySettled(err, base)).toBe(true);
    const synth = [...err, { type: "synthetic" }];
    expect(replySettled(synth, base)).toBe(true);
  });

  it("settles when server idle advances past baseline and is not running", () => {
    expect(replySettled([user], base, { busy: 410, idle: 900 })).toBe(true);
    expect(replySettled([user], base, { busy: 950, idle: 900 })).toBe(false);
    expect(replySettled([user], base, { busy: 100, idle: 300 })).toBe(false);
  });

  it("replyBaseline captures latest completed and idle in server time", () => {
    const messages = [
      { type: "assistant", time: { completed: 200 } },
      user,
      { type: "assistant", time: { completed: 300 } },
      { type: "assistant", time: {} },
    ];
    expect(replyBaseline(messages, { idle: 350 })).toEqual({ completed: 300, idle: 350 });
    expect(replyBaseline([], null)).toEqual({ completed: 0, idle: 0 });
  });
});
