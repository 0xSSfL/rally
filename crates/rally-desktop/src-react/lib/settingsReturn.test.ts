import { describe, expect, it } from "vitest";

import {
  isSettingsPath,
  readSettingsReturn,
  rememberSettingsReturn,
  resolveSettingsCloseTarget,
  sanitizeReturnPath,
  threadIdFromPath,
  type ReturnStorage,
} from "./settingsReturn";

function memoryStorage(): ReturnStorage {
  const map = new Map<string, string>();
  return {
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => void map.set(key, value),
    removeItem: (key) => void map.delete(key),
  };
}

describe("settings return target", () => {
  it("remembers the thread Settings was opened from and closes back to it", () => {
    const storage = memoryStorage();
    rememberSettingsReturn("/thread/ses_abc123", storage);
    // Moving between Settings sections must not overwrite the origin.
    rememberSettingsReturn("/settings/general", storage);
    rememberSettingsReturn("/settings/models", storage);
    expect(readSettingsReturn(storage)).toBe("/thread/ses_abc123");
    expect(resolveSettingsCloseTarget(readSettingsReturn(storage))).toBe(
      "/thread/ses_abc123",
    );
  });

  it("tracks the latest origin, so home then Settings closes home", () => {
    const storage = memoryStorage();
    rememberSettingsReturn("/thread/ses_abc123", storage);
    rememberSettingsReturn("/", storage);
    expect(resolveSettingsCloseTarget(readSettingsReturn(storage))).toBe("/");
    rememberSettingsReturn("/usage", storage);
    expect(resolveSettingsCloseTarget(readSettingsReturn(storage))).toBe("/usage");
  });

  it("closes to the conversation on direct entry with nothing remembered", () => {
    const storage = memoryStorage();
    expect(readSettingsReturn(storage)).toBeNull();
    expect(resolveSettingsCloseTarget(null)).toBe("/");
    expect(resolveSettingsCloseTarget(undefined)).toBe("/");
  });

  it("rejects anything that is not an in-app non-Settings pathname", () => {
    for (const bad of [
      "",
      "thread/ses_1",
      "//evil.example/thread",
      "https://evil.example/",
      "/settings",
      "/settings/general",
      "/thread\\ses_1",
      "/thread/ses_1\n",
      `/${"x".repeat(600)}`,
      42,
      null,
      undefined,
    ]) {
      expect(sanitizeReturnPath(bad), String(bad)).toBeNull();
      expect(resolveSettingsCloseTarget(bad as string), String(bad)).toBe("/");
    }
    // A lookalike prefix is a different route, not Settings.
    expect(sanitizeReturnPath("/settingsXYZ")).toBe("/settingsXYZ");
  });

  it("recognises Settings paths", () => {
    expect(isSettingsPath("/settings")).toBe(true);
    expect(isSettingsPath("/settings/general")).toBe(true);
    expect(isSettingsPath("/settingsXYZ")).toBe(false);
    expect(isSettingsPath("/thread/ses_1")).toBe(false);
  });

  it("extracts the thread id only from thread paths", () => {
    expect(threadIdFromPath("/thread/ses_abc123")).toBe("ses_abc123");
    expect(threadIdFromPath("/thread/ses_abc123/")).toBe("ses_abc123");
    expect(threadIdFromPath("/")).toBeNull();
    expect(threadIdFromPath("/usage")).toBeNull();
    expect(threadIdFromPath("/thread")).toBeNull();
    expect(threadIdFromPath("/thread/a/b")).toBeNull();
    expect(threadIdFromPath(null)).toBeNull();
  });
});
