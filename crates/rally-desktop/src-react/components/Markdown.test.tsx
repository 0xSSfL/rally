import { renderToString } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { Markdown } from "./Markdown";

describe("Markdown overflow guards", () => {
  it("wraps unbreakable inline tokens instead of widening the transcript", () => {
    const long = `FONTCONFIG_FILE_${"A".repeat(180)}_RallyDesktopAppImage`;
    const html = renderToString(
      <Markdown text={`Launched with \`${long}\` and https://example.com/${"A".repeat(120)}`} />,
    );
    expect(html).toContain("min-w-0");
    expect(html).toContain("max-w-full");
    expect(html).toContain("[overflow-wrap:anywhere]");
    expect(html).toContain(long);
  });

  it("keeps tables internally scrollable with non-collapsing cells", () => {
    const long = `FONTCONFIG_FILE_${"A".repeat(120)}`;
    const html = renderToString(
      <Markdown text={`| Path | Value |\n| --- | --- |\n| file | ${long} |`} />,
    );
    expect(html).toContain("overflow-x-auto");
    expect(html).toContain("min-w-28");
    expect(html).toContain("[overflow-wrap:anywhere]");
  });
  it("renders Darija RTL, headings, table, workflow card and safe diagram", () => {
    const html = renderToString(
      <Markdown text={"# شرح بسيط\n\nهادا **مثال** مع `Rally` و English.\n\n```mermaid\nflowchart LR\n  A[المستخدم] --> B[الوكيل]\n  B -->|جواب| C[النتيجة]\n```\n\n| الجزء | الدور |\n| --- | --- |\n| الوكيل | يخدم |\n\n1. كتب السؤال\n2. راجع الجواب\n\n> ملاحظة مهمة"} />,
    );
    expect(html).toContain('dir="auto"');
    expect(html).toContain("المستخدم");
    expect(html).toContain('<table dir="rtl"');
    expect(html).toContain("text-start");
    expect(html).toContain("→");
    expect(html).toContain("rounded-2xl");
    expect(html).not.toContain("flowchart LR");
  });

  it("renders named and bare links accent, underline on hover, wrapping", () => {
    const html = renderToString(
      <Markdown
        text={`[YouTube](https://www.youtube.com/) is open. Raw (https://www.youtube.com/) and long https://example.com/${"a".repeat(120)}.`}
      />,
    );
    expect(html).toContain('href="https://www.youtube.com/"');
    expect(html).toContain(">YouTube</a>");
    // Bare URL autolinked, trailing sentence period stays outside the link.
    expect(html).toContain(`href="https://example.com/${"a".repeat(120)}"`);
    expect(html).toContain("text-accent");
    expect(html).toContain("hover:underline");
    expect(html).toContain("[overflow-wrap:anywhere]");
  });

  it("falls back to code for unsupported diagram syntax, never raw HTML", () => {
    const html = renderToString(
      <Markdown text={"```mermaid\nA --> B\nclick A call evil()\n```\n\n<script>alert(1)</script>"} />,
    );
    expect(html).toContain("click A call evil()");
    expect(html).not.toContain("<script>");
    expect(html).toContain("&lt;script&gt;");
  });
});
