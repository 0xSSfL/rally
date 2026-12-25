import { describe, expect, it } from "vitest";

import {
  formatInZone, instantFromWallClock, relativeFuture, sortAutomations, triggerLabel, validateSchedulerInput, wallClockInZone,
  type SchedulerAutomation,
} from "./scheduler";

const base = {
  name: "Morning checks",
  sessionID: "ses_1",
  directory: "/work/rally",
  trigger: { type: "cron", cron: "0 8 * * 1-5", tz: "Europe/Paris" } as const,
  action: { type: "prompt", prompt: "Check builds", to: { session: "ses_1" } } as const,
};

describe("validateSchedulerInput", () => {
  it("accepts a cron prompt schedule", () => {
    expect(validateSchedulerInput(base, 0)).toBeNull();
  });
  it("rejects past one-off, bad zone and shell without owner", () => {
    expect(validateSchedulerInput({ ...base, trigger: { type: "at", at: "2020-01-01T08:00:00Z", tz: "UTC" } }, Date.parse("2026-01-01"))).toMatch(/past/);
    expect(validateSchedulerInput({ ...base, trigger: { type: "cron", cron: "0 8 * * *", tz: "Nope/Zone" } }, 0)).toMatch(/time zone/);
    expect(validateSchedulerInput({ ...base, sessionID: undefined, action: { type: "shell", command: "cargo test" } }, 0)).toMatch(/owner session/);
  });
  it("rejects event creation from the form", () => {
    expect(validateSchedulerInput({ ...base, trigger: { type: "event", server: "mcp", event: "push" } }, 0)).toMatch(/tool call/);
  });
});

describe("labels and ordering", () => {
  it("formats next run in the schedule zone", () => {
    expect(formatInZone(Date.parse("2026-12-25T07:00:00Z"), "Europe/Paris")).toContain("Europe/Paris");
    expect(relativeFuture(3_600_000, 0)).toBe("in 1h");
    expect(triggerLabel(base.trigger)).toBe("Cron 0 8 * * 1-5");
  });
  it("round-trips wall-clock times in a foreign zone", () => {
    const instant = instantFromWallClock("2026-12-25T08:00", "Europe/Paris");
    expect(wallClockInZone(instant, "Europe/Paris")).toBe("2026-12-25T08:00");
    expect(instantFromWallClock("2026-06-01T09:30", "Europe/Paris")).toBe(Date.parse("2026-06-01T07:30:00Z"));
  });
  it("sorts active by next due before paused/done", () => {
    const row = (id: string, status: string, nextDueAt?: number) => ({ id, name: id, directory: "/w", trigger: base.trigger, tz: "UTC", action: base.action, status, nextDueAt, runCount: 0 }) as SchedulerAutomation;
    expect(sortAutomations([row("done", "done", 1), row("later", "active", 9), row("soon", "active", 2), row("paused", "paused", 1)]).map((r) => r.id))
      .toEqual(["soon", "later", "paused", "done"]);
  });
});
