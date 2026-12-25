import { describe, expect, it } from "vitest";

import {
  contrastRatio,
  exportImportedTheme,
  parseColor,
  parseThemeImport,
  stripJsonc,
} from "./themeImport";

const VSCODE_DARK = JSON.stringify({
  name: "Midnight Test",
  type: "dark",
  colors: {
    "editor.background": "#101418",
    "editor.foreground": "#e8eef4",
    "sideBar.background": "#0b0e11",
    "sideBar.foreground": "#c9d4de",
    "editorWidget.background": "#161c22",
    "input.background": "#1b232c",
    "descriptionForeground": "#8fa3b3",
    "panel.border": "#232d36",
    "button.background": "#2f7fd0",
    "button.foreground": "#ffffff",
    "list.hoverBackground": "#182029",
    "list.activeSelectionBackground": "#1e3a52",
    "errorForeground": "#ff6b6b",
    "editorWarning.foreground": "#ffb454",
    "charts.green": "#4cc38a",
    "terminal.ansiMagenta": "#c792ea",
  },
  tokenColors: [{ scope: "comment", settings: { foreground: "#5a6b7a" } }],
});

describe("parseColor", () => {
  it("parses hex, rgb and hsl forms VS Code themes use", () => {
    expect(parseColor("#fff")).toEqual({ r: 255, g: 255, b: 255, a: 1 });
    expect(parseColor("#10141880")?.a).toBeCloseTo(0.5, 1);
    expect(parseColor("rgb(16, 20, 24)")).toEqual({ r: 16, g: 20, b: 24, a: 1 });
    expect(parseColor("rgba(255 255 255 / 50%)")?.a).toBe(0.5);
    expect(parseColor("hsl(0, 100%, 50%)")).toEqual({ r: 255, g: 0, b: 0, a: 1 });
    expect(parseColor("not-a-color")).toBeNull();
    expect(parseColor("url(https://example.com/x.png)")).toBeNull();
  });
});

describe("contrastRatio", () => {
  it("is 21 for black on white and 1 for identical colors", () => {
    const black = parseColor("#000")!;
    const white = parseColor("#fff")!;
    expect(contrastRatio(black, white)).toBeCloseTo(21, 0);
    expect(contrastRatio(white, white)).toBeCloseTo(1, 5);
  });
});

describe("stripJsonc", () => {
  it("removes comments and trailing commas but keeps strings intact", () => {
    const text = '{ // note\n "name": "a // b", /* block */ "colors": {}, }';
    expect(JSON.parse(stripJsonc(text))).toEqual({ name: "a // b", colors: {} });
  });
});

describe("parseThemeImport", () => {
  it("maps VS Code colors onto rally tokens with a contrast report", () => {
    const result = parseThemeImport(VSCODE_DARK);
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    const { report } = result;
    expect(report.theme.name).toBe("Midnight Test");
    expect(report.theme.base).toBe("dark");
    expect(report.theme.vars["--color-canvas"]).toBe("#101418");
    expect(report.theme.vars["--color-sidebar"]).toBe("#0b0e11");
    expect(report.theme.vars["--color-accent"]).toBe("#2f7fd0");
    expect(report.theme.vars["--color-sidebar-row-active"]).toBe("#1e3a52");
    // Accent-as-text is derived to pass small-text contrast on the canvas.
    const accentText = report.contrast.find((c) => c.label.startsWith("Accent links"));
    expect(accentText?.pass).toBe(true);
    expect(report.ignoredTokenColors).toBe(1);
    expect(report.rtlSafe).toBe(true);
    const rtl = report.contrast.find((c) => c.label.includes("RTL"));
    expect(rtl?.pass).toBe(true);
  });

  it("infers a light base from a bright background", () => {
    const result = parseThemeImport(
      JSON.stringify({
        colors: { "editor.background": "#fafafa", "editor.foreground": "#1a1a1a" },
      }),
    );
    expect(result.ok && result.report.theme.base).toBe("light");
    // Sparse themes still get every surface token filled.
    if (result.ok) {
      expect(result.report.theme.vars["--color-surface"]).toBeTruthy();
      expect(result.report.theme.vars["--color-muted"]).toBeTruthy();
      expect(result.report.theme.vars["--color-onaccent"]).toBeTruthy();
    }
  });

  it("rejects external resources anywhere in the file", () => {
    const result = parseThemeImport(
      JSON.stringify({
        colors: {
          "editor.background": "#101418",
          "editor.foreground": "#e8eef4",
          "editor.backgroundImage": "url(https://example.com/bg.png)",
        },
      }),
    );
    expect(result.ok).toBe(false);
    if (!result.ok) expect(result.errors.join(" ")).toContain("external resource");
  });

  it("rejects direction overrides so RTL layout cannot be flipped", () => {
    const result = parseThemeImport(
      JSON.stringify({
        colors: { "editor.background": "#101418", "editor.foreground": "#e8eef4" },
        direction: "ltr",
      }),
    );
    // "direction" as a key is refused even though colors are fine.
    expect(result.ok).toBe(false);
  });

  it("refuses unreadable main text but only warns on weaker pairs", () => {
    const unreadable = parseThemeImport(
      JSON.stringify({
        colors: { "editor.background": "#777777", "editor.foreground": "#888888" },
      }),
    );
    expect(unreadable.ok).toBe(false);
    const weakMuted = parseThemeImport(
      JSON.stringify({
        colors: {
          "editor.background": "#101418",
          "editor.foreground": "#e8eef4",
          descriptionForeground: "#3a4652",
        },
      }),
    );
    expect(weakMuted.ok).toBe(true);
    if (weakMuted.ok) {
      expect(weakMuted.report.warnings.some((w) => w.includes("Muted text"))).toBe(true);
    }
  });

  it("requires editor background/foreground and valid JSON", () => {
    expect(parseThemeImport("{nope").ok).toBe(false);
    expect(parseThemeImport('{"colors":{"button.background":"#fff"}}').ok).toBe(false);
    expect(parseThemeImport('{"name":"x"}').ok).toBe(false);
  });

  it("round-trips a rally export", () => {
    const first = parseThemeImport(VSCODE_DARK);
    expect(first.ok).toBe(true);
    if (!first.ok) return;
    const exported = exportImportedTheme(first.report.theme);
    const second = parseThemeImport(exported);
    expect(second.ok).toBe(true);
    if (second.ok) expect(second.report.theme.vars).toEqual(first.report.theme.vars);
  });
});
