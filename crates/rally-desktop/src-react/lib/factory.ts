// Software factory v1 core: ticket schema, dispatcher, gates, ledger,
// morning report, and blind-arena orchestration logic.
//
// This module is pure logic. It does NOT execute agents, run verify
// commands, or touch the filesystem: it produces dispatch plans expressed
// in Rally's existing team/subagent vocabulary (team_open, subagent with a
// generationID, reviewer agent) for the host to execute, and it judges the
// evidence the host reports back. Gates are enforced here in code, not in
// prompts: a ticket without a verify command or a budget cannot dispatch,
// and evidence that breaks a gate cannot pass.
//
// Board states mirror the factory board: Planned -> Building -> Proving ->
// Needs you -> Merged, plus Parked (blocked, with notes) and Killed
// (kill switch). Merged and Killed are terminal: no transition resurrects
// them. Merge itself stays the owner's word; "merged" here only records
// that the owner said so.
//
// Evidence numbers are deltas for the attempt being reported: attempts and
// rounds accumulate across submissions, and elapsed time is judged against
// the dispatcher's own clock (parked time excluded) as well as the reported
// figure, so neither unparking nor under-reporting resets a stop rule.

export type BoardState =
  | "planned"
  | "building"
  | "proving"
  | "needs_you"
  | "merged"
  | "parked"
  | "killed";

export const TERMINAL_STATES: readonly BoardState[] = ["merged", "killed"];

export interface TicketBudget {
  /** Wall-clock minutes a builder may spend before the stop rule fires. */
  maxMinutes: number;
  /** Builder attempts (tries) before the stop rule fires. */
  maxAttempts: number;
  /** Changed lines (additions + deletions) allowed in the diff. */
  maxDiffLines: number;
  /** Review correction rounds before the stop rule fires. Default 2. */
  maxRounds?: number;
}

export interface Ticket {
  id: string;
  title: string;
  /** What "done" looks like, in one outcome statement. */
  outcome: string;
  constraints: string[];
  /** The exact command that proves the outcome; exit 0 is the gate. */
  verify: { command: string; timeoutMs?: number };
  budget: TicketBudget;
  /** Extra glob patterns no builder may touch (defaults always apply). */
  protectedFiles?: string[];
  /** Blind builders on the same ticket: 1 (default), 2 or 3. */
  arena?: 1 | 2 | 3;
}

export const DEFAULT_PROTECTED_FILES: readonly string[] = [
  "**/.env",
  "**/.env.*",
  "**/*.pem",
  "**/*.key",
  "**/id_rsa*",
  // Nested checkouts / vendored repos carry their own workflows; a bare
  // ".github/workflows/**" would miss "sub/.github/workflows/ci.yml".
  "**/.github/workflows/**",
];

export const DEFAULT_MAX_ROUNDS = 2;

// ---------------------------------------------------------------------------
// Small shared helpers
// ---------------------------------------------------------------------------

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

function nonEmptyString(v: unknown): v is string {
  return typeof v === "string" && v.trim().length > 0;
}

function positiveNumber(v: unknown): v is number {
  return typeof v === "number" && Number.isFinite(v) && v > 0;
}

function nonNegativeFinite(v: unknown): v is number {
  return typeof v === "number" && Number.isFinite(v) && v >= 0;
}

function nonNegativeInt(v: unknown): v is number {
  return nonNegativeFinite(v) && Number.isInteger(v);
}

function positiveInt(v: unknown): v is number {
  return positiveNumber(v) && Number.isInteger(v);
}

/** Deep copy via structured clone; inputs here are plain JSON-shaped data. */
function deepCopy<T>(value: T): T {
  return structuredClone(value);
}

function deepFreeze<T>(value: T): T {
  if (value !== null && typeof value === "object") {
    for (const child of Object.values(value as Record<string, unknown>)) {
      deepFreeze(child);
    }
    Object.freeze(value);
  }
  return value;
}

/** Immutable snapshot: a deep copy the caller cannot mutate back into us. */
function snapshot<T>(value: T): T {
  return deepFreeze(deepCopy(value));
}

function dedupeTrimmed(values: string[]): string[] {
  return [...new Set(values.map((v) => v.trim()))];
}

// ---------------------------------------------------------------------------
// Protected-file globs
// ---------------------------------------------------------------------------

/**
 * Supported glob syntax is deliberately small: `*` within a segment, `**`
 * as a whole segment across segments, `?` one character. Anything richer
 * (character classes, brace expansion, extglob) is rejected at validation
 * instead of being silently treated as literal text — a protected pattern
 * that does not mean what its author thinks is worse than no pattern.
 * Backslash is a path separator (Windows paths), never an escape.
 * Matching is case-insensitive: filesystems and CI disagree about case,
 * and ".ENV" must not slip past the .env patterns.
 */
export function globError(glob: unknown): string | null {
  if (!nonEmptyString(glob)) return "glob must be a non-empty string";
  const normalized = glob.trim().replace(/\\/g, "/").replace(/^\.\//, "");
  if (normalized.startsWith("/")) return `glob "${glob}" must be relative, not absolute`;
  if (/[[\]{}]/.test(normalized))
    return `glob "${glob}": character classes and brace expansion are not supported`;
  if (/[!+?*@]\(/.test(normalized))
    return `glob "${glob}": extglob syntax is not supported`;
  for (const segment of normalized.split("/")) {
    if (segment === "") return `glob "${glob}": empty path segment`;
    if (segment === "." || segment === "..")
      return `glob "${glob}": "." and ".." segments are not supported`;
    if (segment.includes("**") && segment !== "**")
      return `glob "${glob}": "**" must be a whole path segment`;
  }
  return null;
}

export function globToRegExp(glob: string): RegExp {
  const error = globError(glob);
  if (error) throw new Error(error);
  const normalized = glob.trim().replace(/\\/g, "/").replace(/^\.\//, "");
  let out = "^";
  for (let i = 0; i < normalized.length; i++) {
    const ch = normalized[i];
    if (ch === "*") {
      if (normalized[i + 1] === "*") {
        // `**/` matches zero or more directories; bare `**` matches anything.
        if (normalized[i + 2] === "/") {
          out += "(?:.*/)?";
          i += 2;
        } else {
          out += ".*";
          i += 1;
        }
      } else {
        out += "[^/]*";
      }
    } else if (ch === "?") {
      out += "[^/]";
    } else {
      out += ch.replace(/[.+^${}()|[\]\\]/g, "\\$&");
    }
  }
  return new RegExp(out + "$", "i");
}

const globCache = new Map<string, RegExp>();
function compiledGlob(glob: string): RegExp {
  let re = globCache.get(glob);
  if (!re) {
    re = globToRegExp(glob);
    globCache.set(glob, re);
  }
  return re;
}

function normalizeChangedPath(file: string): string {
  return file.trim().replace(/\\/g, "/").replace(/^\.\//, "").replace(/\/{2,}/g, "/");
}

/**
 * Changed files that break the protected list. Windows separators and case
 * are normalized on both sides. A pattern with no slash (e.g. "Cargo.lock")
 * matches at any depth — protected means protected everywhere, not only at
 * the repo root. An unsupported pattern (only possible when a ticket was
 * built bypassing validateTicket) flags every changed file: unprovable
 * safety is not safety.
 */
export function protectedViolations(
  ticket: Ticket,
  changedFiles: string[],
): string[] {
  const patterns = [...DEFAULT_PROTECTED_FILES, ...(ticket.protectedFiles ?? [])];
  const files = changedFiles.map(normalizeChangedPath).filter((f) => f.length > 0);
  const regexes: RegExp[] = [];
  for (const pattern of patterns) {
    if (globError(pattern) !== null) return files;
    regexes.push(compiledGlob(pattern));
    if (!pattern.replace(/\\/g, "/").includes("/")) {
      regexes.push(compiledGlob(`**/${pattern}`));
    }
  }
  return files.filter((f) => regexes.some((re) => re.test(f)));
}

// ---------------------------------------------------------------------------
// Ticket schema
// ---------------------------------------------------------------------------

export interface ValidationResult {
  ok: boolean;
  ticket?: Ticket;
  errors: string[];
}

/**
 * Validate an untrusted ticket. Missing verify or budget is a hard refusal:
 * those are the two fields the whole factory stands on. The returned ticket
 * is a normalized deep copy — mutating the caller's object afterwards
 * cannot rewrite a ticket the dispatcher already accepted.
 */
export function validateTicket(input: unknown): ValidationResult {
  const errors: string[] = [];
  if (!isRecord(input)) return { ok: false, errors: ["ticket must be an object"] };

  if (!nonEmptyString(input.id)) errors.push("id: required non-empty string");
  if (!nonEmptyString(input.title)) errors.push("title: required non-empty string");
  if (!nonEmptyString(input.outcome))
    errors.push("outcome: required — say what done looks like");
  if (
    !Array.isArray(input.constraints) ||
    input.constraints.some((c) => !nonEmptyString(c))
  )
    errors.push("constraints: required array of non-empty strings (may be empty)");

  if (!isRecord(input.verify) || !nonEmptyString(input.verify.command)) {
    errors.push("verify.command: required — no verify command, no dispatch");
  } else if (
    input.verify.timeoutMs !== undefined &&
    !positiveNumber(input.verify.timeoutMs)
  ) {
    errors.push("verify.timeoutMs: must be a positive finite number when present");
  }

  if (!isRecord(input.budget)) {
    errors.push("budget: required — no budget, no dispatch");
  } else {
    if (!positiveNumber(input.budget.maxMinutes))
      errors.push("budget.maxMinutes: required positive finite number");
    if (!positiveInt(input.budget.maxAttempts))
      errors.push("budget.maxAttempts: required positive integer");
    if (!positiveInt(input.budget.maxDiffLines))
      errors.push("budget.maxDiffLines: required positive integer");
    if (
      input.budget.maxRounds !== undefined &&
      !positiveInt(input.budget.maxRounds)
    )
      errors.push("budget.maxRounds: must be a positive integer when present");
  }

  if (input.protectedFiles !== undefined) {
    if (
      !Array.isArray(input.protectedFiles) ||
      input.protectedFiles.some((p) => !nonEmptyString(p))
    ) {
      errors.push("protectedFiles: array of non-empty glob strings when present");
    } else {
      for (const pattern of input.protectedFiles as string[]) {
        const error = globError(pattern);
        if (error) errors.push(`protectedFiles: ${error}`);
      }
    }
  }

  if (
    input.arena !== undefined &&
    input.arena !== 1 &&
    input.arena !== 2 &&
    input.arena !== 3
  )
    errors.push("arena: must be 1, 2 or 3 blind builders");

  if (errors.length > 0) return { ok: false, errors };

  const raw = input as unknown as Ticket;
  const ticket: Ticket = {
    id: raw.id.trim(),
    title: raw.title.trim(),
    outcome: raw.outcome.trim(),
    constraints: dedupeTrimmed(raw.constraints),
    verify: {
      command: raw.verify.command.trim(),
      ...(raw.verify.timeoutMs !== undefined
        ? { timeoutMs: raw.verify.timeoutMs }
        : {}),
    },
    budget: {
      maxMinutes: raw.budget.maxMinutes,
      maxAttempts: raw.budget.maxAttempts,
      maxDiffLines: raw.budget.maxDiffLines,
      ...(raw.budget.maxRounds !== undefined
        ? { maxRounds: raw.budget.maxRounds }
        : {}),
    },
    ...(raw.protectedFiles !== undefined
      ? { protectedFiles: dedupeTrimmed(raw.protectedFiles) }
      : {}),
    ...(raw.arena !== undefined ? { arena: raw.arena } : {}),
  };
  return { ok: true, ticket, errors: [] };
}

// ---------------------------------------------------------------------------
// Gates + stop rules
// ---------------------------------------------------------------------------

export interface Evidence {
  /** Exit code of the ticket's verify command; null = not run yet. */
  verifyExitCode: number | null;
  diffLines: number;
  changedFiles: string[];
  /** Minutes spent on this attempt (delta; the dispatcher accumulates). */
  elapsedMinutes: number;
  /** Attempts spent on this report (delta; accumulates across reports). */
  attempts: number;
  /** Review rounds spent on this report (delta; accumulates). */
  rounds: number;
}

export type GateName =
  | "invalid_evidence"
  | "verify"
  | "diff_budget"
  | "protected_files"
  | "stop_time"
  | "stop_attempts"
  | "stop_rounds";

export interface GateFailure {
  gate: GateName;
  detail: string;
}

export interface GateResult {
  pass: boolean;
  failures: GateFailure[];
  /** Where the ticket goes next: proving on pass, parked on any failure. */
  nextState: Extract<BoardState, "proving" | "parked">;
}

/**
 * Evidence is untrusted numbers from a builder. NaN/Infinity/negative
 * values must fail loudly: every NaN comparison is false, so unvalidated
 * NaN diff/elapsed/attempts would sail through every budget gate.
 */
export function validateEvidence(evidence: unknown): string[] {
  if (!isRecord(evidence)) return ["evidence must be an object"];
  const errors: string[] = [];
  if (
    evidence.verifyExitCode !== null &&
    !nonNegativeInt(evidence.verifyExitCode)
  )
    errors.push("verifyExitCode must be null or a non-negative integer");
  if (!nonNegativeInt(evidence.diffLines))
    errors.push("diffLines must be a finite non-negative integer");
  if (
    !Array.isArray(evidence.changedFiles) ||
    evidence.changedFiles.some((f) => !nonEmptyString(f))
  )
    errors.push("changedFiles must be an array of non-empty path strings");
  if (!nonNegativeFinite(evidence.elapsedMinutes))
    errors.push("elapsedMinutes must be a finite non-negative number");
  if (!nonNegativeInt(evidence.attempts))
    errors.push("attempts must be a finite non-negative integer");
  if (!nonNegativeInt(evidence.rounds))
    errors.push("rounds must be a finite non-negative integer");
  return errors;
}

/**
 * Judge builder evidence against the ticket. Every gate is checked even
 * after a failure, so the parked note lists all reasons at once. Invalid
 * evidence fails the invalid_evidence gate and never passes.
 */
export function evaluateGates(ticket: Ticket, evidence: Evidence): GateResult {
  const failures: GateFailure[] = [];
  const { budget } = ticket;

  const evidenceErrors = validateEvidence(evidence);
  for (const detail of evidenceErrors) {
    failures.push({ gate: "invalid_evidence", detail });
  }
  if (evidenceErrors.length > 0) {
    // Still surface protected-file violations when the file list itself is
    // readable; the other numeric gates cannot be judged on bad numbers.
    if (
      Array.isArray(evidence?.changedFiles) &&
      evidence.changedFiles.every((f) => nonEmptyString(f))
    ) {
      const violations = protectedViolations(ticket, evidence.changedFiles);
      if (violations.length > 0)
        failures.push({
          gate: "protected_files",
          detail: `protected files changed: ${violations.join(", ")}`,
        });
    }
    return { pass: false, failures, nextState: "parked" };
  }

  if (evidence.verifyExitCode === null) {
    failures.push({
      gate: "verify",
      detail: `verify command not run: ${ticket.verify.command}`,
    });
  } else if (evidence.verifyExitCode !== 0) {
    failures.push({
      gate: "verify",
      detail: `verify exited ${evidence.verifyExitCode}, gate requires 0: ${ticket.verify.command}`,
    });
  }

  if (evidence.diffLines > budget.maxDiffLines) {
    failures.push({
      gate: "diff_budget",
      detail: `diff is ${evidence.diffLines} lines, budget is ${budget.maxDiffLines}`,
    });
  }

  const violations = protectedViolations(ticket, evidence.changedFiles);
  if (violations.length > 0) {
    failures.push({
      gate: "protected_files",
      detail: `protected files changed: ${violations.join(", ")}`,
    });
  }

  failures.push(...stopRuleFailures(ticket, evidence));

  return {
    pass: failures.length === 0,
    failures,
    nextState: failures.length === 0 ? "proving" : "parked",
  };
}

/** Stop rules alone, for checking a ticket that is still building/proving. */
export function stopRuleFailures(
  ticket: Ticket,
  usage: { elapsedMinutes: number; attempts: number; rounds: number },
): GateFailure[] {
  const failures: GateFailure[] = [];
  const { budget } = ticket;
  const maxRounds = budget.maxRounds ?? DEFAULT_MAX_ROUNDS;
  if (
    !nonNegativeFinite(usage?.elapsedMinutes) ||
    !nonNegativeInt(usage?.attempts) ||
    !nonNegativeInt(usage?.rounds)
  ) {
    return [
      {
        gate: "invalid_evidence",
        detail: "usage must be finite non-negative elapsedMinutes/attempts/rounds",
      },
    ];
  }
  if (usage.elapsedMinutes > budget.maxMinutes)
    failures.push({
      gate: "stop_time",
      detail: `${usage.elapsedMinutes}min spent, budget ${budget.maxMinutes}min — stop`,
    });
  if (usage.attempts > budget.maxAttempts)
    failures.push({
      gate: "stop_attempts",
      detail: `${usage.attempts} attempts, budget ${budget.maxAttempts} — stop`,
    });
  if (usage.rounds > maxRounds)
    failures.push({
      gate: "stop_rounds",
      detail: `${usage.rounds} review rounds, budget ${maxRounds} — stop`,
    });
  return failures;
}

// ---------------------------------------------------------------------------
// Roles + blind arena
// ---------------------------------------------------------------------------

export type FactoryRole = "foreman" | "worker" | "reviewer";

/**
 * Rally agent ids a host may spawn. The foreman is the root Lead session
 * itself (team_open is called by the Lead; there is no "lead" agent to
 * spawn), so its agent is null — a plan naming a non-existent agent is
 * not executable.
 */
export type SpawnableAgent = "build" | "reviewer";

export interface RoleAssignment {
  role: FactoryRole;
  /** Rally agent kind the host spawns; null for the foreman (root Lead). */
  agent: SpawnableAgent | null;
  /** 1-based blind builder slot for workers; absent for other roles. */
  builderSlot?: number;
  writesCode: boolean;
  /** Brief handed to the agent. Workers never see each other's existence. */
  brief: string;
}

function ticketBrief(ticket: Ticket): string {
  const lines = [
    `Ticket ${ticket.id}: ${ticket.title}`,
    `Outcome: ${ticket.outcome}`,
    ...ticket.constraints.map((c) => `Constraint: ${c}`),
    `Verify (must exit 0): ${ticket.verify.command}`,
    `Budget: ${ticket.budget.maxMinutes}min, ${ticket.budget.maxAttempts} attempts, ` +
      `${ticket.budget.maxDiffLines} diff lines, ${ticket.budget.maxRounds ?? DEFAULT_MAX_ROUNDS} review rounds. ` +
      `Exceeding any of these parks the ticket.`,
  ];
  const protectedFiles = [...DEFAULT_PROTECTED_FILES, ...(ticket.protectedFiles ?? [])];
  lines.push(`Protected files (never touch): ${protectedFiles.join(", ")}`);
  return lines.join("\n");
}

/**
 * Role plan for a ticket. Foreman (the root Lead) splits and judges, writes
 * no code. Workers are blind builders in isolated worktrees. The reviewer
 * is fresh: spawned after building and after the gates pass, read-only,
 * never a builder of this ticket.
 */
export function planRoles(ticket: Ticket): RoleAssignment[] {
  const builders = ticket.arena ?? 1;
  const assignments: RoleAssignment[] = [
    {
      role: "foreman",
      agent: null,
      writesCode: false,
      brief:
        `You are the foreman (the root Lead session; you are not spawned). ` +
        `Split the ticket, dispatch workers, judge evidence against the ` +
        `gates. You write no code.\n${ticketBrief(ticket)}`,
    },
  ];
  for (let slot = 1; slot <= builders; slot++) {
    assignments.push({
      role: "worker",
      agent: "build",
      builderSlot: slot,
      writesCode: true,
      // Blind: no mention of other builders, slots, or the arena.
      brief:
        `You are a worker on one ticket, in your own isolated worktree. ` +
        `Build the smallest change that achieves the outcome, then run the ` +
        `verify command and report its exit code and your diff size.\n${ticketBrief(ticket)}`,
    });
  }
  assignments.push({
    role: "reviewer",
    agent: "reviewer",
    writesCode: false,
    brief:
      `You are a fresh reviewer: you did not build this and you do not edit. ` +
      `Block only on a reproducible bug. Judge the diff against the outcome, ` +
      `constraints and verify result.\n${ticketBrief(ticket)}`,
  });
  return assignments;
}

/** A reviewer is fresh only if they built none of the candidates. */
export function isFreshReviewer(reviewerId: string, builderIds: string[]): boolean {
  return (
    nonEmptyString(reviewerId) &&
    builderIds.every((id) => nonEmptyString(id)) &&
    !builderIds.includes(reviewerId)
  );
}

export interface Candidate {
  builderId: string;
  verifyExitCode: number | null;
  testsPassed: number;
  testsTotal: number;
  diffLines: number;
  /** Files the candidate changed; required when a ticket gates the arena. */
  changedFiles?: string[];
  /** Blocking findings from the fresh reviewer. */
  reviewerBlocking: number;
}

export interface RejectedCandidate {
  builderId: string;
  reasons: string[];
}

export interface ArenaResult {
  winner: Candidate | null;
  reason: string;
  /** Candidates that were eligible (verify green, no blocking findings). */
  eligible: Candidate[];
  /** Every ineligible candidate with why — no silent drops. */
  rejected: RejectedCandidate[];
}

function candidateErrors(candidate: Candidate): string[] {
  if (!isRecord(candidate)) return ["candidate must be an object"];
  const errors: string[] = [];
  if (!nonEmptyString(candidate.builderId)) errors.push("builderId required");
  if (
    candidate.verifyExitCode !== null &&
    !nonNegativeInt(candidate.verifyExitCode)
  )
    errors.push("verifyExitCode must be null or a non-negative integer");
  if (!nonNegativeInt(candidate.testsPassed))
    errors.push("testsPassed must be a finite non-negative integer");
  if (!positiveInt(candidate.testsTotal))
    errors.push("testsTotal must be a positive integer");
  if (
    nonNegativeInt(candidate.testsPassed) &&
    positiveInt(candidate.testsTotal) &&
    candidate.testsPassed > candidate.testsTotal
  )
    errors.push("testsPassed cannot exceed testsTotal");
  if (!nonNegativeInt(candidate.diffLines))
    errors.push("diffLines must be a finite non-negative integer");
  if (!nonNegativeInt(candidate.reviewerBlocking))
    errors.push("reviewerBlocking must be a finite non-negative integer");
  if (
    candidate.changedFiles !== undefined &&
    (!Array.isArray(candidate.changedFiles) ||
      candidate.changedFiles.some((f) => !nonEmptyString(f)))
  )
    errors.push("changedFiles must be an array of non-empty path strings");
  return errors;
}

/**
 * Best-of-2/3 winner. Eligible means: well-formed numbers, verify exit 0,
 * zero blocking findings, and — when the ticket is supplied (hosts should
 * always supply it) — diff within budget and no protected files changed,
 * with changedFiles actually reported. Among eligible, most tests passed
 * wins; ties break to the smaller diff, then builder id for determinism.
 * No eligible candidate means no winner — the ticket parks, it does not
 * ship the least-bad diff. Returned candidates are copies.
 */
export function pickWinner(candidates: Candidate[], ticket?: Ticket): ArenaResult {
  if (!Array.isArray(candidates) || candidates.length < 2 || candidates.length > 3)
    return {
      winner: null,
      reason: `arena needs 2 or 3 candidates, got ${Array.isArray(candidates) ? candidates.length : "non-array"}`,
      eligible: [],
      rejected: [],
    };

  const seen = new Set<string>();
  const eligible: Candidate[] = [];
  const rejected: RejectedCandidate[] = [];
  for (const candidate of candidates) {
    const builderId = nonEmptyString(candidate?.builderId)
      ? candidate.builderId
      : "(invalid)";
    const reasons = candidateErrors(candidate);
    if (nonEmptyString(candidate?.builderId)) {
      if (seen.has(candidate.builderId))
        reasons.push(`duplicate builderId ${candidate.builderId}`);
      seen.add(candidate.builderId);
    }
    if (reasons.length === 0) {
      if (candidate.verifyExitCode !== 0)
        reasons.push(
          candidate.verifyExitCode === null
            ? "verify not run"
            : `verify exited ${candidate.verifyExitCode}`,
        );
      if (candidate.reviewerBlocking > 0)
        reasons.push(`${candidate.reviewerBlocking} blocking reviewer finding(s)`);
      if (ticket) {
        if (candidate.diffLines > ticket.budget.maxDiffLines)
          reasons.push(
            `diff is ${candidate.diffLines} lines, budget is ${ticket.budget.maxDiffLines}`,
          );
        if (candidate.changedFiles === undefined) {
          reasons.push("changedFiles not reported — protected-file gate cannot pass");
        } else {
          const violations = protectedViolations(ticket, candidate.changedFiles);
          if (violations.length > 0)
            reasons.push(`protected files changed: ${violations.join(", ")}`);
        }
      }
    }
    if (reasons.length > 0) rejected.push({ builderId, reasons });
    else eligible.push(deepCopy(candidate));
  }

  if (eligible.length === 0)
    return {
      winner: null,
      reason: "no candidate passed verify, review and gates — park the ticket",
      eligible,
      rejected,
    };
  const ranked = [...eligible].sort(
    (a, b) =>
      b.testsPassed - a.testsPassed ||
      a.diffLines - b.diffLines ||
      a.builderId.localeCompare(b.builderId),
  );
  const winner = ranked[0];
  return {
    winner: deepCopy(winner),
    reason:
      `${winner.builderId} wins: ${winner.testsPassed}/${winner.testsTotal} tests, ` +
      `${winner.diffLines} diff lines` +
      (ranked.length > 1
        ? ` (runner-up ${ranked[1].builderId}: ${ranked[1].testsPassed}/${ranked[1].testsTotal}, ${ranked[1].diffLines} lines)`
        : " (only eligible candidate)"),
    eligible,
    rejected,
  };
}

export interface AnonymizedCandidate {
  label: string;
  verifyExitCode: number | null;
  testsPassed: number;
  testsTotal: number;
  diffLines: number;
  changedFiles?: string[];
}

/** Deterministic PRNG (mulberry32) seeded from a string/number. */
function seededRandom(seed: string | number): () => number {
  const text = String(seed);
  let hash = 2166136261;
  for (let i = 0; i < text.length; i++) {
    hash ^= text.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  let state = hash >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * Strip builder identity before review so the fresh reviewer judges diffs,
 * not authors. Order is shuffled deterministically from `seed` (same seed
 * + same candidates = same labels, so the host can reproduce the mapping;
 * a different seed re-labels), then labels A, B, C are assigned. The host
 * keeps the seed and the original list; the reviewer sees only labels.
 */
export function anonymizeCandidates(
  candidates: Candidate[],
  seed: string | number = "factory",
): AnonymizedCandidate[] {
  for (const candidate of candidates) {
    const errors = candidateErrors(candidate);
    if (errors.length > 0)
      throw new Error(`invalid candidate: ${errors.join("; ")}`);
  }
  const shuffled = [...candidates];
  const random = seededRandom(seed);
  for (let i = shuffled.length - 1; i > 0; i--) {
    const j = Math.floor(random() * (i + 1));
    [shuffled[i], shuffled[j]] = [shuffled[j], shuffled[i]];
  }
  return shuffled.map((c, i) => ({
    label: String.fromCharCode(65 + i),
    verifyExitCode: c.verifyExitCode,
    testsPassed: c.testsPassed,
    testsTotal: c.testsTotal,
    diffLines: c.diffLines,
    ...(c.changedFiles !== undefined ? { changedFiles: [...c.changedFiles] } : {}),
  }));
}

// ---------------------------------------------------------------------------
// Ledger (JSONL) + morning report
// ---------------------------------------------------------------------------

export type LedgerEvent =
  | "planned"
  | "dispatched"
  | "refused"
  | "gate_passed"
  | "gate_failed"
  | "parked"
  | "unparked"
  | "needs_you"
  | "merged"
  | "killed"
  | "arena_winner"
  | "note";

export interface LedgerEntry {
  /** ISO 8601 timestamp. */
  ts: string;
  ticketId: string;
  event: LedgerEvent;
  actor?: string;
  detail?: string;
}

const LEDGER_EVENTS: readonly string[] = [
  "planned", "dispatched", "refused", "gate_passed", "gate_failed",
  "parked", "unparked", "needs_you", "merged", "killed", "arena_winner",
  "note",
];

const ISO_TS = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,9})?(Z|[+-]\d{2}:\d{2})$/;

export function isLedgerEntry(v: unknown): v is LedgerEntry {
  return (
    isRecord(v) &&
    typeof v.ts === "string" &&
    ISO_TS.test(v.ts) &&
    !Number.isNaN(Date.parse(v.ts)) &&
    nonEmptyString(v.ticketId) &&
    typeof v.event === "string" &&
    LEDGER_EVENTS.includes(v.event) &&
    (v.actor === undefined || typeof v.actor === "string") &&
    (v.detail === undefined || typeof v.detail === "string")
  );
}

/**
 * Append-only JSONL ledger. One entry per line, parseable forever. Entries
 * are copied on the way in and on the way out: history cannot be rewritten
 * by mutating an object someone still holds.
 */
export class Ledger {
  private entries: LedgerEntry[] = [];

  constructor(entries: readonly LedgerEntry[] = []) {
    for (const entry of entries) this.append(entry);
  }

  append(entry: LedgerEntry): LedgerEntry {
    if (!isLedgerEntry(entry))
      throw new Error(`invalid ledger entry: ${JSON.stringify(entry)}`);
    const stored = deepFreeze(deepCopy(entry));
    this.entries.push(stored);
    return deepCopy(stored);
  }

  all(): readonly LedgerEntry[] {
    return deepFreeze(this.entries.map((e) => deepCopy(e)));
  }

  toJSONL(): string {
    return this.entries.map((e) => JSON.stringify(e)).join("\n") +
      (this.entries.length > 0 ? "\n" : "");
  }

  /** Parse JSONL, reporting bad lines instead of silently dropping them. */
  static parse(text: string): { ledger: Ledger; badLines: number[] } {
    const ledger = new Ledger();
    const badLines: number[] = [];
    text.split("\n").forEach((line, i) => {
      if (line.trim().length === 0) return;
      try {
        const parsed: unknown = JSON.parse(line);
        if (isLedgerEntry(parsed)) ledger.append(parsed);
        else badLines.push(i + 1);
      } catch {
        badLines.push(i + 1);
      }
    });
    return { ledger, badLines };
  }
}

/**
 * Ledger text is untrusted (ticket ids, notes, verify output). Flatten it
 * to one line and escape markdown so a detail cannot inject headings,
 * links, or fake report sections.
 */
function sanitizeReportText(text: string): string {
  const flat = text.replace(/\s+/g, " ").trim().slice(0, 300);
  return flat
    .replace(/\\/g, "\\\\")
    .replace(/([`*_[\]<>|~#])/g, "\\$1")
    .replace(/^([#>\-+])/, "\\$1");
}

function reportDateLabel(dateLabel: string): string {
  if (/^\d{4}-\d{2}-\d{2}$/.test(dateLabel) && !Number.isNaN(Date.parse(dateLabel)))
    return dateLabel;
  const parsed = Date.parse(dateLabel);
  if (!Number.isNaN(parsed)) return new Date(parsed).toISOString().slice(0, 10);
  return sanitizeReportText(dateLabel);
}

/**
 * Morning report: what the factory did, what is parked and why, and what
 * needs the owner. Derived only from ledger entries — no invented state.
 * Classification follows the last state-bearing event (notes and arena
 * results do not move a ticket), terminal merged/killed always win, and
 * killed is reported as killed, never folded into parked.
 */
export function morningReport(entries: readonly LedgerEntry[], dateLabel: string): string {
  const byTicket = new Map<string, LedgerEntry[]>();
  for (const entry of entries) {
    if (!isLedgerEntry(entry)) continue;
    const list = byTicket.get(entry.ticketId) ?? [];
    list.push(entry);
    byTicket.set(entry.ticketId, list);
  }

  const section = (title: string, rows: string[]) =>
    rows.length > 0 ? [`## ${title}`, ...rows, ""] : [];

  const merged: string[] = [];
  const killed: string[] = [];
  const needsYou: string[] = [];
  const parked: string[] = [];
  const inFlight: string[] = [];
  const refused: string[] = [];

  const STATE_EVENTS: readonly LedgerEvent[] = [
    "planned", "dispatched", "refused", "gate_passed", "gate_failed",
    "parked", "unparked", "needs_you", "merged", "killed",
  ];

  for (const [ticketId, list] of [...byTicket.entries()].sort(([a], [b]) =>
    a.localeCompare(b),
  )) {
    const stateEvents = list.filter((e) => STATE_EVENTS.includes(e.event));
    const last = stateEvents[stateEvents.length - 1] ?? list[list.length - 1];
    const terminal = [...stateEvents]
      .reverse()
      .find((e) => e.event === "merged" || e.event === "killed");
    const classifying = terminal ?? last;
    const everStarted = stateEvents.some(
      (e) => e.event === "planned" || e.event === "dispatched",
    );
    const ts = new Date(classifying.ts).toISOString();
    const detail = classifying.detail
      ? ` — ${sanitizeReportText(classifying.detail)}`
      : "";
    const row = `- ${sanitizeReportText(ticketId)} (${classifying.event}, ${ts})${detail}`;
    switch (classifying.event) {
      case "merged":
        merged.push(row);
        break;
      case "killed":
        killed.push(row);
        break;
      case "needs_you":
        needsYou.push(row);
        break;
      case "parked":
      case "gate_failed":
        parked.push(row);
        break;
      case "refused":
        // A refusal after planning/dispatch is not a refused ticket; the
        // ticket itself is wherever its state events left it.
        if (everStarted) inFlight.push(row);
        else refused.push(row);
        break;
      default:
        inFlight.push(row);
    }
  }

  const counts = new Map<LedgerEvent, number>();
  for (const entry of entries) {
    if (isLedgerEntry(entry))
      counts.set(entry.event, (counts.get(entry.event) ?? 0) + 1);
  }
  const countLine = [...counts.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([event, n]) => `${event}: ${n}`)
    .join(" · ");

  return [
    `# Factory morning report — ${reportDateLabel(dateLabel)}`,
    "",
    `${byTicket.size} tickets · ${entries.length} ledger entries${countLine ? ` · ${countLine}` : ""}`,
    "",
    ...section("Needs you", needsYou),
    ...section("Merged", merged),
    ...section("Parked / blocked", parked),
    ...section("Killed", killed),
    ...section("In flight", inFlight),
    ...section("Refused at dispatch", refused),
  ]
    .join("\n")
    .trimEnd() + "\n";
}

// ---------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------

export interface DispatchStep {
  /** Stable step id within the plan, referenced by dependsOn. */
  id: string;
  /** Existing Rally team/subagent tool the host calls for this step. */
  tool: "team_open" | "team_task_create" | "subagent";
  role: FactoryRole;
  /** Spawnable Rally agent; absent for foreman steps (root Lead). */
  agent?: SpawnableAgent;
  builderSlot?: number;
  /** Step ids that must complete before this step may start. */
  dependsOn: string[];
  /**
   * Extra precondition beyond step completion. The reviewer step requires
   * "gate_passed": spawn it only once the dispatcher has judged evidence
   * and moved the ticket to proving — never straight after building.
   */
  requires?: "gate_passed";
  brief: string;
}

export interface DispatchPlan {
  ticketId: string;
  steps: DispatchStep[];
  roles: RoleAssignment[];
}

export type DispatchResult =
  | { ok: true; plan: DispatchPlan; state: BoardState }
  | { ok: false; errors: string[] };

export interface TicketRecord {
  ticket: Ticket;
  state: BoardState;
  /** Accumulated attempts across all evidence reports. */
  attempts: number;
  /** Accumulated review rounds across all evidence reports. */
  rounds: number;
  createdAtMs: number;
  /** Null while planned (not dispatched yet); 0 is a real clock reading. */
  dispatchedAtMs: number | null;
  /** Last transition time — the board's real updatedAt. */
  updatedAtMs: number;
  /** Why the owner is needed; set only in needs_you. */
  needsYouReason?: string;
  /** Latest parked/killed reason; cleared when work resumes. */
  statusNote?: string;
  /** Milliseconds spent parked before the current park (clock excludes it). */
  parkedAccumMs: number;
  /** When the current park began; null when not parked. */
  parkedSinceMs: number | null;
  notes: string[];
}

export interface DispatcherOptions {
  /** Kill switch: when engaged, dispatch is refused and building stops. */
  killSwitch?: boolean;
  /** Clock injection for tests; defaults to Date.now. */
  now?: () => number;
  ledger?: Ledger;
}

export interface DispatcherSnapshot {
  version: 1;
  killSwitch: boolean;
  records: TicketRecord[];
  ledger: LedgerEntry[];
}

const BOARD_STATES: readonly string[] = [
  "planned", "building", "proving", "needs_you", "merged", "parked", "killed",
];

/**
 * Owns ticket state and refuses work that breaks the rules. Execution is
 * the host's job (team_open/subagent); this decides what may run, judges
 * evidence, parks blocked tickets with notes, and honours the kill switch.
 * Every transition is guarded by current state: terminal merged/killed
 * tickets cannot be parked, unparked, re-evidenced, or merged again, and
 * the kill switch blocks merging as well as dispatch.
 */
export class Dispatcher {
  readonly ledger: Ledger;
  private records = new Map<string, TicketRecord>();
  private killed: boolean;
  private now: () => number;

  constructor(options: DispatcherOptions = {}) {
    this.killed = options.killSwitch ?? false;
    this.now = options.now ?? Date.now;
    this.ledger = options.ledger ?? new Ledger();
  }

  get killSwitchEngaged(): boolean {
    return this.killed;
  }

  private log(ticketId: string, event: LedgerEvent, detail?: string): void {
    this.ledger.append({
      ts: new Date(this.now()).toISOString(),
      ticketId,
      event,
      actor: "dispatcher",
      ...(detail ? { detail } : {}),
    });
  }

  private touch(record: TicketRecord): void {
    record.updatedAtMs = this.now();
  }

  private buildPlan(ticket: Ticket): DispatchPlan {
    const roles = planRoles(ticket);
    const workerSteps: DispatchStep[] = roles
      .filter((r) => r.role === "worker")
      .map((r): DispatchStep => ({
        id: `worker-${r.builderSlot}`,
        tool: "subagent",
        role: "worker",
        agent: "build",
        builderSlot: r.builderSlot,
        dependsOn: ["board-row"],
        brief: r.brief,
      }));
    const steps: DispatchStep[] = [
      {
        id: "open-team",
        tool: "team_open",
        role: "foreman",
        dependsOn: [],
        brief: roles[0].brief,
      },
      {
        id: "board-row",
        tool: "team_task_create",
        role: "foreman",
        dependsOn: ["open-team"],
        brief: `Board row for ${ticket.id}: ${ticket.title}. Verify: ${ticket.verify.command}`,
      },
      ...workerSteps,
      // Reviewer is planned now, spawned fresh only after the gates pass
      // (ticket in proving): the host must not reuse a builder session
      // for it (isFreshReviewer) and must not spawn it on raw builds.
      {
        id: "reviewer",
        tool: "subagent",
        role: "reviewer",
        agent: "reviewer",
        dependsOn: workerSteps.map((s) => s.id),
        requires: "gate_passed",
        brief: roles[roles.length - 1].brief,
      },
    ];
    return { ticketId: ticket.id, steps, roles };
  }

  /** Create a planned ticket without dispatching it. */
  plan(input: unknown): DispatchResult {
    const validation = validateTicket(input);
    if (!validation.ok || !validation.ticket) {
      const id =
        isRecord(input) && nonEmptyString(input.id) ? input.id.trim() : "(invalid)";
      this.log(id, "refused", validation.errors.join("; "));
      return { ok: false, errors: validation.errors };
    }
    const ticket = validation.ticket;
    const existing = this.records.get(ticket.id);
    if (existing) {
      const errors = [
        `ticket ${ticket.id} already exists (${existing.state}) — ids are never reused`,
      ];
      this.log(ticket.id, "refused", errors[0]);
      return { ok: false, errors };
    }
    const now = this.now();
    this.records.set(ticket.id, {
      ticket,
      state: "planned",
      attempts: 0,
      rounds: 0,
      createdAtMs: now,
      dispatchedAtMs: null,
      updatedAtMs: now,
      parkedAccumMs: 0,
      parkedSinceMs: null,
      notes: [],
    });
    this.log(ticket.id, "planned", `verify="${ticket.verify.command}"`);
    return { ok: true, plan: this.buildPlan(ticket), state: "planned" };
  }

  /** Dispatch a planned ticket: planned -> building, plan returned. */
  dispatchPlanned(ticketId: string): DispatchResult {
    const record = this.records.get(ticketId);
    if (!record) return { ok: false, errors: [`unknown ticket ${ticketId}`] };
    if (this.killed) {
      const errors = ["kill switch engaged — dispatch refused"];
      this.log(ticketId, "refused", errors[0]);
      return { ok: false, errors };
    }
    if (record.state !== "planned") {
      const errors = [
        `ticket ${ticketId} is ${record.state}, not planned — dispatch refused`,
      ];
      this.log(ticketId, "refused", errors[0]);
      return { ok: false, errors };
    }
    record.state = "building";
    record.dispatchedAtMs = this.now();
    this.touch(record);
    this.log(
      ticketId,
      "dispatched",
      `arena=${record.ticket.arena ?? 1} verify="${record.ticket.verify.command}"`,
    );
    return { ok: true, plan: this.buildPlan(record.ticket), state: "building" };
  }

  /** Plan + dispatch in one call (the original entry point). */
  dispatch(input: unknown): DispatchResult {
    const validation = validateTicket(input);
    if (!validation.ok || !validation.ticket) {
      const id =
        isRecord(input) && nonEmptyString(input.id) ? input.id.trim() : "(invalid)";
      this.log(id, "refused", validation.errors.join("; "));
      return { ok: false, errors: validation.errors };
    }
    if (this.killed) {
      // Refuse before creating anything: releasing the switch must leave
      // the id free for a deliberate dispatch, not a zombie planned row.
      const errors = ["kill switch engaged — dispatch refused"];
      this.log(validation.ticket.id, "refused", errors[0]);
      return { ok: false, errors };
    }
    const planned = this.plan(validation.ticket);
    if (!planned.ok) return planned;
    return this.dispatchPlanned(validation.ticket.id);
  }

  /** Immutable snapshot of one record; mutating it changes nothing here. */
  record(ticketId: string): TicketRecord | undefined {
    const record = this.records.get(ticketId);
    return record ? snapshot(record) : undefined;
  }

  recordsSnapshot(): TicketRecord[] {
    return [...this.records.values()].map((r) => snapshot(r));
  }

  private require(ticketId: string): TicketRecord {
    const record = this.records.get(ticketId);
    if (!record) throw new Error(`unknown ticket ${ticketId}`);
    return record;
  }

  private requireState(
    record: TicketRecord,
    allowed: readonly BoardState[],
    action: string,
  ): void {
    if (!allowed.includes(record.state))
      throw new Error(
        `ticket ${record.ticket.id} is ${record.state} — cannot ${action}` +
          (TERMINAL_STATES.includes(record.state) ? " (terminal state)" : ""),
      );
  }

  private requireKillSwitchOff(action: string): void {
    if (this.killed) throw new Error(`kill switch engaged — cannot ${action}`);
  }

  /**
   * Active minutes on the dispatcher's clock: since dispatch, excluding
   * parked time. Unparking resumes this clock; it never resets it.
   */
  elapsedMinutes(ticketId: string): number {
    const record = this.require(ticketId);
    if (record.dispatchedAtMs === null) return 0;
    const end = record.parkedSinceMs ?? this.now();
    return Math.max(0, end - record.dispatchedAtMs - record.parkedAccumMs) / 60000;
  }

  /**
   * Judge builder evidence. Only building/proving tickets may submit.
   * Attempts/rounds in the evidence are deltas and accumulate; elapsed is
   * judged at max(reported, dispatcher clock). Pass -> proving. Any gate
   * failure -> parked with every failure as a note.
   */
  submitEvidence(ticketId: string, evidence: Evidence): GateResult {
    const record = this.require(ticketId);
    this.requireKillSwitchOff("submit evidence");
    this.requireState(record, ["building", "proving"], "submit evidence");

    const attemptsDelta = nonNegativeInt(evidence?.attempts) ? evidence.attempts : 0;
    const roundsDelta = nonNegativeInt(evidence?.rounds) ? evidence.rounds : 0;
    const reportedElapsed = nonNegativeFinite(evidence?.elapsedMinutes)
      ? evidence.elapsedMinutes
      : 0;
    const totals: Evidence = {
      ...evidence,
      attempts: record.attempts + attemptsDelta,
      rounds: record.rounds + roundsDelta,
      elapsedMinutes: Math.max(reportedElapsed, this.elapsedMinutes(ticketId)),
    };
    const result = evaluateGates(record.ticket, totals);
    record.attempts = totals.attempts;
    record.rounds = totals.rounds;
    if (result.pass) {
      record.state = "proving";
      record.statusNote = undefined;
      record.needsYouReason = undefined;
      this.log(ticketId, "gate_passed", `verify exit 0, diff ${evidence.diffLines} lines`);
    } else {
      record.state = "parked";
      record.parkedSinceMs = this.now();
      const detail = result.failures.map((f) => `${f.gate}: ${f.detail}`).join("; ");
      record.statusNote = detail;
      record.notes.push(detail);
      this.log(ticketId, "gate_failed", detail);
      this.log(ticketId, "parked", detail);
    }
    this.touch(record);
    return result;
  }

  /**
   * Stop-rule check for a building or proving ticket; parks it if exceeded.
   * `usage` numbers are deltas and accumulate. Terminal/planned/needs_you
   * tickets are untouched and report no failures — stop rules never
   * resurrect or re-park a ticket that is not actively being built/proven.
   */
  checkStopRules(
    ticketId: string,
    usage?: { attempts: number; rounds: number },
  ): GateFailure[] {
    const record = this.require(ticketId);
    if (record.state !== "building" && record.state !== "proving") return [];
    if (usage !== undefined) {
      if (!nonNegativeInt(usage.attempts) || !nonNegativeInt(usage.rounds))
        throw new Error("usage attempts/rounds must be finite non-negative integers");
      record.attempts += usage.attempts;
      record.rounds += usage.rounds;
    }
    const failures = stopRuleFailures(record.ticket, {
      elapsedMinutes: this.elapsedMinutes(ticketId),
      attempts: record.attempts,
      rounds: record.rounds,
    });
    if (failures.length > 0) {
      record.state = "parked";
      record.parkedSinceMs = this.now();
      const detail = failures.map((f) => `${f.gate}: ${f.detail}`).join("; ");
      record.statusNote = detail;
      record.notes.push(detail);
      this.log(ticketId, "parked", detail);
      this.touch(record);
    }
    return failures;
  }

  /** Park a blocked ticket. A note is mandatory — silent parking is banned. */
  park(ticketId: string, note: string): TicketRecord {
    if (!nonEmptyString(note)) throw new Error("park requires a note saying why");
    const record = this.require(ticketId);
    this.requireState(
      record,
      ["planned", "building", "proving", "needs_you"],
      "park",
    );
    record.state = "parked";
    record.parkedSinceMs = record.dispatchedAtMs !== null ? this.now() : null;
    record.statusNote = note.trim();
    record.needsYouReason = undefined;
    record.notes.push(note.trim());
    this.touch(record);
    this.log(ticketId, "parked", note.trim());
    return snapshot(record);
  }

  /**
   * Resume a parked ticket. Only parked tickets unpark — merged/killed
   * never resurrect. The elapsed clock resumes where it stopped (parked
   * time excluded); attempts and rounds are preserved, so parking cannot
   * be used to reset a budget.
   */
  unpark(ticketId: string, note: string): TicketRecord {
    if (!nonEmptyString(note)) throw new Error("unpark requires a note saying what changed");
    this.requireKillSwitchOff("unpark");
    const record = this.require(ticketId);
    this.requireState(record, ["parked"], "unpark");
    if (record.parkedSinceMs !== null) {
      record.parkedAccumMs += Math.max(0, this.now() - record.parkedSinceMs);
      record.parkedSinceMs = null;
    }
    record.state = record.dispatchedAtMs !== null ? "building" : "planned";
    record.statusNote = undefined;
    record.notes.push(note.trim());
    this.touch(record);
    this.log(ticketId, "unparked", note.trim());
    return snapshot(record);
  }

  /** Move a proving ticket to the owner. Only proving tickets get here. */
  requestOwner(ticketId: string, detail: string): TicketRecord {
    if (!nonEmptyString(detail))
      throw new Error("requestOwner requires a detail saying what the owner must decide");
    this.requireKillSwitchOff("request the owner");
    const record = this.require(ticketId);
    if (record.state !== "proving")
      throw new Error(`ticket ${ticketId} is ${record.state}, not proving — gates first`);
    record.state = "needs_you";
    record.needsYouReason = detail.trim();
    record.notes.push(detail.trim());
    this.touch(record);
    this.log(ticketId, "needs_you", detail.trim());
    return snapshot(record);
  }

  /** Record the owner's merge word. Never called by the factory itself. */
  recordMerged(ticketId: string, detail: string): TicketRecord {
    if (!nonEmptyString(detail))
      throw new Error("recordMerged requires a detail recording the owner's word");
    // The kill switch blocks merging too: engaged means nothing lands.
    this.requireKillSwitchOff("record a merge");
    const record = this.require(ticketId);
    if (record.state !== "needs_you")
      throw new Error(`ticket ${ticketId} is ${record.state}, not needs_you — owner word comes last`);
    record.state = "merged";
    record.needsYouReason = undefined;
    record.statusNote = undefined;
    record.notes.push(detail.trim());
    this.touch(record);
    this.log(ticketId, "merged", detail.trim());
    return snapshot(record);
  }

  /**
   * Judge a blind arena for a building/proving ticket, gated by the
   * ticket's diff budget and protected files. Logs the winner; no winner
   * parks nothing by itself — the host parks with the rejected reasons.
   */
  pickArenaWinner(ticketId: string, candidates: Candidate[]): ArenaResult {
    this.requireKillSwitchOff("pick an arena winner");
    const record = this.require(ticketId);
    this.requireState(record, ["building", "proving"], "pick an arena winner");
    const result = pickWinner(candidates, record.ticket);
    if (result.winner) this.log(ticketId, "arena_winner", result.reason);
    return result;
  }

  /**
   * Engage the kill switch: refuse new dispatch and kill everything not
   * yet with the owner (planned/building/proving), with a ledger entry per
   * ticket. Needs-you tickets survive but cannot merge while engaged.
   * Releasing it does not resurrect killed tickets; ids are never reused,
   * so a killed ticket's work restarts under a new id deliberately.
   */
  engageKillSwitch(reason: string): string[] {
    if (!nonEmptyString(reason)) throw new Error("kill switch requires a reason");
    this.killed = true;
    const killedIds: string[] = [];
    for (const record of this.records.values()) {
      if (
        record.state === "planned" ||
        record.state === "building" ||
        record.state === "proving"
      ) {
        record.state = "killed";
        record.statusNote = `kill switch: ${reason.trim()}`;
        record.notes.push(record.statusNote);
        this.touch(record);
        this.log(record.ticket.id, "killed", reason.trim());
        killedIds.push(record.ticket.id);
      }
    }
    return killedIds;
  }

  releaseKillSwitch(): void {
    this.killed = false;
  }

  /** Serializable state for host persistence (e.g. browser storage). */
  snapshot(): DispatcherSnapshot {
    return {
      version: 1,
      killSwitch: this.killed,
      records: [...this.records.values()].map((r) => deepCopy(r)),
      ledger: this.ledger.all().map((e) => deepCopy(e)),
    };
  }

  /**
   * Restore from snapshot() data. Corrupt data throws — the host decides
   * whether to start empty, loudly, rather than silently losing tickets.
   */
  static restore(data: unknown, options: DispatcherOptions = {}): Dispatcher {
    if (!isRecord(data) || data.version !== 1)
      throw new Error("factory snapshot: unsupported version");
    if (typeof data.killSwitch !== "boolean" || !Array.isArray(data.records) ||
        !Array.isArray(data.ledger))
      throw new Error("factory snapshot: malformed shape");
    const ledger = new Ledger(data.ledger as LedgerEntry[]);
    const dispatcher = new Dispatcher({ ...options, killSwitch: data.killSwitch, ledger });
    for (const raw of data.records as unknown[]) {
      if (!isRecord(raw)) throw new Error("factory snapshot: record must be an object");
      const validation = validateTicket(raw.ticket);
      if (!validation.ok || !validation.ticket)
        throw new Error(`factory snapshot: invalid ticket (${validation.errors.join("; ")})`);
      if (typeof raw.state !== "string" || !BOARD_STATES.includes(raw.state))
        throw new Error("factory snapshot: invalid record state");
      for (const field of [
        "attempts", "rounds", "createdAtMs", "updatedAtMs", "parkedAccumMs",
      ] as const) {
        if (!nonNegativeFinite(raw[field]))
          throw new Error(`factory snapshot: record.${field} must be finite non-negative`);
      }
      if (raw.dispatchedAtMs !== null && !nonNegativeFinite(raw.dispatchedAtMs))
        throw new Error("factory snapshot: record.dispatchedAtMs invalid");
      if (raw.parkedSinceMs !== null && !nonNegativeFinite(raw.parkedSinceMs))
        throw new Error("factory snapshot: record.parkedSinceMs invalid");
      if (
        !Array.isArray(raw.notes) ||
        raw.notes.some((n) => typeof n !== "string")
      )
        throw new Error("factory snapshot: record.notes invalid");
      if (dispatcher.records.has(validation.ticket.id))
        throw new Error(`factory snapshot: duplicate ticket ${validation.ticket.id}`);
      dispatcher.records.set(validation.ticket.id, {
        ticket: validation.ticket,
        state: raw.state as BoardState,
        attempts: raw.attempts as number,
        rounds: raw.rounds as number,
        createdAtMs: raw.createdAtMs as number,
        dispatchedAtMs: raw.dispatchedAtMs as number | null,
        updatedAtMs: raw.updatedAtMs as number,
        ...(nonEmptyString(raw.needsYouReason)
          ? { needsYouReason: raw.needsYouReason }
          : {}),
        ...(nonEmptyString(raw.statusNote) ? { statusNote: raw.statusNote } : {}),
        parkedAccumMs: raw.parkedAccumMs as number,
        parkedSinceMs: raw.parkedSinceMs as number | null,
        notes: [...(raw.notes as string[])],
      });
    }
    return dispatcher;
  }
}
