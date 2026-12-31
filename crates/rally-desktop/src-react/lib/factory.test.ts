import { describe, expect, it } from "vitest";
import {
  Dispatcher,
  Ledger,
  anonymizeCandidates,
  evaluateGates,
  globError,
  globToRegExp,
  isFreshReviewer,
  morningReport,
  pickWinner,
  planRoles,
  protectedViolations,
  validateTicket,
  type Evidence,
  type Ticket,
} from "./factory";

const ticket: Ticket = {
  id: "T-1",
  title: "Add limit flag",
  outcome: "CLI accepts --limit and caps output rows",
  constraints: ["no new deps"],
  verify: { command: "cargo test -p rally limit" },
  budget: { maxMinutes: 60, maxAttempts: 3, maxDiffLines: 400, maxRounds: 2 },
  protectedFiles: ["Cargo.lock"],
  arena: 2,
};

const goodEvidence: Evidence = {
  verifyExitCode: 0,
  diffLines: 120,
  changedFiles: ["crates/rally/src/cli.rs"],
  elapsedMinutes: 12,
  attempts: 1,
  rounds: 1,
};

describe("validateTicket", () => {
  it("accepts a complete ticket", () => {
    expect(validateTicket(ticket).ok).toBe(true);
  });

  it("refuses missing verify command", () => {
    const { verify: _v, ...rest } = ticket;
    const result = validateTicket(rest);
    expect(result.ok).toBe(false);
    expect(result.errors.join(" ")).toContain("verify.command");
  });

  it("refuses empty verify command and missing budget", () => {
    expect(validateTicket({ ...ticket, verify: { command: "  " } }).ok).toBe(false);
    const { budget: _b, ...rest } = ticket;
    const result = validateTicket(rest);
    expect(result.ok).toBe(false);
    expect(result.errors.join(" ")).toContain("budget");
  });

  it("refuses partial budget, bad arena, missing outcome", () => {
    expect(
      validateTicket({ ...ticket, budget: { maxMinutes: 10 } }).errors.length,
    ).toBeGreaterThan(0);
    expect(validateTicket({ ...ticket, arena: 4 }).ok).toBe(false);
    expect(validateTicket({ ...ticket, outcome: "" }).ok).toBe(false);
    expect(validateTicket(null).ok).toBe(false);
    expect(validateTicket({ ...ticket, budget: { ...ticket.budget, maxAttempts: 0 } }).ok).toBe(false);
  });
});

describe("gates", () => {
  it("passes clean evidence to proving", () => {
    const result = evaluateGates(ticket, goodEvidence);
    expect(result.pass).toBe(true);
    expect(result.nextState).toBe("proving");
  });

  it("fails verify non-zero and verify not run", () => {
    expect(evaluateGates(ticket, { ...goodEvidence, verifyExitCode: 1 }).failures[0].gate).toBe("verify");
    expect(evaluateGates(ticket, { ...goodEvidence, verifyExitCode: null }).pass).toBe(false);
  });

  it("fails diff over budget", () => {
    const result = evaluateGates(ticket, { ...goodEvidence, diffLines: 401 });
    expect(result.failures.map((f) => f.gate)).toContain("diff_budget");
    expect(result.nextState).toBe("parked");
  });

  it("fails protected files: ticket list and defaults", () => {
    expect(protectedViolations(ticket, ["Cargo.lock"])).toEqual(["Cargo.lock"]);
    expect(protectedViolations(ticket, [".github/workflows/ci.yml"])).toHaveLength(1);
    expect(protectedViolations(ticket, ["config/.env"])).toEqual(["config/.env"]);
    expect(protectedViolations(ticket, [".env.local", "certs/a.pem", "src/main.rs"])).toEqual([
      ".env.local",
      "certs/a.pem",
    ]);
    const result = evaluateGates(ticket, { ...goodEvidence, changedFiles: ["Cargo.lock"] });
    expect(result.failures.map((f) => f.gate)).toContain("protected_files");
  });

  it("stop rules: time, attempts, rounds each park", () => {
    for (const patch of [
      { elapsedMinutes: 61 },
      { attempts: 4 },
      { rounds: 3 },
    ]) {
      const result = evaluateGates(ticket, { ...goodEvidence, ...patch });
      expect(result.pass).toBe(false);
      expect(result.failures.some((f) => f.gate.startsWith("stop_"))).toBe(true);
    }
    // Exactly at budget is allowed; exceeding parks.
    expect(evaluateGates(ticket, { ...goodEvidence, elapsedMinutes: 60, attempts: 3, rounds: 2 }).pass).toBe(true);
  });

  it("reports every failure at once", () => {
    const result = evaluateGates(ticket, {
      verifyExitCode: 2,
      diffLines: 9999,
      changedFiles: ["Cargo.lock"],
      elapsedMinutes: 999,
      attempts: 99,
      rounds: 99,
    });
    expect(result.failures).toHaveLength(6);
  });

  it("glob semantics", () => {
    expect(globToRegExp("src/*.rs").test("src/main.rs")).toBe(true);
    expect(globToRegExp("src/*.rs").test("src/a/main.rs")).toBe(false);
    expect(globToRegExp("src/**/*.rs").test("src/main.rs")).toBe(true);
    expect(globToRegExp("src/**/*.rs").test("src/a/b.rs")).toBe(true);
    expect(globToRegExp("**/*.pem").test("a.pem")).toBe(true);
  });
});

describe("roles and arena", () => {
  it("foreman writes no code, workers are blind, reviewer is fresh", () => {
    const roles = planRoles(ticket);
    expect(roles.map((r) => r.role)).toEqual(["foreman", "worker", "worker", "reviewer"]);
    expect(roles[0].writesCode).toBe(false);
    expect(roles[3].agent).toBe("reviewer");
    for (const worker of roles.filter((r) => r.role === "worker")) {
      expect(worker.brief).not.toMatch(/arena|other builder|blind/i);
      expect(worker.brief).toContain("cargo test -p rally limit");
    }
  });

  it("fresh reviewer check", () => {
    expect(isFreshReviewer("rev-1", ["b1", "b2"])).toBe(true);
    expect(isFreshReviewer("b1", ["b1", "b2"])).toBe(false);
    expect(isFreshReviewer("", ["b1"])).toBe(false);
  });

  it("winner: most tests, then smaller diff; ineligible never wins", () => {
    const result = pickWinner([
      { builderId: "b1", verifyExitCode: 0, testsPassed: 40, testsTotal: 42, diffLines: 300, reviewerBlocking: 0 },
      { builderId: "b2", verifyExitCode: 0, testsPassed: 42, testsTotal: 42, diffLines: 500, reviewerBlocking: 0 },
      { builderId: "b3", verifyExitCode: 0, testsPassed: 42, testsTotal: 42, diffLines: 200, reviewerBlocking: 0 },
    ]);
    expect(result.winner?.builderId).toBe("b3");

    const blocked = pickWinner([
      { builderId: "b1", verifyExitCode: 0, testsPassed: 42, testsTotal: 42, diffLines: 100, reviewerBlocking: 1 },
      { builderId: "b2", verifyExitCode: 1, testsPassed: 42, testsTotal: 42, diffLines: 100, reviewerBlocking: 0 },
    ]);
    expect(blocked.winner).toBeNull();
    expect(pickWinner([{ builderId: "b1", verifyExitCode: 0, testsPassed: 1, testsTotal: 1, diffLines: 1, reviewerBlocking: 0 }]).winner).toBeNull();
  });

  it("anonymize strips builder identity", () => {
    const anon = anonymizeCandidates([
      { builderId: "secret-b1", verifyExitCode: 0, testsPassed: 1, testsTotal: 1, diffLines: 10, reviewerBlocking: 0 },
      { builderId: "secret-b2", verifyExitCode: 0, testsPassed: 1, testsTotal: 1, diffLines: 20, reviewerBlocking: 0 },
    ]);
    expect(JSON.stringify(anon)).not.toContain("secret");
    expect(anon.map((a) => a.label)).toEqual(["A", "B"]);
    expect(anon.map((a) => a.diffLines).sort()).toEqual([10, 20]);
  });
});

describe("dispatcher", () => {
  it("dispatches with a team/subagent plan and refuses duplicates", () => {
    const d = new Dispatcher();
    const result = d.dispatch(ticket);
    expect(result.ok).toBe(true);
    if (result.ok) {
      expect(result.plan.steps.map((s) => s.tool)).toEqual([
        "team_open",
        "team_task_create",
        "subagent",
        "subagent",
        "subagent",
      ]);
      expect(result.plan.steps.at(-1)?.agent).toBe("reviewer");
    }
    expect(d.dispatch(ticket).ok).toBe(false);
  });

  it("refuses tickets missing verify or budget, and logs the refusal", () => {
    const d = new Dispatcher();
    const { verify: _v, ...noVerify } = ticket;
    expect(d.dispatch(noVerify).ok).toBe(false);
    const { budget: _b, ...noBudget } = ticket;
    expect(d.dispatch({ ...noBudget, id: "T-2" }).ok).toBe(false);
    expect(d.ledger.all().filter((e) => e.event === "refused")).toHaveLength(2);
  });

  it("gate pass -> proving -> needs_you -> merged; shortcuts throw", () => {
    const d = new Dispatcher();
    d.dispatch(ticket);
    expect(() => d.requestOwner("T-1", "ship?")).toThrow(/not proving/);
    expect(d.submitEvidence("T-1", goodEvidence).pass).toBe(true);
    expect(d.record("T-1")?.state).toBe("proving");
    expect(() => d.recordMerged("T-1", "merged")).toThrow(/not needs_you/);
    d.requestOwner("T-1", "screenshots + proof attached");
    d.recordMerged("T-1", "owner said merge");
    expect(d.record("T-1")?.state).toBe("merged");
  });

  it("gate failure parks with notes; park requires a note; unpark resumes", () => {
    const d = new Dispatcher();
    d.dispatch(ticket);
    d.submitEvidence("T-1", { ...goodEvidence, verifyExitCode: 1 });
    expect(d.record("T-1")?.state).toBe("parked");
    expect(d.record("T-1")?.notes.join(" ")).toContain("verify");
    expect(() => d.park("T-1", "  ")).toThrow(/requires a note/);
    d.unpark("T-1", "fixed the test");
    expect(d.record("T-1")?.state).toBe("building");
  });

  it("stop rules park a building ticket when the clock runs out", () => {
    let now = 0;
    const d = new Dispatcher({ now: () => now });
    d.dispatch(ticket);
    now = 61 * 60000;
    const failures = d.checkStopRules("T-1", { attempts: 1, rounds: 0 });
    expect(failures.map((f) => f.gate)).toContain("stop_time");
    expect(d.record("T-1")?.state).toBe("parked");
  });

  it("kill switch refuses dispatch, kills in-flight, release does not resurrect", () => {
    const d = new Dispatcher();
    d.dispatch(ticket);
    d.dispatch({ ...ticket, id: "T-2", arena: 1 });
    expect(d.engageKillSwitch("owner stop")).toEqual(["T-1", "T-2"]);
    expect(d.dispatch({ ...ticket, id: "T-3" }).ok).toBe(false);
    expect(() => d.unpark("T-1", "go")).toThrow(/kill switch/);
    d.releaseKillSwitch();
    expect(d.record("T-1")?.state).toBe("killed");
    expect(d.dispatch({ ...ticket, id: "T-3" }).ok).toBe(true);
  });
});

describe("ledger and morning report", () => {
  it("JSONL round-trips and reports bad lines", () => {
    const ledger = new Ledger();
    ledger.append({ ts: "2026-12-31T01:00:00.000Z", ticketId: "T-1", event: "dispatched" });
    ledger.append({ ts: "2026-12-31T02:00:00.000Z", ticketId: "T-1", event: "merged", detail: "owner word" });
    const text = ledger.toJSONL() + "not json\n" + '{"ts":"x"}\n';
    const { ledger: parsed, badLines } = Ledger.parse(text);
    expect(parsed.all()).toHaveLength(2);
    expect(badLines).toEqual([3, 4]);
    expect(() =>
      ledger.append({ ts: "nope", ticketId: "T-1", event: "merged" }),
    ).toThrow(/invalid ledger entry/);
  });

  it("morning report groups by final state with parked reasons", () => {
    const d = new Dispatcher({ now: () => Date.parse("2026-12-31T08:00:00Z") });
    d.dispatch(ticket);
    d.submitEvidence("T-1", goodEvidence);
    d.requestOwner("T-1", "proof attached");
    d.dispatch({ ...ticket, id: "T-2", arena: 1 });
    d.park("T-2", "blocked on native Arch test");
    const { verify: _v, ...bad } = ticket;
    d.dispatch({ ...bad, id: "T-3" });

    const report = morningReport(d.ledger.all(), "2026-12-31");
    expect(report).toContain("# Factory morning report — 2026-12-31");
    expect(report).toContain("## Needs you");
    expect(report).toContain("- T-1 (needs_you, 2026-12-31T08:00:00.000Z) — proof attached");
    expect(report).toContain("## Parked / blocked");
    expect(report).toContain("blocked on native Arch test");
    expect(report).toContain("## Refused at dispatch");
    expect(report).toContain("T-3");
  });
});

describe("reviewer must-fixes: state guards", () => {
  it("submitEvidence/park/unpark refuse wrong and terminal states", () => {
    const d = new Dispatcher();
    d.plan(ticket);
    expect(() => d.submitEvidence("T-1", goodEvidence)).toThrow(/planned/);
    expect(() => d.unpark("T-1", "go")).toThrow(/planned/);
    d.dispatchPlanned("T-1");
    expect(() => d.unpark("T-1", "go")).toThrow(/building/);
    d.submitEvidence("T-1", goodEvidence);
    d.requestOwner("T-1", "merge?");
    expect(() => d.submitEvidence("T-1", goodEvidence)).toThrow(/needs_you/);
    d.recordMerged("T-1", "owner said merge");
    // Terminal: nothing resurrects merged.
    expect(() => d.park("T-1", "why")).toThrow(/terminal/);
    expect(() => d.unpark("T-1", "go")).toThrow(/terminal/);
    expect(() => d.submitEvidence("T-1", goodEvidence)).toThrow(/terminal/);
    expect(() => d.recordMerged("T-1", "again")).toThrow(/not needs_you/);
    expect(d.dispatch(ticket).ok).toBe(false);
    expect(d.record("T-1")?.state).toBe("merged");
  });

  it("killed tickets never resurrect, even after release", () => {
    const d = new Dispatcher();
    d.dispatch(ticket);
    d.engageKillSwitch("stop");
    d.releaseKillSwitch();
    expect(() => d.unpark("T-1", "go")).toThrow(/terminal/);
    expect(() => d.park("T-1", "why")).toThrow(/terminal/);
    expect(() => d.submitEvidence("T-1", goodEvidence)).toThrow(/terminal/);
    expect(d.dispatch(ticket).ok).toBe(false);
    expect(d.record("T-1")?.state).toBe("killed");
  });

  it("kill switch blocks merging a needs-you ticket until released", () => {
    const d = new Dispatcher();
    d.dispatch(ticket);
    d.submitEvidence("T-1", goodEvidence);
    d.requestOwner("T-1", "merge?");
    // Needs-you survives the switch, but nothing lands while engaged.
    expect(d.engageKillSwitch("freeze")).toEqual([]);
    expect(d.record("T-1")?.state).toBe("needs_you");
    expect(() => d.recordMerged("T-1", "owner said merge")).toThrow(/kill switch/);
    d.releaseKillSwitch();
    d.recordMerged("T-1", "owner said merge");
    expect(d.record("T-1")?.state).toBe("merged");
  });

  it("stop rules park a proving ticket too, and ignore terminal ones", () => {
    let now = 0;
    const d = new Dispatcher({ now: () => now });
    d.dispatch(ticket);
    d.submitEvidence("T-1", { ...goodEvidence, elapsedMinutes: 1 });
    expect(d.record("T-1")?.state).toBe("proving");
    now = 61 * 60000;
    expect(d.checkStopRules("T-1").map((f) => f.gate)).toContain("stop_time");
    expect(d.record("T-1")?.state).toBe("parked");
    // Parked/terminal tickets are untouched by stop-rule checks.
    expect(d.checkStopRules("T-1", { attempts: 99, rounds: 99 })).toEqual([]);
    expect(d.record("T-1")?.attempts).toBe(1);
  });

  it("attempts and rounds accumulate across evidence reports", () => {
    const d = new Dispatcher();
    d.dispatch(ticket); // maxAttempts 3, maxRounds 2
    expect(
      d.submitEvidence("T-1", { ...goodEvidence, attempts: 2, rounds: 1 }).pass,
    ).toBe(true);
    // Second report alone looks fine (2 attempts); accumulated it is 4 > 3.
    const result = d.submitEvidence("T-1", {
      ...goodEvidence,
      attempts: 2,
      rounds: 1,
    });
    expect(result.pass).toBe(false);
    expect(result.failures.map((f) => f.gate)).toContain("stop_attempts");
    expect(d.record("T-1")?.attempts).toBe(4);
    expect(d.record("T-1")?.rounds).toBe(2);
    expect(d.record("T-1")?.state).toBe("parked");
  });

  it("unpark resumes the clock instead of resetting it", () => {
    let now = 0;
    const d = new Dispatcher({ now: () => now });
    d.dispatch(ticket); // maxMinutes 60
    now = 50 * 60000;
    d.park("T-1", "blocked");
    now = 500 * 60000; // parked time does not count
    d.unpark("T-1", "unblocked");
    expect(d.elapsedMinutes("T-1")).toBe(50);
    now += 11 * 60000;
    // 61 active minutes: the pre-park 50 were not forgiven.
    expect(d.checkStopRules("T-1").map((f) => f.gate)).toContain("stop_time");
    expect(d.record("T-1")?.state).toBe("parked");
  });

  it("reported elapsed cannot under-report the dispatcher clock", () => {
    let now = 0;
    const d = new Dispatcher({ now: () => now });
    d.dispatch(ticket);
    now = 61 * 60000;
    const result = d.submitEvidence("T-1", { ...goodEvidence, elapsedMinutes: 1 });
    expect(result.pass).toBe(false);
    expect(result.failures.map((f) => f.gate)).toContain("stop_time");
  });
});

describe("reviewer must-fixes: evidence validation + immutability", () => {
  it("NaN/Infinity/negative evidence never passes a gate", () => {
    for (const patch of [
      { diffLines: Number.NaN },
      { diffLines: Number.POSITIVE_INFINITY },
      { diffLines: -1 },
      { elapsedMinutes: Number.NaN },
      { attempts: -1 },
      { rounds: 1.5 },
      { verifyExitCode: Number.NaN },
      { changedFiles: ["ok.ts", ""] },
    ]) {
      const result = evaluateGates(ticket, { ...goodEvidence, ...patch });
      expect(result.pass).toBe(false);
      expect(result.failures.map((f) => f.gate)).toContain("invalid_evidence");
    }
  });

  it("validateTicket deep-copies: caller mutation cannot rewrite a ticket", () => {
    const input = structuredClone(ticket);
    const result = validateTicket(input);
    expect(result.ok).toBe(true);
    input.budget.maxDiffLines = 999999;
    input.constraints.push("sneaky");
    input.protectedFiles?.push("**/*");
    expect(result.ticket?.budget.maxDiffLines).toBe(400);
    expect(result.ticket?.constraints).toEqual(["no new deps"]);
    expect(result.ticket?.protectedFiles).toEqual(["Cargo.lock"]);

    const d = new Dispatcher();
    const dispatched = structuredClone(ticket);
    d.dispatch(dispatched);
    dispatched.budget.maxAttempts = 999;
    expect(d.record("T-1")?.ticket.budget.maxAttempts).toBe(3);
  });

  it("record snapshots and ledger entries are immutable copies", () => {
    const d = new Dispatcher();
    d.dispatch(ticket);
    const snap = d.record("T-1");
    expect(snap).toBeDefined();
    expect(() => {
      (snap as { state: string }).state = "merged";
    }).toThrow();
    expect(() => {
      snap?.notes.push("forged");
    }).toThrow();
    expect(d.record("T-1")?.state).toBe("building");

    const ledger = new Ledger();
    const entry = {
      ts: "2026-12-31T01:00:00.000Z",
      ticketId: "T-1",
      event: "dispatched" as const,
      detail: "original",
    };
    ledger.append(entry);
    entry.detail = "rewritten";
    expect(ledger.all()[0].detail).toBe("original");
    expect(() => {
      (ledger.all() as unknown[]).push(entry);
    }).toThrow();
    expect(ledger.all()).toHaveLength(1);
  });

  it("snapshot/restore round-trips and rejects corrupt data", () => {
    const d = new Dispatcher();
    d.dispatch(ticket);
    d.park("T-1", "waiting");
    const restored = Dispatcher.restore(
      JSON.parse(JSON.stringify(d.snapshot())) as unknown,
    );
    expect(restored.record("T-1")?.state).toBe("parked");
    expect(restored.record("T-1")?.statusNote).toBe("waiting");
    expect(restored.ledger.all().length).toBe(d.ledger.all().length);
    expect(() => Dispatcher.restore({ version: 2 })).toThrow(/version/);
    expect(() =>
      Dispatcher.restore({ version: 1, killSwitch: false, records: [{}], ledger: [] }),
    ).toThrow(/invalid ticket/);
  });
});

describe("reviewer must-fixes: protected globs", () => {
  it("windows separators, nested workflows and case all match", () => {
    expect(protectedViolations(ticket, ["config\\.env"])).toEqual(["config/.env"]);
    expect(
      protectedViolations(ticket, ["sub\\.github\\workflows\\ci.yml"]),
    ).toEqual(["sub/.github/workflows/ci.yml"]);
    expect(protectedViolations(ticket, ["sub/.github/workflows/ci.yml"])).toHaveLength(1);
    expect(protectedViolations(ticket, ["CONFIG/.ENV"])).toEqual(["CONFIG/.ENV"]);
    expect(protectedViolations(ticket, ["keys/ID_RSA"])).toEqual(["keys/ID_RSA"]);
    expect(protectedViolations(ticket, [".GitHub/Workflows/CI.YML"])).toHaveLength(1);
    // Bare pattern matches at any depth.
    expect(protectedViolations(ticket, ["crates/x/Cargo.lock"])).toEqual([
      "crates/x/Cargo.lock",
    ]);
    expect(protectedViolations(ticket, ["src/main.rs"])).toEqual([]);
  });

  it("unsupported glob syntax is rejected, not silently literal", () => {
    for (const bad of ["src/[abc].rs", "src/{a,b}.rs", "src/!(x).rs", "a**b", "/abs/**", "src//x", ""]) {
      expect(globError(bad)).not.toBeNull();
      expect(() => globToRegExp(bad)).toThrow();
      expect(
        validateTicket({ ...ticket, protectedFiles: [bad] }).ok,
      ).toBe(false);
    }
    expect(globError("src/**/*.rs")).toBeNull();
    expect(globError("**/.env.*")).toBeNull();
  });
});

describe("reviewer must-fixes: executable plan + arena gates", () => {
  it("foreman is the root Lead (no invented agent); steps carry dependencies", () => {
    const d = new Dispatcher();
    const result = d.dispatch(ticket);
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    const { plan } = result;
    expect(plan.roles[0]).toMatchObject({ role: "foreman", agent: null });
    const agents = plan.steps.map((s) => s.agent).filter(Boolean);
    expect(agents).toEqual(["build", "build", "reviewer"]);
    const byId = new Map(plan.steps.map((s) => [s.id, s]));
    expect(byId.get("open-team")?.dependsOn).toEqual([]);
    expect(byId.get("board-row")?.dependsOn).toEqual(["open-team"]);
    expect(byId.get("worker-1")?.dependsOn).toEqual(["board-row"]);
    const reviewer = byId.get("reviewer");
    expect(reviewer?.dependsOn).toEqual(["worker-1", "worker-2"]);
    // Reviewer spawns after proving (gates passed), not after building.
    expect(reviewer?.requires).toBe("gate_passed");
    expect(plan.steps.at(-1)?.id).toBe("reviewer");
  });

  it("pickWinner validates candidates and gates diff/protected with a ticket", () => {
    const base = {
      verifyExitCode: 0,
      testsPassed: 10,
      testsTotal: 10,
      diffLines: 100,
      changedFiles: ["src/a.ts"],
      reviewerBlocking: 0,
    };
    const result = pickWinner(
      [
        { ...base, builderId: "b1", diffLines: 9999 },
        { ...base, builderId: "b2", changedFiles: ["config/.env"] },
        { ...base, builderId: "b3", testsPassed: Number.NaN },
      ],
      ticket,
    );
    expect(result.winner).toBeNull();
    expect(result.rejected.map((r) => r.builderId)).toEqual(["b1", "b2", "b3"]);
    expect(result.rejected[0].reasons.join(" ")).toContain("budget");
    expect(result.rejected[1].reasons.join(" ")).toContain("protected");
    // Missing changedFiles cannot pass the protected gate.
    const { changedFiles: _c, ...noFiles } = base;
    const missing = pickWinner(
      [
        { ...noFiles, builderId: "b1" },
        { ...base, builderId: "b2" },
      ],
      ticket,
    );
    expect(missing.winner?.builderId).toBe("b2");
    expect(missing.rejected[0].reasons.join(" ")).toContain("changedFiles");
    // Duplicate ids and impossible test counts are invalid.
    const dup = pickWinner(
      [
        { ...base, builderId: "b1", testsPassed: 11 },
        { ...base, builderId: "b1" },
      ],
      ticket,
    );
    expect(dup.winner).toBeNull();
  });

  it("anonymize shuffles deterministically from the seed", () => {
    const candidates = [10, 20, 30].map((diffLines, i) => ({
      builderId: `b${i + 1}`,
      verifyExitCode: 0,
      testsPassed: 1,
      testsTotal: 1,
      diffLines,
      reviewerBlocking: 0,
    }));
    const a = anonymizeCandidates(candidates, "ticket-42");
    const b = anonymizeCandidates(candidates, "ticket-42");
    expect(a).toEqual(b);
    expect(a.map((c) => c.label)).toEqual(["A", "B", "C"]);
    expect(a.map((c) => c.diffLines).sort()).toEqual([10, 20, 30]);
    // Some seed relabels versus input order (order blindness is real).
    const orders = new Set(
      ["s1", "s2", "s3", "s4", "s5", "s6"].map((seed) =>
        anonymizeCandidates(candidates, seed)
          .map((c) => c.diffLines)
          .join(","),
      ),
    );
    expect(orders.size).toBeGreaterThan(1);
    expect(() =>
      anonymizeCandidates([{ ...candidates[0], diffLines: -1 }], "x"),
    ).toThrow(/invalid candidate/);
  });
});

describe("reviewer must-fixes: morning report", () => {
  it("classifies killed as killed and terminal states win over notes", () => {
    const ledger = new Ledger();
    const at = (min: number) =>
      `2026-12-31T0${Math.floor(min / 60)}:${String(min % 60).padStart(2, "0")}:00.000Z`;
    ledger.append({ ts: at(0), ticketId: "T-killed", event: "dispatched" });
    ledger.append({ ts: at(1), ticketId: "T-killed", event: "killed", detail: "owner stop" });
    ledger.append({ ts: at(2), ticketId: "T-merged", event: "dispatched" });
    ledger.append({ ts: at(3), ticketId: "T-merged", event: "merged", detail: "landed" });
    ledger.append({ ts: at(4), ticketId: "T-merged", event: "note", detail: "postscript" });
    ledger.append({ ts: at(5), ticketId: "T-planned", event: "planned" });
    const report = morningReport(ledger.all(), "2026-12-31");
    expect(report).toContain("## Killed");
    expect(report).toContain("- T-killed (killed,");
    expect(report).toContain("## Merged");
    expect(report).toContain("- T-merged (merged,");
    expect(report).not.toContain("postscript");
    expect(report).toContain("- T-planned (planned,");
  });

  it("sanitizes markdown injection and normalizes timestamps", () => {
    const ledger = new Ledger();
    ledger.append({
      ts: "2026-12-31T01:00:00+01:00",
      ticketId: "T-1\n## Fake section",
      event: "parked",
      detail: "blocked [click](https://evil.example) `code`\n# heading",
    });
    const report = morningReport(ledger.all(), "not a date\n# injected");
    expect(report).not.toContain("\n## Fake section");
    expect(report).not.toContain("\n# heading");
    expect(report).not.toContain("[click](https://evil.example)");
    expect(report).toContain("\\[click\\]");
    // +01:00 normalized to UTC ISO.
    expect(report).toContain("2026-12-31T00:00:00.000Z");
    expect(report.split("\n")[0]).toContain("\\# injected");
  });

  it("ledger rejects non-ISO timestamps", () => {
    const ledger = new Ledger();
    expect(() =>
      ledger.append({ ts: "2026-12-31 01:00", ticketId: "T-1", event: "note" }),
    ).toThrow(/invalid ledger entry/);
    expect(() =>
      ledger.append({ ts: "2026-13-31T01:00:00Z", ticketId: "T-1", event: "note" }),
    ).toThrow(/invalid ledger entry/);
  });
});
