import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  DEFAULT_MEMORY_CONFIG,
  memoryLessonCaptureEnabled,
  memoryRetrievalEnabled,
  memoryWritebackEnabled,
  normalizeMemoryConfig,
} from "./memory";

const store = new Map<string, string>();
vi.stubGlobal("localStorage", {
  getItem: (key: string) => store.get(key) ?? null,
  setItem: (key: string, value: string) => store.set(key, value),
  removeItem: (key: string) => store.delete(key),
});

beforeEach(() => store.clear());

describe("memory opt-ins", () => {
  it("default everything off", () => {
    expect(DEFAULT_MEMORY_CONFIG.retrievalEnabled).toBe(false);
    expect(DEFAULT_MEMORY_CONFIG.writebackEnabled).toBe(false);
    expect(DEFAULT_MEMORY_CONFIG.lessonCaptureEnabled).toBe(false);
    expect(DEFAULT_MEMORY_CONFIG.environmentAccess).toEqual({});
    expect(memoryRetrievalEnabled()).toBe(false);
    expect(memoryWritebackEnabled()).toBe(false);
    expect(memoryLessonCaptureEnabled()).toBe(false);
  });

  it("normalizeMemoryConfig only accepts explicit true grants", () => {
    const config = normalizeMemoryConfig({
      vaultPath: "/vault",
      retrievalEnabled: true,
      writebackEnabled: "yes",
      environmentAccess: { scraper: true, laptop: false, ghost: "true" },
      decayHalfLifeDays: 90,
    });
    expect(config.vaultPath).toBe("/vault");
    expect(config.retrievalEnabled).toBe(true);
    expect(config.writebackEnabled).toBe(false);
    expect(config.environmentAccess).toEqual({ scraper: true });
    expect(config.decayHalfLifeDays).toBe(90);
    expect(config.proposalTtlDays).toBe(30);
  });

  it("normalizeMemoryConfig survives garbage", () => {
    expect(normalizeMemoryConfig(null)).toEqual(DEFAULT_MEMORY_CONFIG);
    expect(normalizeMemoryConfig("nope")).toEqual(DEFAULT_MEMORY_CONFIG);
  });
});
