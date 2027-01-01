// Factory dispatch/gate latency benchmark (AGENTS.md: benchmark before/after).
// Run: node scripts/factory-bench.mjs
// "before" = naive ad-hoc inline checks (the pre-factory state: no factory
// module existed, validation was whatever the caller remembered to do).
// "after"  = src-react/lib/factory.ts dispatcher + gates, same inputs.
import { performance } from "node:perf_hooks";

const ticket = {
  id: "T-1",
  title: "Add limit flag",
  outcome: "CLI accepts --limit and caps output rows",
  constraints: ["no new deps", "keep default behaviour"],
  verify: { command: "cargo test -p rally limit", timeoutMs: 600000 },
  budget: { maxMinutes: 60, maxAttempts: 3, maxDiffLines: 400, maxRounds: 2 },
  protectedFiles: [".github/workflows/**", "Cargo.lock"],
  arena: 2,
};
const evidence = {
  verifyExitCode: 0,
  diffLines: 120,
  changedFiles: ["crates/rally/src/cli.rs", "docs/USAGE.md"],
  elapsedMinutes: 12,
  attempts: 1,
  rounds: 1,
};

// Naive pre-factory baseline: minimal truthiness checks, no gates at all.
function naiveDispatch(t) {
  if (!t.verify?.command) return false;
  if (!t.budget) return false;
  return true;
}
function naiveGate(t, e) {
  return e.verifyExitCode === 0 && e.diffLines <= t.budget.maxDiffLines;
}

function bench(name, fn, n = 20000) {
  fn(); // warmup path once outside timing loop shape
  const t0 = performance.now();
  let acc = 0;
  for (let i = 0; i < n; i++) acc += fn() ? 1 : 0;
  const ms = performance.now() - t0;
  console.log(
    `${name.padEnd(28)} ${n} iters  ${ms.toFixed(1)}ms total  ${((ms / n) * 1000).toFixed(2)}us/op  (acc=${acc})`,
  );
  return ms / n;
}

console.log("== before (naive ad-hoc checks, no factory) ==");
bench("naive dispatch check", () => naiveDispatch(ticket));
bench("naive gate check", () => naiveGate(ticket, evidence));

let factory;
try {
  factory = await import(
    "../crates/rally-desktop/src-react/lib/factory.ts"
  );
} catch (err) {
  console.log(`\n== after: factory module not present yet (${err.code ?? err.message}) ==`);
  process.exit(0);
}

console.log("\n== after (factory dispatcher + gates) ==");
const { Dispatcher, evaluateGates, validateTicket } = factory;
bench("validateTicket", () => validateTicket(ticket).ok);
bench("dispatch (fresh each op)", () => {
  const d = new Dispatcher();
  return d.dispatch(ticket).ok;
});
bench("evaluateGates", () => evaluateGates(ticket, evidence).pass);
bench("dispatch+gate combined", () => {
  const d = new Dispatcher();
  return d.dispatch(ticket).ok && evaluateGates(ticket, evidence).pass;
});
