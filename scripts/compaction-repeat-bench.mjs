#!/usr/bin/env node
/**
 * Benchmark for repeated automatic compaction (Copilot CLI principle,
 * 2026-12-30: do not re-compact on consecutive turns when the last
 * compaction freed too little context).
 *
 * Model: a session whose post-compaction floor (system + tools + summary +
 * kept recent) is at/above the auto-compaction ceiling — realistic on a
 * small context window, where `keep` alone defaults to 15k tokens. Each
 * turn grows the context; before the turn's request, auto-compaction is
 * checked. A compaction resets the size to the floor (the summary covers
 * everything since, the kept tail is part of the floor) and costs one
 * summary model call.
 *
 *   current logic: due whenever size >= ceiling, except when the last
 *     message is the compaction itself. After one assistant turn that
 *     exception is gone, so a floor above the ceiling re-compacts EVERY
 *     turn, freeing only that turn's growth each time.
 *   new logic: also suppressed while the previous checkpoint's floor is
 *     within REPEAT_GROWTH of the ceiling (or above it) and the context
 *     has not grown more than REPEAT_GROWTH past that floor, where
 *     REPEAT_GROWTH = max(REPEAT_GROWTH_MIN, ceiling * REPEAT_GROWTH_SHARE).
 *     Overflow and manual compaction are never suppressed (not modelled:
 *     they do not go through this check).
 *
 * The constants are read from the Rust source, so the "new" column only
 * appears once the guard exists. Run before the change (guard absent ->
 * exit 1, current column is the baseline) and after (exit 0). This models
 * the decision logic on one estimate basis; the Rust guard additionally
 * calibrates the floor onto the provider-measured basis, which this script
 * does not model.
 *
 *   node scripts/compaction-repeat-bench.mjs
 */
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const source = readFileSync(join(root, "crates/rally-core/src/compaction.rs"), "utf8");

function constant(pattern) {
  const match = source.match(pattern);
  return match ? Number(match[1].replaceAll("_", "")) : null;
}
const growthMin = constant(/REPEAT_GROWTH_MIN:\s*i64\s*=\s*([\d_]+)/);
const growthShare = constant(/REPEAT_GROWTH_SHARE:\s*f64\s*=\s*([\d_.]+)/);
const guardPresent = growthMin !== null && growthShare !== null && /repeat_compaction_suppressed/.test(source);

function growthThreshold(ceiling) {
  return Math.max(growthMin, Math.floor(ceiling * growthShare));
}

/** Auto-compactions (== summary calls) over `turns` turns of `growth` tokens each. */
function simulate({ ceiling, floor, growth, turns, guarded }) {
  let size = floor; // just compacted; the compaction is the last message
  let compactions = 0;
  for (let turn = 0; turn < turns; turn++) {
    size += growth; // user + assistant exchange; the last-message exception no longer applies
    let due = size >= ceiling;
    if (due && guarded) {
      const threshold = growthThreshold(ceiling);
      if (floor >= ceiling - threshold && size <= floor + threshold) due = false;
    }
    if (due) {
      compactions++;
      size = floor;
    }
  }
  return compactions;
}

const scenarios = [
  // 100k window -> ceiling 84k (16k reserve). Floor 90k: system+tools+summary+15k kept
  // already exceeds it. Small turns: the pathological every-turn case.
  { name: "floor above ceiling, small turns", ceiling: 84_000, floor: 90_000, growth: 800, turns: 20 },
  // Same floor, larger turns: growth crosses the threshold sooner.
  { name: "floor above ceiling, large turns", ceiling: 84_000, floor: 90_000, growth: 3_000, turns: 20 },
  // 200k window -> ceiling 170k. Floor just under it: compaction freed almost nothing.
  { name: "floor just under ceiling", ceiling: 170_000, floor: 166_000, growth: 1_500, turns: 20 },
  // Normal cycle: floor far below the ceiling, genuine growth must still compact
  // exactly as often as today.
  { name: "normal growth, floor far below", ceiling: 170_000, floor: 40_000, growth: 15_000, turns: 20 },
  // 32k window -> ceiling 27.2k; the 2k minimum threshold is the binding one.
  { name: "small window, minimum threshold", ceiling: 27_200, floor: 30_000, growth: 500, turns: 20 },
];

console.log(`guard in source: ${guardPresent ? `yes (min ${growthMin}, share ${growthShare})` : "NO [pre-change baseline]"}`);
const failures = [];
for (const s of scenarios) {
  const current = simulate({ ...s, guarded: false });
  const next = guardPresent ? simulate({ ...s, guarded: true }) : null;
  console.log(
    `${s.name}: ceiling ${s.ceiling / 1000}k floor ${s.floor / 1000}k +${s.growth}/turn x${s.turns}` +
      ` -> auto-compactions current ${current}` +
      (next === null ? "" : `, guarded ${next}`),
  );
  if (!guardPresent) continue;
  if (!s.name.startsWith("normal") && next >= current) failures.push(`${s.name}: guard did not reduce compactions`);
  if (s.name.startsWith("normal") && next !== current) failures.push(`normal growth changed: ${current} -> ${next}`);
  if (next === 0) failures.push(`${s.name}: guard suppressed compaction forever`);
}
if (!guardPresent) failures.push("repeat-compaction guard not implemented in rally-core");
if (failures.length > 0) {
  for (const failure of failures) console.log(`FAIL: ${failure}`);
  process.exit(1);
}
console.log("PASS: repeated auto-compaction cut where the floor frees too little; normal growth unchanged");
