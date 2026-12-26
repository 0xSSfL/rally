import { describe, expect, it } from "vitest";

import {
  mergeQueueRows,
  newPromptId,
  promptAttemptId,
  unconfirmedPending,
  type QueueRow,
} from "./promptQueue";

const row = (id: string, text = "open chrome", pending = false): QueueRow => ({
  id,
  text,
  ...(pending ? { pending: true } : {}),
});

describe("prompt idempotency id", () => {
  it("mints server-shaped message ids", () => {
    expect(newPromptId(() => 0)).toBe(`msg_${"0".repeat(26)}`);
    expect(newPromptId()).toMatch(/^msg_[0-9A-Za-z]{26}$/);
  });

  it("reuses the id when the same draft is retried after a failure", () => {
    let minted = 0;
    const make = () => `msg_${++minted}`;
    const first = promptAttemptId(null, "sig-a", make);
    // Response lost / send reported failed, user sends the kept draft again:
    // same id, so the server reconciles instead of queueing a duplicate.
    expect(promptAttemptId(first, "sig-a", make)).toEqual(first);
    expect(minted).toBe(1);
  });

  it("mints a fresh id for an edited or new draft", () => {
    let minted = 0;
    const make = () => `msg_${++minted}`;
    const first = promptAttemptId(null, "sig-a", make);
    expect(promptAttemptId(first, "sig-b", make).id).toBe("msg_2");
    // After a confirmed success the caller clears the attempt, so sending
    // the same text again on purpose is a new prompt, not a reconcile.
    expect(promptAttemptId(null, "sig-a", make).id).toBe("msg_3");
  });
});

describe("mergeQueueRows", () => {
  it("shows a confirmed pending prompt once, not pending + server", () => {
    // The reported duplicate: inbox refresh lands, pending row lingers.
    const merged = mergeQueueRows([row("msg_1")], [row("msg_1", "open chrome", true)]);
    expect(merged.map((r) => r.id)).toEqual(["msg_1"]);
    expect(merged[0]?.pending).toBeUndefined();
  });

  it("drops a pending row already delivered into the transcript", () => {
    // Steered into the running turn (or drained when it failed) before the
    // inbox ever listed it: the transcript copy is the prompt, the strip
    // must not keep showing it as queued.
    const merged = mergeQueueRows([], [row("msg_1", "open chrome", true)], new Set(["msg_1"]));
    expect(merged).toEqual([]);
  });

  it("keeps two intentionally identical texts with distinct ids", () => {
    const merged = mergeQueueRows(
      [row("msg_1")],
      [row("msg_2", "open chrome", true)],
    );
    expect(merged.map((r) => r.id)).toEqual(["msg_1", "msg_2"]);
  });

  it("keeps an unconfirmed pending row visible", () => {
    expect(mergeQueueRows([], [row("msg_9", "hi", true)])).toHaveLength(1);
  });
});

describe("unconfirmedPending", () => {
  it("confirms by id even when an identical earlier row drained first", () => {
    // Text-count confirmation never fired here: baseline 1 (identical row
    // queued), that row drains, ours arrives — count stays 1.
    const pending = [row("msg_2", "same", true)];
    expect(unconfirmedPending(pending, [row("msg_2", "same")])).toEqual([]);
    expect(unconfirmedPending(pending, [], new Set(["msg_2"]))).toEqual([]);
    expect(unconfirmedPending(pending, [row("msg_1", "same")])).toEqual(pending);
  });
});
