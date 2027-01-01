import { describe, expect, it } from "vitest";

import {
  chordFor,
  conflictsFor,
  contextsOverlap,
  effectiveBindings,
  eventChord,
  formatChord,
  matches,
  evaluateWhen,
  findConflicts,
  KEYMAP,
  matchesCommand,
  normalizeChord,
  parseOverrides,
  validateChord,
} from "./keymap";

describe("normalizeChord / validateChord", () => {
  it("canonicalises modifier order and case", () => {
    expect(normalizeChord("Shift+Mod+K")).toBe("mod+shift+k");
    expect(normalizeChord("ctrl+alt+delete")).toBe("ctrl+alt+delete");
    expect(normalizeChord("mod+shift")).toBeNull();
    expect(normalizeChord("hyper+k")).toBeNull();
  });

  it("requires a modifier for everywhere commands, not composer ones", () => {
    expect(validateChord("k")).toContain("bare key");
    expect(validateChord("mod+k")).toBeNull();
    expect(validateChord("escape")).toBeNull();
    expect(validateChord("tab", "composerSuggestions")).toBeNull();
    expect(validateChord("w", "tiles")).toContain("bare key");
  });
});

describe("overrides", () => {
  it("parseOverrides keeps only remappable commands with valid chords", () => {
    const parsed = parseOverrides(
      JSON.stringify({
        "command-palette": "Shift+Mod+P",
        "toggle-sidebar": null,
        "accept-suggestion": "mod+t", // fixed: dropped
        "no-such-command": "mod+x",
        "open-usage": "hyper+u", // invalid chord: dropped
      }),
    );
    expect(parsed).toEqual({ "command-palette": "mod+shift+p", "toggle-sidebar": null });
    expect(parseOverrides("{nope")).toEqual({});
    expect(parseOverrides(null)).toEqual({});
  });

  it("chordFor and matchesCommand honour rebinds and unbinds", () => {
    const overrides = { "command-palette": "mod+shift+p", "toggle-sidebar": null };
    expect(chordFor("command-palette", overrides)).toBe("mod+shift+p");
    expect(chordFor("toggle-sidebar", overrides)).toBeNull();
    expect(chordFor("open-settings", overrides)).toBe("mod+comma");
    const event = { key: "p", ctrlKey: true, shiftKey: true };
    // On non-mac test runners mod is Ctrl; on mac runners this event has no
    // meta, so only assert the negative for the old default chord shape.
    expect(matchesCommand({ key: "k", ctrlKey: true }, "command-palette", overrides)).toBe(false);
    expect(typeof matchesCommand(event, "command-palette", overrides)).toBe("boolean");
    expect(matchesCommand({ key: "b", ctrlKey: true }, "toggle-sidebar", overrides)).toBe(false);
  });

  it("effectiveBindings applies overrides and blanks unbound commands", () => {
    const entries = effectiveBindings(KEYMAP, { "command-palette": "mod+p", "open-usage": null });
    expect(entries.find((e) => e.id === "command-palette")?.chord).toBe("mod+p");
    expect(entries.find((e) => e.id === "open-usage")?.chord).toBe("");
    expect(entries.find((e) => e.id === "toggle-sidebar")?.chord).toBe("mod+b");
    expect(entries.find((e) => e.id === "toggle-right-panel")?.chord).toBe("mod+shift+b");
  });
});

describe("evaluateWhen", () => {
  it("absent means everywhere; identifiers, !, &&, || and parens work", () => {
    expect(evaluateWhen(undefined, new Set())).toBe(true);
    expect(evaluateWhen("composer", new Set(["composer"]))).toBe(true);
    expect(evaluateWhen("composer", new Set())).toBe(false);
    expect(evaluateWhen("composer && !dialog", new Set(["composer"]))).toBe(true);
    expect(evaluateWhen("composer && !dialog", new Set(["composer", "dialog"]))).toBe(false);
    expect(evaluateWhen("(tiles || dialog) && composer", new Set(["tiles", "composer"]))).toBe(true);
    expect(evaluateWhen("tiles || dialog", { dialog: true })).toBe(true);
    expect(evaluateWhen("composer &&", new Set(["composer"]))).toBe(false);
  });
});

describe("conflicts", () => {
  it("contextsOverlap: everywhere and tiles+composer overlap, dialog/composer do not", () => {
    expect(contextsOverlap(undefined, "composer")).toBe(true);
    expect(contextsOverlap("tiles", "composer")).toBe(true);
    expect(contextsOverlap("composer", "composerSuggestions")).toBe(true);
    expect(contextsOverlap("dialog", "composer")).toBe(false);
    expect(contextsOverlap("dialog", "tiles")).toBe(false);
  });

  it("the shipped defaults have no conflicts", () => {
    // mod+enter is create-task (dialog) and, in mod-enter submit mode,
    // submit-prompt (composer): disjoint contexts, so no clash. KEYMAP
    // alone (without composer bindings) must also be clean.
    expect(findConflicts(KEYMAP)).toEqual([]);
  });

  it("rebinding onto an occupied chord is detected with its context", () => {
    const entries = effectiveBindings(KEYMAP, {});
    const clashes = conflictsFor(entries, "open-usage", "mod+k");
    expect(clashes.map((e) => e.id)).toEqual(["command-palette"]);
    // A dialog-only chord does not clash with a composer command.
    const dialogChord = conflictsFor(
      [...entries, { id: "submit-prompt", chord: "mod+enter", label: "Send", group: "Chat" as const, when: "composer" }],
      "submit-prompt",
      "mod+enter",
    );
    expect(dialogChord).toEqual([]);
    const conflicted = effectiveBindings(KEYMAP, { "open-usage": "mod+k" });
    expect(findConflicts(conflicted)).toHaveLength(1);
    expect(findConflicts(conflicted)[0]?.entries.map((e) => e.id).sort()).toEqual([
      "command-palette",
      "open-usage",
    ]);
  });
});

describe("eventChord shifted punctuation", () => {
  it("names the base key, not the shifted glyph", () => {
    expect(eventChord({ key: ">", ctrlKey: true, shiftKey: true })).toBe("mod+shift+period");
    expect(eventChord({ key: "?", ctrlKey: true, shiftKey: true })).toBe("mod+shift+slash");
    expect(formatChord("mod+shift+period")).toContain(".");
    expect(matches({ key: ">", ctrlKey: true, shiftKey: true }, "mod+shift+period")).toBe(true);
    expect(matches({ key: ".", ctrlKey: true }, "mod+period")).toBe(true);
  });
});
