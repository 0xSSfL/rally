import { describe, expect, it } from "vitest";

import {
  addContextChips,
  boundExcerpt,
  buildSelectionChip,
  buildBrowserElementChip,
  buildTerminalChip,
  dispatchContextChip,
  drainPendingContextChips,
  extractElementText,
  formatChipsForPrompt,
  parsePendingChips,
  redactChipUrl,
  selectorForElement,
  type ChipStorage,
  type ElementLike,
  type NodeLike,
} from "./contextChips";

function memoryStorage(): ChipStorage & { map: Map<string, string> } {
  const map = new Map<string, string>();
  return {
    map,
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => void map.set(key, value),
    removeItem: (key) => void map.delete(key),
  };
}

describe("buildBrowserElementChip", () => {
  it("labels page content untrusted and bounds the text", () => {
    const chip = buildBrowserElementChip({
      url: "https://example.com/page",
      title: "Example",
      selector: "main > h1.title",
      tag: "H1",
      text: "x".repeat(5_000),
    });
    expect(chip.kind).toBe("browser-element");
    expect(chip.label).toContain("example.com");
    expect(chip.detail).toContain("untrusted page content");
    expect(chip.detail).toContain("Selector: main > h1.title");
    expect(chip.detail.length).toBeLessThan(1_400);
  });

  it("strips URL credentials and credential-like query params", () => {
    expect(redactChipUrl("https://user:pw@example.com/a?token=abc&q=hi")).toBe(
      "https://example.com/a?token=%E2%80%A6&q=hi",
    );
    expect(redactChipUrl("not a url")).toBe("not a url");
  });
});

describe("buildTerminalChip / boundExcerpt", () => {
  it("returns null for blank output", () => {
    expect(buildTerminalChip("  \n\n", "visible")).toBeNull();
  });

  it("keeps the tail, marks truncation and escapes fences", () => {
    const lines = Array.from({ length: 200 }, (_, i) => `line ${i}`);
    lines.push("```");
    const chip = buildTerminalChip(lines.join("\n"), "selection");
    expect(chip?.detail).toContain("[earlier output omitted]");
    expect(chip?.detail).toContain("line 199");
    expect(chip?.detail).not.toContain("line 0\n");
    expect(chip?.detail).toContain("`` `");
    expect(chip?.label).toContain("Terminal");
  });

  it("bounds by characters from the end", () => {
    const excerpt = boundExcerpt("a".repeat(10_000), 100, 80);
    expect(excerpt.length).toBeLessThan(140);
    expect(excerpt.startsWith("[earlier output omitted]")).toBe(true);
  });
});

describe("selectorForElement / extractElementText", () => {
  const el = (partial: Partial<ElementLike>): ElementLike => ({
    tagName: "DIV",
    getAttribute: () => null,
    ...partial,
  });

  it("prefers an id and stops there", () => {
    const parent = el({ tagName: "MAIN" });
    const child = el({ tagName: "H1", id: "hero", parentElement: parent });
    expect(selectorForElement(child)).toBe("h1#hero");
  });

  it("builds a class path with nth-of-type among same-tag siblings", () => {
    const body = el({ tagName: "BODY" });
    const first = el({ tagName: "P", parentElement: body });
    const second = el({
      tagName: "P",
      parentElement: body,
      previousElementSibling: first,
      getAttribute: (name) => (name === "class" ? "note big extra" : null),
    });
    expect(selectorForElement(second)).toBe("body > p.note.big:nth-of-type(2)");
  });

  it("excludes script/style and form-control subtrees (values never attach)", () => {
    const text = (value: string): NodeLike => ({ nodeType: 3, textContent: value });
    const node = (tagName: string, childNodes: NodeLike[]): NodeLike => ({
      nodeType: 1,
      tagName,
      childNodes,
    });
    const root = node("DIV", [
      text("Hello"),
      node("SCRIPT", [text("alert(1)")]),
      node("STYLE", [text(".x{}")]),
      node("INPUT", [text("hunter2")]),
      node("TEXTAREA", [text("secret draft")]),
      node("SPAN", [text("world")]),
    ]);
    expect(extractElementText(root)).toBe("Hello world");
  });
});

describe("pending chip bridge", () => {
  it("dispatch stores, drain takes once and clears", () => {
    const storage = memoryStorage();
    const chip = buildTerminalChip("boom", "visible");
    expect(chip).not.toBeNull();
    expect(dispatchContextChip(chip!, storage, null)).toBe(true);
    expect(drainPendingContextChips(storage)).toHaveLength(1);
    expect(drainPendingContextChips(storage)).toHaveLength(0);
  });

  it("rejects malformed pending entries", () => {
    expect(parsePendingChips("not json")).toEqual([]);
    expect(parsePendingChips(JSON.stringify([{ kind: "nope" }, 42]))).toEqual([]);
  });

  it("formats chips for the prompt", () => {
    const chip = buildTerminalChip("boom", "visible")!;
    expect(formatChipsForPrompt([chip])).toContain("```terminal\nboom\n```");
    expect(formatChipsForPrompt([])).toBe("");
  });
});

describe("buildSelectionChip / addContextChips", () => {
  it("carries a readable snippet and blockquote payload, markers stripped on the card", () => {
    const chip = buildSelectionChip(
      "Pulled. Local `main` is at `origin/main`:\n\n- **`1f6c904`** — merge\n- Working tree clean",
    );
    expect(chip?.kind).toBe("selection");
    expect(chip?.snippet).toContain("Pulled. Local main is at origin/main:");
    expect(chip?.snippet).toContain("- 1f6c904 — merge");
    expect(chip?.snippet).not.toContain("**");
    expect(chip?.snippet).not.toContain("`");
    expect(chip?.detail).toContain("> Pulled. Local `main`");
    expect(chip?.detail).toContain(">\n> - **`1f6c904`**");
  });

  it("keeps Arabic snippet intact and returns null for blank text", () => {
    const arabic = "ولكن عندك الحق: Dot هي المسؤولة على Sky";
    expect(buildSelectionChip(arabic)?.snippet).toBe(arabic);
    expect(buildSelectionChip("  \n ")).toBeNull();
  });

  it("preformatted comment payloads are not blockquoted again", () => {
    const chip = buildSelectionChip("Comment on `a.ts`:\n\nMy comment:\nfix it", {
      preformatted: true,
    });
    expect(chip?.detail.startsWith(">")).toBe(false);
    expect(chip?.detail).toContain("My comment:");
  });

  it("dedupes an identical quote and keeps distinct selections numbered by order", () => {
    const first = buildSelectionChip("first selection")!;
    const again = buildSelectionChip("first selection")!;
    const second = buildSelectionChip("second selection")!;
    const chips = addContextChips(addContextChips([], [first]), [again, second]);
    expect(chips.map((chip) => chip.snippet)).toEqual([
      "first selection",
      "second selection",
    ]);
  });

  it("round-trips a selection chip through the pending bridge", () => {
    const storage = memoryStorage();
    const chip = buildSelectionChip("quoted words")!;
    dispatchContextChip(chip, storage, null);
    const drained = drainPendingContextChips(storage);
    expect(drained[0]?.kind).toBe("selection");
    expect(drained[0]?.snippet).toBe("quoted words");
  });
});

describe("selection chip truncation and comment source", () => {
  it("marks payload and card truncation honestly instead of silent amputation", () => {
    const chip = buildSelectionChip("word ".repeat(2_000))!;
    expect(chip.detail).toContain("_(quote truncated)_");
    expect(chip.snippet?.endsWith("…")).toBe(true);
  });

  it("comment chips lead with the user's comment and label the payload", () => {
    const chip = buildSelectionChip(
      "Comment on `a.ts` (line 3):\n\n```diff\n+__init__()\n```\n\nMy comment:\nfix __init__ please",
      { preformatted: true, source: "comment" },
    )!;
    expect(chip.source).toBe("comment");
    expect(chip.snippet).toBe("fix __init__ please");
    expect(formatChipsForPrompt([chip])).toContain("[Comment]\nComment on");
  });

  it("labels multiple selections in the payload, single stays bare", () => {
    const a = buildSelectionChip("alpha")!;
    const b = buildSelectionChip("beta")!;
    expect(formatChipsForPrompt([a, b])).toBe("[Selection 1]\n> alpha\n\n[Selection 2]\n> beta");
    expect(formatChipsForPrompt([a])).toBe("> alpha");
  });
});
