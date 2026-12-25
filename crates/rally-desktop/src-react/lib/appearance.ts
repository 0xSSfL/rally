/**
 * Appearance (Settings › Appearance, T3-inspired): theme families with a
 * light+dark pairing, an accent choice, contrast / glass / panel-animation
 * sliders, a small theme editor and a safe custom-CSS subset.
 *
 * How painting works: the resolved tokens for BOTH modes are written into
 * one injected <style> element as `html[data-theme="dark"] { … }` and
 * `html[data-theme="light"] { … }` blocks. Flipping `data-theme` (mode
 * change, follow-system, the command-palette toggle) therefore swaps the
 * whole pairing with no repaint. An imported VS Code theme still wins: it
 * paints inline custom properties on <html>, which outrank any stylesheet
 * (see lib/themeImport.ts) — picking a family (or saving/applying a custom
 * theme) clears the import, everything else leaves it painting on top.
 * `data-theme` has exactly one owner (see effectiveThemeMode): the
 * import's base while an import is active, else the resolved mode.
 *
 * Persistence is device-local (`rally.appearance.v1`), like lib/prefs.ts.
 * Two legacy mirrors are kept in sync so older consumers stay honest:
 * `rally.theme` holds the resolved light/dark, and the `followSystemTheme`
 * pref mirrors `mode === "system"`. First run migrates from those two.
 */
import { useSyncExternalStore } from "react";

import { getPrefs, PREFS_EVENT, setPref } from "./prefs";
import {
  clearImportedTheme,
  contrastRatio,
  deriveAccentText,
  IMPORTED_THEME_EVENT,
  IMPORTABLE_TOKENS,
  initImportedTheme,
  loadImportedTheme,
  parseColor,
  toHex,
  type Rgba,
} from "./themeImport";

export type AppearanceMode = "system" | "light" | "dark";
export type ResolvedMode = "light" | "dark";

/** Core palette tokens every family defines for both modes. */
export interface Palette {
  canvas: string;
  sidebar: string;
  surface: string;
  inset: string;
  raised: string;
  message: string;
  active: string;
  hover: string;
  foreground: string;
  soft: string;
  muted: string;
  border: string;
  composerBorder: string;
  accent: string;
  accentText: string;
  onAccent: string;
  success: string;
  danger: string;
  warning: string;
}

export interface ThemeFamily {
  id: string;
  name: string;
  description: string;
  light: Palette;
  dark: Palette;
}

/**
 * Theme families. "Rally" is the approved Style C palette, copied exactly
 * from index.css (the stylesheet stays the no-JS / first-paint fallback);
 * the rest are tinted pairings built to the same contrast floor.
 */
export const THEME_FAMILIES: readonly ThemeFamily[] = [
  {
    id: "rally",
    name: "Rally",
    description: "Style C neutrals, blue accent",
    dark: {
      canvas: "#111113", sidebar: "#131315", surface: "#1a1a1d", inset: "#161618",
      raised: "#1d1d21", message: "#1d1d21", active: "#1c2a44", hover: "#1a1a1d",
      foreground: "#f2f2f3", soft: "#cfcfd4", muted: "#92929b", border: "#26262a",
      composerBorder: "#2f4a7d", accent: "#2f6fe4", accentText: "#60a5fa",
      onAccent: "#ffffff", success: "#4ade80", danger: "#f87171", warning: "#e5b84b",
    },
    light: {
      canvas: "#fafafa", sidebar: "#f2f2f4", surface: "#ffffff", inset: "#f4f4f6",
      raised: "#f4f4f6", message: "#ececf0", active: "#dbeafe", hover: "#fafafa",
      foreground: "#17171a", soft: "#3f3f46", muted: "#666670", border: "#e2e2e6",
      composerBorder: "#a8c2f0", accent: "#2563eb", accentText: "#1d4ed8",
      onAccent: "#ffffff", success: "#166534", danger: "#b91c1c", warning: "#8a610a",
    },
  },
  {
    id: "cobalt",
    name: "Cobalt",
    description: "Deep blue-slate surfaces",
    dark: {
      canvas: "#0d1220", sidebar: "#0f1626", surface: "#151e33", inset: "#101827",
      raised: "#1a2742", message: "#1a2742", active: "#1d3a6e", hover: "#121b2e",
      foreground: "#e8eefc", soft: "#c3cfe8", muted: "#96a6c6", border: "#24304d",
      composerBorder: "#3b6fd4", accent: "#3370e2", accentText: "#7aa8ff",
      onAccent: "#ffffff", success: "#4ade80", danger: "#f87171", warning: "#e5b84b",
    },
    light: {
      canvas: "#f5f8ff", sidebar: "#eaf0fc", surface: "#ffffff", inset: "#eef3fd",
      raised: "#eef3fd", message: "#e2ebfb", active: "#d3e2fd", hover: "#eef3fd",
      foreground: "#14213d", soft: "#33456b", muted: "#516488", border: "#d3def2",
      composerBorder: "#93b4ee", accent: "#2456c8", accentText: "#1d4aa8",
      onAccent: "#ffffff", success: "#166534", danger: "#b91c1c", warning: "#8a610a",
    },
  },
  {
    id: "sage",
    name: "Sage",
    description: "Quiet green-grey, easy on the eyes",
    dark: {
      canvas: "#101511", sidebar: "#121812", surface: "#1a211b", inset: "#141a15",
      raised: "#1f2820", message: "#1f2820", active: "#24402e", hover: "#171f18",
      foreground: "#eef3ec", soft: "#cbd6c8", muted: "#9aa997", border: "#28332a",
      composerBorder: "#4c7a58", accent: "#2e7d4f", accentText: "#7fce9b",
      onAccent: "#ffffff", success: "#4ade80", danger: "#f87171", warning: "#e5b84b",
    },
    light: {
      canvas: "#f7faf5", sidebar: "#eef3ea", surface: "#ffffff", inset: "#f0f4ec",
      raised: "#f0f4ec", message: "#e4ecdd", active: "#d8ead3", hover: "#f0f4ec",
      foreground: "#1a241a", soft: "#3d4d3a", muted: "#596a56", border: "#dbe4d6",
      composerBorder: "#9dbf9f", accent: "#2c6e43", accentText: "#205c36",
      onAccent: "#ffffff", success: "#166534", danger: "#b91c1c", warning: "#8a610a",
    },
  },
  {
    id: "violet",
    name: "Violet",
    description: "Plum-dark with a violet accent",
    dark: {
      canvas: "#14101d", sidebar: "#171221", surface: "#201a30", inset: "#191325",
      raised: "#261e3a", message: "#261e3a", active: "#37265e", hover: "#1c162c",
      foreground: "#f1ecfb", soft: "#d3c8ea", muted: "#a294c4", border: "#2e2547",
      composerBorder: "#7a5fd0", accent: "#6d4bd8", accentText: "#b79cff",
      onAccent: "#ffffff", success: "#4ade80", danger: "#f87171", warning: "#e5b84b",
    },
    light: {
      canvas: "#faf8ff", sidebar: "#f1ecfb", surface: "#ffffff", inset: "#f4f0fc",
      raised: "#f4f0fc", message: "#e9e1f9", active: "#e2d5fb", hover: "#f4f0fc",
      foreground: "#221736", soft: "#463a63", muted: "#655986", border: "#e0d7f2",
      composerBorder: "#b7a3e8", accent: "#5b3ec4", accentText: "#4c32a8",
      onAccent: "#ffffff", success: "#166534", danger: "#b91c1c", warning: "#8a610a",
    },
  },
  {
    id: "sand",
    name: "Sand",
    description: "Warm paper and amber",
    dark: {
      canvas: "#171310", sidebar: "#1a1511", surface: "#221c16", inset: "#1c1712",
      raised: "#28201a", message: "#28201a", active: "#4a3418", hover: "#201912",
      foreground: "#f5ede2", soft: "#dccbb4", muted: "#b0a089", border: "#332a20",
      composerBorder: "#a97a2f", accent: "#b45309", accentText: "#f0b35e",
      onAccent: "#ffffff", success: "#4ade80", danger: "#f87171", warning: "#e5b84b",
    },
    light: {
      canvas: "#fdf9f2", sidebar: "#f6efe2", surface: "#fffdf8", inset: "#f8f1e4",
      raised: "#f8f1e4", message: "#f1e5cf", active: "#f3dfba", hover: "#f8f1e4",
      foreground: "#2a2013", soft: "#54452c", muted: "#726146", border: "#e8dcc6",
      composerBorder: "#d9b878", accent: "#9a4a08", accentText: "#8a4206",
      onAccent: "#ffffff", success: "#166534", danger: "#b91c1c", warning: "#8a610a",
    },
  },
];

export interface AccentChoice {
  id: string;
  name: string;
  /** Accent fill per mode; "family" keeps the family's own accent. */
  dark?: string;
  light?: string;
}

export const ACCENT_CHOICES: readonly AccentChoice[] = [
  { id: "family", name: "Family" },
  { id: "blue", name: "Blue", dark: "#2f6fe4", light: "#2563eb" },
  { id: "sky", name: "Sky", dark: "#0284c7", light: "#0369a1" },
  { id: "teal", name: "Teal", dark: "#0f766e", light: "#0f766e" },
  { id: "green", name: "Green", dark: "#2e7d4f", light: "#2c6e43" },
  { id: "amber", name: "Amber", dark: "#b45309", light: "#9a4a08" },
  { id: "rose", name: "Rose", dark: "#be3455", light: "#b02a4a" },
  { id: "violet", name: "Violet", dark: "#6d4bd8", light: "#5b3ec4" },
  { id: "slate", name: "Slate", dark: "#475569", light: "#475569" },
];

/** The six tokens the theme editor exposes as color pickers. */
export const EDITOR_TOKENS = [
  "canvas",
  "surface",
  "foreground",
  "muted",
  "accent",
  "border",
] as const;
export type EditorToken = (typeof EDITOR_TOKENS)[number];
export type EditorColors = Partial<Record<EditorToken, string>>;

export interface CustomTheme {
  name: string;
  /** Editor colors per mode; a missing mode falls back to the family. */
  dark?: EditorColors;
  light?: EditorColors;
}

export interface AppearanceState {
  familyId: string;
  mode: AppearanceMode;
  accentId: string;
  /** 0–100; 50 is the family's own contrast. */
  contrast: number;
  /** Surface opacity percent, 40–100; 100 is solid, lower is glassier. */
  glassOpacity: number;
  /** Panel slide duration, 0–400ms (reduce-motion overrides to 0). */
  panelAnimationMs: number;
  customActive: boolean;
  custom: CustomTheme | null;
  /** Applied safe custom CSS (see parseCustomCss); "" when none. */
  customCss: string;
}

export const DEFAULT_APPEARANCE: Readonly<AppearanceState> = {
  familyId: "rally",
  mode: "dark",
  accentId: "family",
  contrast: 50,
  glassOpacity: 100,
  panelAnimationMs: 150,
  customActive: false,
  custom: null,
  customCss: "",
};

export const APPEARANCE_STORAGE_KEY = "rally.appearance.v1";
export const APPEARANCE_EVENT = "rally:appearance-changed";

export const CONTRAST_RANGE = { min: 0, max: 100 } as const;
export const GLASS_RANGE = { min: 40, max: 100 } as const;
export const PANEL_ANIMATION_RANGE = { min: 0, max: 400 } as const;

function clamp(value: unknown, min: number, max: number, fallback: number): number {
  const number = typeof value === "number" ? value : Number(value);
  if (!Number.isFinite(number)) return fallback;
  return Math.round(Math.min(max, Math.max(min, number)));
}

function sanitizeEditorColors(raw: unknown): EditorColors | undefined {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return undefined;
  const source = raw as Record<string, unknown>;
  const colors: EditorColors = {};
  for (const token of EDITOR_TOKENS) {
    const value = source[token];
    if (typeof value === "string" && parseColor(value)) {
      colors[token] = toHex(parseColor(value)!).slice(0, 7);
    }
  }
  return Object.keys(colors).length > 0 ? colors : undefined;
}

function sanitizeCustom(raw: unknown): CustomTheme | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const source = raw as Record<string, unknown>;
  const dark = sanitizeEditorColors(source.dark);
  const light = sanitizeEditorColors(source.light);
  if (!dark && !light) return null;
  return {
    name:
      typeof source.name === "string" && source.name.trim()
        ? source.name.trim().slice(0, 60)
        : "Custom theme",
    ...(dark ? { dark } : {}),
    ...(light ? { light } : {}),
  };
}

/**
 * Validate an untrusted stored value into a complete state. Unknown ids
 * fall back to Rally/family accent, numbers clamp to their slider ranges,
 * so a corrupt blob can never half-apply. Custom CSS is re-parsed and
 * only kept when it still passes the safety rules.
 */
export function parseAppearance(raw: unknown): AppearanceState {
  const source =
    raw !== null && typeof raw === "object" && !Array.isArray(raw)
      ? (raw as Record<string, unknown>)
      : {};
  const custom = sanitizeCustom(source.custom);
  const customCss = typeof source.customCss === "string" ? source.customCss : "";
  return {
    familyId: THEME_FAMILIES.some((family) => family.id === source.familyId)
      ? (source.familyId as string)
      : DEFAULT_APPEARANCE.familyId,
    mode:
      source.mode === "system" || source.mode === "light" || source.mode === "dark"
        ? source.mode
        : DEFAULT_APPEARANCE.mode,
    accentId: ACCENT_CHOICES.some((accent) => accent.id === source.accentId)
      ? (source.accentId as string)
      : DEFAULT_APPEARANCE.accentId,
    contrast: clamp(source.contrast, CONTRAST_RANGE.min, CONTRAST_RANGE.max, 50),
    glassOpacity: clamp(source.glassOpacity, GLASS_RANGE.min, GLASS_RANGE.max, 100),
    panelAnimationMs: clamp(
      source.panelAnimationMs,
      PANEL_ANIMATION_RANGE.min,
      PANEL_ANIMATION_RANGE.max,
      150,
    ),
    customActive: source.customActive === true && custom !== null,
    custom,
    customCss: customCss && parseCustomCss(customCss).rejected.length === 0 ? customCss : "",
  };
}

/**
 * First-run migration from the pre-appearance settings: follow-system
 * becomes mode "system", otherwise the stored light/dark wins.
 */
export function migrateLegacyAppearance(legacy: {
  theme?: string | null;
  followSystemTheme?: boolean;
}): AppearanceState {
  return {
    ...DEFAULT_APPEARANCE,
    mode: legacy.followSystemTheme
      ? "system"
      : legacy.theme === "light"
        ? "light"
        : "dark",
  };
}

export function familyById(id: string): ThemeFamily {
  return THEME_FAMILIES.find((family) => family.id === id) ?? THEME_FAMILIES[0]!;
}

export function resolveMode(state: AppearanceState, systemLight: boolean): ResolvedMode {
  return state.mode === "system" ? (systemLight ? "light" : "dark") : state.mode;
}

// ---------------------------------------------------------------------------
// Token resolution: family → custom editor colors → accent → contrast →
// glass → custom CSS (last wins, it is the user's explicit override).
// ---------------------------------------------------------------------------

function rgba(hex: string): Rgba {
  return parseColor(hex) ?? { r: 0, g: 0, b: 0, a: 1 };
}

function mixHex(a: string, b: string, amount: number): string {
  const from = rgba(a);
  const to = rgba(b);
  return toHex({
    r: from.r + (to.r - from.r) * amount,
    g: from.g + (to.g - from.g) * amount,
    b: from.b + (to.b - from.b) * amount,
    a: 1,
  });
}

function withAlpha(hex: string, alpha: number): string {
  const color = rgba(hex);
  return toHex({ ...color, a: Math.min(1, Math.max(0, alpha)) });
}

function bestOnAccent(accent: string): string {
  const fill = rgba(accent);
  const white = { r: 255, g: 255, b: 255, a: 1 };
  const black = { r: 0, g: 0, b: 0, a: 1 };
  return contrastRatio(white, fill) >= contrastRatio(black, fill) ? "#ffffff" : "#000000";
}

/** Accent-as-text at >= 4.5:1 on BOTH the canvas and the active row
 * (accent text sits on selected rows too, where the tint eats contrast).
 * deriveAccentText only targets the canvas and its steps can land a hair
 * under; keep nudging toward the foreground until both pass. The
 * foreground itself passes on both in every built-in pairing, so this
 * always terminates with a passing color there. */
function accentTextFor(
  accent: string,
  canvas: string,
  active: string,
  foreground: string,
): string {
  let candidate = toHex(deriveAccentText(rgba(accent), rgba(canvas), rgba(foreground)));
  for (let step = 0; step < 24; step += 1) {
    if (
      contrastRatio(rgba(candidate), rgba(canvas)) >= 4.5 &&
      contrastRatio(rgba(candidate), rgba(active)) >= 4.5
    ) {
      break;
    }
    candidate = mixHex(candidate, foreground, 0.15);
  }
  return candidate;
}

/** Selected-row tint for an accent. Light uses a weaker mix than dark:
 * at 0.16 the tint dropped muted text under 4.5:1 for several accents. */
function activeFor(canvas: string, accent: string, mode: ResolvedMode): string {
  return mixHex(canvas, accent, mode === "dark" ? 0.24 : 0.1);
}

/**
 * Derive the dependent tokens (sidebar, inset, active, accent-as-text…)
 * from the six editor colors, seeded from the family palette so untouched
 * tokens stay close to the design.
 */
function applyEditorColors(palette: Palette, colors: EditorColors, mode: ResolvedMode): Palette {
  const next: Palette = { ...palette, ...colors };
  const { canvas, surface, foreground, muted, accent } = next;
  if (colors.canvas || colors.surface) {
    next.sidebar = mixHex(canvas, surface, 0.35);
    next.inset = mixHex(canvas, surface, 0.55);
    next.hover = mixHex(canvas, surface, 0.7);
    next.raised = mixHex(surface, foreground, 0.04);
    next.message = mixHex(surface, foreground, 0.06);
  }
  if (colors.foreground || colors.muted) {
    next.soft = mixHex(foreground, muted, 0.45);
  }
  if (colors.accent || colors.canvas) {
    next.active = activeFor(canvas, accent, mode);
    next.composerBorder = mixHex(canvas, accent, 0.55);
    next.accentText = accentTextFor(accent, canvas, next.active, foreground);
    next.onAccent = bestOnAccent(accent);
  }
  return next;
}

function applyAccent(palette: Palette, accent: string, mode: ResolvedMode): Palette {
  const active = activeFor(palette.canvas, accent, mode);
  return {
    ...palette,
    accent,
    active,
    composerBorder: mixHex(palette.canvas, accent, 0.55),
    accentText: accentTextFor(accent, palette.canvas, active, palette.foreground),
    onAccent: bestOnAccent(accent),
  };
}

/**
 * Contrast slider, deterministic: 50 is identity. Above 50 muted/soft/
 * border step toward the foreground and the foreground toward its extreme
 * (black on light, white on dark); below 50 they soften toward the canvas.
 */
function applyContrast(palette: Palette, contrast: number, mode: ResolvedMode): Palette {
  const t = (contrast - 50) / 50;
  if (t === 0) return palette;
  if (t > 0) {
    const extreme = mode === "light" ? "#000000" : "#ffffff";
    return {
      ...palette,
      foreground: mixHex(palette.foreground, extreme, 0.25 * t),
      soft: mixHex(palette.soft, palette.foreground, 0.35 * t),
      muted: mixHex(palette.muted, palette.foreground, 0.55 * t),
      border: mixHex(palette.border, palette.foreground, 0.45 * t),
    };
  }
  const s = -t;
  return {
    ...palette,
    foreground: mixHex(palette.foreground, palette.canvas, 0.12 * s),
    soft: mixHex(palette.soft, palette.canvas, 0.3 * s),
    muted: mixHex(palette.muted, palette.canvas, 0.45 * s),
    border: mixHex(palette.border, palette.canvas, 0.5 * s),
  };
}

/**
 * Glass, deliberately bounded: only the sidebar token goes translucent
 * here, and the Card component's background scales with --glass-opacity
 * in index.css (.rally-card), both with a backdrop blur. Surface/inset/
 * raised/message/active/hover stay solid, so the composer, popovers,
 * dialogs and message bubbles never turn see-through.
 */
function applyGlass(palette: Palette, glassOpacity: number): Palette {
  if (glassOpacity >= 100) return palette;
  return { ...palette, sidebar: withAlpha(palette.sidebar, glassOpacity / 100) };
}

/** Palette → the full CSS custom-property map (core + reference aliases). */
export function paletteToVars(palette: Palette): Record<string, string> {
  return {
    "--color-canvas": palette.canvas,
    "--color-sidebar": palette.sidebar,
    "--color-surface": palette.surface,
    "--color-inset": palette.inset,
    "--color-raised": palette.raised,
    "--color-message": palette.message,
    "--color-active": palette.active,
    "--color-foreground": palette.foreground,
    "--color-soft": palette.soft,
    "--color-muted": palette.muted,
    "--color-border": palette.border,
    "--color-composer-border": palette.composerBorder,
    "--color-input": palette.inset,
    "--color-accent": palette.accent,
    "--color-accent-text": palette.accentText,
    "--color-onaccent": palette.onAccent,
    "--color-success": palette.success,
    "--color-danger": palette.danger,
    "--color-warning": palette.warning,
    // Reference aliases (same mapping as index.css).
    "--color-background": palette.canvas,
    "--color-muted-foreground": palette.muted,
    "--color-primary": palette.accent,
    "--color-sidebar-foreground": palette.foreground,
    "--color-sidebar-muted-foreground": palette.muted,
    "--color-sidebar-control-surface": palette.inset,
    "--color-sidebar-row-hover": palette.hover,
    "--color-sidebar-row-active": palette.active,
    "--color-sidebar-border": palette.border,
    "--color-message-action": palette.accent,
    "--color-message-action-foreground": palette.onAccent,
    "--color-message-action-hover": mixHex(palette.accent, "#000000", 0.08),
    "--app-scrollbar-thumb": mixHex(palette.border, palette.foreground, 0.25),
    "--app-scrollbar-thumb-hover": mixHex(palette.border, palette.foreground, 0.45),
  };
}

/** Every `--color-*` token appearance may paint (custom-CSS allowlist). */
export const APPEARANCE_COLOR_TOKENS: readonly string[] = Object.keys(
  paletteToVars(THEME_FAMILIES[0]!.dark),
).filter((token) => token.startsWith("--color-"));

/** Resolved CSS variables for one mode, custom CSS included. */
export function resolveAppearanceVars(
  state: AppearanceState,
  mode: ResolvedMode,
): Record<string, string> {
  const family = familyById(state.familyId);
  let palette = family[mode];
  if (state.customActive && state.custom?.[mode]) {
    palette = applyEditorColors(palette, state.custom[mode]!, mode);
  }
  const accent = ACCENT_CHOICES.find((choice) => choice.id === state.accentId);
  const accentFill = accent?.[mode];
  if (accentFill) palette = applyAccent(palette, accentFill, mode);
  palette = applyContrast(palette, state.contrast, mode);
  palette = applyGlass(palette, state.glassOpacity);
  const vars = paletteToVars(palette);
  if (state.customCss) {
    const parsed = parseCustomCss(state.customCss);
    Object.assign(vars, parsed.vars, parsed.scoped[mode]);
  }
  return vars;
}

/**
 * The injected stylesheet: both mode blocks plus the panel/glass vars.
 * Pure so tests can assert exactly what the document will get.
 */
export function buildAppearanceCss(state: AppearanceState, reduceMotion: boolean): string {
  const block = (mode: ResolvedMode) =>
    `html[data-theme="${mode}"]{color-scheme:${mode};${Object.entries(
      resolveAppearanceVars(state, mode),
    )
      .map(([token, value]) => `${token}:${value};`)
      .join("")}}`;
  const panelMs = reduceMotion ? 0 : state.panelAnimationMs;
  return [
    `:root{--panel-animation-ms:${panelMs}ms;--glass-opacity:${state.glassOpacity / 100};}`,
    block("dark"),
    block("light"),
  ].join("\n");
}

// ---------------------------------------------------------------------------
// Safe custom CSS: an allowlist parser, never raw injection. Only CSS
// variables may be set — --color-* (known tokens, alpha >= 0.5, var()
// references acyclic), --radius-* and the two font stacks — inside
// :root / html blocks
// (optionally scoped to one mode) or as bare declarations, one per line.
// Anything else is rejected line-by-line with a reason; the accepted
// declarations are re-serialized from parsed values, so the user's text
// itself never reaches the document.
// ---------------------------------------------------------------------------

export interface CustomCssRejection {
  line: number;
  text: string;
  reason: string;
}

export interface CustomCssResult {
  /** Declarations applying to both modes. */
  vars: Record<string, string>;
  scoped: Record<ResolvedMode, Record<string, string>>;
  accepted: number;
  rejected: CustomCssRejection[];
}

const RADIUS_TOKENS = [
  "--radius-lg",
  "--radius-md",
  "--radius-sm",
  "--radius-control",
  "--radius-bubble",
  "--radius-composer",
  "--radius-pill",
] as const;

const FORBIDDEN_VALUE =
  /url\s*\(|@import|expression\s*\(|javascript:|data:|-moz-binding|behavior\s*:|direction|unicode-bidi|writing-mode|!important|[<>{}\\]/i;

function validateCustomDeclaration(
  property: string,
  value: string,
): { value: string } | { reason: string } {
  if (FORBIDDEN_VALUE.test(value)) {
    return { reason: "value references something rally never loads or applies from a theme" };
  }
  if (APPEARANCE_COLOR_TOKENS.includes(property)) {
    const reference = /^var\(\s*(--color-[a-z-]+)\s*\)$/.exec(value);
    if (reference) {
      return APPEARANCE_COLOR_TOKENS.includes(reference[1]!)
        ? { value: `var(${reference[1]})` }
        : { reason: `${reference[1]} is not a rally color token` };
    }
    const color = parseColor(value);
    if (!color) {
      return { reason: "not a color rally understands (use #hex, rgb() or hsl())" };
    }
    // Near-transparent text/surfaces would silently erase the UI; the
    // glass slider is the bounded route to translucency.
    if (color.a < 0.5) {
      return { reason: "color alpha must be at least 0.5 (use the glass slider for translucency)" };
    }
    return { value: toHex(color) };
  }
  if ((RADIUS_TOKENS as readonly string[]).includes(property)) {
    const length = /^(\d+(?:\.\d+)?)(px|rem)$/.exec(value);
    if (!length) return { reason: "radius must be a length like 10px or 0.625rem" };
    const px = length[2] === "rem" ? parseFloat(length[1]!) * 16 : parseFloat(length[1]!);
    return px <= 32 ? { value } : { reason: "radius is capped at 32px" };
  }
  if (property === "--font-sans" || property === "--font-mono") {
    // Font family names only: letters, digits, spaces, hyphens, quotes, commas.
    return /^["'A-Za-z0-9 ,-]+$/.test(value) && /[A-Za-z]/.test(value)
      ? { value }
      : { reason: "font stack may only list family names" };
  }
  if (property === "--panel-animation-ms") {
    // Excluded on purpose: the panel-animation slider (and reduce-motion
    // overriding it to 0) must stay the single owner of this var.
    return { reason: "panel animation is owned by the slider and reduce-motion, not custom CSS" };
  }
  return {
    reason: "only --color-*, --radius-*, --font-sans and --font-mono may be set",
  };
}

const SELECTOR_SCOPE: Record<string, "both" | ResolvedMode> = {
  ":root": "both",
  html: "both",
  'html[data-theme="dark"]': "dark",
  "html[data-theme='dark']": "dark",
  "html[data-theme=dark]": "dark",
  'html[data-theme="light"]': "light",
  "html[data-theme='light']": "light",
  "html[data-theme=light]": "light",
};

interface CustomCssEntry {
  scope: "both" | ResolvedMode;
  property: string;
  value: string;
  line: number;
  text: string;
}

export function parseCustomCss(text: string): CustomCssResult {
  const result: CustomCssResult = {
    vars: {},
    scoped: { dark: {}, light: {} },
    accepted: 0,
    rejected: [],
  };
  // Blank out /* */ comments while preserving line numbers.
  const cleaned = text.replace(/\/\*[\s\S]*?\*\//g, (comment) =>
    comment.replace(/[^\n]/g, " "),
  );
  let scope: "both" | ResolvedMode | null = null;
  // Brace depth inside a rejected block (at-rule, unknown selector or
  // nested block). Everything until its matching close is swallowed, so
  // declarations inside @media { :root { … } } can never leak out and
  // apply unconditionally.
  let ignoredDepth = 0;
  const entries: CustomCssEntry[] = [];

  const reject = (line: number, segment: string, reason: string) =>
    result.rejected.push({ line, text: segment.trim().slice(0, 120), reason });

  const declaration = (line: number, segment: string) => {
    const trimmed = segment.trim();
    if (!trimmed) return;
    const colon = trimmed.indexOf(":");
    if (colon < 0) {
      reject(line, trimmed, "expected a declaration like --color-accent: #2f6fe4;");
      return;
    }
    const property = trimmed.slice(0, colon).trim().toLowerCase();
    const value = trimmed.slice(colon + 1).trim();
    if (!property.startsWith("--")) {
      reject(line, trimmed, "only CSS variables may be set, not regular properties");
      return;
    }
    const validated = validateCustomDeclaration(property, value);
    if ("reason" in validated) {
      reject(line, trimmed, validated.reason);
      return;
    }
    const entry: CustomCssEntry = {
      scope: scope ?? "both",
      property,
      value: validated.value,
      line,
      text: trimmed,
    };
    entries.push(entry);
    const target =
      entry.scope === "dark" || entry.scope === "light"
        ? result.scoped[entry.scope]
        : result.vars;
    target[property] = validated.value;
    result.accepted += 1;
  };

  cleaned.split("\n").forEach((rawLine, index) => {
    const line = index + 1;
    let rest = rawLine.trim();
    // A line may open/close a block and carry declarations: `:root { --x: y; }`
    while (rest) {
      if (ignoredDepth > 0) {
        const open = rest.indexOf("{");
        const close = rest.indexOf("}");
        if (open < 0 && close < 0) {
          rest = "";
        } else if (close >= 0 && (open < 0 || close < open)) {
          ignoredDepth -= 1;
          rest = rest.slice(close + 1).trim();
        } else {
          ignoredDepth += 1;
          rest = rest.slice(open + 1).trim();
        }
        continue;
      }
      if (rest.startsWith("@")) {
        reject(line, rest, "at-rules (@import, @media, …) are not allowed");
        const brace = rest.indexOf("{");
        if (brace >= 0) {
          ignoredDepth = 1;
          rest = rest.slice(brace + 1).trim();
        } else {
          rest = "";
        }
        continue;
      }
      if (rest.startsWith("}")) {
        if (scope === null) reject(line, "}", "closing brace without an opening block");
        scope = null;
        rest = rest.slice(1).trim();
        continue;
      }
      const brace = rest.indexOf("{");
      const close = rest.indexOf("}");
      if (brace >= 0 && (close < 0 || brace < close)) {
        const selector = rest.slice(0, brace).trim().toLowerCase().replace(/\s+/g, "");
        const normalized = selector.replace(/:root\[data-theme/, "html[data-theme");
        const found = SELECTOR_SCOPE[normalized];
        if (scope !== null) {
          reject(line, rest.slice(0, brace + 1), "nested blocks are not allowed");
          ignoredDepth = 1;
        } else if (!found) {
          reject(
            line,
            rest.slice(0, brace + 1),
            'only :root, html and html[data-theme="dark"|"light"] selectors are allowed',
          );
          ignoredDepth = 1;
        } else {
          scope = found;
        }
        rest = rest.slice(brace + 1).trim();
        continue;
      }
      const segment = close >= 0 ? rest.slice(0, close) : rest;
      for (const part of segment.split(";")) declaration(line, part);
      rest = close >= 0 ? rest.slice(close).trim() : "";
    }
  });
  if (scope !== null || ignoredDepth > 0) {
    result.rejected.push({
      line: cleaned.split("\n").length,
      text: "{",
      reason: "block is never closed",
    });
  }

  // var() references must be acyclic in each mode's effective map
  // (both-scope declarations overridden by mode-scoped ones). A self- or
  // mutually-referential token is invalid at computed-value time in CSS
  // and would silently unset the color, so every declaration in a cycle
  // is rejected and removed.
  const cyclic = new Set<CustomCssEntry>();
  for (const mode of ["dark", "light"] as const) {
    const effective = new Map<string, CustomCssEntry>();
    for (const entry of entries) {
      if (entry.scope === "both" || entry.scope === mode) {
        effective.set(entry.property, entry);
      }
    }
    const referenceOf = (entry: CustomCssEntry) =>
      /^var\((--color-[a-z-]+)\)$/.exec(entry.value)?.[1];
    for (const entry of effective.values()) {
      const path: CustomCssEntry[] = [];
      let current: CustomCssEntry | undefined = entry;
      while (current) {
        const seenAt = path.indexOf(current);
        if (seenAt >= 0) {
          for (const member of path.slice(seenAt)) cyclic.add(member);
          break;
        }
        path.push(current);
        const reference = referenceOf(current);
        current = reference ? effective.get(reference) : undefined;
      }
    }
  }
  for (const entry of cyclic) {
    const target =
      entry.scope === "dark" || entry.scope === "light"
        ? result.scoped[entry.scope]
        : result.vars;
    if (target[entry.property] === entry.value) delete target[entry.property];
    result.accepted -= 1;
    reject(entry.line, entry.text, "var() references must not reference themselves or form a cycle");
  }
  result.rejected.sort((a, b) => a.line - b.line);
  return result;
}

/** Re-serialize the accepted declarations (what Apply actually stores). */
export function serializeCustomCss(result: CustomCssResult): string {
  const block = (selector: string, vars: Record<string, string>) =>
    Object.keys(vars).length === 0
      ? ""
      : `${selector} {\n${Object.entries(vars)
          .map(([token, value]) => `  ${token}: ${value};`)
          .join("\n")}\n}`;
  return [
    block(":root", result.vars),
    block('html[data-theme="dark"]', result.scoped.dark),
    block('html[data-theme="light"]', result.scoped.light),
  ]
    .filter(Boolean)
    .join("\n");
}

// ---------------------------------------------------------------------------
// Export / import JSON. The editor exports a rally theme (lib/themeImport
// format) so it round-trips through that module's contrast/RTL report;
// appearance settings export/import as their own small envelope.
// ---------------------------------------------------------------------------

export function exportAppearanceJson(state: AppearanceState): string {
  return `${JSON.stringify({ rallyAppearance: 1, appearance: state }, null, 2)}\n`;
}

/** Parse an appearance envelope; null when the text is something else. */
export function parseAppearanceJson(text: string): AppearanceState | null {
  try {
    const parsed: unknown = JSON.parse(text);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null;
    const root = parsed as Record<string, unknown>;
    if (root.rallyAppearance !== 1 || !root.appearance) return null;
    return parseAppearance(root.appearance);
  } catch {
    return null;
  }
}

/** Vars an editor export carries: the importable subset, current mode. */
export function exportableVars(state: AppearanceState, mode: ResolvedMode): Record<string, string> {
  const vars = resolveAppearanceVars(state, mode);
  return Object.fromEntries(
    IMPORTABLE_TOKENS.filter((token) => vars[token]).map((token) => [token, vars[token]!]),
  );
}

// ---------------------------------------------------------------------------
// Store + painting. The store core takes injected storage (unit-testable,
// like lib/prefs.ts); the app singleton wires localStorage, the legacy
// mirrors, the system-scheme listener and reduce-motion repainting.
// ---------------------------------------------------------------------------

export interface AppearanceStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem?(key: string): void;
}

export interface AppearanceStore {
  get(): AppearanceState;
  update(patch: Partial<AppearanceState>): AppearanceState;
  reset(): AppearanceState;
  subscribe(listener: () => void): () => void;
}

export function createAppearanceStore(
  storage: AppearanceStorage | null,
  legacy: { theme?: string | null; followSystemTheme?: boolean } = {},
  onChange?: (state: AppearanceState) => void,
): AppearanceStore {
  let current: AppearanceState = (() => {
    try {
      const raw = storage?.getItem(APPEARANCE_STORAGE_KEY);
      if (raw) return parseAppearance(JSON.parse(raw) as unknown);
    } catch {
      // Corrupt blob: fall through to the legacy migration.
    }
    return migrateLegacyAppearance(legacy);
  })();
  const listeners = new Set<() => void>();

  const commit = (next: AppearanceState): AppearanceState => {
    const parsed = parseAppearance(next);
    if (JSON.stringify(parsed) === JSON.stringify(current)) return current;
    current = parsed;
    try {
      storage?.setItem(APPEARANCE_STORAGE_KEY, JSON.stringify(current));
    } catch {
      // Ignore quota / privacy-mode failures; the in-memory value applies.
    }
    for (const listener of listeners) listener();
    onChange?.(current);
    return current;
  };

  return {
    get: () => current,
    update: (patch) => commit({ ...current, ...patch }),
    reset: () => commit({ ...DEFAULT_APPEARANCE }),
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

function browserStorage(): AppearanceStorage | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

function systemPrefersLight(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-color-scheme: light)").matches
  );
}

const STYLE_ID = "rally-appearance-style";

/**
 * Who owns `data-theme` (and the `rally.theme` mirror): an active
 * imported theme's base wins over the appearance mode; otherwise the
 * resolved appearance mode decides. Nothing else may write either —
 * lib/prefs.ts no longer flips the theme for follow-system, it only
 * mirrors `mode === "system"` in the legacy pref.
 */
export function effectiveThemeMode(
  state: AppearanceState,
  systemLight: boolean,
  importedBase: ResolvedMode | null,
): ResolvedMode {
  return importedBase ?? resolveMode(state, systemLight);
}

function paint(
  state: AppearanceState,
  options: { ignoreImported?: boolean; persistMirror?: boolean } = {},
): ResolvedMode {
  const importedBase = options.ignoreImported ? null : (loadImportedTheme()?.base ?? null);
  const effective = effectiveThemeMode(state, systemPrefersLight(), importedBase);
  if (typeof document === "undefined") return effective;
  let style = document.getElementById(STYLE_ID) as HTMLStyleElement | null;
  if (!style) {
    style = document.createElement("style");
    style.id = STYLE_ID;
    document.head.append(style);
  }
  style.textContent = buildAppearanceCss(state, getPrefs().reduceMotion);
  const root = document.documentElement;
  root.dataset.theme = effective;
  root.dataset.appearanceFamily = state.customActive ? "custom" : state.familyId;
  root.dataset.appearanceMode = state.mode;
  root.dataset.glass = String(state.glassOpacity < 100);
  if (options.persistMirror !== false) {
    try {
      localStorage.setItem("rally.theme", effective);
    } catch {
      // Storage may be unavailable in a hardened webview.
    }
  }
  return effective;
}

/**
 * Paint a state onto the document: the injected stylesheet (both modes),
 * `data-theme` per {@link effectiveThemeMode}, family/mode/glass hooks
 * for CSS, and the legacy `rally.theme` mirror (the import's base while
 * an import is active, else the resolved mode). An imported theme's
 * inline vars still win over the stylesheet.
 */
export function paintAppearance(state: AppearanceState): ResolvedMode {
  return paint(state);
}

/** Resync the legacy follow-system pref mirror from the appearance mode. */
function syncFollowSystemMirror(state: AppearanceState): void {
  if (getPrefs().followSystemTheme !== (state.mode === "system")) {
    setPref("followSystemTheme", state.mode === "system");
  }
}

const store = createAppearanceStore(
  browserStorage(),
  {
    theme: (() => {
      try {
        return localStorage.getItem("rally.theme");
      } catch {
        return null;
      }
    })(),
    followSystemTheme: getPrefs().followSystemTheme,
  },
  (state) => {
    syncFollowSystemMirror(state);
    paintAppearance(state);
    if (typeof window !== "undefined") {
      window.dispatchEvent(
        new CustomEvent<AppearanceState>(APPEARANCE_EVENT, { detail: state }),
      );
    }
  },
);

export function getAppearance(): AppearanceState {
  return store.get();
}

/** The mode actually on screen right now (system resolved). */
export function resolvedAppearanceMode(): ResolvedMode {
  return resolveMode(store.get(), systemPrefersLight());
}

/**
 * Change appearance. `clearImported` is for explicit theme choices
 * (family pick, custom save/apply, reset): the imported VS Code theme
 * stops painting over the new choice. Sliders/accent/mode leave it on top.
 */
export function updateAppearance(
  patch: Partial<AppearanceState>,
  options: { clearImported?: boolean } = {},
): AppearanceState {
  if (options.clearImported) clearImportedTheme();
  const next = store.update(patch);
  // A patch that changed nothing still needs the import cleared + repaint.
  if (options.clearImported) paintAppearance(next);
  return next;
}

export function resetAppearance(): AppearanceState {
  clearImportedTheme();
  const next = store.reset();
  paintAppearance(next);
  return next;
}

/**
 * Live editor preview: paint without persisting. An active import would
 * otherwise hide the preview entirely (its inline vars outrank the
 * stylesheet), so previewing temporarily lifts the inline vars and
 * paints the preview's own mode; passing null restores the saved
 * appearance and repaints the import exactly as it was. The stored
 * import and the `rally.theme` mirror are untouched either way.
 */
export function previewAppearance(state: AppearanceState | null): void {
  if (state) {
    if (typeof document !== "undefined") {
      const root = document.documentElement;
      for (const token of IMPORTABLE_TOKENS) root.style.removeProperty(token);
      delete root.dataset.importedTheme;
    }
    paint(state, { ignoreImported: true, persistMirror: false });
    return;
  }
  paintAppearance(store.get());
  initImportedTheme();
}

export function subscribeAppearance(listener: () => void): () => void {
  return store.subscribe(listener);
}

/** React binding: re-renders when appearance changes. */
export function useAppearance(): AppearanceState {
  return useSyncExternalStore(subscribeAppearance, getAppearance, getAppearance);
}

let initialized = false;

/**
 * Apply persisted appearance at startup. Call in routes/__root.tsx after
 * initPrefs()/initTheme() and before initImportedTheme(), so an imported
 * theme still paints over the family pairing.
 */
export function initAppearance(): void {
  // The stored appearance is authoritative: resync the legacy
  // follow-system mirror first (it may be stale from before appearance
  // existed, or from a prefs reset), then paint. data-theme follows
  // effectiveThemeMode, so an active import keeps its base.
  syncFollowSystemMirror(store.get());
  paintAppearance(store.get());
  if (initialized || typeof window === "undefined") return;
  initialized = true;
  // Follow the OS scheme while mode is "system" (paint still leaves
  // data-theme to an active import's base).
  if (typeof window.matchMedia === "function") {
    window
      .matchMedia("(prefers-color-scheme: light)")
      .addEventListener("change", () => {
        if (store.get().mode === "system") paintAppearance(store.get());
      });
  }
  // Any prefs change repaints (reduce-motion flips the panel var), but
  // never flips data-theme away from the import/appearance owner; a
  // stale follow-system mirror is resynced back to the mode.
  window.addEventListener(PREFS_EVENT, () => {
    syncFollowSystemMirror(store.get());
    paintAppearance(store.get());
  });
  // Applying an import hands data-theme/mirror to its base; clearing it
  // returns both to the family pairing and its mode.
  window.addEventListener(IMPORTED_THEME_EVENT, () => paintAppearance(store.get()));
}
