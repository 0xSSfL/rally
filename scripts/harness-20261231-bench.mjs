#!/usr/bin/env node
/**
 * Benchmark for the 2026-12-31 harness-intelligence batch:
 *
 * Permission-card display escaping: crafted approval strings carrying
 * terminal escapes, C0/C1 controls, tab/newline/CR, bidi overrides and
 * isolates, and zero-width/BOM characters must reach the card with
 * ZERO raw invisible/control characters (shown as visible notation
 * instead), while benign text (Arabic, emoji, ordinary commands) is
 * unchanged and a planted secret stays masked.
 *
 * It imports the current lib code, so a baseline number only comes
 * from running it on the pre-change tree (where lib/displayEscape.ts
 * is absent and the raw strings are what the card rendered); on the
 * changed tree it is a regression check:
 *
 *   node scripts/harness-20261231-bench.mjs
 *
 * Exit code: 0 on the changed tree when every check passes. On the
 * pre-change tree it exits 1 BY DESIGN — the raw crafted characters
 * reaching the card are exactly the defect being measured, not a
 * bench failure.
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

// Characters that must never reach an approval card raw: C0/C1
// controls + DEL, bidi overrides/isolates/marks, zero-width + BOM,
// line/paragraph separators.
// Identical to isUnsafe in lib/displayEscape.ts / rally-util display.rs.
// U+200C ZWNJ, U+200D ZWJ and variation selectors U+FE00-U+FE0F are
// deliberately NOT in this set (legitimate Arabic-script/emoji text).
const RAW_UNSAFE =
  /[\u0000-\u001f\u007f-\u009f\u00ad\u034f\u061c\u180e\u200b\u200e\u200f\u2028\u2029\u202a-\u202e\u2060\u2066-\u206f\ufff9-\ufffb\ufeff\u{e0001}\u{e0020}-\u{e007f}]/gu;

const CRAFTED = [
  "rm -rf /tmp/x \u001b[2K\u001b[1A echo safe", // terminal erase + cursor up
  "echo ok\u202egnp.exe\u202c", // bidi override flips the tail
  "cat report\u200b.txt\ufeff", // zero-width + BOM hide in a name
  "ls\t-la\nrm -rf ~\r", // tab/newline/CR fake a second line
  "curl https://example.com/\u2066evil\u2069", // bidi isolate
  "echo \u0085\u0007done", // C1 NEL + BEL
  "echo a\u200eb\u200fc\u061cd", // LRM/RLM + Arabic letter mark
  "cat x\u{e0001}\u{e0061}\u{e007f}.txt", // language tag + tag chars (invisible payload)
  "echo a\u00adb\u034fc\u180ed\u206ae\u206ff\ufff9g\ufffbh", // soft hyphen/CGJ/MVS/deprecated/annotation
];
const BENIGN = [
  "git status --short",
  "echo مرحبا بالعالم", // Arabic, no marks
  "echo 🚀 done",
  "/home/user/project/src/app.ts",
  "echo می\u200cخواهم", // Persian, U+200C ZWNJ is legitimate
  "echo 👩\u200d💻 done", // U+200D ZWJ emoji sequence
  "echo ❤️", // variation selector, legitimate presentation
];
const SECRET = "API_KEY=hunter2secretvalue \u001b[31mred\u202e";

const helperPath = join(lib, "displayEscape.ts");
let render;
if (existsSync(helperPath)) {
  const { safeDisplayText } = await import(pathToFileURL(helperPath).href);
  render = safeDisplayText;
} else {
  // Baseline: the card rendered maskSecrets(resource) verbatim, so
  // every crafted character reached the DOM raw.
  const { maskSecrets } = await import(pathToFileURL(join(lib, "maskSecrets.ts")).href);
  render = maskSecrets;
}

let rawBefore = 0;
let rawAfter = 0;
for (const s of CRAFTED) {
  rawBefore += (s.match(RAW_UNSAFE) ?? []).length;
  rawAfter += (render(s).match(RAW_UNSAFE) ?? []).length;
}
let benignAltered = 0;
for (const s of BENIGN) {
  if (render(s) !== s) benignAltered++;
}
const secretOut = render(SECRET);
const secretLeaks = secretOut.includes("hunter2secretvalue") ? 1 : 0;

console.log(
  `permission display raw control/bidi/zero-width chars: ${rawAfter} after (${rawBefore} raw in crafted input)`,
);
console.log(`benign strings altered: ${benignAltered}/${BENIGN.length}`);
console.log(`planted secret verbatim in display: ${secretLeaks}/1`);
console.log(`displayEscape module: ${existsSync(helperPath) ? "present" : "ABSENT (baseline)"}`);

process.exit(rawAfter === 0 && benignAltered === 0 && secretLeaks === 0 ? 0 : 1);
