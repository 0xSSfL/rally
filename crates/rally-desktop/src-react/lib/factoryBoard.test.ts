import { describe, expect, it } from "vitest";

import {
  FACTORY_COLUMNS,
  factoryBudgetLabels,
  factoryTicketProblems,
  groupFactoryTickets,
  factoryTicketFromRecord,
  normalizeFactoryBoard,
  type FactoryTicket,
} from "./factoryBoard";

const ticket = (overrides: Partial<FactoryTicket> = {}): FactoryTicket => ({
  id: "t1",
  title: "Ticket",
  outcome: "Something a user can see works.",
  verifyCommand: "npm test",
  budget: { minutes: 60, attempts: 2, maxDiffLines: 300 },
  state: "planned",
  ...overrides,
});

describe("factory board columns", () => {
  it("runs Planned → Building → Proving → Needs you → Merged", () => {
    expect(FACTORY_COLUMNS.map((column) => column.label)).toEqual([
      "Planned",
      "Building",
      "Proving",
      "Needs you",
      "Merged",
    ]);
  });

  it("groups tickets by state and keeps every column present when empty", () => {
    const grouped = groupFactoryTickets([
      ticket({ id: "a", state: "building" }),
      ticket({ id: "b", state: "building" }),
      ticket({ id: "c", state: "merged" }),
    ]);
    expect(grouped.building.map((entry) => entry.id)).toEqual(["a", "b"]);
    expect(grouped.merged.map((entry) => entry.id)).toEqual(["c"]);
    expect(grouped.planned).toEqual([]);
    expect(grouped["needs-you"]).toEqual([]);
  });

  it("groups parked and killed instead of dropping them", () => {
    const grouped = groupFactoryTickets([
      ticket({ id: "p", state: "parked", statusNote: "blocked" }),
      ticket({ id: "k", state: "killed", statusNote: "owner stop" }),
    ]);
    expect(grouped.parked.map((entry) => entry.id)).toEqual(["p"]);
    expect(grouped.killed.map((entry) => entry.id)).toEqual(["k"]);
  });
});

describe("ticket schema checks", () => {
  it("accepts a ticket with outcome, verify command and budget", () => {
    expect(factoryTicketProblems(ticket())).toEqual([]);
  });

  it("flags missing outcome, verify command and every budget cap", () => {
    expect(
      factoryTicketProblems(ticket({ outcome: " ", verifyCommand: "", budget: {} })),
    ).toEqual([
      "No outcome written",
      "No verify command",
      "No minute budget",
      "No attempt budget",
      "No diff-line budget",
    ]);
    // A partial budget could never dispatch: each missing cap is named.
    expect(factoryTicketProblems(ticket({ budget: { minutes: 60 } }))).toEqual([
      "No attempt budget",
      "No diff-line budget",
    ]);
    expect(
      factoryTicketProblems(
        ticket({ budget: { minutes: Number.NaN, attempts: -1, maxDiffLines: 0 } }),
      ),
    ).toHaveLength(3);
    expect(
      factoryTicketProblems(ticket({ state: "needs-you" })),
    ).toContain("Needs you with no reason given");
    expect(factoryTicketProblems(ticket({ state: "parked" }))).toContain(
      "Parked with no note saying why",
    );
  });

  it("formats budget chips and omits unset caps", () => {
    expect(factoryBudgetLabels({ minutes: 90, attempts: 1, maxDiffLines: 400 })).toEqual([
      "≤90 min",
      "≤1 attempt",
      "≤400 lines",
    ]);
    expect(factoryBudgetLabels({})).toEqual([]);
  });
});

describe("normalizeFactoryBoard", () => {
  it("coerces a core-feed payload and drops malformed tickets", () => {
    const tickets = normalizeFactoryBoard({
      tickets: [
        {
          id: "x",
          title: "Real ticket",
          outcome: "Works",
          verifyCommand: "cargo test",
          budget: { minutes: 30, attempts: -1, maxDiffLines: "big" },
          state: "proving",
          constraints: ["keep it small", 42, ""],
          owner: "builder lane",
        },
        { id: "bad-state", title: "Nope", state: "doing" },
        { title: "No id", state: "planned" },
        "garbage",
        null,
      ],
    });
    expect(tickets).toHaveLength(1);
    expect(tickets[0]).toMatchObject({
      id: "x",
      state: "proving",
      constraints: ["keep it small"],
      owner: "builder lane",
    });
    expect(tickets[0].budget.minutes).toBe(30);
    expect(tickets[0].budget.attempts).toBeUndefined();
    expect(tickets[0].budget.maxDiffLines).toBeUndefined();
  });

  it("degrades unknown payloads to an honest empty board", () => {
    expect(normalizeFactoryBoard(undefined)).toEqual([]);
    expect(normalizeFactoryBoard({ tickets: "nope" })).toEqual([]);
    expect(normalizeFactoryBoard([])).toEqual([]);
  });
});

describe("core TicketRecord adapter", () => {
  const record = (state: "needs_you" | "parked" | "building" | "killed") => ({
    ticket: {
      id: "core-1",
      title: "Core ticket",
      outcome: "Done looks like this",
      constraints: ["small"],
      verify: { command: "cargo test" },
      budget: { maxMinutes: 45, maxAttempts: 2, maxDiffLines: 250 },
    },
    state,
    attempts: 1,
    rounds: 0,
    createdAtMs: 100,
    dispatchedAtMs: 123,
    updatedAtMs: 999,
    needsYouReason: "merge word needed",
    statusNote: "blocked on native test",
    parkedAccumMs: 0,
    parkedSinceMs: null,
    notes: ["an older note that is not the reason"],
  });

  it("maps needs_you, verify.command and max* budget fields", () => {
    expect(factoryTicketFromRecord(record("needs_you"))).toMatchObject({
      state: "needs-you",
      verifyCommand: "cargo test",
      budget: { minutes: 45, attempts: 2, maxDiffLines: 250 },
      // The dedicated field, not whatever note is last; updatedAt is the
      // last transition, not the dispatch time.
      needsYouReason: "merge word needed",
      updatedAt: 999,
      attemptsUsed: 1,
    });
  });

  it("surfaces parked and killed records with their status note", () => {
    expect(factoryTicketFromRecord(record("parked"))).toMatchObject({
      state: "parked",
      statusNote: "blocked on native test",
    });
    expect(factoryTicketFromRecord(record("killed"))).toMatchObject({
      state: "killed",
      statusNote: "blocked on native test",
    });
    expect(factoryTicketFromRecord(record("building")).state).toBe("building");
  });
});

describe("normalize hardening", () => {
  it("trims, dedupes constraints and ticket ids, strips sample trust", () => {
    const tickets = normalizeFactoryBoard([
      {
        id: "  x  ",
        title: "  Real ticket  ",
        outcome: " Works ",
        verifyCommand: " cargo test ",
        budget: { minutes: 30, attempts: 2, maxDiffLines: 100 },
        state: "parked",
        statusNote: " blocked ",
        constraints: [" small ", "small", "", "  "],
        sample: true,
      },
      {
        id: "x",
        title: "Duplicate id, dropped",
        outcome: "Nope",
        verifyCommand: "true",
        budget: { minutes: 1, attempts: 1, maxDiffLines: 1 },
        state: "building",
      },
    ]);
    expect(tickets).toHaveLength(1);
    expect(tickets[0]).toMatchObject({
      id: "x",
      title: "Real ticket",
      outcome: "Works",
      verifyCommand: "cargo test",
      state: "parked",
      statusNote: "blocked",
      constraints: ["small"],
    });
    // An untrusted payload cannot label itself sample (or live).
    expect(tickets[0].sample).toBeUndefined();
  });
});
