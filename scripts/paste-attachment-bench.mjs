#!/usr/bin/env node
/**
 * Benchmark for large-paste handling in the desktop composer
 * (OpenCode v2.7.0 principle, 2026-12-29: pastes over 16 KiB or 200
 * lines attach as text files so the composer stays responsive).
 *
 * Measures, on fixed paste fixtures: how many characters land in the
 * composer textarea (the thing that makes typing/rendering crawl) and
 * the paste-decision cost. Run before and after a change and compare.
 *
 *   node scripts/paste-attachment-bench.mjs
 */
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const modulePath = join(
  root,
  "crates/rally-desktop/src-react/lib/pastedText.ts",
);

// Baseline: no large-paste handling, every paste lands in the textarea.
let shouldAttachPastedText = () => false;
if (
  existsSync(modulePath) &&
  readFileSync(modulePath, "utf8").includes("shouldAttachPastedText")
) {
  ({ shouldAttachPastedText } = await import(pathToFileURL(modulePath).href));
}

const line = "const value = computeSomething(argumentOne, argumentTwo); // note\n";
const FIXTURES = [
  ["short prompt (200 B)", "Explain this function and fix the bug. ".repeat(5)],
  ["medium paste (8 KiB, ~120 lines)", line.repeat(120)],
  ["large paste (64 KiB, ~950 lines)", line.repeat(950)],
  ["huge paste (512 KiB, ~7600 lines)", line.repeat(7600)],
  ["many short lines (201 lines, 1.4 KiB)", "x = 1\n".repeat(201)],
  ["one long line (32 KiB, 1 line)", "a".repeat(32 * 1024)],
];

console.log("fixture | paste chars | chars in textarea | attached as file");
for (const [name, text] of FIXTURES) {
  const attach = shouldAttachPastedText(text);
  console.log(
    `${name} | ${text.length} | ${attach ? 0 : text.length} | ${attach ? "yes" : "no"}`,
  );
}

// Decision cost, worst cases: a paste just under the byte limit with
// many lines (full line scan) and non-ASCII near the limit (TextEncoder
// path). The 512 KiB fixture short-circuits on length and is not timed.
const huge = "x = 1\n".repeat(200) + "س".repeat(6000);
const iterations = 200;
const start = performance.now();
for (let i = 0; i < iterations; i++) shouldAttachPastedText(huge);
const perCallUs = ((performance.now() - start) / iterations) * 1000;
console.log(`decision cost, worst-case near-limit paste: ${perCallUs.toFixed(1)} us/call`);
