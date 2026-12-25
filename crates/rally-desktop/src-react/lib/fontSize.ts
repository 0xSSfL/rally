/**
 * User-selectable UI zoom level (shown as "Font size" in Settings). The scale
 * is applied with Tauri's native webview zoom, so the entire app scales —
 * panels, spacing, controls and canvas — without CSS side effects on layout.
 * This module persists the choice and applies it to the webview, like
 * lib/theme.ts does for palettes.
 */
import { getCurrentWebview } from "@tauri-apps/api/webview";

export type FontSize = "small" | "medium" | "large" | "extra-large";

export const FONT_SIZES: ReadonlyArray<{ value: FontSize; label: string; scale: number }> = [
  { value: "small", label: "Small", scale: 0.9 },
  { value: "medium", label: "Medium", scale: 1 },
  { value: "large", label: "Large", scale: 1.12 },
  { value: "extra-large", label: "Extra large", scale: 1.25 },
];

export const FONT_SIZE_EVENT = "rally:fontsize";

const STORAGE_KEY = "rally.font-size";

export function currentFontSize(): FontSize {
  try {
    const stored = localStorage.getItem(STORAGE_KEY);
    if (FONT_SIZES.some((size) => size.value === stored)) return stored as FontSize;
  } catch {
    // Storage may be unavailable in a hardened webview.
  }
  return "medium";
}

export function fontSizeScale(size: FontSize): number {
  return FONT_SIZES.find((candidate) => candidate.value === size)?.scale ?? 1;
}

/** Index of a size in the scale, falling back to Medium for an unknown value. */
export function fontSizeIndex(size: FontSize): number {
  const found = FONT_SIZES.findIndex((candidate) => candidate.value === size);
  return found >= 0
    ? found
    : FONT_SIZES.findIndex((candidate) => candidate.value === "medium");
}

/**
 * Move the UI zoom level one step toward Small (-1) or Extra large (+1),
 * clamped at both ends. Applies and persists via the shared font-size system.
 */
export function stepFontSize(direction: -1 | 1): FontSize {
  const current = fontSizeIndex(currentFontSize());
  const target = Math.min(FONT_SIZES.length - 1, Math.max(0, current + direction));
  const size = FONT_SIZES[target]?.value ?? "medium";
  applyFontSize(size);
  return size;
}

/** Reset the UI zoom level to Medium (the default). */
export function resetFontSize(): FontSize {
  applyFontSize("medium");
  return "medium";
}

export function applyFontSize(size: FontSize): void {
  const scale = fontSizeScale(size);
  // Native webview zoom scales everything and reflows correctly. Outside Tauri
  // (browser preview) `getCurrentWebview()` throws and the IPC call rejects —
  // both are harmless, so zoom is simply a no-op there.
  try {
    void getCurrentWebview()
      .setZoom(scale)
      .catch(() => {
        // Zoom permission missing or not running in Tauri: ignore silently.
      });
  } catch {
    // No Tauri internals in a plain browser: ignore silently.
  }
  window.dispatchEvent(new Event(FONT_SIZE_EVENT));
  try {
    localStorage.setItem(STORAGE_KEY, size);
  } catch {
    // Ignore quota / privacy-mode failures.
  }
}

export function initFontSize(): void {
  applyFontSize(currentFontSize());
}
