import { describe, expect, it } from "vitest";

import {
  formatContextTokens,
  formatRelativeTime,
  isTurnRunning,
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
