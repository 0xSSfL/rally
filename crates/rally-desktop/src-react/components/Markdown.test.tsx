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
});
