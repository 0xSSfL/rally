/**
 * VS Code theme import (user-chosen only — rally's own palettes in
 * index.css are never edited by this). A theme file's `colors` map is
 * translated onto rally's existing `--color-*` tokens and applied as
 * inline custom properties on <html>, over whichever base palette
 * (dark/light) the theme declares. Reset removes the inline properties
 * and the stored import, returning exactly to the built-in design.
 *
 * Safety rules, enforced at parse time:
 * - Colors only. Token colors (syntax highlighting) are counted and
 *   ignored; nothing else in the file is interpreted.
 * - No external resources: any value mentioning url(, http:, data:,
 *   @import or similar is rejected outright, so a theme can never make
 *   rally fetch anything.
 * - Contrast is measured (WCAG relative luminance) for the pairs the UI
 *   actually renders, including the Arabic/RTL text pair, and reported
 *   before applying. A theme whose main text is unreadable on its own
 *   background (< 3:1) is refused; weaker pairs warn.
 * - Direction is never imported: no direction/unicode-bidi values are
 *   accepted, so RTL layout cannot be flipped by a theme file. The
 *   settings card shows a live Arabic sample so the user sees the result.
 */

export interface ImportedTheme {
  name: string;
  base: "dark" | "light";
  /** Rally CSS custom properties, e.g. { "--color-canvas": "#101418" }. */
  vars: Record<string, string>;
}

export interface ContrastCheck {
  label: string;
  ratio: number;
  required: number;
  pass: boolean;
}

export interface ThemeImportReport {
  theme: ImportedTheme;
  /** VS Code color keys that mapped onto a rally token. */
  mappedKeys: string[];
  /** VS Code color keys with no rally equivalent (ignored). */
  ignoredKeys: number;
  /** Syntax tokenColors entries (ignored — rally has no editor surface). */
  ignoredTokenColors: number;
  contrast: ContrastCheck[];
  warnings: string[];
  /** True when nothing in the file could affect text direction. */
  rtlSafe: boolean;
}

export type ThemeImportResult =
  | { ok: true; report: ThemeImportReport }
  | { ok: false; errors: string[] };

export const IMPORTED_THEME_STORAGE_KEY = "rally.importedTheme.v1";
export const IMPORTED_THEME_EVENT = "rally:imported-theme-changed";

// ---------------------------------------------------------------------------
// Color parsing (hex / rgb / hsl — the forms VS Code themes use)
// ---------------------------------------------------------------------------

export interface Rgba {
  r: number;
  g: number;
  b: number;
  a: number;
}

export function parseColor(value: string): Rgba | null {
  const text = value.trim().toLowerCase();
  const hex = /^#([0-9a-f]{3,8})$/.exec(text);
  if (hex) {
    const digits = hex[1]!;
    if (digits.length === 3 || digits.length === 4) {
      const [r, g, b, a] = [...digits].map((digit) => parseInt(digit + digit, 16));
      return { r: r!, g: g!, b: b!, a: digits.length === 4 ? a! / 255 : 1 };
    }
    if (digits.length === 6 || digits.length === 8) {
      return {
        r: parseInt(digits.slice(0, 2), 16),
        g: parseInt(digits.slice(2, 4), 16),
        b: parseInt(digits.slice(4, 6), 16),
        a: digits.length === 8 ? parseInt(digits.slice(6, 8), 16) / 255 : 1,
      };
    }
    return null;
  }
  const rgb = /^rgba?\(\s*([\d.]+%?)[\s,]+([\d.]+%?)[\s,]+([\d.]+%?)(?:[\s,/]+([\d.]+%?))?\s*\)$/.exec(text);
  if (rgb) {
    const channel = (part: string) =>
      part.endsWith("%") ? (parseFloat(part) / 100) * 255 : parseFloat(part);
    const alpha = rgb[4]
      ? rgb[4].endsWith("%")
        ? parseFloat(rgb[4]) / 100
        : parseFloat(rgb[4])
      : 1;
    const color = { r: channel(rgb[1]!), g: channel(rgb[2]!), b: channel(rgb[3]!), a: alpha };
    return validColor(color) ? color : null;
  }
  const hsl = /^hsla?\(\s*([\d.]+)(?:deg)?[\s,]+([\d.]+)%[\s,]+([\d.]+)%(?:[\s,/]+([\d.]+%?))?\s*\)$/.exec(text);
  if (hsl) {
    const h = ((parseFloat(hsl[1]!) % 360) + 360) % 360;
    const s = parseFloat(hsl[2]!) / 100;
    const l = parseFloat(hsl[3]!) / 100;
    const alpha = hsl[4]
      ? hsl[4].endsWith("%")
        ? parseFloat(hsl[4]) / 100
        : parseFloat(hsl[4])
      : 1;
    const c = (1 - Math.abs(2 * l - 1)) * s;
    const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
    const m = l - c / 2;
    const [r, g, b] =
      h < 60 ? [c, x, 0] : h < 120 ? [x, c, 0] : h < 180 ? [0, c, x]
      : h < 240 ? [0, x, c] : h < 300 ? [x, 0, c] : [c, 0, x];
    const color = { r: (r! + m) * 255, g: (g! + m) * 255, b: (b! + m) * 255, a: alpha };
    return validColor(color) ? color : null;
  }
  return null;
}

function validColor(color: Rgba): boolean {
  return [color.r, color.g, color.b].every((v) => Number.isFinite(v) && v >= 0 && v <= 255)
    && Number.isFinite(color.a) && color.a >= 0 && color.a <= 1;
}

export function toHex(color: Rgba): string {
  const part = (v: number) =>
    Math.round(Math.max(0, Math.min(255, v))).toString(16).padStart(2, "0");
  const base = `#${part(color.r)}${part(color.g)}${part(color.b)}`;
  return color.a >= 1 ? base : `${base}${part(color.a * 255)}`;
}

/** Composite a possibly-translucent color over an opaque backdrop. */
export function compositeOver(color: Rgba, backdrop: Rgba): Rgba {
  const a = color.a;
  return {
    r: color.r * a + backdrop.r * (1 - a),
    g: color.g * a + backdrop.g * (1 - a),
    b: color.b * a + backdrop.b * (1 - a),
    a: 1,
  };
}

function luminance(color: Rgba): number {
  const channel = (v: number) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b);
}

/** WCAG contrast ratio (1–21); translucent foregrounds composite first. */
export function contrastRatio(foreground: Rgba, background: Rgba): number {
  const fg = foreground.a < 1 ? compositeOver(foreground, background) : foreground;
  const [hi, lo] = [luminance(fg), luminance(background)].sort((a, b) => b - a);
  return (hi! + 0.05) / (lo! + 0.05);
}

function mix(a: Rgba, b: Rgba, amount: number): Rgba {
  return {
    r: a.r + (b.r - a.r) * amount,
    g: a.g + (b.g - a.g) * amount,
    b: a.b + (b.b - a.b) * amount,
    a: 1,
  };
}

/**
 * Accent-as-text: rally keeps a separate token because a fill accent often
 * fails small-text contrast on the canvas. Nudge the accent toward the
 * foreground until it passes 4.5:1 (or give up at the foreground itself).
 */
export function deriveAccentText(accent: Rgba, canvas: Rgba, foreground: Rgba): Rgba {
  let candidate = compositeOver(accent, canvas);
  for (let step = 0; step <= 10; step += 1) {
    if (contrastRatio(candidate, canvas) >= 4.5) return candidate;
    candidate = mix(candidate, foreground, 0.18);
  }
  return candidate;
}

// ---------------------------------------------------------------------------
// VS Code → rally token mapping (first present key wins per token)
// ---------------------------------------------------------------------------

const TOKEN_SOURCES: ReadonlyArray<readonly [string, readonly string[]]> = [
  ["--color-canvas", ["editor.background", "window.activeBackground"]],
  ["--color-background", ["editor.background"]],
  ["--color-sidebar", ["sideBar.background", "activityBar.background"]],
  ["--color-surface", ["editorWidget.background", "panel.background", "sideBarSectionHeader.background"]],
  ["--color-raised", ["input.background", "dropdown.background", "list.hoverBackground"]],
  ["--color-input", ["input.background", "dropdown.background"]],
  ["--color-message", ["textBlockQuote.background", "editor.inactiveSelectionBackground", "editorWidget.background"]],
  ["--color-foreground", ["editor.foreground", "foreground"]],
  ["--color-sidebar-foreground", ["sideBar.foreground", "editor.foreground", "foreground"]],
  ["--color-muted", ["descriptionForeground", "editorLineNumber.foreground", "sideBarTitle.foreground"]],
  ["--color-muted-foreground", ["descriptionForeground", "editorLineNumber.foreground"]],
  ["--color-sidebar-muted-foreground", ["sideBarTitle.foreground", "descriptionForeground"]],
  ["--color-border", ["panel.border", "editorWidget.border", "sideBar.border", "contrastBorder"]],
  ["--color-sidebar-border", ["sideBar.border", "panel.border"]],
  ["--color-sidebar-control-surface", ["sideBarSectionHeader.background", "activityBar.background", "input.background"]],
  ["--color-sidebar-row-hover", ["list.hoverBackground", "list.inactiveSelectionBackground"]],
  ["--color-sidebar-row-active", ["list.activeSelectionBackground", "list.focusBackground"]],
  ["--color-accent", ["button.background", "focusBorder", "textLink.foreground", "activityBarBadge.background"]],
  ["--color-primary", ["button.background", "focusBorder", "textLink.foreground"]],
  ["--color-message-action", ["button.background", "textLink.foreground", "focusBorder"]],
  ["--color-message-action-hover", ["button.hoverBackground", "textLink.activeForeground"]],
  ["--color-onaccent", ["button.foreground", "activityBarBadge.foreground"]],
  ["--color-message-action-foreground", ["button.foreground"]],
  ["--color-danger", ["errorForeground", "editorError.foreground", "list.errorForeground"]],
  ["--color-warning", ["editorWarning.foreground", "list.warningForeground"]],
  ["--color-success", ["charts.green", "gitDecoration.addedResourceForeground", "terminal.ansiGreen"]],
];

/** Every rally token an import may set (also the export/reset allowlist). */
export const IMPORTABLE_TOKENS: readonly string[] = [
  ...TOKEN_SOURCES.map(([token]) => token),
  "--color-accent-text",
];

const EXTERNAL_RESOURCE = /url\s*\(|https?:|data:|@import|expression\s*\(|javascript:|-moz-binding/i;
const DIRECTION_VALUE = /direction|unicode-bidi|writing-mode/i;

/** Strip // and block comments plus trailing commas (VS Code themes are JSONC). */
export function stripJsonc(text: string): string {
  let out = "";
  let inString = false;
  let escaped = false;
  for (let i = 0; i < text.length; i += 1) {
    const char = text[i]!;
    const next = text[i + 1] ?? "";
    if (inString) {
      out += char;
      if (escaped) escaped = false;
      else if (char === "\\") escaped = true;
      else if (char === '"') inString = false;
      continue;
    }
    if (char === '"') {
      inString = true;
      out += char;
    } else if (char === "/" && next === "/") {
      while (i < text.length && text[i] !== "\n") i += 1;
      out += "\n";
    } else if (char === "/" && next === "*") {
      i += 2;
      while (i < text.length && !(text[i] === "*" && text[i + 1] === "/")) i += 1;
      i += 1;
    } else {
      out += char;
    }
  }
  return out.replace(/,\s*([}\]])/g, "$1");
}

function scanForExternal(value: unknown, path: string, errors: string[]): void {
  if (typeof value === "string") {
    if (EXTERNAL_RESOURCE.test(value)) {
      errors.push(`${path} references an external resource, which rally never loads from a theme.`);
    }
    if (DIRECTION_VALUE.test(value)) {
      errors.push(`${path} tries to set text direction; themes cannot change RTL layout.`);
    }
  } else if (Array.isArray(value)) {
    value.forEach((entry, index) => scanForExternal(entry, `${path}[${index}]`, errors));
  } else if (value && typeof value === "object") {
    for (const [key, entry] of Object.entries(value)) {
      if (DIRECTION_VALUE.test(key)) {
        errors.push(`${path}.${key} tries to set text direction; themes cannot change RTL layout.`);
      }
      scanForExternal(entry, `${path}.${key}`, errors);
    }
  }
}

function contrastReport(vars: Record<string, string>): ContrastCheck[] {
  const color = (token: string) => {
    const value = vars[token];
    return value ? parseColor(value) : null;
  };
  const pairs: Array<[string, string, string, number]> = [
    ["Main text on background", "--color-foreground", "--color-canvas", 4.5],
    ["Arabic / RTL text on background", "--color-foreground", "--color-canvas", 4.5],
    ["Muted text on background", "--color-muted", "--color-canvas", 4.5],
    ["Sidebar text on sidebar", "--color-sidebar-foreground", "--color-sidebar", 4.5],
    ["Button text on accent", "--color-onaccent", "--color-accent", 4.5],
    ["Accent links on background", "--color-accent-text", "--color-canvas", 4.5],
    ["Error text on background", "--color-danger", "--color-canvas", 3],
  ];
  const checks: ContrastCheck[] = [];
  for (const [label, fgToken, bgToken, required] of pairs) {
    const fg = color(fgToken);
    const bg = color(bgToken);
    if (!fg || !bg) continue;
    const ratio = contrastRatio(fg, compositeOver(bg, bg));
    checks.push({ label, ratio: Math.round(ratio * 100) / 100, required, pass: ratio >= required });
  }
  return checks;
}

/**
 * Parse a VS Code theme JSON (or a rally theme export) into rally tokens
 * plus an honest report. Nothing is applied here — the caller shows the
 * report and applies only on the user's say-so.
 */
export function parseThemeImport(text: string): ThemeImportResult {
  let parsed: unknown;
  try {
    parsed = JSON.parse(stripJsonc(text));
  } catch {
    return { ok: false, errors: ["That is not valid JSON (comments and trailing commas are allowed)."] };
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    return { ok: false, errors: ["A theme file is a JSON object with a \"colors\" map."] };
  }
  const root = parsed as Record<string, unknown>;
  const errors: string[] = [];
  scanForExternal(root, "theme", errors);
  if (errors.length > 0) return { ok: false, errors: [...new Set(errors)].slice(0, 5) };

  // Rally's own export format round-trips through the same checks.
  if (root.rallyTheme === 1 && root.vars && typeof root.vars === "object") {
    const vars: Record<string, string> = {};
    for (const [token, value] of Object.entries(root.vars as Record<string, unknown>)) {
      if (!IMPORTABLE_TOKENS.includes(token)) continue;
      if (typeof value !== "string" || !parseColor(value)) {
        return { ok: false, errors: [`${token} is not a color rally understands: ${String(value)}`] };
      }
      vars[token] = toHex(parseColor(value)!);
    }
    if (Object.keys(vars).length === 0) {
      return { ok: false, errors: ["That rally theme export contains no colors."] };
    }
    const theme: ImportedTheme = {
      name: typeof root.name === "string" && root.name.trim() ? root.name.trim() : "Imported theme",
      base: root.base === "light" ? "light" : "dark",
      vars,
    };
    return finishReport(theme, Object.keys(vars), 0, 0);
  }

  const colors = root.colors;
  if (!colors || typeof colors !== "object" || Array.isArray(colors)) {
    return {
      ok: false,
      errors: ["No \"colors\" map found. Export the theme from VS Code (a *-color-theme.json file) and import that."],
    };
  }
  const colorMap = colors as Record<string, unknown>;
  const vars: Record<string, string> = {};
  const mappedKeys: string[] = [];
  for (const [token, sources] of TOKEN_SOURCES) {
    for (const source of sources) {
      const value = colorMap[source];
      if (typeof value !== "string") continue;
      const color = parseColor(value);
      if (!color) continue;
      vars[token] = toHex(color);
      if (!mappedKeys.includes(source)) mappedKeys.push(source);
      break;
    }
  }
  if (!vars["--color-canvas"] || !vars["--color-foreground"]) {
    return {
      ok: false,
      errors: [
        "The theme needs at least editor.background and editor.foreground so rally can tell text from background.",
      ],
    };
  }

  const canvas = parseColor(vars["--color-canvas"]!)!;
  const foreground = parseColor(vars["--color-foreground"]!)!;
  const declared = typeof root.type === "string" ? root.type.toLowerCase() : "";
  const base: "dark" | "light" = declared.includes("light")
    ? "light"
    : declared.includes("dark") || declared.startsWith("hc")
      ? "dark"
      : luminance(canvas) > 0.35
        ? "light"
        : "dark";

  // Fill the tokens a sparse theme leaves out from what it does declare,
  // so no surface keeps a built-in color that clashes with the import.
  vars["--color-sidebar"] ??= vars["--color-canvas"];
  vars["--color-surface"] ??= toHex(mix(canvas, foreground, 0.06));
  vars["--color-raised"] ??= toHex(mix(canvas, foreground, 0.1));
  vars["--color-input"] ??= vars["--color-raised"];
  vars["--color-message"] ??= vars["--color-surface"];
  vars["--color-muted"] ??= toHex(mix(foreground, canvas, 0.45));
  vars["--color-muted-foreground"] ??= vars["--color-muted"];
  vars["--color-sidebar-foreground"] ??= vars["--color-foreground"];
  vars["--color-sidebar-muted-foreground"] ??= vars["--color-muted"];
  vars["--color-border"] ??= toHex(mix(canvas, foreground, 0.16));
  vars["--color-sidebar-border"] ??= vars["--color-border"];
  vars["--color-sidebar-control-surface"] ??= vars["--color-surface"];
  vars["--color-sidebar-row-hover"] ??= toHex(mix(canvas, foreground, 0.08));
  vars["--color-sidebar-row-active"] ??= toHex(mix(canvas, foreground, 0.14));
  vars["--color-accent"] ??= vars["--color-foreground"];
  vars["--color-primary"] ??= vars["--color-accent"];
  vars["--color-message-action"] ??= vars["--color-accent"];
  vars["--color-message-action-hover"] ??= vars["--color-accent"];
  if (!vars["--color-onaccent"]) {
    const accent = parseColor(vars["--color-accent"]!)!;
    const white = { r: 255, g: 255, b: 255, a: 1 };
    const black = { r: 0, g: 0, b: 0, a: 1 };
    vars["--color-onaccent"] =
      contrastRatio(white, accent) >= contrastRatio(black, accent) ? "#ffffff" : "#000000";
  }
  vars["--color-message-action-foreground"] ??= vars["--color-onaccent"];
  const accent = parseColor(vars["--color-accent"]!)!;
  vars["--color-accent-text"] = toHex(deriveAccentText(accent, canvas, foreground));

  const theme: ImportedTheme = {
    name:
      typeof root.name === "string" && root.name.trim()
        ? root.name.trim()
        : "Imported VS Code theme",
    base,
    vars,
  };
  const ignoredKeys = Object.keys(colorMap).filter((key) => !mappedKeys.includes(key)).length;
  const ignoredTokenColors = Array.isArray(root.tokenColors) ? root.tokenColors.length : 0;
  return finishReport(theme, mappedKeys, ignoredKeys, ignoredTokenColors);
}

function finishReport(
  theme: ImportedTheme,
  mappedKeys: string[],
  ignoredKeys: number,
  ignoredTokenColors: number,
): ThemeImportResult {
  const contrast = contrastReport(theme.vars);
  const main = contrast.find((check) => check.label.startsWith("Main text"));
  if (main && main.ratio < 3) {
    return {
      ok: false,
      errors: [
        `Main text is only ${main.ratio}:1 against its background — unreadable, so rally will not apply this theme.`,
      ],
    };
  }
  const warnings = contrast
    .filter((check) => !check.pass)
    .map(
      (check) =>
        `${check.label} is ${check.ratio}:1 (aim for ${check.required}:1). It will still apply if you choose it.`,
    );
  if (ignoredTokenColors > 0) {
    warnings.push(
      `${ignoredTokenColors} syntax-highlighting rules were ignored — rally has no code editor surface to paint.`,
    );
  }
  return {
    ok: true,
    report: {
      theme,
      mappedKeys,
      ignoredKeys,
      ignoredTokenColors,
      contrast,
      warnings,
      rtlSafe: true,
    },
  };
}

// ---------------------------------------------------------------------------
// Apply / persist / export / reset
// ---------------------------------------------------------------------------

export function loadImportedTheme(): ImportedTheme | null {
  try {
    const raw = window.localStorage.getItem(IMPORTED_THEME_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<ImportedTheme>;
    if (!parsed || typeof parsed.vars !== "object" || parsed.vars === null) return null;
    const vars: Record<string, string> = {};
    for (const [token, value] of Object.entries(parsed.vars)) {
      if (IMPORTABLE_TOKENS.includes(token) && typeof value === "string" && parseColor(value)) {
        vars[token] = value;
      }
    }
    if (Object.keys(vars).length === 0) return null;
    return {
      name: typeof parsed.name === "string" ? parsed.name : "Imported theme",
      base: parsed.base === "light" ? "light" : "dark",
      vars,
    };
  } catch {
    return null;
  }
}

function paintImportedTheme(theme: ImportedTheme | null): void {
  const root = document.documentElement;
  for (const token of IMPORTABLE_TOKENS) root.style.removeProperty(token);
  if (!theme) {
    delete root.dataset.importedTheme;
    return;
  }
  root.dataset.theme = theme.base;
  root.dataset.importedTheme = theme.name;
  for (const [token, value] of Object.entries(theme.vars)) {
    root.style.setProperty(token, value);
  }
}

export function applyImportedTheme(theme: ImportedTheme): void {
  paintImportedTheme(theme);
  try {
    window.localStorage.setItem(IMPORTED_THEME_STORAGE_KEY, JSON.stringify(theme));
    window.localStorage.setItem("rally.theme", theme.base);
  } catch {
    // Applied for this session even if storage is unavailable.
  }
  window.dispatchEvent(new CustomEvent(IMPORTED_THEME_EVENT));
}

/** Remove the import entirely, back to the built-in palette. */
export function clearImportedTheme(): void {
  paintImportedTheme(null);
  try {
    window.localStorage.removeItem(IMPORTED_THEME_STORAGE_KEY);
  } catch {
    // Nothing stored to remove.
  }
  window.dispatchEvent(new CustomEvent(IMPORTED_THEME_EVENT));
}

/** Re-apply a stored import at startup (after initTheme sets the base). */
export function initImportedTheme(): void {
  const theme = loadImportedTheme();
  if (theme) paintImportedTheme(theme);
}

export function exportImportedTheme(theme: ImportedTheme): string {
  return `${JSON.stringify({ rallyTheme: 1, name: theme.name, base: theme.base, vars: theme.vars }, null, 2)}\n`;
}
