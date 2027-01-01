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
    expect(html).toContain("list-decimal");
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

describe("Markdown ChatGPT-level structure", () => {
  it("renders a big title hierarchy with semantic headings", () => {
    const html = renderToString(<Markdown text={"# Big title\n\n## Section\n\n### Sub"} />);
    expect(html).toContain("<h1");
    expect(html).toContain("text-[30px]");
    expect(html).toContain("<h2");
    expect(html).toContain("text-[24px]");
    expect(html).toContain("<h3");
  });

  it("renders display and inline LaTeX as MathML, money stays money", () => {
    const html = renderToString(
      <Markdown
        text={
          "Donc $(f^{-1})'(2) = \\dfrac{1}{f'(2)}$, costs $5 and $10 total.\n\n$$\\boxed{\\frac{12}{13}}$$\n\n\\[\\lim_{x \\to +\\infty} f(x) = +\\infty\\]"
        }
      />,
    );
    expect(html).toContain("<math");
    expect(html).toContain("<mfrac");
    expect(html).toContain("<menclose");
    expect(html).toContain("∞");
    expect(html).toContain("$5 and $10");
    expect(html).not.toContain(">\\dfrac");
  });

  it("renders nested and task lists", () => {
    const html = renderToString(
      <Markdown text={"- outer\n  - inner one\n  - inner two\n- [x] done thing\n- [ ] open thing"} />,
    );
    expect(html).toContain("inner one");
    expect(html).toContain('type="checkbox"');
    expect(html).toContain("checked");
    expect(html).toContain("line-through");
    // Two <ul> levels: outer + nested.
    expect(html.match(/<ul/g)?.length).toBe(2);
  });

  it("click-to-load https images and setext headings, blocks unsafe images", () => {
    const html = renderToString(
      <Markdown
        text={"Title here\n===\n\n![diagram](https://example.com/a.png) ![local](/etc/passwd)"}
      />,
    );
    expect(html).toContain("<h1");
    expect(html).not.toContain("<img");
    expect(html).toContain("example.com");
    expect(html).toContain("click to load");
    expect(html).not.toContain("/etc/passwd");
  });

  it("keeps Arabic RTL tables and math islands isolated", () => {
    const html = renderToString(
      <Markdown text={"| الملف | الحالة |\n| --- | :---: |\n| Zeno.md | $x^2$ |"} />,
    );
    expect(html).toContain('<table dir="rtl"');
    expect(html).toContain("<math");
    expect(html).toContain("<msup");
  });
});

describe("Markdown structural regressions (review round)", () => {
  it("nested list does not swallow following parent siblings", () => {
    const html = renderToString(
      <Markdown text={"- a\n    - deep\n- b\n\n1. one\n   1. sub\n2. two"} />,
    );
    // Parent items a/b and one/two stay at top level: b after nested </ul>.
    expect(html.indexOf("deep")).toBeLessThan(html.indexOf(">b<"));
    expect(html.indexOf("</ul>")).toBeLessThan(html.indexOf(">b<"));
    expect(html.indexOf("sub")).toBeLessThan(html.indexOf("two"));
  });

  it("money before real math still renders the math; ranges stay money", () => {
    const html = renderToString(
      <Markdown text={"Pay $5 then solve $x+1=2$ done. It costs $5-$10. Mid $$y=2$$ here."} />,
    );
    expect(html).toContain("<math");
    expect(html).toContain("$5 then solve");
    expect(html).toContain("$5-$10");
    expect(html).not.toContain("$<math");
  });

  it("display math with trailing prose and empty $$$$ do not swallow text", () => {
    const html = renderToString(
      <Markdown text={"$$x^2$$ trailing words\n\n$$$$\n\nafter"} />,
    );
    expect(html).toContain("trailing words");
    expect(html).toContain("after");
    expect(html).not.toContain("trailing words</annotation>");
  });

  it("blocks loopback/private images and unsafe link schemes", () => {
    const html = renderToString(
      <Markdown
        text={
          "![a](http://127.0.0.1:8080/x.png) ![b](http://192.168.1.1/x.png) [c](javascript:alert(1)) [d](data:text/html,hi)"
        }
      />,
    );
    expect(html).not.toContain("<img");
    expect(html).not.toContain("javascript:");
    expect(html).not.toContain("data:text");
  });

  it("renders array environments without the column spec as content", () => {
    const html = renderToString(
      <Markdown text={"$$\\begin{array}{cc} a & b \\\\ c & d \\end{array}$$"} />,
    );
    expect(html).toContain("<mtable");
    expect(html).not.toContain(">cc<");
  });

  it("snake_case stays literal and compact size shrinks headings", () => {
    const html = renderToString(
      <Markdown text={"# Title\n\nuse snake_case_name here"} size="compact" />,
    );
    expect(html).toContain("snake_case_name");
    expect(html).toContain("text-[20px]");
    expect(html).not.toContain("text-[30px]");
  });
});

describe("Markdown re-review blockers", () => {
  it("display math with trailing prose, empty $$$$ and \\[\\] never hang or swallow", () => {
    const html = renderToString(
      <Markdown
        text={"$$x^2$$ trailing words\n\n$$$$\n\n\\[\\]\n\n\\[y^2\\] more prose\n\n$$\nz\n$$ after close\n\nend"}
      />,
    );
    expect(html).toContain("trailing words");
    expect(html).toContain("more prose");
    expect(html).toContain("after close");
    expect(html).toContain("end");
    expect(html).toContain("<math");
  });

  it("blocks mapped-ipv6, *.localhost, link-local, ULA and CGNAT images", () => {
    const html = renderToString(
      <Markdown
        text={
          "![a](http://[::ffff:127.0.0.1]/x.png) ![b](http://foo.localhost/x.png) ![c](http://localhost./x.png) ![d](http://[fe80::1]/x.png) ![e](http://[fd00::1]/x.png) ![f](http://100.64.0.1/x.png) ![g](https://example.com/x.png)"
        }
      />,
    );
    expect(html).not.toContain("<img");
    expect(html).toContain("example.com");
    expect(html).not.toContain("127.0.0.1");
  });

  it("mixed nested list groups are all kept, table after intro line renders", () => {
    const html = renderToString(
      <Markdown
        text={"- a\n  - x\n  1. y\n- b\n\nintro line\n| A | B |\n| --- | ---: |\n| 1 | 2 |"}
      />,
    );
    expect(html).toContain(">x<");
    expect(html).toContain(">y<");
    expect(html).toContain("<table");
    expect(html).toContain("intro line");
  });
});

describe("Markdown image host classification (final review)", () => {
  it("preserves public mapped-ipv6 URLs and blocks multicast/site-local/embedded", () => {
    const html = renderToString(
      <Markdown
        text={
          "![a](https://[::ffff:8.8.8.8]/a.png) ![b](http://[ff02::1]/x.png) ![c](http://[fec0::1]/x.png) ![d](http://[::7f00:1]/x.png) ![e](http://[64:ff9b::7f00:1]/x.png) \\[y^2\\] more prose"
        }
      />,
    );
    expect(html).not.toContain("<img");
    expect(html).toContain("click to load");
    expect(html).toContain("<math");
    expect(html).toContain("more prose");
  });
});
