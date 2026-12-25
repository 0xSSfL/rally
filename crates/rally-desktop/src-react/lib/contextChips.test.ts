import { describe, expect, it } from "vitest";

import {
  boundExcerpt,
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
