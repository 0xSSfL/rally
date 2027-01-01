/**
 * A Markdown renderer for the transcript, ChatGPT-clean structure.
 *
 * Agent replies are Markdown; this renders them with a real heading
 * hierarchy (big titles, not chrome-sized labels), clean tables, nested
 * and task lists, syntax-tinted code, images, and LaTeX math
 * ($...$, $$...$$, \(...\), \[...\]) compiled to MathML by lib/texMath.
 *
 * Safety invariant: never `dangerouslySetInnerHTML`. Raw HTML stays
 * text, links/images are limited to http(s), and math is built from
 * parsed tokens, so model output can never inject markup. An
 * unterminated fence or $$ block renders to the end, which keeps a
 * streaming reply readable.
 */
import { useMemo, useState, type ReactNode } from "react";

import { hasRtlScript, needsLtrIsolation, splitBidiRuns } from "../lib/bidi";
import { copyText } from "../lib/clipboard";
import { texMathNode } from "../lib/texMath";

interface ListItem {
  text: string;
  checked: boolean | null;
  children: ListBlock[];
}

interface ListBlock {
  kind: "list";
  ordered: boolean;
  start: number;
  items: ListItem[];
}

type Block =
  | { kind: "code"; lang: string; text: string }
  | { kind: "math"; text: string }
  | { kind: "heading"; level: number; text: string }
  | ListBlock
  | { kind: "quote"; lines: string[] }
  | { kind: "table"; header: string[]; align: Array<"left" | "center" | "right">; rows: string[][] }
  | { kind: "rule" }
  | { kind: "paragraph"; lines: string[] };

const FENCE = /^\s*```\s*([\w+-]*)\s*$/;
const HEADING = /^(#{1,6})\s+(.*?)\s*#*\s*$/;
const SETEXT_1 = /^\s*=+\s*$/;
const RULE = /^\s*(?:(?:-\s*){3,}|(?:\*\s*){3,}|(?:_\s*){3,})$/;
const QUOTE = /^\s*>\s?(.*)$/;
const LIST_ITEM = /^(\s*)(?:([-*+])|(\d{1,9})[.)])\s+(.*)$/;
const TASK = /^\[([ xX])\]\s+(.*)$/;
/** The `| --- | :--: |` line under a table's header row. */
const TABLE_SEPARATOR = /^\s*\|?\s*:?-{1,}:?\s*(?:\|\s*:?-{1,}:?\s*)*\|?\s*$/;
const MATH_FENCE = /^\s*(?:\$\$|\\\[)\s*(.*?)\s*(?:\$\$|\\\])?\s*$/;

function indentOf(line: string): number {
  const match = /^[\t ]*/.exec(line);
  return (match?.[0] ?? "").replace(/\t/g, "    ").length;
}

/** Cells of one `| a | b |` row; `\|` and pipes inside `code`/$math$ stay. */
function tableRow(line: string): string[] {
  let row = line.trim();
  if (row.startsWith("|")) row = row.slice(1);
  if (row.endsWith("|") && !row.endsWith("\\|")) row = row.slice(0, -1);
  const cells: string[] = [];
  let cell = "";
  let inCode = false;
  let inMath = false;
  for (let i = 0; i < row.length; i += 1) {
    const ch = row[i]!;
    if (ch === "\\" && row[i + 1] === "|") {
      cell += "|";
      i += 1;
    } else if (ch === "`") {
      inCode = !inCode;
      cell += ch;
    } else if (ch === "$" && !inCode) {
      inMath = !inMath;
      cell += ch;
    } else if (ch === "|" && !inCode && !inMath) {
      cells.push(cell.trim());
      cell = "";
    } else {
      cell += ch;
    }
  }
  cells.push(cell.trim());
  return cells;
}

/**
 * Parse a list starting at `lines[start]`, honouring indentation for
 * nesting and indented continuation lines. Returns the block and the
 * first line index after it.
 */
function parseList(lines: string[], start: number): { block: ListBlock; next: number } {
  const first = LIST_ITEM.exec(lines[start]!)!;
  const baseIndent = indentOf(lines[start]!);
  const ordered = first[3] !== undefined;
  const block: ListBlock = {
    kind: "list",
    ordered,
    start: ordered ? Number.parseInt(first[3]!, 10) : 1,
    items: [],
  };
  let index = start;
  while (index < lines.length) {
    const line = lines[index]!;
    const match = LIST_ITEM.exec(line);
    if (!match || indentOf(line) > baseIndent + 1 || indentOf(line) < baseIndent - 1) break;
    if ((match[3] !== undefined) !== ordered) break;
    index += 1;
    let text = match[4] ?? "";
    let checked: boolean | null = null;
    const task = TASK.exec(text);
    if (task && !ordered) {
      checked = task[1]!.toLowerCase() === "x";
      text = task[2] ?? "";
    }
    const item: ListItem = { text, checked, children: [] };
    // Continuation lines and nested lists belong to this item.
    while (index < lines.length) {
      const next = lines[index]!;
      if (next.trim() === "") {
        // A blank line ends the list unless a same-level item follows.
        let look = index + 1;
        while (look < lines.length && lines[look]!.trim() === "") look += 1;
        const after = look < lines.length ? LIST_ITEM.exec(lines[look]!) : null;
        if (after && indentOf(lines[look]!) <= baseIndent + 1 && indentOf(lines[look]!) >= baseIndent - 1 && (after[3] !== undefined) === ordered) {
          index = look;
        }
        break;
      }
      const nested = LIST_ITEM.exec(next);
      if (nested && indentOf(next) > baseIndent + 1) {
        const child = parseList(lines, index);
        item.children.push(child.block);
        index = child.next;
        continue;
      }
      if (nested) break;
      if (indentOf(next) > baseIndent + 1) {
        item.text += `\n${next.trim()}`;
        index += 1;
        continue;
      }
      break;
    }
    block.items.push(item);
  }
  return { block, next: index };
}

function parseBlocks(text: string): Block[] {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const blocks: Block[] = [];
  let index = 0;
  while (index < lines.length) {
    const line = lines[index]!;
    if (line.trim() === "") {
      index += 1;
      continue;
    }
    const fence = FENCE.exec(line);
    if (fence) {
      const body: string[] = [];
      index += 1;
      while (index < lines.length && !FENCE.test(lines[index]!)) {
        body.push(lines[index]!);
        index += 1;
      }
      index += 1; // closing fence (or end of text)
      blocks.push({ kind: "code", lang: fence[1] ?? "", text: body.join("\n") });
      continue;
    }
    // Display math: $$...$$ or \[...\], fenced or single-line. A line
    // that closes and then continues with prose is a paragraph (inline
    // $$...$$ handles it); empty $$$$ / \[\] is plain text.
    const mathCloser = line.trimStart().startsWith("$$") ? "$$" : "\\]";
    const mathTrimmed = line.trim();
    const mathClosedInline =
      mathTrimmed.includes(mathCloser, mathCloser.length) &&
      !mathTrimmed.endsWith(mathCloser);
    const mathEmpty = /^\$\$\s*\$\$$/.test(mathTrimmed) || /^\\\[\s*\\\]$/.test(mathTrimmed);
    const mathOpen =
      /^\s*(?:\$\$|\\\[)/.test(line) && !mathClosedInline && !mathEmpty;
    if (mathOpen) {
      const single = MATH_FENCE.exec(line);
      const closer = mathCloser;
      const trimmedLine = line.trimEnd();
      if (
        single &&
        trimmedLine.endsWith(closer) &&
        trimmedLine.length > closer.length * 2 &&
        (single[1] ?? "").trim() !== ""
      ) {
        blocks.push({ kind: "math", text: single[1] ?? "" });
        index += 1;
        continue;
      }
      {
      const body: string[] = [];
      const firstBody = line.replace(/^\s*(?:\$\$|\\\[)/, "");
      if (firstBody.trim()) body.push(firstBody);
      index += 1;
      while (index < lines.length && !lines[index]!.includes(closer)) {
        body.push(lines[index]!);
        index += 1;
      }
      let trailing = "";
      if (index < lines.length) {
        const closeAt = lines[index]!.indexOf(closer);
        const lastBody = lines[index]!.slice(0, closeAt);
        if (lastBody.trim()) body.push(lastBody);
        trailing = lines[index]!.slice(closeAt + closer.length).trim();
        index += 1;
      }
      blocks.push({ kind: "math", text: body.join("\n") });
      if (trailing) blocks.push({ kind: "paragraph", lines: [trailing] });
      continue;
      }
    }
    const heading = HEADING.exec(line);
    if (heading) {
      blocks.push({ kind: "heading", level: heading[1]!.length, text: heading[2] ?? "" });
      index += 1;
      continue;
    }
    if (RULE.test(line)) {
      blocks.push({ kind: "rule" });
      index += 1;
      continue;
    }
    if (QUOTE.test(line)) {
      const quoted: string[] = [];
      while (index < lines.length) {
        const match = QUOTE.exec(lines[index]!);
        if (!match) break;
        quoted.push(match[1] ?? "");
        index += 1;
      }
      blocks.push({ kind: "quote", lines: quoted });
      continue;
    }
    if (LIST_ITEM.test(line)) {
      const parsed = parseList(lines, index);
      blocks.push(parsed.block);
      index = parsed.next;
      continue;
    }
    // A table is a pipe row directly above a `---` separator row.
    if (line.includes("|") && TABLE_SEPARATOR.test(lines[index + 1] ?? "")) {
      const header = tableRow(line);
      const align = tableRow(lines[index + 1]!).map((cell) =>
        cell.startsWith(":") && cell.endsWith(":")
          ? ("center" as const)
          : cell.endsWith(":")
            ? ("right" as const)
            : ("left" as const),
      );
      index += 2;
      const rows: string[][] = [];
      while (index < lines.length && lines[index]!.includes("|") && lines[index]!.trim() !== "") {
        rows.push(tableRow(lines[index]!));
        index += 1;
      }
      blocks.push({ kind: "table", header, align, rows });
      continue;
    }
    // Setext heading: a text line underlined with === (--- stays a rule).
    const nextLine = lines[index + 1] ?? "";
    if (SETEXT_1.test(nextLine)) {
      blocks.push({
        kind: "heading",
        level: 1,
        text: line.trim(),
      });
      index += 2;
      continue;
    }
    const paragraph: string[] = [];
    while (index < lines.length) {
      const next = lines[index]!;
      if (
        next.trim() === "" ||
        FENCE.test(next) ||
        HEADING.test(next) ||
        RULE.test(next) ||
        QUOTE.test(next) ||
        LIST_ITEM.test(next) ||
        (paragraph.length > 0 && /^\s*(?:\$\$|\\\[)/.test(next)) ||
        (paragraph.length > 0 && next.includes("|") && TABLE_SEPARATOR.test(lines[index + 1] ?? ""))
      ) {
        break;
      }
      paragraph.push(next);
      index += 1;
    }
    blocks.push({ kind: "paragraph", lines: paragraph });
  }
  return blocks;
}

/** Only web links/images are rendered; anything else stays text. */
function safeHref(raw: string): string | null {
  try {
    const url = new URL(raw);
    return url.protocol === "http:" || url.protocol === "https:" ? url.href : null;
  } catch {
    return null;
  }
}

/**
 * Remote images never auto-load (click-to-load in RemoteImage): a public
 * hostname can still resolve to loopback/LAN via attacker DNS, and
 * tracking pixels leak read-time. Host classification here is the first
 * gate; the user's click is the second.
 */
function safeImageHref(raw: string): string | null {
  const href = safeHref(raw);
  if (!href || !href.startsWith("https://")) return null;
  let host = new URL(href).hostname.toLowerCase().replace(/\.$/, "");
  if (host.startsWith("[") && host.endsWith("]")) host = host.slice(1, -1);
  if (
    host === "localhost" ||
    host.endsWith(".localhost") ||
    host.endsWith(".local") ||
    host.endsWith(".internal") ||
    host === "::1" ||
    host === "::"
  ) {
    return null;
  }
  // IPv4 (URL parsing already normalises exotic forms to dotted quad).
  const v4 = /^(\d+)\.(\d+)\.(\d+)\.(\d+)$/.exec(host);
  if (v4) {
    const [a, b] = [Number(v4[1]), Number(v4[2])];
    if (
      a === 0 || a === 10 || a === 127 ||
      (a === 172 && b >= 16 && b <= 31) ||
      (a === 192 && b === 168) ||
      (a === 169 && b === 254) ||
      (a === 100 && b >= 64 && b <= 127) ||
      a >= 224
    ) {
      return null;
    }
    return href;
  }
  // IPv6: unwrap IPv4-mapped/compatible, block loopback/link-local/ULA.
  if (host.includes(":")) {
    const mapped =
      /::ffff:(\d+\.\d+\.\d+\.\d+)$/.exec(host) ??
      /::ffff:([0-9a-f]{1,4}):([0-9a-f]{1,4})$/.exec(host) ??
      /::ffff:0:([0-9a-f]{1,4}):([0-9a-f]{1,4})$/.exec(host) ??
      /^64:ff9b::([0-9a-f]{1,4}):([0-9a-f]{1,4})$/.exec(host) ??
      /^::([0-9a-f]{1,4}):([0-9a-f]{1,4})$/.exec(host);
    if (mapped) {
      const dotted = mapped[1]!.includes(".")
        ? mapped[1]!
        : `${parseInt(mapped[1]!, 16) >> 8}.${parseInt(mapped[1]!, 16) & 255}.${parseInt(mapped[2]!, 16) >> 8}.${parseInt(mapped[2]!, 16) & 255}`;
      // Classify the embedded IPv4, but keep the original URL intact.
      return safeImageHref(`https://${dotted}/`) ? href : null;
    }
    if (host.startsWith("ff") || /^fe[89ab]/.test(host) || host.startsWith("fec")) {
      return null; // multicast ff00::/8, link-local fe80::/10, site-local fec0::/10
    }
    const first = host.split(":")[0] ?? "";
    const firstValue = first === "" ? 0 : parseInt(first, 16);
    if (
      host.startsWith("fe8") || host.startsWith("fe9") ||
      host.startsWith("fea") || host.startsWith("feb") ||
      (firstValue & 0xfe00) === 0xfc00
    ) {
      return null;
    }
  }
  return href;
}

/** Click-to-load remote image: no network request until the user asks. */
function RemoteImage({ href, alt }: { href: string; alt: string }) {
  const [loaded, setLoaded] = useState(false);
  if (loaded) {
    return (
      <img
        src={href}
        alt={alt}
        loading="lazy"
        referrerPolicy="no-referrer"
        className="my-1 block max-h-[420px] max-w-full rounded-xl border border-border/60 object-contain"
      />
    );
  }
  let host = href;
  try {
    host = new URL(href).hostname;
  } catch {
    /* href already validated */
  }
  return (
    <button
      type="button"
      onClick={() => setLoaded(true)}
      title={href}
      className="my-1 flex max-w-full items-center gap-2 rounded-xl border border-border/60 bg-surface px-3 py-2 text-left text-sm text-muted outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
    >
      <span aria-hidden="true">🖼</span>
      <span className="min-w-0 truncate">
        {alt || "Image"} · {host} — click to load
      </span>
    </button>
  );
}

const INLINE_SOURCE =
  "(\\$\\$[^$\\n]+?\\$\\$|\\\\\\[[^\\n]+?\\\\\\]|\\\\\\([^\\n]+?\\\\\\)|\\$[^$\\n]+?\\$|`[^`\\n]+`|!\\[[^\\]\\n]*\\]\\([^)\\s]+(?:\\s+\"[^\"]*\")?\\)|\\*\\*\\*[^*\\n]+\\*\\*\\*|___[^_\\n]+___|\\*\\*[^*\\n]+\\*\\*|(?<![A-Za-z0-9])__[^_\\n]+__(?![A-Za-z0-9])|~~[^~\\n]+~~|\\*[^*\\n]+\\*|(?<![A-Za-z0-9])_[^_\\n]+_(?![A-Za-z0-9])|\\[[^\\]\\n]+\\]\\([^)\\s]+(?:\\s+\"[^\"]*\")?\\)|<https?:\\/\\/[^>\\s]+>)";

/** Inline code (a path, a command) copies itself on click. */
function InlineCode({ text }: { text: string }) {
  const [copied, setCopied] = useState(false);
  const copy = () => {
    void copyText(text).then((copied) => {
      if (!copied) return;
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    });
  };
  return (
    <code
      dir="ltr"
      role="button"
      tabIndex={0}
      title={copied ? "Copied" : "Click to copy"}
      onClick={copy}
      onKeyDown={(event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          copy();
        }
      }}
      className={`bidi-isolate cursor-pointer rounded-md px-1.5 py-0.5 font-mono text-[13.5px] outline-none ${
        copied
          ? "bg-success/15 text-success"
          : "bg-raised text-foreground hover:bg-surface focus-visible:ring-1 focus-visible:ring-accent"
      }`}
    >
      {text}
    </code>
  );
}

const LINK_CLASS =
  "bidi-isolate text-accent no-underline decoration-accent/50 underline-offset-2 [overflow-wrap:anywhere] hover:underline focus-visible:underline";

/** A named or bare link, styled identically: accent, underline on hover. */
function Link({ href, label, linkKey }: { href: string; label: string; linkKey: string }) {
  return (
    <a
      key={linkKey}
      href={href}
      target="_blank"
      rel="noreferrer noopener"
      dir={needsLtrIsolation(label) ? "ltr" : "auto"}
      className={LINK_CLASS}
    >
      {label}
    </a>
  );
}

const BARE_URL = /https?:\/\/[^\s<>()[\]{}"']+/g;

/** Trim sentence punctuation a bare URL almost certainly does not own. */
function trimBareUrl(raw: string): string {
  let url = raw.replace(/[.,;:!?]+$/, "");
  while (
    url.endsWith(")") &&
    (url.match(/\)/g)?.length ?? 0) > (url.match(/\(/g)?.length ?? 0)
  ) {
    url = url.slice(0, -1).replace(/[.,;:!?]+$/, "");
  }
  return url;
}

/**
 * Plain text between inline spans. Bare http(s) URLs autolink with the same
 * styling as named links (a raw URL in parentheses still reads clean), and
 * inside an RTL block bare paths/numbers become isolated LTR islands.
 */
function plainRuns(text: string, keyPrefix: string, rtl: boolean): ReactNode[] {
  const nodes: ReactNode[] = [];
  let last = 0;
  for (const match of text.matchAll(BARE_URL)) {
    const url = trimBareUrl(match[0]);
    const href = safeHref(url);
    if (!href) continue;
    if (match.index > last) nodes.push(...bidiRuns(text.slice(last, match.index), `${keyPrefix}-p${last}`, rtl));
    nodes.push(<Link key={`${keyPrefix}-url${match.index}`} linkKey={`${keyPrefix}-url${match.index}`} href={href} label={url} />);
    last = match.index + url.length;
  }
  if (last < text.length) nodes.push(...bidiRuns(text.slice(last), `${keyPrefix}-p${last}`, rtl));
  return nodes.length > 0 ? nodes : [text];
}

function bidiRuns(text: string, keyPrefix: string, rtl: boolean): ReactNode[] {
  if (!rtl) return [text];
  return splitBidiRuns(text, true).map((run, index) =>
    run.isolate ? (
      <span key={`${keyPrefix}-bidi${index}`} dir="ltr" className="bidi-isolate">
        {run.text}
      </span>
    ) : (
      run.text
    ),
  );
}

/**
 * Plain (non-Markdown) text with the same bidi isolation, for user bubbles
 * and other verbatim text. The caller owns the paragraph's dir="auto".
 */
export function BidiText({ text }: { text: string }) {
  return <>{plainRuns(text, "bidi", hasRtlScript(text))}</>;
}

/**
 * Inline $...$ is math only when it cannot be money: no space at either
 * edge, and not a bare number pair like "$5 and $10" (remark-math's rule).
 */
function isInlineMath(inner: string): boolean {
  if (inner.trim() !== inner || inner === "") return false;
  // A bare number ($0$, $1$ in a variation table) is math: money pairs
  // like "$5 and $10" never reach here as a bare number, because the
  // first $ pairs with the second and the inner text has spaces.
  if (/[+\-*/=<>^_,]$/.test(inner)) return false;
  return /[\\^_{}=<>+\-*/()[\]|a-zA-Z0-9]/.test(inner);
}

/** Inline spans: math, code, images, bold, italic, strikethrough, links. */
function inline(text: string, keyPrefix: string, rtl = hasRtlScript(text)): ReactNode[] {
  const nodes: ReactNode[] = [];
  let last = 0;
  // A fresh regex per call: recursion into a token must not move the outer
  // scan's lastIndex, which would re-match the same token forever.
  const pattern = new RegExp(INLINE_SOURCE, "g");
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(text)) !== null) {
    const token = match[0];
    const key = `${keyPrefix}-${match.index}`;
    // A $...$ that is really money stays plain text (with its dollars).
    if (token.startsWith("$") && !token.startsWith("$$") && !isInlineMath(token.slice(1, -1))) {
      // Rewind so a later real formula on the same line still scans.
      pattern.lastIndex = match.index + 1;
      continue;
    }
    if (match.index > last) nodes.push(...plainRuns(text.slice(last, match.index), `${keyPrefix}-p${last}`, rtl));
    if (token.startsWith("\\(") || token.startsWith("\\[") || token.startsWith("$")) {
      const source = token.startsWith("$$")
        ? token.slice(2, -2)
        : token.startsWith("$")
          ? token.slice(1, -1)
          : token.slice(2, -2);
      nodes.push(
        texMathNode(source, false, key) ?? (
          <code key={key} dir="ltr" className="bidi-isolate font-mono text-[13.5px]">
            {source}
          </code>
        ),
      );
    } else if (token.startsWith("`")) {
      nodes.push(<InlineCode key={key} text={token.slice(1, -1)} />);
    } else if (token.startsWith("![")) {
      const split = token.indexOf("](");
      const alt = token.slice(2, split);
      const href = safeImageHref(token.slice(split + 2, -1).split(/\s+/)[0] ?? "");
      nodes.push(
        href ? (
          <RemoteImage key={key} href={href} alt={alt} />
        ) : (
          <span key={key} className="text-muted">
            {alt || "image"}
          </span>
        ),
      );
    } else if (token.startsWith("***") || token.startsWith("___")) {
      nodes.push(
        <strong key={key} className="font-semibold text-foreground">
          <em>{inline(token.slice(3, -3), key, rtl)}</em>
        </strong>,
      );
    } else if (token.startsWith("**") || token.startsWith("__")) {
      nodes.push(
        <strong key={key} className="font-semibold text-foreground">
          {inline(token.slice(2, -2), key, rtl)}
        </strong>,
      );
    } else if (token.startsWith("~~")) {
      nodes.push(
        <s key={key} className="text-muted">
          {inline(token.slice(2, -2), key, rtl)}
        </s>,
      );
    } else if (token.startsWith("[")) {
      const split = token.indexOf("](");
      const label = token.slice(1, split);
      const href = safeHref(token.slice(split + 2, -1).split(/\s+/)[0] ?? "");
      nodes.push(href ? <Link key={key} linkKey={key} href={href} label={label} /> : label);
    } else if (token.startsWith("<http")) {
      const url = token.slice(1, -1);
      const href = safeHref(url);
      nodes.push(href ? <Link key={key} linkKey={key} href={href} label={url} /> : token);
    } else {
      nodes.push(
        <em key={key}>
          {inline(token.slice(1, -1), key, rtl)}
        </em>,
      );
    }
    last = match.index + token.length;
  }
  if (last < text.length) nodes.push(...plainRuns(text.slice(last), `${keyPrefix}-p${last}`, rtl));
  return nodes;
}

/**
 * ChatGPT-scale heading hierarchy: a real big title, then clear steps
 * down. Margins (not a uniform flex gap) give headings air above and
 * bind them to the text below; the container zeroes the first margin.
 */
const HEADING_CLASS = [
  "mt-7 mb-3 text-[30px] font-bold leading-[1.25] tracking-[-0.01em] text-foreground",
  "mt-7 mb-2.5 text-[24px] font-bold leading-[1.3] tracking-[-0.01em] text-foreground",
  "mt-6 mb-2 text-[19px] font-semibold leading-[1.35] text-foreground",
  "mt-5 mb-1.5 text-[17px] font-semibold leading-[1.4] text-foreground",
  "mt-4 mb-1 text-[16px] font-semibold text-foreground",
  "mt-4 mb-1 text-[15px] font-semibold text-muted",
] as const;

const HEADING_CLASS_COMPACT = [
  "mt-4 mb-2 text-[20px] font-bold leading-[1.3] text-foreground",
  "mt-4 mb-1.5 text-[17px] font-bold leading-[1.35] text-foreground",
  "mt-3.5 mb-1.5 text-[15px] font-semibold leading-[1.4] text-foreground",
  "mt-3 mb-1 text-[14px] font-semibold text-foreground",
  "mt-3 mb-1 text-[13.5px] font-semibold text-foreground",
  "mt-3 mb-1 text-[13px] font-semibold text-muted",
] as const;

const ALIGN = { left: "text-start", center: "text-center", right: "text-end" } as const;

type DiagramNode = { id: string; label: string };
type DiagramEdge = { from: string; to: string; label?: string };

/**
 * Safe, tiny flowchart subset for ```mermaid / ```diagram fences:
 * `A[Label] --> B[Other]` and `A -->|text| B`. Parsed into React cards;
 * anything outside the subset falls back to the plain code block, so model
 * output can never inject markup, scripts, or arbitrary diagram features.
 */
function parseDiagram(text: string): { nodes: DiagramNode[]; edges: DiagramEdge[] } | null {
  const nodes = new Map<string, DiagramNode>();
  const edges: DiagramEdge[] = [];
  const node = (raw: string): string | null => {
    const match = /^([A-Za-z0-9_-]+)(?:\[([^\]]+)\]|\(([^)]+)\)|\{([^}]+)\})?$/.exec(raw.trim());
    if (!match) return null;
    const id = match[1]!;
    const label = (match[2] ?? match[3] ?? match[4] ?? id).trim();
    if (!nodes.has(id) || label !== id) nodes.set(id, { id, label });
    return id;
  };
  for (const rawLine of text.split("\n")) {
    const line = rawLine.trim().replace(/;$/, "");
    if (!line || /^(flowchart|graph)\s+(TD|TB|LR|RL|BT)$/i.test(line)) continue;
    const parts = line.split(/\s*-->(?:\|([^|]+)\|)?\s*/);
    if (parts.length < 2) {
      if (!node(line)) return null;
      continue;
    }
    let previous: string | null = null;
    for (let i = 0; i < parts.length; i += 2) {
      const id = node(parts[i] ?? "");
      if (!id) return null;
      if (previous) edges.push({ from: previous, to: id, label: parts[i - 1]?.trim() || undefined });
      previous = id;
    }
  }
  return nodes.size >= 2 && edges.length >= 1 ? { nodes: [...nodes.values()], edges } : null;
}

function DiagramBlock({ text }: { text: string }) {
  const diagram = parseDiagram(text);
  if (!diagram) return <CodeBlock lang="diagram" text={text} />;
  const labelOf = (id: string) => diagram.nodes.find((n) => n.id === id)?.label ?? id;
  return (
    <figure dir="auto" aria-label="Diagram" className="my-4 min-w-0 rounded-2xl border border-border/70 bg-canvas/50 p-3">
      <div className="flex flex-wrap items-stretch gap-2">
        {diagram.nodes.map((node) => (
          <div key={node.id} className="min-w-28 flex-1 rounded-xl border border-border bg-surface px-3 py-2.5 text-center shadow-sm">
            <span className="text-sm font-medium leading-snug text-foreground">{inline(node.label, `diagram-${node.id}`)}</span>
          </div>
        ))}
      </div>
      <figcaption className="mt-3 flex flex-col gap-1 text-xs text-muted">
        {diagram.edges.map((edge, index) => (
          <span key={index} className="flex flex-wrap items-center gap-1.5">
            <span className="font-medium text-foreground/80">{labelOf(edge.from)}</span>
            <span aria-hidden="true">→</span>
            <span className="font-medium text-foreground/80">{labelOf(edge.to)}</span>
            {edge.label ? <span>· {edge.label}</span> : null}
          </span>
        ))}
      </figcaption>
    </figure>
  );
}

const KEYWORDS =
  /\b(?:fn|let|mut|const|static|pub|struct|enum|impl|trait|match|if|else|for|while|loop|return|break|continue|in|of|new|class|extends|function|var|async|await|yield|import|from|export|default|type|interface|def|print|println|None|True|False|true|false|null|nil|self|this|super|try|catch|finally|throw|throws|switch|case|do|typeof|instanceof|void|int|float|bool|char|String|Vec|Option|Result|Some|Ok|Err)\b/;

/**
 * Light syntax tinting with a tiny original tokenizer (comments,
 * strings, numbers, keywords) in theme colours. Not a full grammar:
 * anything unrecognised stays foreground, so it can never mangle code.
 */
function highlightCode(text: string, lang: string): ReactNode[] {
  const hashComments = /^(py|python|sh|bash|zsh|shell|yaml|yml|toml|rb|ruby|pl|perl|r|dockerfile|makefile|ini|conf)$/i.test(lang);
  const singleQuotes = !/^(rs|rust|c|cpp|c\+\+|h|hpp|go|java|kt|kotlin|swift|scala)$/i.test(lang);
  const slashComments = !/^(py|python|sh|bash|zsh|shell|yaml|yml|toml|rb|ruby|pl|perl|r|sql|lua|hs|haskell)$/i.test(lang);
  const pattern = new RegExp(
    "(" +
      (slashComments ? "//[^\\n]*" : "(?!)") +
      (hashComments ? "|#[^\\n]*" : "") +
      "|/\\*[\\s\\S]*?\\*/)|(" +
      '\"(?:\\\\.|[^\"\\\\\\n])*\"' +
      (singleQuotes ? "|'(?:\\\\.|[^'\\\\\\n])*'" : "") +
      "|`(?:\\\\.|[^`\\\\])*`)|\\b(\\d[\\d_]*(?:\\.\\d+)?(?:[eE][+-]?\\d+)?)\\b",
    "g",
  );
  const nodes: ReactNode[] = [];
  let last = 0;
  let key = 0;
  const pushPlain = (chunk: string) => {
    if (!chunk) return;
    const parts = chunk.split(new RegExp(`(${KEYWORDS.source})`, "g"));
    for (const part of parts) {
      if (!part) continue;
      key += 1;
      nodes.push(
        KEYWORDS.test(part) && part.trim() === part ? (
          <span key={key} className="text-accent">
            {part}
          </span>
        ) : (
          part
        ),
      );
    }
  };
  for (const match of text.matchAll(pattern)) {
    if (match.index > last) pushPlain(text.slice(last, match.index));
    key += 1;
    const className = match[1] ? "italic text-muted" : match[2] ? "text-success" : "text-warning";
    nodes.push(
      <span key={key} className={className}>
        {match[0]}
      </span>,
    );
    last = match.index + match[0].length;
  }
  if (last < text.length) pushPlain(text.slice(last));
  return nodes;
}

/** A fenced block with its language and a copy control. */
function CodeBlock({ lang, text }: { lang: string; text: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div dir="ltr" className="group/code relative my-4 min-w-0 max-w-full overflow-hidden rounded-xl border border-border bg-inset">
      <div className="flex items-center gap-2 px-3.5 pt-2">
        <span className="text-2xs text-muted">{lang || "code"}</span>
        <button
          type="button"
          aria-label={copied ? "Copied" : "Copy code"}
          title={copied ? "Copied" : "Copy code"}
          onClick={() => {
            void copyText(text).then((copied) => {
              if (!copied) return;
              setCopied(true);
              window.setTimeout(() => setCopied(false), 1200);
            });
          }}
          className="ml-auto flex min-h-6 min-w-6 items-center justify-center gap-1 rounded px-1.5 py-0.5 text-2xs text-muted hover:bg-surface hover:text-foreground"
        >
          {copied ? "Copied" : "Copy"}
        </button>
      </div>
      <pre className="max-h-[480px] min-w-0 overflow-auto px-3.5 pb-3.5 pt-1.5 text-left text-[13.5px] leading-[1.6] text-foreground">
        <code dir="ltr" className="bidi-isolate font-mono">{highlightCode(text, lang)}</code>
      </pre>
    </div>
  );
}

function ListView({ block, keyPrefix, depth = 0 }: { block: ListBlock; keyPrefix: string; depth?: number }) {
  const Tag = block.ordered ? "ol" : "ul";
  return (
    <Tag
      dir="auto"
      start={block.ordered && block.start !== 1 ? block.start : undefined}
      className={`${depth === 0 ? "my-3.5" : "mt-1.5"} flex flex-col gap-1.5 ps-6 ${
        block.ordered ? "list-decimal marker:text-muted" : "list-disc marker:text-muted"
      }`}
    >
      {block.items.map((item, itemIndex) => (
        <li
          key={`${keyPrefix}-${itemIndex}`}
          dir="auto"
          className={`min-w-0 ps-1 ${item.checked !== null ? "list-none -ms-6 flex items-start gap-2.5" : ""}`}
        >
          {item.checked !== null && (
            <input
              type="checkbox"
              checked={item.checked}
              readOnly
              aria-label={item.checked ? "Done" : "Not done"}
              tabIndex={-1}
              className="mt-[7px] size-4 shrink-0 accent-accent"
            />
          )}
          <span className="min-w-0">
            <span className={item.checked ? "text-muted line-through decoration-muted/60" : undefined}>
              {inline(item.text, `${keyPrefix}-${itemIndex}`)}
            </span>
            {item.children.map((child, childIndex) => (
              <ListView
                key={`${keyPrefix}-${itemIndex}-sub${childIndex}`}
                block={child}
                keyPrefix={`${keyPrefix}-${itemIndex}-sub${childIndex}`}
                depth={depth + 1}
              />
            ))}
          </span>
        </li>
      ))}
    </Tag>
  );
}

function BlockView({ block, blockKey, compact = false }: { block: Block; blockKey: string; compact?: boolean }): ReactNode {
  switch (block.kind) {
    case "code":
      return block.lang === "mermaid" || block.lang === "diagram" ? (
        <DiagramBlock key={blockKey} text={block.text} />
      ) : (
        <CodeBlock key={blockKey} lang={block.lang} text={block.text} />
      );
    case "math": {
      const rendered = texMathNode(block.text, true);
      return (
        <div
          key={blockKey}
          dir="ltr"
          className="my-4 overflow-x-auto py-1 text-center text-[17px] text-foreground"
        >
          {rendered ?? (
            <code dir="ltr" className="bidi-isolate whitespace-pre-wrap font-mono text-[13.5px] text-soft">
              {block.text}
            </code>
          )}
        </div>
      );
    }
    case "heading": {
      const Tag = `h${Math.min(block.level, 6)}` as "h1" | "h2" | "h3" | "h4" | "h5" | "h6";
      return (
        <Tag key={blockKey} dir="auto" className={(compact ? HEADING_CLASS_COMPACT : HEADING_CLASS)[block.level - 1] ?? HEADING_CLASS[5]!}>
          {inline(block.text, blockKey)}
        </Tag>
      );
    }
    case "list":
      return <ListView key={blockKey} block={block} keyPrefix={blockKey} />;
    case "quote":
      return (
        <blockquote
          key={blockKey}
          dir="auto"
          className="my-4 border-s-[3px] border-border ps-4 text-soft [&>*:first-child]:mt-0 [&>*:last-child]:mb-0"
        >
          {parseBlocks(block.lines.join("\n")).map((inner, innerIndex) => (
            <BlockView key={`${blockKey}-q${innerIndex}`} block={inner} blockKey={`${blockKey}-q${innerIndex}`} compact={compact} />
          ))}
        </blockquote>
      );
    case "table": {
      const rtl = hasRtlScript(block.header.join(" "));
      return (
        <div
          key={blockKey}
          dir={rtl ? "rtl" : "ltr"}
          className="my-4 min-w-0 overflow-x-auto rounded-xl border border-border/80"
        >
          <table dir={rtl ? "rtl" : "ltr"} className="w-full border-collapse text-[14.5px] leading-[1.55] [overflow-wrap:normal]">
            <thead className="bg-surface">
              <tr>
                {block.header.map((cell, cellIndex) => (
                  <th
                    key={cellIndex}
                    dir="auto"
                    className={`min-w-28 border-b border-border px-3.5 py-2.5 font-semibold text-foreground [overflow-wrap:anywhere] ${
                      ALIGN[block.align[cellIndex] ?? "left"]
                    }`}
                  >
                    {inline(cell, `${blockKey}-h${cellIndex}`)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {block.rows.map((row, rowIndex) => (
                <tr
                  key={rowIndex}
                  className={`border-b border-border/50 last:border-0 ${rowIndex % 2 === 1 ? "bg-canvas/60" : ""}`}
                >
                  {block.header.map((_, cellIndex) => (
                    <td
                      key={cellIndex}
                      dir="auto"
                      className={`min-w-28 px-3.5 py-2.5 align-top text-soft [overflow-wrap:anywhere] ${
                        ALIGN[block.align[cellIndex] ?? "left"]
                      }`}
                    >
                      {inline(row[cellIndex] ?? "", `${blockKey}-${rowIndex}-${cellIndex}`)}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    }
    case "rule":
      return <hr key={blockKey} className="my-6 border-border" />;
    case "paragraph":
      return (
        <p key={blockKey} dir="auto" className="my-3.5 whitespace-pre-wrap first:mt-0 last:mb-0">
          {inline(block.lines.join("\n"), blockKey)}
        </p>
      );
  }
}

export function Markdown({
  text,
  className = "",
  size = "chat",
}: {
  text: string;
  className?: string;
  /** "chat" is the full ChatGPT scale; "compact" for thinking/cards/panes. */
  size?: "chat" | "compact";
}) {
  const blocks = useMemo(() => parseBlocks(text), [text]);
  const compact = size === "compact";
  return (
    <div
      className={`min-w-0 max-w-full ${
        compact ? "text-[13.5px] leading-[1.6]" : "text-[16px] leading-[1.7]"
      } text-foreground/95 [overflow-wrap:anywhere] [&>*:first-child]:mt-0 [&>*:last-child]:mb-0 ${className}`}
    >
      {blocks.map((block, index) => (
        <BlockView key={`b${index}`} block={block} blockKey={`b${index}`} compact={compact} />
      ))}
    </div>
  );
}
