/**
 * Display-only escaping for approval surfaces (permission card).
 *
 * A command, path or pattern the agent asks to approve is untrusted
 * text: it can carry terminal escapes, C0/C1 controls, bidi
 * overrides/isolates that visually reorder the string, and
 * zero-width/BOM characters that make two different strings look
 * identical. Rendered raw, what the user reads is not what they
 * approve. This renders those characters as visible notation
 * (`\x1b`, `\t`, `\n`, `\u{202E}`) so the card shows the truth.
 *
 * Display only: the approved/executed request is never rewritten.
 * Ordinary text — including Arabic and emoji — passes through
 * unchanged.
 */
import { maskSecrets } from "./maskSecrets";

function notation(code: number): string {
  switch (code) {
    case 0x09:
      return "\\t";
    case 0x0a:
      return "\\n";
    case 0x0d:
      return "\\r";
    default:
      break;
  }
  if (code <= 0xff) return `\\x${code.toString(16).padStart(2, "0")}`;
  return `\\u{${code.toString(16).toUpperCase().padStart(4, "0")}}`;
}

function isUnsafe(code: number): boolean {
  return (
    code <= 0x1f || // C0 controls (incl. ESC, tab, newline, CR)
    (code >= 0x7f && code <= 0x9f) || // DEL + C1 controls
    code === 0x00ad || // soft hyphen (invisible unless it breaks)
    code === 0x034f || // combining grapheme joiner
    code === 0x061c || // Arabic letter mark
    code === 0x180e || // Mongolian vowel separator (was zero-width)
    // Zero-width space + LRM/RLM. U+200C ZWNJ and U+200D ZWJ are
    // deliberately exempt: they are legitimate, meaning-bearing
    // characters in Arabic-script text (e.g. Persian) and in
    // emoji sequences, so escaping them would corrupt honest text.
    code === 0x200b ||
    (code >= 0x200e && code <= 0x200f) ||
    code === 0x2028 || // line separator
    code === 0x2029 || // paragraph separator
    (code >= 0x202a && code <= 0x202e) || // bidi embeddings/overrides
    code === 0x2060 || // word joiner
    (code >= 0x2061 && code <= 0x2064) || // invisible operators
    code === 0x115f || code === 0x1160 || code === 0x3164 || code === 0xffa0 || // Hangul fillers
    (code >= 0x180b && code <= 0x180d) || // Mongolian free variation selectors
    (code >= 0xe0100 && code <= 0xe01ef) || // supplementary variation selectors
    (code >= 0x2066 && code <= 0x2069) || // bidi isolates
    (code >= 0x206a && code <= 0x206f) || // deprecated format controls
    // Variation selectors U+FE00–U+FE0F are deliberately left
    // alone: they select legitimate emoji/text presentation.
    code === 0xfeff || // BOM / zero-width no-break space
    (code >= 0xfff9 && code <= 0xfffb) || // interlinear annotation anchors
    code === 0xe0001 || // language tag
    (code >= 0xe0020 && code <= 0xe007f) // tag characters (invisible payload)
  );
}

/** Escape control/invisible characters as visible notation. */
export function escapeDisplayText(text: string): string {
  let out = "";
  for (const char of text) {
    const code = char.codePointAt(0) ?? 0;
    out += isUnsafe(code) ? notation(code) : char;
  }
  return out;
}

/**
 * The one renderer for untrusted approval text: mask secrets first
 * (on the original string, so masking patterns see it whole), then
 * escape. Escaping after masking can only rewrite characters the
 * mask left behind — it can never unmask a secret.
 */
export function safeDisplayText(text: string): string {
  const out = escapeDisplayText(maskSecrets(text));
  // Masking on the original can be evaded by an unsafe character
  // inside the key name (`API\u202e_KEY=...`, `pass\u200bword=...`):
  // the assignment pattern never matches. Re-run masking on a copy
  // with unsafe characters stripped; any substring that masking
  // removed there is a secret value, so remove it (allowing escaped
  // notation interleaved) from the display form too.
  const stripped = [...text].filter((c) => !isUnsafe(c.codePointAt(0) ?? 0)).join("");
  if (stripped === text) return out;
  const maskedStripped = maskSecrets(stripped);
  if (maskedStripped === stripped) return out;
  if (stripped.length > 4000) return escapeDisplayText(maskedStripped);
  // LCS alignment to find substrings masking removed from `stripped`.
  const a = [...stripped], b = [...maskedStripped];
  const dp = Array.from({length: a.length + 1}, () => new Uint32Array(b.length + 1));
  for (let i = a.length - 1; i >= 0; i--)
    for (let j = b.length - 1; j >= 0; j--)
      dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
  const removed: string[] = []; let cur = "", i = 0, j = 0;
  while (i < a.length && j < b.length) {
    if (a[i] === b[j]) { if (cur) { removed.push(cur); cur = ""; } i++; j++; }
    else if (dp[i + 1][j] >= dp[i][j + 1]) { cur += a[i++]; }
    else j++;
  }
  if (cur) removed.push(cur + a.slice(i).join(""));
  let result = out;
  const notation = String.raw`(?:\\x[0-9a-f]{2}|\\u\{[0-9A-F]+\}|\\[tnr])*`;
  for (const secret of removed) {
    if (secret.length < 2) continue;
    const pattern = [...secret].map((c) => c.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join(notation);
    result = result.replace(new RegExp(pattern, "g"), "••••");
  }
  return result;
}
