/**
 * Settings › Appearance › Import a VS Code theme. User-chosen import only:
 * rally's built-in palettes are untouched, the imported colors paint over
 * them as CSS variables, and Reset returns exactly to the built-in design.
 * Parsing/contrast/RTL rules live in lib/themeImport.ts; this card shows
 * the report before anything applies, including a live Arabic sample so
 * RTL text is judged with the imported colors, not assumed.
 */
import { useEffect, useRef, useState } from "react";

import { downloadTextFile } from "../../lib/exportSession";
import {
  applyImportedTheme,
  clearImportedTheme,
  exportImportedTheme,
  IMPORTED_THEME_EVENT,
  loadImportedTheme,
  parseThemeImport,
  type ImportedTheme,
  type ThemeImportReport,
} from "../../lib/themeImport";
import { Badge, Button, Card } from "../ui";

const SAMPLE_THEME = `{
  // A small VS Code theme — replace with your own *-color-theme.json
  "name": "Sample Midnight",
  "type": "dark",
  "colors": {
    "editor.background": "#101418",
    "editor.foreground": "#e8eef4",
    "sideBar.background": "#0b0e11",
    "sideBar.foreground": "#c9d4de",
    "editorWidget.background": "#161c22",
    "input.background": "#1b232c",
    "descriptionForeground": "#8fa3b3",
    "panel.border": "#232d36",
    "button.background": "#2a6cb5",
    "button.foreground": "#ffffff",
    "list.hoverBackground": "#182029",
    "list.activeSelectionBackground": "#1e3a52",
    "errorForeground": "#ff6b6b",
    "editorWarning.foreground": "#ffb454",
    "charts.green": "#4cc38a"
  },
  "tokenColors": []
}`;

export function ThemeImportSettings() {
  const [text, setText] = useState("");
  const [report, setReport] = useState<ThemeImportReport | null>(null);
  const [errors, setErrors] = useState<string[]>([]);
  const [applied, setApplied] = useState<ImportedTheme | null>(() => loadImportedTheme());
  const [notice, setNotice] = useState("");
  const fileRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const sync = () => setApplied(loadImportedTheme());
    window.addEventListener(IMPORTED_THEME_EVENT, sync);
    return () => window.removeEventListener(IMPORTED_THEME_EVENT, sync);
  }, []);

  const check = (value: string) => {
    setNotice("");
    const result = parseThemeImport(value);
    if (result.ok) {
      setReport(result.report);
      setErrors([]);
    } else {
      setReport(null);
      setErrors(result.errors);
    }
  };

  const onFile = async (file: File | undefined) => {
    if (!file) return;
    const value = await file.text();
    setText(value);
    check(value);
  };

  return (
    <Card
      title="Import a VS Code theme"
      description="Paste or open a VS Code *-color-theme.json. Only its colors are used — no external files are ever loaded — and Reset returns to rally's built-in palette."
    >
      {applied && (
        <div className="mb-3 flex flex-wrap items-center gap-2 rounded-lg border border-border bg-canvas px-3 py-2">
          <span className="min-w-0 flex-1 text-sm text-foreground">
            Imported theme active: <strong>{applied.name}</strong>{" "}
            <span className="text-muted">({applied.base} base)</span>
          </span>
          <Button
            size="xs"
            variant="ghost"
            onClick={() =>
              downloadTextFile(
                `${applied.name.replace(/[^\w-]+/g, "-").toLowerCase() || "rally"}-theme.json`,
                exportImportedTheme(applied),
              )
            }
          >
            Export
          </Button>
          <Button
            size="xs"
            variant="ghost"
            onClick={() => {
              clearImportedTheme();
              setNotice("Imported theme removed — back to the built-in palette.");
            }}
          >
            Reset to built-in
          </Button>
        </div>
      )}

      <label className="mb-1 block text-sm text-foreground" htmlFor="theme-import-text">
        Theme JSON
      </label>
      <textarea
        id="theme-import-text"
        value={text}
        onChange={(event) => setText(event.currentTarget.value)}
        placeholder='{"name": "My theme", "type": "dark", "colors": { "editor.background": "#101418", … }}'
        rows={6}
        dir="ltr"
        spellCheck={false}
        className="bidi-isolate w-full rounded-lg border border-border bg-canvas px-2.5 py-2 font-mono text-11 text-foreground outline-none placeholder:text-muted focus-within:border-accent"
      />
      <div className="mt-2 flex flex-wrap items-center gap-2">
        <Button size="xs" disabled={!text.trim()} onClick={() => check(text)}>
          Check theme
        </Button>
        <Button size="xs" variant="ghost" onClick={() => fileRef.current?.click()}>
          Open theme file…
        </Button>
        <input
          ref={fileRef}
          type="file"
          accept=".json,application/json"
          className="hidden"
          aria-label="Open VS Code theme file"
          onChange={(event) => void onFile(event.currentTarget.files?.[0])}
        />
        <Button
          size="xs"
          variant="ghost"
          onClick={() => {
            setText(SAMPLE_THEME);
            check(SAMPLE_THEME);
          }}
        >
          Load sample
        </Button>
      </div>

      {errors.length > 0 && (
        <div role="alert" className="mt-3 space-y-1">
          {errors.map((error) => (
            <p key={error} className="text-sm text-danger">
              {error}
            </p>
          ))}
        </div>
      )}
      {notice && (
        <p role="status" className="mt-3 text-sm text-muted">
          {notice}
        </p>
      )}

      {report && (
        <div className="mt-4 space-y-3">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-sm font-medium text-foreground">{report.theme.name}</span>
            <Badge tone="muted">{report.theme.base} base</Badge>
            <Badge tone="muted">{report.mappedKeys.length} colors mapped</Badge>
            {report.ignoredKeys > 0 && (
              <Badge tone="muted">{report.ignoredKeys} colors ignored</Badge>
            )}
            <Badge tone={report.rtlSafe ? "accent" : "muted"}>
              {report.rtlSafe ? "RTL-safe" : "RTL check failed"}
            </Badge>
          </div>

          {/* Preview swatches painted with the imported values themselves. */}
          <div
            className="flex flex-wrap items-center gap-2 rounded-lg border px-3 py-2"
            style={{
              background: report.theme.vars["--color-canvas"],
              color: report.theme.vars["--color-foreground"],
              borderColor: report.theme.vars["--color-border"],
            }}
          >
            <span className="text-sm">Preview text</span>
            <span className="text-sm" style={{ color: report.theme.vars["--color-muted"] }}>
              muted
            </span>
            <span
              className="rounded-md px-2 py-0.5 text-xs font-medium"
              style={{
                background: report.theme.vars["--color-accent"],
                color: report.theme.vars["--color-onaccent"],
              }}
            >
              Button
            </span>
            <span dir="rtl" lang="ar" className="text-sm">
              مراجعة سكريبت الحلقة في{" "}
              <span dir="ltr" className="bidi-isolate font-mono text-xs">
                src-react/routes/__root.tsx
              </span>{" "}
              قبل النشر
            </span>
          </div>

          <div className="space-y-1">
            {report.contrast.map((checkRow) => (
              <p key={checkRow.label} className="flex flex-wrap items-center gap-2 text-xs">
                <Badge tone={checkRow.pass ? "accent" : "muted"}>
                  {checkRow.pass ? "Pass" : "Low"}
                </Badge>
                <span className="min-w-0 flex-1 text-muted">{checkRow.label}</span>
                <span className="tabular-nums text-foreground">
                  {checkRow.ratio}:1 <span className="text-muted">(aim {checkRow.required}:1)</span>
                </span>
              </p>
            ))}
          </div>

          {report.warnings.map((warning) => (
            <p key={warning} className="text-xs text-warning">
              {warning}
            </p>
          ))}

          <div className="flex flex-wrap gap-2">
            <Button
              size="xs"
              onClick={() => {
                applyImportedTheme(report.theme);
                setNotice(
                  `${report.theme.name} applied. Reset above returns to the built-in palette.`,
                );
              }}
            >
              Apply imported theme
            </Button>
            <Button
              size="xs"
              variant="ghost"
              onClick={() =>
                downloadTextFile(
                  `${report.theme.name.replace(/[^\w-]+/g, "-").toLowerCase() || "rally"}-theme.json`,
                  exportImportedTheme(report.theme),
                )
              }
            >
              Export as rally theme
            </Button>
          </div>
        </div>
      )}
    </Card>
  );
}
