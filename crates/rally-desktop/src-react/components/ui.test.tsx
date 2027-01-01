import { renderToString } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { Select } from "./ui";

describe("Select dropdown", () => {
  it("renders a Rally button, not a native select with GTK chrome", () => {
    const html = renderToString(
      <Select value="newest" aria-label="Thread sort order" onChange={() => {}}>
        <option value="newest">Newest first</option>
        <option value="oldest">Oldest first</option>
      </Select>,
    );
    expect(html).not.toContain("<select");
    expect(html).toContain('aria-haspopup="listbox"');
    expect(html).toContain('aria-expanded="false"');
    expect(html).toContain("Newest first");
  });

  it("shows the defaultValue label when uncontrolled and honours disabled", () => {
    const html = renderToString(
      <Select defaultValue="ssh" disabled aria-label="Environment type">
        <option value="url">URL</option>
        <option value="ssh">SSH</option>
      </Select>,
    );
    expect(html).toContain("SSH");
    expect(html).toContain("disabled");
  });

  it("falls back to the first option and keeps width classes on the wrapper", () => {
    const html = renderToString(
      <Select className="w-full" aria-label="Unit">
        <option value="second">seconds</option>
        <option value="minute">minutes</option>
      </Select>,
    );
    expect(html).toContain("seconds");
    expect(html).toContain("w-full");
  });
});
