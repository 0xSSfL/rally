/**
 * Composer density from its *measured* width, not the viewport: with the
 * sidebar (240px) and right panel (~46vw) open at 1160px the composer is
 * only ~320px wide, so viewport breakpoints never fire and the footer
 * squeezes/wraps. The component feeds a ResizeObserver width in here.
 */
export type ComposerDensity = "wide" | "compact" | "tight";

export interface ComposerLayout {
  density: ComposerDensity;
  /** Quota badge on the model trigger (still in the picker menu). */
  showQuotaBadge: boolean;
  /** "effort: medium" vs just "medium" (bolt icon carries the meaning). */
  effortLabel: "full" | "short" | "icon";
  /** Model picker menu width, never wider than the composer itself. */
  pickerWidth: number;
  /** Provider column inside the picker. */
  providerColumnWidth: number;
}

export function composerLayout(width: number): ComposerLayout {
  const density: ComposerDensity = width >= 600 ? "wide" : width >= 440 ? "compact" : "tight";
  return {
    density,
    showQuotaBadge: density !== "tight",
    effortLabel: density === "wide" ? "full" : density === "compact" ? "short" : "icon",
    pickerWidth: Math.max(280, Math.min(520, width)),
    providerColumnWidth: density === "tight" ? 112 : 180,
  };
}
