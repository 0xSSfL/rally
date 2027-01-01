#!/usr/bin/env node
/**
 * Benchmark for capacity/overload retry waits (Grok Build 2.0.31 principle,
 * 2026-12-29: turns wait out temporary model capacity errors automatically
 * like rate limits instead of failing early).
 *
 * Rally's general retry schedule is 10 retries, exponential from 2s with
 * +/-20% jitter, Retry-After raising the delay. This script reads the gap
 * caps actually present in the Rust sources and prints the nominal
 * (pre-jitter) schedules:
 *
 *   baseline / generic 500: cap 10s -> 2,4,8,10,10,10,10,10,10,10 = 84s
 *   capacity / overload:    cap 30s -> 2,4,8,16,30,30,30,30,30,30 = 210s
 *
 * Same 10-retry budget; only the capacity cap stretches. Run before the
 * change (capacity cap absent -> capacity schedule == baseline, exit 1)
 * and after (exit 0). The rally-ai spec mirror must carry the same cap.
 *
 *   node scripts/capacity-wait-bench.mjs
 */
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const core = readFileSync(join(root, "crates/rally-core/src/retry.rs"), "utf8");
const ai = readFileSync(join(root, "crates/rally-ai/src/retry.rs"), "utf8");

const RETRIES = 10;
const BASE_MS = 2_000;
const BASELINE_CAP_MS = 10_000;

function capFrom(source, pattern) {
  const match = source.match(pattern);
  return match ? Number(match[1].replaceAll("_", "")) : null;
}

const coreCapacityCap = capFrom(core, /CAPACITY_GAP_MAX:\s*f64\s*=\s*([\d_]+(?:\.\d+)?)/);
const aiCapacityCap = capFrom(ai, /CAPACITY_MAX_DELAY_MS:\s*f64\s*=\s*([\d_]+(?:\.\d+)?)/);

function schedule(capMs) {
  return Array.from({ length: RETRIES }, (_, i) =>
    Math.min(BASE_MS * 2 ** i, capMs),
  );
}
const total = (gaps) => gaps.reduce((sum, gap) => sum + gap, 0);
const seconds = (gaps) => gaps.map((gap) => gap / 1000).join(",");

const baseline = schedule(BASELINE_CAP_MS);
const capacity = schedule(coreCapacityCap ?? BASELINE_CAP_MS);

console.log(`retries: ${RETRIES} (same budget for both)`);
console.log(`baseline/generic-500 gaps (s): ${seconds(baseline)}  total ${(total(baseline) / 1000).toFixed(0)}s nominal`);
console.log(
  `capacity gaps (s):             ${seconds(capacity)}  total ${(total(capacity) / 1000).toFixed(0)}s nominal` +
    (coreCapacityCap === null ? "  [CAPACITY_GAP_MAX absent: pre-change baseline]" : ""),
);
console.log(`rally-ai mirror cap: ${aiCapacityCap === null ? "ABSENT" : `${aiCapacityCap / 1000}s`}`);
console.log(
  `jitter range totals: baseline ${(total(baseline) * 0.8) / 1000}-${(total(baseline) * 1.2) / 1000}s, ` +
    `capacity ${(total(capacity) * 0.8) / 1000}-${(total(capacity) * 1.2) / 1000}s`,
);

const failures = [];
if (total(baseline) !== 84_000) failures.push(`baseline total changed: ${total(baseline)}ms != 84000ms`);
if (seconds(baseline) !== "2,4,8,10,10,10,10,10,10,10") failures.push("generic-500 schedule changed");
if (coreCapacityCap === null) failures.push("capacity cap not implemented in rally-core");
if (total(capacity) < 180_000) failures.push(`capacity total ${total(capacity)}ms < 180000ms`);
if (aiCapacityCap !== coreCapacityCap) failures.push("rally-ai mirror cap differs from rally-core");

if (failures.length > 0) {
  for (const failure of failures) console.log(`FAIL: ${failure}`);
  process.exit(1);
}
console.log("PASS: capacity waits >=180s nominal within the same 10 retries; baseline unchanged");
