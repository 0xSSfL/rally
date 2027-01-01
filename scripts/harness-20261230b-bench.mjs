#!/usr/bin/env node
/**
 * Benchmark for the 2026-12-30b harness-intelligence batch:
 *
 * 1. Diff-comment secret masking before truncation: how many planted
 *    secret values survive verbatim into the composer block produced by
 *    formatCommentForComposer (leaks), including a secret straddling the
 *    240-char per-line cap and a PEM body. (Pre-change code masked after
 *    truncation in the composer and the ChangesPane preview, leaking a
 *    straddling secret's head: baseline 4/4 leaks. This script always
 *    runs the current code, so it now reports 0/4; the preview masks
 *    before truncating too, so preview and composer agree.)
 * 2. Turn-finished notifications: false toasts in a simulated event
 *    sequence (parent + two subagent children). Ideal: exactly one
 *    toast, when the last busy child idles after the parent. Baseline
 *    (no lib/turnFinished.ts): every session.idle toasts.
 *
 * It imports the current lib code, so a baseline number only comes
 * from running it on the pre-change tree (e.g. a worktree at the
 * parent commit); on the changed tree it is a regression check:
 *
 *   node scripts/harness-20261230b-bench.mjs
 */
import { existsSync } from "node:fs";
import { register } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// The desktop lib uses bundler-style extensionless imports; teach
// Node's type-stripping loader to resolve them to the .ts file.
register(
  "data:text/javascript," +
    encodeURIComponent(`
      export async function resolve(specifier, context, next) {
        if (/^\\.\\.?\\//.test(specifier) && !/\\.[a-z]+$/.test(specifier)) {
          try { return await next(specifier + ".ts", context); } catch {}
        }
        return next(specifier, context);
      }
    `),
);

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const lib = join(root, "crates/rally-desktop/src-react/lib");

const { formatCommentForComposer, diffFileTarget } = await import(
  pathToFileURL(join(lib, "diffComment.ts")).href
);

// [snippet, planted secret that must not survive verbatim in the composer]
const straddle = `+${"x".repeat(215)} API_KEY = "hunter2secretvalue"`;
const SECRET_SNIPPETS = [
  ['+API_KEY = "hunter2secretvalue"', "hunter2secretvalue"],
  ["+password: correct horse battery staple", "horse battery"],
  [straddle, "hunter2secre"], // secret straddles the 240-char line cap (partial leak)
  [
    "+-----BEGIN OPENSSH PRIVATE KEY-----\n+MIIEvQIBADANBgSECRETbody123456\n+-----END OPENSSH PRIVATE KEY-----",
    "SECRETbody",
  ],
  ["+const tokenCount = messages.length;", null], // benign: must stay intact
];

let leaks = 0;
let benignAltered = 0;
for (const [snippet, secret] of SECRET_SNIPPETS) {
  const out = formatCommentForComposer(diffFileTarget("src/app.ts", snippet), "why?");
  if (secret && out.includes(secret)) leaks++;
  if (!secret && !out.includes(snippet)) benignAltered++;
}
const secretCount = SECRET_SNIPPETS.filter(([, s]) => s).length;
console.log(`diff-comment composer leaks: ${leaks}/${secretCount} planted secrets verbatim`);
console.log(`diff-comment benign lines altered: ${benignAltered}/1`);

// Simulated sequence: parent starts, two children start, child A idles,
// parent idles (children still the real work), child B idles last.
const SESSIONS = [
  { id: "parent", parentID: null },
  { id: "childA", parentID: "parent" },
  { id: "childB", parentID: "parent" },
];
const EVENTS = [
  ["session.execution.started", "parent"],
  ["session.execution.started", "childA"],
  ["session.execution.started", "childB"],
  ["session.idle", "childA"],
  ["session.idle", "parent"],
  ["session.idle", "childB"],
];

let toasts;
const helperPath = join(lib, "turnFinished.ts");
if (existsSync(helperPath)) {
  const { TurnFinishedGate } = await import(pathToFileURL(helperPath).href);
  const gate = new TurnFinishedGate();
  toasts = [];
  for (const [type, sessionID] of EVENTS) {
    const notify = gate.handle(type, sessionID, SESSIONS);
    if (notify) toasts.push(notify);
  }
} else {
  // Baseline: Notifications.tsx toasts on every session.idle.
  toasts = EVENTS.filter(([type]) => type === "session.idle").map(([, id]) => id);
}
console.log(
  `turn-finished toasts: ${toasts.length} (${toasts.join(", ") || "none"}) — ideal 1 (parent, last)`,
);
console.log(`turn-finished gate module: ${existsSync(helperPath) ? "present" : "ABSENT (baseline)"}`);

process.exit(leaks === 0 && benignAltered === 0 && toasts.length === 1 ? 0 : 1);
