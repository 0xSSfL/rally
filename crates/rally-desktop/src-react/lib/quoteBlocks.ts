/**
 * Split a sent user message into plain-text and blockquote segments so the
 * bubble can style quoted selections (folded in from composer quote chips
 * as `> ` lines at send time) instead of showing raw markdown markers.
 * Only whole-line `> ` prefixes count; a `>` inside a line stays text.
 */
export interface QuoteSegment {
  kind: "text" | "quote";
  text: string;
}

const QUOTE_LINE = /^\s*>\s?(.*)$/;

export function splitQuoteBlocks(text: string): QuoteSegment[] {
  const segments: QuoteSegment[] = [];
  let current: QuoteSegment | null = null;
  const push = () => {
    if (current && current.text.trim() !== "") {
      segments.push({
        kind: current.kind,
        text: current.text.replace(/^\n+/, "").replace(/\n+$/, ""),
      });
    }
    current = null;
  };
  for (const line of text.split("\n")) {
    const match = QUOTE_LINE.exec(line);
    const kind = match ? "quote" : "text";
    const content = match ? (match[1] ?? "") : line;
    if (!current || current.kind !== kind) {
      push();
      current = { kind, text: content };
    } else {
      current.text += `\n${content}`;
    }
  }
  push();
  return segments;
}
