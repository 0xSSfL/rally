/**
 * Pure match-finding for find-in-conversation (Ctrl/Cmd+F in a thread).
 *
 * Matching is a plain substring search, case-insensitive, with no word
 * boundaries and no normalisation beyond case folding — so Arabic/Darija
 * text matches exactly as typed, and a query never matches across the
 * boundaries the caller hands in (the transcript passes one string per DOM
 * text node). Matches never overlap: after a hit the scan resumes right
 * after it, the way browser find behaves.
 */

export interface FindRange {
  /** Inclusive start offset in the searched string. */
  start: number;
  /** Exclusive end offset in the searched string. */
  end: number;
}

/** Every non-overlapping occurrence of `query` in `text`, in order. */
export function findRanges(text: string, query: string): FindRange[] {
  const needle = query.toLowerCase();
  if (needle.length === 0 || text.length === 0) return [];
  const haystack = text.toLowerCase();
  const ranges: FindRange[] = [];
  let from = 0;
  for (;;) {
    const start = haystack.indexOf(needle, from);
    if (start < 0) return ranges;
    ranges.push({ start, end: start + needle.length });
    from = start + needle.length;
  }
}

/** Total matches across several strings (e.g. one per transcript text node). */
export function countMatches(texts: readonly string[], query: string): number {
  let total = 0;
  for (const text of texts) total += findRanges(text, query).length;
  return total;
}

/**
 * The index a prev/next step lands on, wrapping at both ends.
 * `current` may be -1 (nothing selected yet): next goes to the first
 * match, prev to the last. Returns -1 when there are no matches.
 */
export function stepMatchIndex(current: number, total: number, direction: 1 | -1): number {
  if (total <= 0) return -1;
  if (current < 0 || current >= total) return direction === 1 ? 0 : total - 1;
  return (current + direction + total) % total;
}

/** Clamp a remembered index after the match set shrank (streaming edits). */
export function clampMatchIndex(current: number, total: number): number {
  if (total <= 0) return -1;
  if (current < 0) return 0;
  return Math.min(current, total - 1);
}

export interface FindSegment {
  text: string;
  match: boolean;
}

/** Split `text` into alternating plain/match segments for rendering. */
export function splitByMatches(text: string, query: string): FindSegment[] {
  const ranges = findRanges(text, query);
  if (ranges.length === 0) return text.length > 0 ? [{ text, match: false }] : [];
  const segments: FindSegment[] = [];
  let cursor = 0;
  for (const range of ranges) {
    if (range.start > cursor) {
      segments.push({ text: text.slice(cursor, range.start), match: false });
    }
    segments.push({ text: text.slice(range.start, range.end), match: true });
    cursor = range.end;
  }
  if (cursor < text.length) segments.push({ text: text.slice(cursor), match: false });
  return segments;
}
