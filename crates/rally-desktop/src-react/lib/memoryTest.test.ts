import { describe, expect, it } from "vitest";

import { memoryTestErrorFeedback, memoryTestFeedback } from "./memoryTest";

const at = new Date(2026, 11, 31, 7, 10, 5);

describe("memory test feedback", () => {
  it("makes a fast identical retest visibly fresh with a timestamp", () => {
    const feedback = memoryTestFeedback(
      {
        path: "/vault",
        exists: true,
        isVault: true,
        noteCount: 837,
        message: "Obsidian vault found on this PC — 837 notes.",
      },
      at,
    );
    expect(feedback.kind).toBe("success");
    expect(feedback.message).toContain("Test passed at");
    expect(feedback.message).toContain("Connected · 837 notes");
  });

  it("distinguishes not-a-vault and missing folders", () => {
    expect(
      memoryTestFeedback(
        { path: "/x", exists: true, isVault: false, noteCount: 0, message: "No .obsidian/." },
        at,
      ).message,
    ).toContain("not an Obsidian vault yet");
    expect(
      memoryTestFeedback(
        { path: "/x", exists: false, isVault: false, noteCount: 0, message: "Check the path." },
        at,
      ).message,
    ).toContain("folder not found");
  });

  it("timestamps failures", () => {
    const feedback = memoryTestErrorFeedback("server unreachable", at);
    expect(feedback.kind).toBe("error");
    expect(feedback.message).toContain("Test failed at");
    expect(feedback.message).toContain("server unreachable");
  });
});
