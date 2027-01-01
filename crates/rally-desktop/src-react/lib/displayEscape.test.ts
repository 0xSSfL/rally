import { describe, expect, it } from "vitest";
import { escapeDisplayText, safeDisplayText } from "./displayEscape";

describe("escapeDisplayText", () => {
  it("renders terminal escapes and C0/C1 controls as visible notation", () => {
    expect(escapeDisplayText("rm x \u001b[2K\u001b[1A safe")).toBe(
      "rm x \\x1b[2K\\x1b[1A safe",
    );
    expect(escapeDisplayText("a\tb\nc\rd")).toBe("a\\tb\\nc\\rd");
    expect(escapeDisplayText("bell\u0007 nel\u0085 del\u007f")).toBe(
      "bell\\x07 nel\\x85 del\\x7f",
    );
  });

  it("renders bidi overrides/isolates and zero-width/BOM visibly", () => {
    expect(escapeDisplayText("echo ok\u202egnp.exe\u202c")).toBe(
      "echo ok\\u{202E}gnp.exe\\u{202C}",
    );
    expect(escapeDisplayText("https://x/\u2066evil\u2069")).toBe(
      "https://x/\\u{2066}evil\\u{2069}",
    );
    expect(escapeDisplayText("report\u200b.txt\ufeff")).toBe(
      "report\\u{200B}.txt\\u{FEFF}",
    );
    expect(escapeDisplayText("a\u200eb\u200fc\u061cd")).toBe(
      "a\\u{200E}b\\u{200F}c\\u{061C}d",
    );
  });

  it("leaves ZWNJ/ZWJ legitimate text unchanged, still escapes neighbours", () => {
    // Persian word with U+200C ZWNJ, woman-technologist emoji with U+200D ZWJ.
    for (const text of ["echo می\u200cخواهم", "echo 👩\u200d💻 done"]) {
      expect(escapeDisplayText(text)).toBe(text);
    }
    expect(escapeDisplayText("a\u200bb\u200ec\u200fd")).toBe(
      "a\\u{200B}b\\u{200E}c\\u{200F}d",
    );
  });

  it("renders tag and other invisible format characters visibly", () => {
    expect(escapeDisplayText("x\u{e0001}\u{e0061}\u{e007f}y")).toBe(
      "x\\u{E0001}\\u{E0061}\\u{E007F}y",
    );
    expect(
      escapeDisplayText("a\u00adb\u034fc\u180ed\u206ae\u206ff\ufff9g\ufffbh"),
    ).toBe("a\\xadb\\u{034F}c\\u{180E}d\\u{206A}e\\u{206F}f\\u{FFF9}g\\u{FFFB}h");
    // Variation selector (emoji presentation) is left alone.
    expect(escapeDisplayText("echo ❤️")).toBe("echo ❤️");
  });

  it("leaves ordinary text, Arabic and emoji unchanged", () => {
    for (const text of [
      "git status --short",
      "echo مرحبا بالعالم",
      "echo 🚀 done",
      "/home/user/project/src/app.ts",
      "",
    ]) {
      expect(escapeDisplayText(text)).toBe(text);
    }
  });
});

describe("safeDisplayText", () => {
  it("masks secrets and escapes, without unmasking", () => {
    const out = safeDisplayText("API_KEY=hunter2secretvalue \u001b[31mred\u202e");
    expect(out).not.toContain("hunter2secretvalue");
    expect(out).toContain("••••");
    expect(out).toContain("\\x1b[31m");
    expect(out).toContain("\\u{202E}");
    // No raw control/bidi character survives.
    expect(out).not.toMatch(/[\u0000-\u001f\u202a-\u202e]/);
  });

  it("masks secrets evaded by unsafe chars inside the key name", () => {
    for (const text of [
      "API\u202e_KEY=hunter2secretvalue",
      "pass\u200bword=hunter2secretvalue",
      "rm x \u001b[2K API\u202e_KEY=hunter2secretvalue",
    ]) {
      const out = safeDisplayText(text);
      expect(out).not.toContain("hunter2secretvalue");
      expect(out).toContain("••••");
    }
    // Notation outside the secret is preserved.
    expect(safeDisplayText("rm x \u001b[2K API\u202e_KEY=hunter2secretvalue")).toContain("\\x1b[2K");
  });

  it("still masks a secret followed by control characters", () => {
    const out = safeDisplayText("password: hunter2secret\u0007\nnext");
    expect(out).not.toContain("hunter2secret");
    // The BEL was part of the masked value; the newline shows escaped.
    expect(out).not.toContain("\u0007");
    expect(out).toContain("\\n");
  });
});
