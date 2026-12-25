import { describe, expect, it } from "vitest";

import { btwTitle, otherDelivery, parseBtwCommand, resolveDelivery } from "./steer";

describe("resolveDelivery", () => {
  it("plain send while busy queues; the steer chord steers", () => {
    expect(resolveDelivery({ busy: true, steerChord: false })).toBe("queue");
    expect(resolveDelivery({ busy: true, steerChord: true })).toBe("steer");
  });

  it("idle sends are ordinary queue delivery either way", () => {
    expect(resolveDelivery({ busy: false, steerChord: true })).toBe("queue");
    expect(resolveDelivery({ busy: false, steerChord: false })).toBe("queue");
  });

  it("otherDelivery flips", () => {
    expect(otherDelivery("steer")).toBe("queue");
    expect(otherDelivery("queue")).toBe("steer");
  });
});

describe("parseBtwCommand", () => {
  it("parses /btw and /side with a question", () => {
    expect(parseBtwCommand("/btw why is the sky blue?")).toEqual({
      question: "why is the sky blue?",
    });
    expect(parseBtwCommand("  /side check the other branch\nplease ")).toEqual({
      question: "check the other branch\nplease",
    });
  });

  it("rejects bare commands, lookalikes and mid-text mentions", () => {
    expect(parseBtwCommand("/btw")).toBeNull();
    expect(parseBtwCommand("/btw   ")).toBeNull();
    expect(parseBtwCommand("/btwfoo bar")).toBeNull();
    expect(parseBtwCommand("hey /btw what about this")).toBeNull();
    expect(parseBtwCommand("")).toBeNull();
  });
});

describe("btwTitle", () => {
  it("is one line, prefixed and clipped", () => {
    expect(btwTitle("why\n  is   this slow?")).toBe("btw: why is this slow?");
    const long = btwTitle("x".repeat(200));
    expect(long.startsWith("btw: ")).toBe(true);
    expect(long.length).toBeLessThanOrEqual(65);
    expect(long.endsWith("…")).toBe(true);
  });
});
