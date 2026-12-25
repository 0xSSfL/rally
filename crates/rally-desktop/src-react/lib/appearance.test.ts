import { describe, expect, it } from "vitest";

import {
  ACCENT_CHOICES,
  APPEARANCE_STORAGE_KEY,
  buildAppearanceCss,
  createAppearanceStore,
  DEFAULT_APPEARANCE,
  effectiveThemeMode,
  exportAppearanceJson,
  migrateLegacyAppearance,
  parseAppearance,
  parseAppearanceJson,
  parseCustomCss,
  resolveAppearanceVars,
  resolveMode,
  serializeCustomCss,
  THEME_FAMILIES,
  type AppearanceState,
  type AppearanceStorage,
} from "./appearance";
import { contrastRatio, parseColor, parseThemeImport } from "./themeImport";

function state(patch: Partial<AppearanceState> = {}): AppearanceState {
  return { ...DEFAULT_APPEARANCE, ...patch };
}

function memoryStorage(initial: Record<string, string> = {}): AppearanceStorage & {
  data: Map<string, string>;
} {
  const data = new Map(Object.entries(initial));
  return {
    data,
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => void data.set(key, value),
    removeItem: (key) => void data.delete(key),
  };
}

describe("theme families", () => {
  it("ships Rally plus tinted families, each with a light+dark pairing", () => {
    expect(THEME_FAMILIES.map((family) => family.id)).toEqual([
      "rally",
      "cobalt",
      "sage",
      "violet",
      "sand",
    ]);
    for (const family of THEME_FAMILIES) {
      for (const mode of ["light", "dark"] as const) {
        for (const value of Object.values(family[mode])) {
          expect(parseColor(value), `${family.id}/${mode} ${value}`).not.toBeNull();
        }
        // Main text stays readable on its own canvas in every pairing.
        const ratio = contrastRatio(
          parseColor(family[mode].foreground)!,
          parseColor(family[mode].canvas)!,
        );
        expect(ratio, `${family.id}/${mode}`).toBeGreaterThan(7);
      }
    }
  });

  it("Rally at defaults resolves to the exact Style C tokens", () => {
    const dark = resolveAppearanceVars(state(), "dark");
    expect(dark["--color-canvas"]).toBe("#111113");
    expect(dark["--color-sidebar"]).toBe("#131315");
    expect(dark["--color-accent"]).toBe("#2f6fe4");
    expect(dark["--color-accent-text"]).toBe("#60a5fa");
    expect(dark["--color-active"]).toBe("#1c2a44");
    const light = resolveAppearanceVars(state(), "light");
    expect(light["--color-canvas"]).toBe("#fafafa");
    expect(light["--color-accent"]).toBe("#2563eb");
    expect(light["--color-muted"]).toBe("#666670");
  });

  it("accent choices re-derive active/accent-text/on-accent", () => {
    for (const accent of ACCENT_CHOICES.filter((choice) => choice.id !== "family")) {
      const vars = resolveAppearanceVars(state({ accentId: accent.id }), "dark");
      expect(vars["--color-accent"]).toBe(accent.dark);
      expect(vars["--color-active"]).not.toBe("#1c2a44");
    }
  });

  it("every family/mode/accent clears the 4.5:1 floors on canvas and active", () => {
    const ratio = (vars: Record<string, string>, fg: string, bg: string) =>
      contrastRatio(parseColor(vars[fg]!)!, parseColor(vars[bg]!)!);
    for (const family of THEME_FAMILIES) {
      for (const mode of ["light", "dark"] as const) {
        for (const accent of ACCENT_CHOICES) {
          const vars = resolveAppearanceVars(
            state({ familyId: family.id, accentId: accent.id }),
            mode,
          );
          const where = `${family.id}/${mode}/${accent.id}`;
          expect(ratio(vars, "--color-muted", "--color-active"), `${where} muted/active`)
            .toBeGreaterThanOrEqual(4.5);
          expect(ratio(vars, "--color-onaccent", "--color-accent"), `${where} on-accent/accent`)
            .toBeGreaterThanOrEqual(4.5);
          expect(
            ratio(vars, "--color-accent-text", "--color-canvas"),
            `${where} accent-text/canvas`,
          ).toBeGreaterThanOrEqual(4.5);
          expect(
            ratio(vars, "--color-accent-text", "--color-active"),
            `${where} accent-text/active`,
          ).toBeGreaterThanOrEqual(4.5);
        }
      }
    }
  });
});

describe("mode + migration", () => {
  it("resolves system from the OS scheme, explicit modes ignore it", () => {
    expect(resolveMode(state({ mode: "system" }), true)).toBe("light");
    expect(resolveMode(state({ mode: "system" }), false)).toBe("dark");
    expect(resolveMode(state({ mode: "light" }), false)).toBe("light");
    expect(resolveMode(state({ mode: "dark" }), true)).toBe("dark");
  });

  it("data-theme owner: import base wins, else resolved mode", () => {
    expect(effectiveThemeMode(state({ mode: "dark" }), true, "light")).toBe("light");
    expect(effectiveThemeMode(state({ mode: "light" }), false, "dark")).toBe("dark");
    expect(effectiveThemeMode(state({ mode: "system" }), true, null)).toBe("light");
    expect(effectiveThemeMode(state({ mode: "system" }), false, null)).toBe("dark");
    expect(effectiveThemeMode(state({ mode: "dark" }), true, null)).toBe("dark");
  });

  it("migrates follow-system and the stored theme", () => {
    expect(migrateLegacyAppearance({ followSystemTheme: true, theme: "dark" }).mode).toBe(
      "system",
    );
    expect(migrateLegacyAppearance({ theme: "light" }).mode).toBe("light");
    expect(migrateLegacyAppearance({}).mode).toBe("dark");
    expect(migrateLegacyAppearance({ theme: "bogus" }).mode).toBe("dark");
  });

  it("store seeds from legacy, then persists under rally.appearance.v1", () => {
    const storage = memoryStorage();
    const store = createAppearanceStore(storage, { theme: "light" });
    expect(store.get().mode).toBe("light");
    store.update({ familyId: "sage", contrast: 80 });
    const saved = JSON.parse(storage.data.get(APPEARANCE_STORAGE_KEY)!);
    expect(saved.familyId).toBe("sage");
    expect(saved.contrast).toBe(80);
    // A second store over the same storage reads the saved state back.
    expect(createAppearanceStore(storage).get().familyId).toBe("sage");
  });
});

describe("parseAppearance clamps", () => {
  it("clamps sliders and falls back on unknown ids", () => {
    const parsed = parseAppearance({
      familyId: "nope",
      mode: "sepia",
      accentId: "nope",
      contrast: 999,
      glassOpacity: 0,
      panelAnimationMs: 9999,
    });
    expect(parsed.familyId).toBe("rally");
    expect(parsed.mode).toBe("dark");
    expect(parsed.accentId).toBe("family");
    expect(parsed.contrast).toBe(100);
    expect(parsed.glassOpacity).toBe(40);
    expect(parsed.panelAnimationMs).toBe(400);
    expect(parseAppearance(null)).toEqual(DEFAULT_APPEARANCE);
    expect(parseAppearance({ contrast: "loud" }).contrast).toBe(50);
  });

  it("drops a custom theme with no valid colors and unsafe stored CSS", () => {
    const parsed = parseAppearance({
      customActive: true,
      custom: { name: "X", dark: { canvas: "url(evil)" } },
      customCss: ":root { --color-accent: url(https://example.com/x); }",
    });
    expect(parsed.custom).toBeNull();
    expect(parsed.customActive).toBe(false);
    expect(parsed.customCss).toBe("");
  });
});

describe("contrast + glass sliders", () => {
  it("contrast 50 is identity; 100 strengthens, 0 softens (deterministic)", () => {
    const base = resolveAppearanceVars(state(), "dark");
    const strong = resolveAppearanceVars(state({ contrast: 100 }), "dark");
    const soft = resolveAppearanceVars(state({ contrast: 0 }), "dark");
    const mutedRatio = (vars: Record<string, string>) =>
      contrastRatio(parseColor(vars["--color-muted"]!)!, parseColor(vars["--color-canvas"]!)!);
    expect(mutedRatio(strong)).toBeGreaterThan(mutedRatio(base));
    expect(mutedRatio(soft)).toBeLessThan(mutedRatio(base));
    expect(strong["--color-border"]).not.toBe(base["--color-border"]);
    expect(resolveAppearanceVars(state({ contrast: 100 }), "dark")).toEqual(strong);
  });

  it("glass alphas only the sidebar token; composer/popover surfaces stay solid", () => {
    const vars = resolveAppearanceVars(state({ glassOpacity: 60 }), "dark");
    expect(parseColor(vars["--color-sidebar"]!)!.a).toBeCloseTo(0.6, 2);
    // Card translucency is the .rally-card CSS rule scaling with
    // --glass-opacity; every surface token itself stays opaque.
    for (const token of [
      "--color-canvas",
      "--color-surface",
      "--color-inset",
      "--color-raised",
      "--color-message",
      "--color-active",
      "--color-hover",
      "--color-foreground",
    ]) {
      if (vars[token]) expect(parseColor(vars[token]!)!.a, token).toBe(1);
    }
    const solid = resolveAppearanceVars(state({ glassOpacity: 100 }), "dark");
    expect(solid["--color-surface"]).toBe("#1a1a1d");
  });
});

describe("custom editor theme", () => {
  it("overrides the six tokens and derives dependents for that mode only", () => {
    const custom = state({
      customActive: true,
      custom: {
        name: "Mine",
        dark: { canvas: "#101418", accent: "#ff8800" },
      },
    });
    const dark = resolveAppearanceVars(custom, "dark");
    expect(dark["--color-canvas"]).toBe("#101418");
    expect(dark["--color-background"]).toBe("#101418");
    expect(dark["--color-accent"]).toBe("#ff8800");
    expect(dark["--color-sidebar"]).not.toBe("#131315");
    expect(dark["--color-active"]).not.toBe("#1c2a44");
    // Light has no custom slot: family pairing shows through.
    expect(resolveAppearanceVars(custom, "light")["--color-canvas"]).toBe("#fafafa");
  });
});

describe("parseCustomCss safety", () => {
  it("accepts bare declarations, :root blocks and mode-scoped blocks", () => {
    const result = parseCustomCss(
      [
        "--color-accent: #ff8800;",
        ":root {",
        "  --radius-lg: 14px;",
        '  --font-sans: "Inter Variable", sans-serif;',
        "}",
        'html[data-theme="dark"] { --color-canvas: #000000; }',
      ].join("\n"),
    );
    expect(result.rejected).toEqual([]);
    expect(result.accepted).toBe(4);
    expect(result.vars["--color-accent"]).toBe("#ff8800");
    expect(result.vars["--radius-lg"]).toBe("14px");
    expect(result.scoped.dark["--color-canvas"]).toBe("#000000");
    expect(serializeCustomCss(result)).toContain("--color-accent: #ff8800;");
    expect(parseCustomCss(serializeCustomCss(result)).rejected).toEqual([]);
  });

  it("rejects external resources, selectors, properties and direction tricks", () => {
    const result = parseCustomCss(
      [
        "@import url(https://example.com/x.css);", // 1
        "body { --color-canvas: #000000; }", // 2
        ":root { background: red; }", // 3
        "--color-accent: url(https://example.com/x.png);", // 4
        "--color-accent: expression(alert(1));", // 5
        "--color-accent: javascript:alert(1);", // 6
        "--unknown-token: #ffffff;", // 7
        "--color-accent: #ffffff !important;", // 8
        "--font-sans: url(font.woff2);", // 9
        "--radius-lg: 99px;", // 10
        "--panel-animation-ms: 900ms;", // 11
        "--color-muted: #aabbcc;", // 12 — the one good line
      ].join("\n"),
    );
    expect(result.accepted).toBe(1);
    expect(result.vars).toEqual({ "--color-muted": "#aabbcc" });
    expect(result.rejected.map((entry) => entry.line)).toEqual([
      1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11,
    ]);
    for (const entry of result.rejected) expect(entry.reason.length).toBeGreaterThan(0);
  });

  it("rejects near-transparent colors, var() cycles/self and panel-animation", () => {
    const result = parseCustomCss(
      [
        "--color-foreground: #ffffff00;", // 1 alpha 0
        "--color-surface: rgba(20, 20, 20, 0.4);", // 2 alpha < 0.5
        "--color-accent: var(--color-accent);", // 3 self-reference
        "--color-muted: var(--color-soft);", // 4 cycle with 5
        "--color-soft: var(--color-muted);", // 5
        "--panel-animation-ms: 200ms;", // 6 slider/reduce-motion own it
        "--color-border: #aabbcc99;", // 7 alpha 0.6 — accepted
        "--color-danger: var(--color-warning);", // 8 acyclic — accepted
      ].join("\n"),
    );
    expect(result.accepted).toBe(2);
    expect(result.vars["--color-border"]).toBe("#aabbcc99");
    expect(result.vars["--color-danger"]).toBe("var(--color-warning)");
    expect(result.vars["--color-accent"]).toBeUndefined();
    expect(result.vars["--color-muted"]).toBeUndefined();
    expect(result.rejected.map((entry) => entry.line)).toEqual([1, 2, 3, 4, 5, 6]);
  });

  it("mode-scoped var() cycle is rejected without killing the other mode's value", () => {
    const result = parseCustomCss(
      [
        ":root { --color-muted: #aabbcc; }",
        'html[data-theme="dark"] { --color-muted: var(--color-soft); --color-soft: var(--color-muted); }',
      ].join("\n"),
    );
    expect(result.vars["--color-muted"]).toBe("#aabbcc");
    expect(result.scoped.dark).toEqual({});
    expect(result.rejected).toHaveLength(2);
  });

  it("@media and unknown/nested blocks never leak declarations", () => {
    const result = parseCustomCss(
      [
        "@media (prefers-color-scheme: light) {",
        "  :root { --color-canvas: #ffffff; }",
        "  --color-accent: #ff0000;",
        "}",
        "body {",
        "  :root { --color-surface: #000000; }",
        "  --color-muted: #111111;",
        "}",
        ":root {",
        "  html { --color-border: #222222; }",
        "  --color-danger: #ff0000;",
        "}",
        "--color-success: #00ff00;",
      ].join("\n"),
    );
    // Only the declaration after the nested block (still inside :root)
    // and the final bare one apply.
    expect(result.vars).toEqual({
      "--color-danger": "#ff0000",
      "--color-success": "#00ff00",
    });
    expect(result.accepted).toBe(2);
    expect(result.rejected.map((entry) => entry.line)).toEqual([1, 5, 10]);
  });

  it("custom CSS wins over family/accent/contrast/glass when applied", () => {
    const vars = resolveAppearanceVars(
      state({
        accentId: "rose",
        glassOpacity: 60,
        customCss: ':root { --color-accent: #123456; }\nhtml[data-theme="light"] { --color-accent: #654321; }',
      }),
      "dark",
    );
    expect(vars["--color-accent"]).toBe("#123456");
    expect(
      resolveAppearanceVars(
        state({ customCss: 'html[data-theme="light"] { --color-accent: #654321; }' }),
        "light",
      )["--color-accent"],
    ).toBe("#654321");
  });
});

describe("buildAppearanceCss", () => {
  it("paints both mode blocks plus panel/glass vars; reduce-motion zeroes panels", () => {
    const css = buildAppearanceCss(state({ panelAnimationMs: 260, glassOpacity: 70 }), false);
    expect(css).toContain("--panel-animation-ms:260ms");
    expect(css).toContain("--glass-opacity:0.7");
    expect(css).toContain('html[data-theme="dark"]{color-scheme:dark;');
    expect(css).toContain('html[data-theme="light"]{color-scheme:light;');
    expect(css).toContain("--color-canvas:#111113;");
    expect(css).toContain("--color-canvas:#fafafa;");
    expect(buildAppearanceCss(state({ panelAnimationMs: 260 }), true)).toContain(
      "--panel-animation-ms:0ms",
    );
  });
});

describe("export / import JSON", () => {
  it("appearance envelope round-trips through parseAppearanceJson", () => {
    const original = state({ familyId: "violet", mode: "system", contrast: 72 });
    expect(parseAppearanceJson(exportAppearanceJson(original))).toEqual(original);
    expect(parseAppearanceJson('{"name":"not appearance"}')).toBeNull();
    expect(parseAppearanceJson("not json")).toBeNull();
  });

  it("editor export re-imports through the themeImport contrast/RTL report", () => {
    const vars = resolveAppearanceVars(state({ familyId: "cobalt" }), "dark");
    const exported = JSON.stringify({
      rallyTheme: 1,
      name: "Cobalt",
      base: "dark",
      vars: Object.fromEntries(
        Object.entries(vars).filter(([token]) => token.startsWith("--color-")),
      ),
    });
    const result = parseThemeImport(exported);
    expect(result.ok).toBe(true);
    if (result.ok) {
      expect(result.report.rtlSafe).toBe(true);
      expect(result.report.contrast.length).toBeGreaterThan(0);
    }
  });
});
