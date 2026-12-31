/**
 * Software Factory board contract (v1).
 *
 * Core logic lives in lib/factory.ts (ticket schema, dispatcher, gates);
 * this module is the board's display contract plus the adapter from core
 * TicketRecords. The page feeds it from a real local Dispatcher persisted
 * in browser storage (lib/factoryLocal.ts), labelled local in the UI.
 * Parked and killed tickets are first-class board states shown in their
 * own section — never silently dropped from the board.
 */

import type { TicketRecord } from "./factory";

export type FactoryTicketState =
  | "planned"
  | "building"
  | "proving"
  | "needs-you"
  | "merged"
  | "parked"
  | "killed";

export interface FactoryTicketBudget {
  /** Wall-clock budget for the builder, in minutes. */
  minutes?: number;
  /** Maximum build/review attempts before the ticket needs a human. */
  attempts?: number;
  /** Soft cap on diff size, in changed lines. */
  maxDiffLines?: number;
}

export interface FactoryTicket {
  id: string;
  title: string;
  /** The user-visible result, not the implementation steps. */
  outcome: string;
  constraints?: string[];
  /** Exact command that proves the outcome; gates run this, not vibes. */
  verifyCommand: string;
  budget: FactoryTicketBudget;
  state: FactoryTicketState;
  /** Builder/reviewer label, e.g. a bot or lane name. */
  owner?: string;
  branch?: string;
  /** Why a human is needed; only meaningful in the needs-you column. */
  needsYouReason?: string;
  /** Parked/killed reason, shown in the off-board section. */
  statusNote?: string;
  /** Attempts/rounds already spent, when the feed knows them. */
  attemptsUsed?: number;
  roundsUsed?: number;
  updatedAt?: number;
  /**
   * True only for in-code preview data. Untrusted payloads cannot set it:
   * normalizeFactoryTicket strips it, so a feed can neither disguise real
   * work as a sample nor dress a sample up as live.
   */
  sample?: boolean;
}

export interface FactoryColumn {
  state: FactoryTicketState;
  label: string;
  /** What a ticket in this column is waiting on / doing. */
  hint: string;
  emptyText: string;
}

export const FACTORY_COLUMNS: readonly FactoryColumn[] = [
  {
    state: "planned",
    label: "Planned",
    hint: "Outcome, verify command and budget written; not started.",
    emptyText: "No planned tickets. A ticket lands here once its outcome and verify command are written.",
  },
  {
    state: "building",
    label: "Building",
    hint: "A builder is working in its own worktree.",
    emptyText: "Nothing building right now.",
  },
  {
    state: "proving",
    label: "Proving",
    hint: "Verify command, tests and independent review running.",
    emptyText: "Nothing proving. Finished builds move here for checks and review.",
  },
  {
    state: "needs-you",
    label: "Needs you",
    hint: "Blocked on an owner decision, approval or merge word.",
    emptyText: "Nothing needs you. Decisions and merge approvals will wait here.",
  },
  {
    state: "merged",
    label: "Merged",
    hint: "Landed on main after proof and the owner's word.",
    emptyText: "Nothing merged yet in this view.",
  },
] as const;

/** Off the five-column flow, but always surfaced with counts and reasons. */
export const FACTORY_OFFBOARD_STATES: readonly FactoryTicketState[] = [
  "parked",
  "killed",
];

export const FACTORY_STATE_LABELS: Record<FactoryTicketState, string> = {
  planned: "Planned",
  building: "Building",
  proving: "Proving",
  "needs-you": "Needs you",
  merged: "Merged",
  parked: "Parked",
  killed: "Killed",
};

const STATES = new Set<string>([
  ...FACTORY_COLUMNS.map((column) => column.state),
  ...FACTORY_OFFBOARD_STATES,
]);

export function isFactoryTicketState(value: unknown): value is FactoryTicketState {
  return typeof value === "string" && STATES.has(value);
}

/** Group tickets into every board state, preserving input order per state. */
export function groupFactoryTickets(
  tickets: readonly FactoryTicket[],
): Record<FactoryTicketState, FactoryTicket[]> {
  const grouped = Object.fromEntries(
    [...FACTORY_COLUMNS.map((c) => c.state), ...FACTORY_OFFBOARD_STATES].map(
      (state) => [state, [] as FactoryTicket[]],
    ),
  ) as Record<FactoryTicketState, FactoryTicket[]>;
  for (const ticket of tickets) {
    if (isFactoryTicketState(ticket.state)) grouped[ticket.state].push(ticket);
  }
  return grouped;
}

function validCap(value: number | undefined): value is number {
  return typeof value === "number" && Number.isFinite(value) && value > 0;
}

/**
 * Ticket-schema problems a gate would reject: no outcome, no verify
 * command, or any budget cap missing/invalid (the core requires all
 * three caps — a board ticket missing one could never dispatch). The
 * board surfaces these on the card instead of silently rendering a
 * ticket that could never be proven.
 */
export function factoryTicketProblems(ticket: FactoryTicket): string[] {
  const problems: string[] = [];
  if (!ticket.title.trim()) problems.push("No title written");
  if (!ticket.outcome.trim()) problems.push("No outcome written");
  if (!ticket.verifyCommand.trim()) problems.push("No verify command");
  const { minutes, attempts, maxDiffLines } = ticket.budget ?? {};
  if (!validCap(minutes)) problems.push("No minute budget");
  if (!validCap(attempts)) problems.push("No attempt budget");
  if (!validCap(maxDiffLines)) problems.push("No diff-line budget");
  if (ticket.state === "needs-you" && !ticket.needsYouReason?.trim())
    problems.push("Needs you with no reason given");
  if (
    (ticket.state === "parked" || ticket.state === "killed") &&
    !ticket.statusNote?.trim()
  )
    problems.push(`${FACTORY_STATE_LABELS[ticket.state]} with no note saying why`);
  return problems;
}

/** Compact budget chips, e.g. ["≤90 min", "≤2 attempts", "≤400 lines"]. */
export function factoryBudgetLabels(budget: FactoryTicketBudget): string[] {
  const labels: string[] = [];
  if (validCap(budget.minutes)) labels.push(`≤${budget.minutes} min`);
  if (validCap(budget.attempts)) {
    labels.push(`≤${budget.attempts} attempt${budget.attempts === 1 ? "" : "s"}`);
  }
  if (validCap(budget.maxDiffLines)) labels.push(`≤${budget.maxDiffLines} lines`);
  return labels;
}

// ---------------------------------------------------------------------------
// Normalization — a feed is untrusted input: partial or older payloads must
// degrade to an honest empty board, never crash or fake state. Strings are
// trimmed, constraints deduped, duplicate ticket ids dropped (first wins),
// and the sample flag is never trusted from the wire.
// ---------------------------------------------------------------------------

function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function text(value: unknown): string {
  return typeof value === "string" ? value.trim() : "";
}

function positiveNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value > 0
    ? value
    : undefined;
}

function nonNegativeNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value >= 0
    ? value
    : undefined;
}

export function normalizeFactoryTicket(raw: unknown): FactoryTicket | null {
  const ticket = record(raw);
  const id = text(ticket.id);
  const title = text(ticket.title);
  if (!id || !title || !isFactoryTicketState(ticket.state)) return null;
  const budget = record(ticket.budget);
  const constraints = Array.isArray(ticket.constraints)
    ? [
        ...new Set(
          ticket.constraints
            .filter((entry): entry is string => typeof entry === "string")
            .map((entry) => entry.trim())
            .filter((entry) => entry !== ""),
        ),
      ]
    : [];
  return {
    id,
    title,
    outcome: text(ticket.outcome),
    ...(constraints.length > 0 ? { constraints } : {}),
    verifyCommand: text(ticket.verifyCommand),
    budget: {
      minutes: positiveNumber(budget.minutes),
      attempts: positiveNumber(budget.attempts),
      maxDiffLines: positiveNumber(budget.maxDiffLines),
    },
    state: ticket.state,
    ...(text(ticket.owner) ? { owner: text(ticket.owner) } : {}),
    ...(text(ticket.branch) ? { branch: text(ticket.branch) } : {}),
    ...(text(ticket.needsYouReason) ? { needsYouReason: text(ticket.needsYouReason) } : {}),
    ...(text(ticket.statusNote) ? { statusNote: text(ticket.statusNote) } : {}),
    ...(nonNegativeNumber(ticket.attemptsUsed) !== undefined
      ? { attemptsUsed: nonNegativeNumber(ticket.attemptsUsed) }
      : {}),
    ...(nonNegativeNumber(ticket.roundsUsed) !== undefined
      ? { roundsUsed: nonNegativeNumber(ticket.roundsUsed) }
      : {}),
    ...(positiveNumber(ticket.updatedAt) !== undefined
      ? { updatedAt: positiveNumber(ticket.updatedAt) }
      : {}),
    // sample is deliberately not read from untrusted payloads.
  };
}

/** Coerce any board payload (`{ tickets: [...] }` or a bare list). */
export function normalizeFactoryBoard(raw: unknown): FactoryTicket[] {
  const list = Array.isArray(raw) ? raw : record(raw).tickets;
  if (!Array.isArray(list)) return [];
  const seen = new Set<string>();
  const tickets: FactoryTicket[] = [];
  for (const entry of list) {
    const ticket = normalizeFactoryTicket(entry);
    if (!ticket || seen.has(ticket.id)) continue;
    seen.add(ticket.id);
    tickets.push(ticket);
  }
  return tickets;
}

/**
 * Adapt a core TicketRecord (lib/factory.ts) for the board. Every core
 * state maps to a board state, parked/killed included. needsYouReason
 * comes from the record's dedicated field (set by requestOwner), never
 * from whatever note happens to be last; updatedAt is the last transition
 * time, not the dispatch time.
 */
export function factoryTicketFromRecord(record: TicketRecord): FactoryTicket {
  const state: FactoryTicketState =
    record.state === "needs_you" ? "needs-you" : record.state;
  const { ticket } = record;
  const updatedAt =
    record.updatedAtMs > 0 ? record.updatedAtMs : (record.dispatchedAtMs ?? 0);
  return {
    id: ticket.id,
    title: ticket.title,
    outcome: ticket.outcome,
    ...(ticket.constraints.length > 0
      ? { constraints: [...ticket.constraints] }
      : {}),
    verifyCommand: ticket.verify.command,
    budget: {
      minutes: ticket.budget.maxMinutes,
      attempts: ticket.budget.maxAttempts,
      maxDiffLines: ticket.budget.maxDiffLines,
    },
    state,
    ...(state === "needs-you" && record.needsYouReason
      ? { needsYouReason: record.needsYouReason }
      : {}),
    ...((state === "parked" || state === "killed") && record.statusNote
      ? { statusNote: record.statusNote }
      : {}),
    attemptsUsed: record.attempts,
    roundsUsed: record.rounds,
    ...(updatedAt > 0 ? { updatedAt } : {}),
  };
}

export function factoryTicketsFromRecords(
  records: readonly TicketRecord[],
): FactoryTicket[] {
  return records.map(factoryTicketFromRecord);
}
