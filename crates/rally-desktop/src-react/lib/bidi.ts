/**
 * Bidi helpers for mixed Arabic/Darija + Latin text.
 *
 * Paragraphs keep `dir="auto"`, so an Arabic reply reads right-to-left. The
 * problem is the LTR islands inside it — inline code, file paths, URLs and
 * numbers are weak/neutral-directional, so the bidi algorithm reorders their
 * punctuation (`dir="auto"` renders with the quotes displaced). Wrapping each
 * island in `dir="ltr"` + `unicode-bidi: isolate` (the `.bidi-isolate` class
 * in index.css) pins its internal order without touching the paragraph.
 *
 * Code spans and links are isolated by their renderers; this module handles
 * the bare runs inside plain text, which have no markup of their own.
 */

/** Hebrew, Arabic and their supplement/presentation-form blocks. */
const RTL_SCRIPT =
  /[\u0590-\u05FF\u0600-\u06FF\u0750-\u077F\u08A0-\u08FF\uFB1D-\uFDFF\uFE70-\uFEFC]/;

export function hasRtlScript(text: string): boolean {
  return RTL_SCRIPT.test(text);
}

/**
 * True when a label (a link's text, say) is an LTR island: it carries Latin
 * letters or digits and no RTL script, so isolating it as LTR cannot flip
 * Arabic wording that happens to be a link label.
 */
export function needsLtrIsolation(text: string): boolean {
  return !hasRtlScript(text) && /[A-Za-z0-9]/.test(text);
}

export interface BidiRun {
  text: string;
  /** Render inside `dir="ltr"` + `.bidi-isolate`. */
  isolate: boolean;
}

/**
 * Bare LTR islands in plain text: URLs, slash paths (with an optional
 * `:line:col` suffix), bare source filenames, and numbers (dates, times,
 * decimals, percentages, signed values). Alternation order matters: a path
 * must win over the number inside its `:1334` suffix.
 */
const ISLAND =
  /https?:\/\/[^\s<>"'`]+|(?:~\/|\.\.?\/|\/)?(?:[\w@.+-]+\/)+[\w@.+-]+(?::\d+(?::\d+)?)?|[\w@.+-]+\.(?:tsx?|jsx?|mjs|cjs|css|scss|html?|jsonc?|md|rs|py|toml|ya?ml|sh|lock)(?::\d+(?::\d+)?)?|[+-]?\d+(?:[.,:/-]\d+)*%?/g;

/** Sentence punctuation that trails an island but is not part of it. */
const TRAILING = /[.,;:!?)\]}،؛؟]+$/;

/**
 * Split plain text into runs, marking the LTR islands for isolation. Only
 * worth doing when the surrounding text actually contains RTL script; in a
 * purely LTR paragraph the runs would be span soup with no visual effect, so
 * callers gate on {@link hasRtlScript} and this returns one plain run.
 * `force` is for a segment of a larger RTL block (the plain text between two
 * bold spans, say): the segment itself may hold no Arabic, but it still
 * renders inside an RTL paragraph.
 */
export function splitBidiRuns(text: string, force = false): BidiRun[] {
  if (!force && !hasRtlScript(text)) return [{ text, isolate: false }];
  const runs: BidiRun[] = [];
  let last = 0;
  ISLAND.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = ISLAND.exec(text)) !== null) {
    let island = match[0];
    // An island glued to a preceding word character is part of that word
    // (an Arabic word ending in digits, a version inside an identifier).
    const before = match.index > 0 ? text[match.index - 1]! : "";
    if (/[\p{L}\p{N}_]/u.test(before)) continue;
    // Trailing sentence punctuation belongs to the sentence, not the island;
    // a bare number keeps its `%`, which TRAILING does not strip.
    const trailing = TRAILING.exec(island);
    if (trailing && trailing[0].length < island.length) {
      island = island.slice(0, -trailing[0].length);
    }
    if (island.length === 0) continue;
    if (match.index > last) runs.push({ text: text.slice(last, match.index), isolate: false });
    runs.push({ text: island, isolate: true });
    last = match.index + island.length;
    // The stripped punctuation is re-scanned as plain text, never as the
    // start of the next island.
    ISLAND.lastIndex = last;
  }
  if (last < text.length) runs.push({ text: text.slice(last), isolate: false });
  return runs.length > 0 ? runs : [{ text, isolate: false }];
}
