#!/usr/bin/env node
/**
 * Quote-chip benchmark (model level, honest scope): the same quoted reply
 * through the old composer path (raw `> ` markdown inserted into the draft)
 * vs the chip path (draft untouched, quote carried as a removable chip,
 * blockquote folded into the payload only at send time).
 *
 * Illustrative model of what the user sees (real behavior is covered by
 * contextChips.test.ts); measures while composing: draft characters, raw
 * markdown markers visible in the draft, and what a second identical
 * quote does (duplication). It does not measure rendering speed.
 */
const reply = [
  "Pulled. Local `main` is already at `origin/main`:",
  "",
  "- **`1f6c904`** — Merge pull request #73 from `0xSSfL/fix/fleet-rewatch`",
  "- Working tree clean, nothing to merge.",
  "",
  "Nothing else done.",
].join("\n");

const formatQuote = (text) =>
  text
    .trim()
    .split("\n")
    .map((line) => (line.length > 0 ? `> ${line}` : ">"))
    .join("\n");

const markers = (text) =>
  (text.match(/^> /gm) ?? []).length +
  (text.match(/\*\*/g) ?? []).length +
  (text.match(/`/g) ?? []).length;

// Old path: quote inserted into the editable draft; quoting again appends.
const oldOnce = `${formatQuote(reply)}\n\n`;
const oldTwice = oldOnce + `${formatQuote(reply)}\n\n`;

// Chip path: draft stays empty; payload at send = typed text + blockquote;
// an identical second quote is deduped to one chip.
const chipDraft = "";
const chipPayload = formatQuote(reply);
const chipCountAfterDoubleQuote = 1;

const rows = [
  ["draft chars while composing", oldOnce.length, chipDraft.length],
  ["raw markdown markers visible in draft", markers(oldOnce), markers(chipDraft)],
  ["draft chars after quoting same text twice", oldTwice.length, chipDraft.length],
  ["copies of quote carried after double-quote", 2, chipCountAfterDoubleQuote],
  ["payload chars sent (quote only)", oldOnce.trim().length, chipPayload.length],
];
console.log("metric | before (raw draft) | after (chip)");
for (const [name, before, after] of rows) console.log(`${name} | ${before} | ${after}`);
