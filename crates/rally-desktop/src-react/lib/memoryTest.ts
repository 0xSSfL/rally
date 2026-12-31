import type { MemoryVaultStatus } from "./api";

export type MemoryTestFeedback =
  | { kind: "testing"; message: string }
  | { kind: "success" | "warning" | "error"; message: string };

export function memoryTestFeedback(
  status: MemoryVaultStatus,
  at: Date = new Date(),
): MemoryTestFeedback {
  const time = at.toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
  if (status.isVault) {
    return {
      kind: "success",
      message: `Test passed at ${time} — Connected · ${status.noteCount}${status.truncated ? "+" : ""} notes.`,
    };
  }
  return {
    kind: "warning",
    message: status.exists
      ? `Test finished at ${time} — folder found, but it is not an Obsidian vault yet. ${status.message}`
      : `Test finished at ${time} — folder not found. ${status.message}`,
  };
}

export function memoryTestErrorFeedback(
  message: string,
  at: Date = new Date(),
): MemoryTestFeedback {
  const time = at.toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
  return { kind: "error", message: `Test failed at ${time} — ${message}` };
}
