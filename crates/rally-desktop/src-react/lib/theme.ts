/**
 * Theme selection. The palettes live in index.css under `html[data-theme=…]`;
 * this module only persists the choice and reflects it on <html>.
 */
export type ThemeName = "dark" | "light";

export const THEMES: readonly ThemeName[] = ["dark", "light"];

const STORAGE_KEY = "rally.theme";

export function currentTheme(): ThemeName {
  try {
    const stored = localStorage.getItem(STORAGE_KEY);
    if (stored === "light" || stored === "dark") return stored;
  } catch {
    // Storage may be unavailable in a hardened webview.
  }
  return "dark";
}

export function applyTheme(name: ThemeName): void {
  document.documentElement.dataset.theme = name;
  try {
    localStorage.setItem(STORAGE_KEY, name);
  } catch {
    // Ignore quota / privacy-mode failures.
  }
}

export function initTheme(): void {
  applyTheme(currentTheme());
}

export function cycleTheme(): ThemeName {
  const next: ThemeName = currentTheme() === "dark" ? "light" : "dark";
  applyTheme(next);
  return next;
}

export function toggleTheme(): ThemeName {
  return cycleTheme();
}
