import { afterEach, describe, expect, it, vi } from "vitest";

import {
  PENDING_PARENT_TIMEOUT_MS,
  PendingExpiryScheduler,
  TurnFinishedGate,
  type GateSession,
} from "./turnFinished";

const SESSIONS: GateSession[] = [
  { id: "parent", parentID: null },
  { id: "childA", parentID: "parent" },
  { id: "childB", parentID: "parent" },
  { id: "grandchild", parentID: "childA" },
  { id: "solo", parentID: null },
];

function run(gate: TurnFinishedGate, events: [string, string][], sessions = SESSIONS) {
  const notified: string[] = [];
  for (const [type, id] of events) {
    const notify = gate.handle(type, id, sessions, 0);
    if (notify) notified.push(notify);
  }
  return notified;
}

describe("TurnFinishedGate", () => {
  it("notifies a session with no children exactly as before", () => {
    const gate = new TurnFinishedGate();
    expect(
      run(gate, [
        ["session.execution.started", "solo"],
        ["session.idle", "solo"],
      ]),
    ).toEqual(["solo"]);
    // Even without a started event (gate mounted mid-turn).
    expect(gate.handle("session.idle", "solo", SESSIONS, 0)).toBe("solo");
    // Unknown sessions keep the old behaviour too.
    expect(gate.handle("session.idle", "unknown", SESSIONS, 0)).toBe("unknown");
  });

  it("suppresses child idles and defers the parent until the last busy child idles", () => {
    const gate = new TurnFinishedGate();
    const notified = run(gate, [
      ["session.execution.started", "parent"],
      ["session.execution.started", "childA"],
      ["session.execution.started", "childB"],
      ["session.idle", "childA"],
      ["session.idle", "parent"],
      ["session.idle", "childB"],
    ]);
    // One toast, for the parent, only when the work is really done.
    expect(notified).toEqual(["parent"]);
  });

  it("notifies the parent at its own idle when children already finished", () => {
    const gate = new TurnFinishedGate();
    expect(
      run(gate, [
        ["session.execution.started", "parent"],
        ["session.execution.started", "childA"],
        ["session.idle", "childA"],
        ["session.idle", "parent"],
      ]),
    ).toEqual(["parent"]);
  });

  it("waits for grandchildren, not just direct children", () => {
    const gate = new TurnFinishedGate();
    expect(
      run(gate, [
        ["session.execution.started", "parent"],
        ["session.execution.started", "childA"],
        ["session.execution.started", "grandchild"],
        ["session.idle", "parent"],
        ["session.idle", "childA"],
        ["session.idle", "grandchild"],
      ]),
    ).toEqual(["parent"]);
  });

  it("a failed child still releases the deferred parent", () => {
    const gate = new TurnFinishedGate();
    expect(
      run(gate, [
        ["session.execution.started", "parent"],
        ["session.execution.started", "childA"],
        ["session.idle", "parent"],
        ["session.execution.failed", "childA"],
      ]),
    ).toEqual(["parent"]);
  });

  it("a parent starting a new turn supersedes its deferred toast", () => {
    const gate = new TurnFinishedGate();
    expect(
      run(gate, [
        ["session.execution.started", "parent"],
        ["session.execution.started", "childA"],
        ["session.idle", "parent"],
        ["session.execution.started", "parent"],
        ["session.idle", "childA"],
        ["session.idle", "parent"],
      ]),
    ).toEqual(["parent"]);
  });

  it("expire() releases a parent whose child never idles, after the cap", () => {
    const gate = new TurnFinishedGate();
    run(gate, [
      ["session.execution.started", "parent"],
      ["session.execution.started", "childA"],
    ]);
    expect(gate.handle("session.idle", "parent", SESSIONS, 1_000)).toBeNull();
    expect(gate.hasPending("parent")).toBe(true);
    expect(gate.expire(1_000 + PENDING_PARENT_TIMEOUT_MS - 1)).toEqual([]);
    expect(gate.expire(1_000 + PENDING_PARENT_TIMEOUT_MS)).toEqual(["parent"]);
    expect(gate.hasPending("parent")).toBe(false);
    // The stuck child idling later does not toast again.
    expect(gate.handle("session.idle", "childA", SESSIONS, 2_000)).toBeNull();
  });

  it("learns parentage from an event hint before the sessions list catches up", () => {
    const gate = new TurnFinishedGate();
    const listed: GateSession[] = [{ id: "parent", parentID: null }];
    gate.handle("session.created", "childA", listed, 0, "parent");
    gate.handle("session.execution.started", "childA", listed, 0);
    expect(gate.handle("session.idle", "parent", listed, 0)).toBeNull();
    expect(gate.handle("session.idle", "childA", listed, 0)).toBe("parent");
  });

  it("ignores unrelated events and missing session ids", () => {
    const gate = new TurnFinishedGate();
    expect(gate.handle("permission.asked", "parent", SESSIONS, 0)).toBeNull();
    expect(gate.handle("session.idle", undefined, SESSIONS, 0)).toBeNull();
  });

  it("an interrupted child still releases the deferred parent", () => {
    const gate = new TurnFinishedGate();
    expect(
      run(gate, [
        ["session.execution.started", "parent"],
        ["session.execution.started", "childA"],
        ["session.idle", "parent"],
        ["session.execution.interrupted", "childA"],
      ]),
    ).toEqual(["parent"]);
  });

  it("a succeeded child still releases the deferred parent", () => {
    const gate = new TurnFinishedGate();
    expect(
      run(gate, [
        ["session.execution.started", "parent"],
        ["session.execution.started", "childA"],
        ["session.idle", "parent"],
        ["session.execution.succeeded", "childA"],
      ]),
    ).toEqual(["parent"]);
  });

  it("a deleted child still releases the deferred parent", () => {
    const gate = new TurnFinishedGate();
    expect(
      run(gate, [
        ["session.execution.started", "parent"],
        ["session.execution.started", "childA"],
        ["session.idle", "parent"],
        ["session.deleted", "childA"],
      ]),
    ).toEqual(["parent"]);
  });

  it("a root succeeded/interrupted does not toast by itself; idle still does", () => {
    const gate = new TurnFinishedGate();
    expect(
      run(gate, [
        ["session.execution.started", "solo"],
        ["session.execution.succeeded", "solo"],
      ]),
    ).toEqual([]);
    expect(gate.handle("session.idle", "solo", SESSIONS, 0)).toBe("solo");
    expect(
      run(gate, [
        ["session.execution.started", "solo"],
        ["session.execution.interrupted", "solo"],
      ]),
    ).toEqual([]);
    expect(gate.handle("session.idle", "solo", SESSIONS, 0)).toBe("solo");
  });

  it("a child ending before the parent idles does not defer the parent", () => {
    const gate = new TurnFinishedGate();
    expect(
      run(gate, [
        ["session.execution.started", "parent"],
        ["session.execution.started", "childA"],
        ["session.execution.interrupted", "childA"],
        ["session.idle", "parent"],
      ]),
    ).toEqual(["parent"]);
  });
});

describe("PendingExpiryScheduler", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  /** Gate + scheduler on a fake clock starting at t=0. */
  function setup() {
    vi.useFakeTimers();
    vi.setSystemTime(0);
    const gate = new TurnFinishedGate();
    const due: string[] = [];
    const scheduler = new PendingExpiryScheduler(gate, (id) => due.push(id));
    // Feed an event at the fake clock's now, then sync timers as
    // Notifications.tsx does after every gate event.
    const feed = (type: string, id: string) => {
      const notify = gate.handle(type, id, SESSIONS, Date.now());
      scheduler.sync(id);
      if (notify && notify !== id) scheduler.sync(notify);
      return notify;
    };
    return { gate, scheduler, due, feed };
  }

  it("releases a deferred parent at the cap when the child hangs", () => {
    const { due, feed } = setup();
    feed("session.execution.started", "parent");
    feed("session.execution.started", "childA");
    expect(feed("session.idle", "parent")).toBeNull();
    vi.advanceTimersByTime(PENDING_PARENT_TIMEOUT_MS - 1);
    expect(due).toEqual([]);
    vi.advanceTimersByTime(1_000);
    expect(due).toEqual(["parent"]);
  });

  it("re-deferral within the cap gets its own deadline, not the old timer's", () => {
    const { due, feed } = setup();
    feed("session.execution.started", "parent");
    feed("session.execution.started", "childA");
    feed("session.idle", "parent"); // deferred at t=0
    vi.advanceTimersByTime(60_000);
    // Child ends: parent released, its timer cleared.
    expect(feed("session.idle", "childA")).toBe("parent");
    // New turn, new child, parent defers again at t=120s; child hangs.
    vi.advanceTimersByTime(60_000);
    feed("session.execution.started", "parent");
    feed("session.execution.started", "childB");
    expect(feed("session.idle", "parent")).toBeNull();
    // The first deferral's deadline passes: no release, cap still armed.
    vi.advanceTimersByTime(PENDING_PARENT_TIMEOUT_MS - 120_000 + 1_000);
    expect(due).toEqual([]);
    // The second deferral's own deadline releases it.
    vi.advanceTimersByTime(120_000);
    expect(due).toEqual(["parent"]);
  });

  it("a superseding new turn clears the timer; nothing fires later", () => {
    const { due, feed } = setup();
    feed("session.execution.started", "parent");
    feed("session.execution.started", "childA");
    feed("session.idle", "parent"); // deferred
    vi.advanceTimersByTime(60_000);
    feed("session.execution.started", "parent"); // supersedes the deferral
    vi.advanceTimersByTime(PENDING_PARENT_TIMEOUT_MS * 2);
    expect(due).toEqual([]);
  });

  it("a timer firing on a newer deferral reschedules instead of dropping the cap", () => {
    const { gate, scheduler, due, feed } = setup();
    feed("session.execution.started", "parent");
    feed("session.execution.started", "childA");
    feed("session.idle", "parent"); // deferred at t=0, timer armed
    vi.advanceTimersByTime(60_000);
    // Release + re-defer WITHOUT syncing (missed sync): the armed
    // timer still points at the first deferral's deadline.
    expect(gate.handle("session.idle", "childA", SESSIONS, Date.now())).toBe("parent");
    gate.handle("session.execution.started", "parent", SESSIONS, Date.now());
    gate.handle("session.execution.started", "childB", SESSIONS, Date.now());
    expect(gate.handle("session.idle", "parent", SESSIONS, Date.now())).toBeNull();
    // Old deadline: expire() finds the deferral too new, and the
    // callback reschedules for the real (t=60s + cap) deadline.
    vi.advanceTimersByTime(PENDING_PARENT_TIMEOUT_MS - 60_000 + 1_000);
    expect(due).toEqual([]);
    expect(gate.hasPending("parent")).toBe(true);
    vi.advanceTimersByTime(60_000);
    expect(due).toEqual(["parent"]);
    scheduler.clearAll();
  });
});
