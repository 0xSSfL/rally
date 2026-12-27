/**
 * A small Markdown renderer for the transcript.
 *
 * Agent replies are Markdown, but the GUI showed them verbatim (`**bold**`,
 * `##`, fences). This renders the common subset as React elements - never via
 * `dangerouslySetInnerHTML` - so model output can never inject markup: raw
 * HTML stays text, and links are limited to http(s).
 *
 * Blocks: fenced code, headings, lists, blockquotes, rules, paragraphs. Inline:
 * code, bold, italic, strikethrough and links. An unterminated fence renders as
 * code to the end, which keeps a streaming reply readable.
 */
import { useMemo, useState, type ReactNode } from "react";

import { hasRtlScript, needsLtrIsolation, splitBidiRuns } from "../lib/bidi";
import { copyText } from "../lib/clipboard";

type Block =
  | { kind: "code"; lang: string; text: string }
  | { kind: "heading"; level: number; text: string }
  | { kind: "list"; ordered: boolean; items: string[] }
  | { kind: "quote"; lines: string[] }
  | { kind: "table"; header: string[]; align: Array<"left" | "center" | "right">; rows: string[][] }
  | { kind: "rule" }
  | { kind: "paragraph"; lines: string[] };

const FENCE = /^\s*```\s*([\w+-]*)\s*$/;
const HEADING = /^(#{1,6})\s+(.*)$/;
const RULE = /^\s*(?:---|\*\*\*|___)\s*$/;
const QUOTE = /^\s*>\s?(.*)$/;
const LIST_ITEM = /^\s*(?:([-*+])|(\d+)[.)])\s+(.*)$/;
/** The `| --- | :--: |` line under a table's header row. */
const TABLE_SEPARATOR = /^\s*\|?\s*:?-{1,}:?\s*(?:\|\s*:?-{1,}:?\s*)*\|?\s*$/;

/** Cells of one `| a | b |` row, outer pipes optional. */
function tableRow(line: string): string[] {
  let row = line.trim();
  if (row.startsWith("|")) row = row.slice(1);
  if (row.endsWith("|")) row = row.slice(0, -1);
  return row.split("|").map((cell) => cell.trim());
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
    const heading = HEADING.exec(line);
    if (heading) {
      blocks.push({
        kind: "heading",
        level: heading[1]!.length,
        text: heading[2] ?? "",
      });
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
      const ordered = /^\s*\d/.test(line);
      const items: string[] = [];
      while (index < lines.length) {
        const match = LIST_ITEM.exec(lines[index]!);
        if (!match) break;
        items.push(match[3] ?? "");
        index += 1;
      }
      blocks.push({ kind: "list", ordered, items });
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
    const paragraph: string[] = [];
    while (index < lines.length) {
      const next = lines[index]!;
      if (
        next.trim() === "" ||
        FENCE.test(next) ||
        HEADING.test(next) ||
        RULE.test(next) ||
        QUOTE.test(next) ||
        LIST_ITEM.test(next)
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

/** Only web links are rendered as links; anything else stays text. */
function safeHref(raw: string): string | null {
  try {
    const url = new URL(raw);
    return url.protocol === "http:" || url.protocol === "https:" ? url.href : null;
  } catch {
    return null;
  }
}

const INLINE_SOURCE =
  "(`[^`\\n]+`|\\*\\*[^*\\n]+\\*\\*|__[^_\\n]+__|~~[^~\\n]+~~|\\*[^*\\n]+\\*|_[^_\\n]+_|\\[[^\\]\\n]+\\]\\([^)\\s]+\\))";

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
      className={`bidi-isolate cursor-pointer rounded px-1 py-0.5 font-mono text-12 outline-none ${
        copied
          ? "bg-success/15 text-success"
          : "bg-canvas text-foreground hover:bg-surface focus-visible:ring-1 focus-visible:ring-accent"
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

/** Inline spans: code, bold, italic, strikethrough, links. */
function inline(text: string, keyPrefix: string, rtl = hasRtlScript(text)): ReactNode[] {
  const nodes: ReactNode[] = [];
  let last = 0;
  // A fresh regex per call: recursion into a token must not move the outer
  // scan's lastIndex, which would re-match the same token forever.
  const pattern = new RegExp(INLINE_SOURCE, "g");
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(text)) !== null) {
    if (match.index > last) nodes.push(...plainRuns(text.slice(last, match.index), `${keyPrefix}-p${last}`, rtl));
    const token = match[0];
    const key = `${keyPrefix}-${match.index}`;
    if (token.startsWith("`")) {
      nodes.push(<InlineCode key={key} text={token.slice(1, -1)} />);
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
      const href = safeHref(token.slice(split + 2, -1));
      nodes.push(href ? <Link key={key} linkKey={key} href={href} label={label} /> : label);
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

/** Heading sizes stay inside the compact chrome scale. */
const HEADING_CLASS = [
  "pt-2 text-[22px] font-semibold leading-tight text-foreground",
  "pt-2 text-[19px] font-semibold leading-tight text-foreground",
  "pt-1 text-base font-semibold text-foreground",
  "text-[15px] font-semibold text-foreground",
  "text-sm font-medium text-foreground",
  "text-sm font-medium text-muted",
] as const;

const ALIGN = { left: "text-start", center: "text-center", right: "text-right" } as const;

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
    <figure dir="auto" aria-label="Diagram" className="min-w-0 rounded-2xl border border-border/70 bg-canvas/50 p-3">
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

/** A fenced block with its language and a copy control. */
function CodeBlock({ lang, text }: { lang: string; text: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div dir="ltr" className="group/code relative min-w-0 max-w-full overflow-hidden rounded-lg border border-border bg-canvas">
      <div className="flex items-center gap-2 border-b border-border/60 px-2.5 py-0.5">
        <span className="text-3xs uppercase tracking-wide text-muted">{lang || "code"}</span>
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
          className="ml-auto flex min-h-6 min-w-6 items-center justify-center gap-1 rounded px-1.5 py-0.5 text-3xs text-muted hover:bg-surface hover:text-foreground"
        >
          {copied ? "Copied" : "Copy"}
        </button>
      </div>
      <pre className="max-h-80 min-w-0 overflow-auto px-3 py-2.5 text-left text-12 leading-[1.55] text-foreground">
        <code dir="ltr" className="bidi-isolate font-mono">{text}</code>
      </pre>
    </div>
  );
}

export function Markdown({ text, className = "" }: { text: string; className?: string }) {
  const blocks = useMemo(() => parseBlocks(text), [text]);
  return (
    <div className={`flex min-w-0 max-w-full flex-col gap-4 text-[15px] leading-[1.65] [overflow-wrap:anywhere] ${className}`}>
      {blocks.map((block, index) => {
        const key = `b${index}`;
        switch (block.kind) {
          case "code":
            return block.lang === "mermaid" || block.lang === "diagram" ? (
              <DiagramBlock key={key} text={block.text} />
            ) : (
              <CodeBlock key={key} lang={block.lang} text={block.text} />
            );
          case "heading":
            return (
              <p key={key} dir="auto" className={HEADING_CLASS[block.level - 1] ?? HEADING_CLASS[5]!}>
                {inline(block.text, key)}
              </p>
            );
          case "list": {
            const Tag = block.ordered ? "ol" : "ul";
            return (
              <Tag
                key={key}
                dir="auto"
                className={`flex flex-col gap-2 ${
                  block.ordered
                    ? "list-none rounded-2xl border border-border/70 bg-canvas/50 p-3 [counter-reset:workflow]"
                    : "list-disc ps-5 marker:text-muted"
                }`}
              >
                {block.items.map((item, itemIndex) => (
                  <li
                    key={`${key}-${itemIndex}`}
                    dir="auto"
                    className={`min-w-0 ${block.ordered ? "flex items-start gap-2.5" : ""}`}
                  >
                    {block.ordered && (
                      <span aria-hidden="true" className="mt-0.5 grid size-5 shrink-0 place-items-center rounded-full bg-raised text-[11px] font-semibold text-muted">
                        {itemIndex + 1}
                      </span>
                    )}
                    <span className="min-w-0 flex-1">{inline(item, `${key}-${itemIndex}`)}</span>
                  </li>
                ))}
              </Tag>
            );
          }
          case "quote":
            return (
              <blockquote
                key={key}
                dir="auto"
                className="rounded-2xl border border-border/70 bg-canvas/50 px-4 py-3 text-foreground/90"
              >
                {inline(block.lines.join("\n"), key)}
              </blockquote>
            );
          case "table":
            return (
              <div
                key={key}
                dir={hasRtlScript(block.header.join(" ")) ? "rtl" : "ltr"}
                className="min-w-0 overflow-x-auto rounded-2xl border border-border/70"
              >
                <table dir={hasRtlScript(block.header.join(" ")) ? "rtl" : "ltr"} className="w-full border-collapse text-sm [overflow-wrap:normal]">
                  <thead className="bg-canvas text-muted">
                    <tr>
                      {block.header.map((cell, cellIndex) => (
                        <th
                          key={cellIndex}
                          dir="auto"
                          className={`min-w-28 border-b border-border px-2.5 py-1.5 font-medium [overflow-wrap:anywhere] ${
                            ALIGN[block.align[cellIndex] ?? "left"]
                          }`}
                        >
                          {inline(cell, `${key}-h${cellIndex}`)}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {block.rows.map((row, rowIndex) => (
                      <tr
                        key={rowIndex}
                        className="border-b border-border/50 last:border-0"
                      >
                        {block.header.map((_, cellIndex) => (
                          <td
                            key={cellIndex}
                            dir="auto"
                            className={`min-w-28 px-2.5 py-1.5 align-top text-foreground [overflow-wrap:anywhere] ${
                              ALIGN[block.align[cellIndex] ?? "left"]
                            }`}
                          >
                            {inline(row[cellIndex] ?? "", `${key}-${rowIndex}-${cellIndex}`)}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            );
          case "rule":
            return <hr key={key} className="border-border" />;
          case "paragraph":
            return (
              <p key={key} dir="auto" className="whitespace-pre-wrap">
                {inline(block.lines.join("\n"), key)}
              </p>
            );
        }
      })}
    </div>
  );
}
