/**
 * Settings › Appearance (T3-inspired): theme family cards with light+dark
 * previews, System/Light/Dark mode, accent swatches, contrast / glass /
 * panel-animation sliders, reduce-motion + app zoom, and a theme editor
 * (color pickers with live preview, JSON export/import through the
 * themeImport contrast/RTL report, and a safe custom-CSS subset).
 * State and painting live in lib/appearance.ts; the VS Code theme import
 * card stays below this in SettingsSectionPage.
 */
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import {
  ACCENT_CHOICES,
  EDITOR_TOKENS,
  exportableVars,
  familyById,
  parseAppearanceJson,
  parseCustomCss,
  previewAppearance,
  resetAppearance,
  resolveAppearanceVars,
  resolvedAppearanceMode,
  serializeCustomCss,
  THEME_FAMILIES,
  updateAppearance,
  useAppearance,
  type AppearanceMode,
  type AppearanceState,
  type CustomCssResult,
  type EditorColors,
  type EditorToken,
  type Palette,
  type ResolvedMode,
} from "../../lib/appearance";
import { downloadTextFile } from "../../lib/exportSession";
import {
  applyFontSize,
  currentFontSize,
  FONT_SIZE_EVENT,
  FONT_SIZES,
  type FontSize,
} from "../../lib/fontSize";
import { PREFS_EVENT, setPref, usePrefs } from "../../lib/prefs";
import {
  applyImportedTheme,
  exportImportedTheme,
  IMPORTED_THEME_EVENT,
  loadImportedTheme,
  parseThemeImport,
  type ThemeImportReport,
} from "../../lib/themeImport";
import { Icon } from "../icons";
import { Badge, Button, Card, Row, Select, Toggle } from "../ui";

const MODES: Array<{ id: AppearanceMode; label: string }> = [
  { id: "system", label: "System" },
  { id: "light", label: "Light" },
  { id: "dark", label: "Dark" },
];

const EDITOR_LABELS: Record<EditorToken, string> = {
  canvas: "Canvas",
  surface: "Surface",
  foreground: "Text",
  muted: "Muted text",
  accent: "Accent",
  border: "Border",
};

/**
 * T3-style theme orb: one large gradient circle per family (light accent
 * glowing into the dark canvas), a ring around the circle — not the card —
 * when selected, and a small sun/moon badge for the resolved mode.
 */
function ThemeOrb({
  light,
  dark,
  selected,
  resolved,
  glowAccent,
}: {
  light: Palette;
  dark: Palette;
  selected: boolean;
  resolved: ResolvedMode;
  /** Live accent override, so the selected orb previews what is applied. */
  glowAccent?: string;
}) {
  const palette = resolved === "dark" ? dark : light;
  const glow = glowAccent ?? palette.accent;
  return (
    <span className="relative mx-auto mt-5 block size-24" aria-hidden="true">
      <span
        className="absolute -inset-1.5 rounded-full border-2 transition-colors"
        style={{ borderColor: selected ? glow : "transparent" }}
      />
      <span
        className="absolute inset-0 rounded-full"
        style={{
          background: `radial-gradient(circle at 35% 78%, ${glow} 0%, color-mix(in srgb, ${glow} 45%, ${palette.sidebar}) 55%, color-mix(in srgb, ${glow} 20%, ${palette.canvas}) 100%)`,
          boxShadow:
            resolved === "dark"
              ? "inset 0 0 24px rgba(0,0,0,0.45), inset 0 0 0 1px rgba(255,255,255,0.14)"
              : "inset 0 0 24px rgba(0,0,0,0.18), inset 0 0 0 1px rgba(0,0,0,0.10)",
        }}
      />
      <span
        className="absolute -bottom-0.5 -right-0.5 flex size-7 items-center justify-center rounded-full border border-border text-foreground"
        style={{ background: resolved === "dark" ? "#000" : "#fff" }}
      >
        <Icon name={resolved === "dark" ? "moon" : "sun"} className="size-4" />
      </span>
    </span>
  );
}

function ThemeCard({
  name,
  description,
  light,
  dark,
  selected,
  resolved,
  glowAccent,
  ariaLabel,
  onPick,
}: {
  name: string;
  description: string;
  light: Palette;
  dark: Palette;
  selected: boolean;
  resolved: ResolvedMode;
  glowAccent?: string;
  ariaLabel?: string;
  onPick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onPick}
      aria-pressed={selected}
      aria-label={ariaLabel ?? `${name} theme`}
      className="group rounded-2xl border border-border bg-canvas text-left outline-none transition-colors hover:border-muted focus-visible:ring-2 focus-visible:ring-accent"
    >
      <ThemeOrb light={light} dark={dark} selected={selected} resolved={resolved} glowAccent={glowAccent} />
      <span className="block px-3 pb-3 pt-4">
        <span className="flex items-center gap-2">
          <span className="min-w-0 truncate text-sm font-medium text-foreground">{name}</span>
          {selected && <Badge tone="accent">Selected</Badge>}
        </span>
        <span className="mt-0.5 block text-xs text-muted">{description}</span>
      </span>
    </button>
  );
}

function SliderRow({
  label,
  hint,
  value,
  display,
  min,
  max,
  step = 1,
  onChange,
}: {
  label: string;
  hint: string;
  value: number;
  display: string;
  min: number;
  max: number;
  step?: number;
  onChange: (value: number) => void;
}) {
  return (
    <div className="flex items-center justify-between gap-4 border-b border-border py-3 last:border-b-0">
      <div className="min-w-0">
        <p className="text-sm text-foreground">{label}</p>
        <p className="mt-0.5 text-sm text-muted">{hint}</p>
      </div>
      <div className="flex w-56 shrink-0 items-center gap-2">
        <input
          type="range"
          aria-label={label}
          min={min}
          max={max}
          step={step}
          value={value}
          onChange={(event) => onChange(Number(event.currentTarget.value))}
          className="min-w-0 flex-1 [accent-color:var(--color-accent)]"
        />
        <span className="w-12 shrink-0 text-right text-sm tabular-nums text-foreground">
          {display}
        </span>
      </div>
    </div>
  );
}

function SectionLabel({ children }: { children: ReactNode }) {
  return (
    <p className="mb-2 text-11 font-medium uppercase tracking-wide text-muted">{children}</p>
  );
}

export function AppearanceSettings() {
  const appearance = useAppearance();
  const prefs = usePrefs();
  const [resolved, setResolved] = useState<ResolvedMode>(() => resolvedAppearanceMode());
  const [importedName, setImportedName] = useState<string | null>(
    () => loadImportedTheme()?.name ?? null,
  );
  const [notice, setNotice] = useState("");
  const [fontSize, setFontSize] = useState<FontSize>(() => currentFontSize());
  const [editorOpen, setEditorOpen] = useState(true);

  // Editor draft: null until the first picker change, then it live-previews.
  const [draft, setDraft] = useState<EditorColors | null>(null);
  const [draftName, setDraftName] = useState("");
  const [hexText, setHexText] = useState<Partial<Record<EditorToken, string>>>({});

  const [importText, setImportText] = useState("");
  const [importReport, setImportReport] = useState<ThemeImportReport | null>(null);
  const [importAppearance, setImportAppearance] = useState<AppearanceState | null>(null);
  const [importErrors, setImportErrors] = useState<string[]>([]);

  const [cssText, setCssText] = useState(() => appearance.customCss);
  const [cssReport, setCssReport] = useState<CustomCssResult | null>(null);

  // Every non-editor appearance change (family, mode, accent, sliders,
  // reduce-motion, import, custom CSS, reset) discards the editor draft
  // first, so the preview/badge can never describe a state that is no
  // longer painting. Unsaved editor state is more than the color draft:
  // a name-only edit and an invalid/partial hex entry count too. Refs
  // mirror all three so event listeners (whose closures predate the
  // typing) discard exactly what is on screen.
  const draftRef = useRef<EditorColors | null>(null);
  const draftNameRef = useRef("");
  const hexTextRef = useRef<Partial<Record<EditorToken, string>>>({});
  const draftBaseRef = useRef<string | null>(null);
  const hasUnsavedEditor = () =>
    Boolean(
      draftRef.current ||
        draftNameRef.current ||
        Object.keys(hexTextRef.current).length > 0,
    );
  // Remember the saved appearance the first unsaved edit was based on,
  // so an appearance change from elsewhere can tell it is stale.
  const markDraftBase = () => {
    if (!hasUnsavedEditor()) draftBaseRef.current = JSON.stringify(appearance);
  };
  const clearDraftState = () => {
    draftRef.current = null;
    draftNameRef.current = "";
    hexTextRef.current = {};
    draftBaseRef.current = null;
    setDraft(null);
    setDraftName("");
    setHexText({});
  };
  const discardDraft = () => {
    if (!hasUnsavedEditor()) return;
    clearDraftState();
    previewAppearance(null);
  };

  useEffect(() => {
    const sync = () => {
      setResolved(resolvedAppearanceMode());
      setImportedName(loadImportedTheme()?.name ?? null);
    };
    // An appearance change from elsewhere (command palette) repaints the
    // saved state over the preview; discard unsaved editor state based
    // on the old one (color draft, name-only edit, partial hex alike).
    if (
      hasUnsavedEditor() &&
      draftBaseRef.current &&
      JSON.stringify(appearance) !== draftBaseRef.current
    ) {
      discardDraft();
    }
    sync();
    // An import applied/cleared elsewhere (the import card below), an
    // external prefs change, or the OS color scheme flipping (which
    // repaints the saved state while mode is "system") all paint over
    // the preview; discard the draft so the badge never claims a
    // preview that is not on screen, then resync the resolved mode —
    // the system hint, accent swatches and editor label all read it.
    const external = () => {
      discardDraft();
      sync();
    };
    const scheme =
      typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-color-scheme: light)")
        : null;
    window.addEventListener(IMPORTED_THEME_EVENT, external);
    window.addEventListener(PREFS_EVENT, external);
    scheme?.addEventListener("change", external);
    return () => {
      window.removeEventListener(IMPORTED_THEME_EVENT, external);
      window.removeEventListener(PREFS_EVENT, external);
      scheme?.removeEventListener("change", external);
    };
    // discardDraft/hasUnsavedEditor read refs and stable setters only.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [appearance]);

  // Keep the zoom select in sync when changed from the command palette.
  useEffect(() => {
    const sync = () => setFontSize(currentFontSize());
    window.addEventListener(FONT_SIZE_EVENT, sync);
    return () => window.removeEventListener(FONT_SIZE_EVENT, sync);
  }, []);

  // Leaving Settings mid-preview restores the saved appearance.
  useEffect(() => () => previewAppearance(null), []);

  const family = familyById(appearance.familyId);
  const currentVars = useMemo(
    () => resolveAppearanceVars(appearance, resolved),
    [appearance, resolved],
  );
  const editorBase: Record<EditorToken, string> = {
    canvas: currentVars["--color-canvas"]!.slice(0, 7),
    surface: currentVars["--color-surface"]!.slice(0, 7),
    foreground: currentVars["--color-foreground"]!.slice(0, 7),
    muted: currentVars["--color-muted"]!.slice(0, 7),
    accent: currentVars["--color-accent"]!.slice(0, 7),
    border: currentVars["--color-border"]!.slice(0, 7),
  };
  const editorColors: Record<EditorToken, string> = { ...editorBase, ...draft };
  const customName = draftName.trim() || appearance.custom?.name || "Custom theme";
  // A name-only edit is saveable on its own (rename, or name the current
  // colors) — it must not need a throwaway color tweak to enable Save.
  const nameEdited =
    draftName.trim() !== "" && draftName.trim() !== (appearance.custom?.name ?? "");

  const previewDraft = (colors: EditorColors, name: string) => {
    previewAppearance({
      ...appearance,
      customActive: true,
      custom: {
        ...appearance.custom,
        name,
        [resolved]: { ...appearance.custom?.[resolved], ...colors },
      },
    });
  };

  const onEditorColor = (token: EditorToken, value: string) => {
    markDraftBase();
    const next = { ...draft, [token]: value };
    draftRef.current = next;
    setDraft(next);
    hexTextRef.current = { ...hexTextRef.current, [token]: value };
    setHexText(hexTextRef.current);
    previewDraft(next, customName);
  };

  const saveDraft = () => {
    if (!draft && !nameEdited) return;
    if (!draft && appearance.custom) {
      // Rename only: keep the saved colors exactly as they are.
      updateAppearance(
        {
          customActive: true,
          custom: { ...appearance.custom, name: customName },
        },
        { clearImported: true },
      );
      clearDraftState();
      setNotice(`Custom theme renamed to “${customName}”.`);
      return;
    }
    // With a color draft, only the tokens actually edited are saved:
    // baking in the resolved values of untouched tokens would freeze
    // today's accent/contrast/glass/custom-CSS into the custom theme.
    // A name-only first save has no edited tokens and no saved colors
    // to preserve, so it snapshots the six editor colors currently on
    // screen for this mode — that is the theme being named. A token
    // custom CSS set to var(--…) has no hex to snapshot; the family's
    // own value stands in for it.
    const snapshot: EditorColors = Object.fromEntries(
      EDITOR_TOKENS.map((token) => [
        token,
        /^#[0-9a-f]{6}$/i.test(editorBase[token])
          ? editorBase[token]
          : family[resolved][token],
      ]),
    );
    updateAppearance(
      {
        customActive: true,
        custom: {
          ...appearance.custom,
          name: customName,
          [resolved]: draft
            ? { ...appearance.custom?.[resolved], ...draft }
            : snapshot,
        },
      },
      { clearImported: true },
    );
    clearDraftState();
    setNotice(
      `Custom theme “${customName}” saved for ${resolved} mode. The other mode keeps the ${family.name} pairing until you edit it there.`,
    );
  };

  const checkImport = () => {
    setNotice("");
    const asAppearance = parseAppearanceJson(importText);
    if (asAppearance) {
      setImportAppearance(asAppearance);
      setImportReport(null);
      setImportErrors([]);
      return;
    }
    const result = parseThemeImport(importText);
    if (result.ok) {
      setImportReport(result.report);
      setImportAppearance(null);
      setImportErrors([]);
    } else {
      setImportReport(null);
      setImportAppearance(null);
      setImportErrors(result.errors);
    }
  };

  const applyImportAsCustom = () => {
    if (!importReport) return;
    discardDraft();
    const vars = importReport.theme.vars;
    const pick = (token: string, fallback: string) =>
      (vars[token] ?? fallback).slice(0, 7);
    updateAppearance(
      {
        mode: importReport.theme.base,
        customActive: true,
        custom: {
          ...appearance.custom,
          name: importReport.theme.name,
          [importReport.theme.base]: {
            canvas: pick("--color-canvas", editorBase.canvas),
            surface: pick("--color-surface", editorBase.surface),
            foreground: pick("--color-foreground", editorBase.foreground),
            muted: pick("--color-muted", editorBase.muted),
            accent: pick("--color-accent", editorBase.accent),
            border: pick("--color-border", editorBase.border),
          },
        },
      },
      { clearImported: true },
    );
    setNotice(`“${importReport.theme.name}” saved as your custom theme.`);
  };

  const checkCss = () => setCssReport(parseCustomCss(cssText));

  const applyCss = () => {
    discardDraft();
    const report = parseCustomCss(cssText);
    setCssReport(report);
    if (report.accepted === 0) {
      setNotice("No safe declarations to apply — see the rejected lines below.");
      return;
    }
    const serialized = serializeCustomCss(report);
    updateAppearance({ customCss: serialized }, { clearImported: true });
    setCssText(serialized);
    setNotice(
      report.rejected.length > 0
        ? `Applied ${report.accepted} safe declaration(s); ${report.rejected.length} line(s) were rejected and left out.`
        : `Custom CSS applied (${report.accepted} declaration(s)).`,
    );
  };

  return (
    <div className="flex flex-col gap-6">
      <Card
        title="Theme"
        description="Pick a family — each one pairs a light and a dark palette. Saved on this device."
      >
        <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
          <div
            role="group"
            aria-label="Color mode"
            className="inline-flex rounded-lg border border-border bg-canvas p-0.5"
          >
            {MODES.map((mode) => (
              <button
                key={mode.id}
                type="button"
                aria-pressed={appearance.mode === mode.id}
                onClick={() => {
                  discardDraft();
                  updateAppearance({ mode: mode.id });
                }}
                className={`rounded-md px-3 py-1 text-sm outline-none focus-visible:ring-2 focus-visible:ring-accent ${
                  appearance.mode === mode.id
                    ? "bg-accent font-medium text-onaccent"
                    : "text-muted hover:text-foreground"
                }`}
              >
                {mode.label}
              </button>
            ))}
          </div>
          <p className="text-sm text-muted">
            {appearance.mode === "system"
              ? `Following the system — currently ${resolved}.`
              : `Always ${resolved}, whatever the system says.`}
          </p>
        </div>

        {importedName && (
          <p className="mb-3 rounded-lg border border-border bg-canvas px-3 py-2 text-sm text-muted">
            Imported theme <strong className="text-foreground">{importedName}</strong> is
            painting over this family. Picking a family, saving a custom theme or resetting
            clears it; sliders and mode keep it on top. Editor previews pause it until you
            save or discard.
          </p>
        )}

        <div className="grid grid-cols-2 gap-3 md:grid-cols-3">
          {THEME_FAMILIES.map((candidate) => (
            <ThemeCard
              key={candidate.id}
              name={candidate.name}
              description={candidate.description}
              light={candidate.light}
              dark={candidate.dark}
              resolved={resolved}
              glowAccent={
                !appearance.customActive && appearance.familyId === candidate.id
                  ? currentVars["--color-accent"]
                  : undefined
              }
              selected={!appearance.customActive && appearance.familyId === candidate.id}
              onPick={() => {
                discardDraft();
                updateAppearance(
                  { familyId: candidate.id, customActive: false },
                  { clearImported: true },
                );
                setNotice(`${candidate.name} theme applied.`);
              }}
            />
          ))}
          {appearance.custom && (
            <ThemeCard
              name={appearance.custom.name}
              description={`Your edited colors, over ${family.name}`}
              light={{
                ...family.light,
                canvas: appearance.custom.light?.canvas ?? family.light.canvas,
                sidebar: appearance.custom.light?.surface ?? family.light.sidebar,
                accent: appearance.custom.light?.accent ?? family.light.accent,
              }}
              dark={{
                ...family.dark,
                canvas: appearance.custom.dark?.canvas ?? family.dark.canvas,
                sidebar: appearance.custom.dark?.surface ?? family.dark.sidebar,
                accent: appearance.custom.dark?.accent ?? family.dark.accent,
              }}
              resolved={resolved}
              glowAccent={appearance.customActive ? currentVars["--color-accent"] : undefined}
              ariaLabel={`${appearance.custom.name} custom theme`}
              selected={appearance.customActive}
              onPick={() => {
                discardDraft();
                updateAppearance({ customActive: true }, { clearImported: true });
                setNotice(`Custom theme \u201c${appearance.custom!.name}\u201d applied.`);
              }}
            />
          )}
        </div>

        <div className="mt-4 flex flex-wrap items-center justify-between gap-2">
          <p className="text-sm text-muted">
            Reset returns to Rally dark with solid surfaces and no custom CSS.
          </p>
          <Button
            size="xs"
            variant="ghost"
            onClick={() => {
              discardDraft();
              resetAppearance();
              setCssText("");
              setCssReport(null);
              setNotice("Appearance reset to the Rally defaults.");
            }}
          >
            Reset appearance
          </Button>
        </div>
      </Card>

      <Card
        title="Accent & surfaces"
        description="Fine-tune the family without leaving it. Everything applies live."
        actions={
          appearance.customCss ? <Badge tone="accent">Custom CSS active</Badge> : undefined
        }
      >
        <SectionLabel>Accent color</SectionLabel>
        <div className="mb-2 flex flex-wrap gap-2" role="group" aria-label="Accent color">
          {ACCENT_CHOICES.map((accent) => {
            const fill =
              accent[resolved] ?? family[resolved].accent;
            const selected = appearance.accentId === accent.id;
            return (
              <button
                key={accent.id}
                type="button"
                aria-pressed={selected}
                aria-label={`${accent.name} accent`}
                title={accent.name}
                onClick={() => {
                  discardDraft();
                  updateAppearance({ accentId: accent.id });
                }}
                className="group flex flex-col items-center gap-1.5 rounded-lg px-1.5 py-1 outline-none focus-visible:ring-2 focus-visible:ring-accent"
              >
                <span
                  className={`block size-9 rounded-full border-2 p-0.5 transition-colors ${
                    selected ? "border-accent" : "border-transparent group-hover:border-muted"
                  }`}
                >
                  <span
                    className="block size-full rounded-full shadow-[inset_0_0_8px_rgba(0,0,0,0.35)]"
                    style={{
                      background: `radial-gradient(circle at 35% 78%, ${fill} 0%, ${fill} 55%, ${family[resolved].canvas} 130%)`,
                    }}
                  />
                </span>
                <span className={`text-xs ${selected ? "text-foreground" : "text-muted"}`}>
                  {accent.name}
                </span>
              </button>
            );
          })}
        </div>

        <SliderRow
          label="Contrast"
          hint={
            appearance.contrast < 25
              ? "Warning: below 25, muted text can fall under the 4.5:1 readability floor."
              : "50 is the family as designed. Higher strengthens muted text and borders; lower softens them."
          }
          value={appearance.contrast}
          display={String(appearance.contrast)}
          min={0}
          max={100}
          onChange={(contrast) => {
            discardDraft();
            updateAppearance({ contrast });
          }}
        />
        <SliderRow
          label="Glass opacity"
          hint="100 is solid; lower makes the sidebar and cards translucent with a blur. Composer and popovers stay solid."
          value={appearance.glassOpacity}
          display={`${appearance.glassOpacity}%`}
          min={40}
          max={100}
          onChange={(glassOpacity) => {
            discardDraft();
            updateAppearance({ glassOpacity });
          }}
        />
        <SliderRow
          label="Panel animations"
          hint="How long side panels take to slide in. Reduce motion overrides this to 0."
          value={appearance.panelAnimationMs}
          display={`${appearance.panelAnimationMs}ms`}
          min={0}
          max={400}
          step={10}
          onChange={(panelAnimationMs) => {
            discardDraft();
            updateAppearance({ panelAnimationMs });
          }}
        />
      </Card>

      <Card title="Motion & zoom" description="Movement and overall scale.">
        <Row label="Reduce motion" hint="Turn off animations and transitions across the app.">
          <Toggle
            label="Reduce motion"
            checked={prefs.reduceMotion}
onChange={(value) => {
              discardDraft();
              setPref("reduceMotion", value);
            }}
          />
        </Row>
        <Row label="App zoom" hint="Scale the entire workspace, not just text. Saved on this device.">
          <Select
            value={fontSize}
            onChange={(event) => {
              const next = event.currentTarget.value as FontSize;
              setFontSize(next);
              applyFontSize(next);
              setNotice(
                `App zoom set to ${FONT_SIZES.find((size) => size.value === next)?.label ?? next}.`,
              );
            }}
            aria-label="App zoom"
          >
            {FONT_SIZES.map((size) => (
              <option key={size.value} value={size.value}>
                {size.label}
              </option>
            ))}
          </Select>
        </Row>
      </Card>

      <Card
        title="Theme editor"
        description="Edit the key colors with live preview, export or import JSON, or set safe CSS variables."
        actions={
          <Button
            size="xs"
            variant="ghost"
            aria-expanded={editorOpen}
onClick={() => {
              if (editorOpen) discardDraft();
              setEditorOpen((open) => !open);
            }}
          >
            {editorOpen ? "Collapse" : "Expand"}
          </Button>
        }
      >
        {editorOpen && (
          <div className="space-y-5">
            <div>
              <SectionLabel>{`Colors — ${resolved} mode`}</SectionLabel>
              <div className="mb-3 flex flex-wrap items-center gap-2">
                <label className="text-sm text-foreground" htmlFor="custom-theme-name">
                  Name
                </label>
                <input
                  id="custom-theme-name"
                  value={draftName}
                  placeholder={appearance.custom?.name ?? "Custom theme"}
                  onChange={(event) => {
                    markDraftBase();
                    draftNameRef.current = event.currentTarget.value;
                    setDraftName(event.currentTarget.value);
                  }}
                  className="h-8 w-48 rounded-lg border border-border bg-canvas px-2.5 text-sm text-foreground outline-none placeholder:text-muted focus:border-accent"
                />
                {draft && (
                  <Badge tone="accent">
                    {importedName
                      ? "Previewing — imported theme paused, not saved yet"
                      : "Previewing — not saved yet"}
                  </Badge>
                )}
              </div>
              <div className="grid grid-cols-2 gap-3 md:grid-cols-3">
                {EDITOR_TOKENS.map((token) => (
                  <div key={token} className="flex items-center gap-2">
                    <input
                      type="color"
                      aria-label={`${EDITOR_LABELS[token]} color`}
                      value={editorColors[token]}
                      onChange={(event) => onEditorColor(token, event.currentTarget.value)}
                      className="h-8 w-10 shrink-0 cursor-pointer rounded-md border border-border bg-canvas p-0.5"
                    />
                    <div className="min-w-0">
                      <p className="text-sm text-foreground">{EDITOR_LABELS[token]}</p>
                      <input
                        aria-label={`${EDITOR_LABELS[token]} hex value`}
                        value={hexText[token] ?? editorColors[token]}
                        spellCheck={false}
                        dir="ltr"
                        onChange={(event) => {
                          const value = event.currentTarget.value;
                          markDraftBase();
                          hexTextRef.current = { ...hexTextRef.current, [token]: value };
                          setHexText(hexTextRef.current);
                          if (/^#[0-9a-fA-F]{6}$/.test(value)) {
                            onEditorColor(token, value.toLowerCase());
                          }
                        }}
                        className="bidi-isolate w-20 bg-transparent font-mono text-xs text-muted outline-none focus:text-foreground"
                      />
                    </div>
                  </div>
                ))}
              </div>
              <div className="mt-3 flex flex-wrap gap-2">
                <Button size="xs" disabled={!draft && !nameEdited} onClick={saveDraft}>
                  Save custom theme
                </Button>
                <Button
                  size="xs"
                  variant="ghost"
                  disabled={!draft && !draftName && Object.keys(hexText).length === 0}
                  onClick={discardDraft}
                >
                  Discard preview
                </Button>
                <Button
                  size="xs"
                  variant="ghost"
                  onClick={() =>
                    downloadTextFile(
                      `${customName.replace(/[^\w-]+/g, "-").toLowerCase() || "rally"}-theme.json`,
                      exportImportedTheme({
                        name: customName,
                        base: resolved,
                        vars: exportableVars(
                          draft
                            ? {
                                ...appearance,
                                customActive: true,
                                custom: {
                                  name: customName,
                                  ...appearance.custom,
                                  [resolved]: {
                                    ...appearance.custom?.[resolved],
                                    ...draft,
                                  },
                                },
                              }
                            : appearance,
                          resolved,
                        ),
                      }),
                    )
                  }
                >
                  Export theme JSON
                </Button>
                {appearance.custom && (
                  <Button
                    size="xs"
                    variant="ghost"
                    onClick={() => {
                      discardDraft();
                      updateAppearance(
                        { custom: null, customActive: false },
                        { clearImported: true },
                      );
                      setNotice("Saved custom theme removed.");
                    }}
                  >
                    Remove custom theme
                  </Button>
                )}
              </div>
            </div>

            <div>
              <SectionLabel>Import theme JSON</SectionLabel>
              <p className="mb-2 text-sm text-muted">
                Paste a rally theme export or a VS Code theme. You get the same contrast and
                RTL report as the import card below before anything applies.
              </p>
              <textarea
                aria-label="Import theme JSON"
                value={importText}
                onChange={(event) => {
                  setImportText(event.currentTarget.value);
                  setImportReport(null);
                  setImportAppearance(null);
                  setImportErrors([]);
                }}
                placeholder='{"rallyTheme": 1, "name": "Mine", "base": "dark", "vars": { "--color-canvas": "#101418", … }}'
                rows={4}
                dir="ltr"
                spellCheck={false}
                className="bidi-isolate w-full rounded-lg border border-border bg-canvas px-2.5 py-2 font-mono text-11 text-foreground outline-none placeholder:text-muted focus-within:border-accent"
              />
              <div className="mt-2 flex flex-wrap gap-2">
                <Button size="xs" disabled={!importText.trim()} onClick={checkImport}>
                  Check import
                </Button>
              </div>
              {importErrors.length > 0 && (
                <div role="alert" className="mt-2 space-y-1">
                  {importErrors.map((error) => (
                    <p key={error} className="text-sm text-danger">
                      {error}
                    </p>
                  ))}
                </div>
              )}
              {importAppearance && (
                <div className="mt-3 flex flex-wrap items-center gap-2">
                  <span className="text-sm text-foreground">
                    Appearance settings: {familyById(importAppearance.familyId).name},{" "}
                    {importAppearance.mode} mode, contrast {importAppearance.contrast}.
                  </span>
                  <Button
                    size="xs"
                    onClick={() => {
                      discardDraft();
                      updateAppearance(importAppearance, { clearImported: true });
                      setCssText(importAppearance.customCss);
                      setNotice("Imported appearance settings applied.");
                    }}
                  >
                    Apply appearance settings
                  </Button>
                </div>
              )}
              {importReport && (
                <div className="mt-3 space-y-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-sm font-medium text-foreground">
                      {importReport.theme.name}
                    </span>
                    <Badge tone="muted">{importReport.theme.base} base</Badge>
                    <Badge tone="muted">{importReport.mappedKeys.length} colors mapped</Badge>
                    <Badge tone={importReport.rtlSafe ? "accent" : "muted"}>
                      {importReport.rtlSafe ? "RTL-safe" : "RTL check failed"}
                    </Badge>
                    <span dir="rtl" lang="ar" className="text-sm text-muted">
                      مراجعة سكريبت الحلقة قبل النشر
                    </span>
                  </div>
                  <div className="space-y-1">
                    {importReport.contrast.map((check) => (
                      <p key={check.label} className="flex flex-wrap items-center gap-2 text-xs">
                        <Badge tone={check.pass ? "accent" : "muted"}>
                          {check.pass ? "Pass" : "Low"}
                        </Badge>
                        <span className="min-w-0 flex-1 text-muted">{check.label}</span>
                        <span className="tabular-nums text-foreground">
                          {check.ratio}:1{" "}
                          <span className="text-muted">(aim {check.required}:1)</span>
                        </span>
                      </p>
                    ))}
                  </div>
                  {importReport.warnings.map((warning) => (
                    <p key={warning} className="text-xs text-warning">
                      {warning}
                    </p>
                  ))}
                  <div className="flex flex-wrap gap-2">
                    <Button size="xs" onClick={applyImportAsCustom}>
                      Apply as custom theme
                    </Button>
                    <Button
                      size="xs"
                      variant="ghost"
                      onClick={() => {
                        discardDraft();
                        applyImportedTheme(importReport.theme);
                        setNotice(
                          `${importReport.theme.name} applied as an imported theme over the family.`,
                        );
                      }}
                    >
                      Apply as imported theme
                    </Button>
                  </div>
                </div>
              )}
            </div>

            <div>
              <SectionLabel>Custom CSS (safe subset)</SectionLabel>
              <p className="mb-2 text-sm text-muted">
                Only CSS variables may be set — <code className="font-mono text-xs">--color-*</code>{" "}
                (alpha at least 0.5, no var() cycles),{" "}
                <code className="font-mono text-xs">--radius-*</code> and font stacks — in{" "}
                <code className="font-mono text-xs">:root</code> or{" "}
                <code className="font-mono text-xs">html[data-theme="dark"]</code> blocks, one
                declaration per line. No external files, selectors or regular properties;
                unsafe lines are rejected and reported, never applied.
              </p>
              <textarea
                aria-label="Custom CSS"
                value={cssText}
                onChange={(event) => {
                  setCssText(event.currentTarget.value);
                  setCssReport(null);
                }}
                placeholder={":root {\n  --color-accent: #ff8800;\n  --radius-lg: 14px;\n}"}
                rows={5}
                dir="ltr"
                spellCheck={false}
                className="bidi-isolate w-full rounded-lg border border-border bg-canvas px-2.5 py-2 font-mono text-11 text-foreground outline-none placeholder:text-muted focus-within:border-accent"
              />
              <div className="mt-2 flex flex-wrap gap-2">
                <Button size="xs" disabled={!cssText.trim()} onClick={checkCss}>
                  Check CSS
                </Button>
                <Button size="xs" variant="ghost" disabled={!cssText.trim()} onClick={applyCss}>
                  Apply CSS
                </Button>
                <Button
                  size="xs"
                  variant="ghost"
                  disabled={!appearance.customCss}
                  onClick={() => {
                    discardDraft();
                    updateAppearance({ customCss: "" });
                    setCssText("");
                    setCssReport(null);
                    setNotice("Custom CSS removed.");
                  }}
                >
                  Clear CSS
                </Button>
              </div>
              {cssReport && (
                <div className="mt-3 space-y-1" role="status">
                  <p className="text-sm text-foreground">
                    {cssReport.accepted} safe declaration(s)
                    {cssReport.rejected.length > 0 &&
                      `, ${cssReport.rejected.length} rejected line(s)`}
                    .
                  </p>
                  {cssReport.rejected.map((entry) => (
                    <p key={`${entry.line}-${entry.text}`} className="text-xs text-danger">
                      Line {entry.line}: <code className="font-mono">{entry.text}</code> —{" "}
                      {entry.reason}
                    </p>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}
      </Card>

      {notice && (
        <p role="status" className="px-1 text-sm text-muted">
          {notice}
        </p>
      )}
    </div>
  );
}
