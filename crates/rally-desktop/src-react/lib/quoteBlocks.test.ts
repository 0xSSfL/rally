import { describe, expect, it } from "vitest";

import { splitQuoteBlocks } from "./quoteBlocks";

describe("splitQuoteBlocks", () => {
  it("splits typed text from a folded-in quote chip payload", () => {
    expect(splitQuoteBlocks("why?\n\n> Pulled. Local `main`\n>\n> Nothing else done.")).toEqual([
      { kind: "text", text: "why?" },
      { kind: "quote", text: "Pulled. Local `main`\n\nNothing else done." },
    ]);
  });

  it("keeps two selections as two quote blocks and inline > as text", () => {
    expect(splitQuoteBlocks("> one\n\n> two\n\na > b")).toEqual([
      { kind: "quote", text: "one" },
      { kind: "quote", text: "two" },
      { kind: "text", text: "a > b" },
    ]);
  });

  it("plain messages stay one text segment, Arabic intact", () => {
    expect(splitQuoteBlocks("دابا بغينا نشوفو العدد")).toEqual([
      { kind: "text", text: "دابا بغينا نشوفو العدد" },
    ]);
    expect(splitQuoteBlocks("")).toEqual([]);
  });
});
