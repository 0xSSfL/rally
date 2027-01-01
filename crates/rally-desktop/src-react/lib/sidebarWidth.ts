/** Left sidebar width: drag/keyboard resize, persisted across restarts. */
export const SIDEBAR_WIDTH_KEY = "rally.sidebar-width";
export const SIDEBAR_DEFAULT_WIDTH = 240;
export const SIDEBAR_MIN_WIDTH = 180;
export const SIDEBAR_MAX_WIDTH = 420;
/**
 * Collapsed rail width as a CSS length. It is rem-based (`w-14` =
 * 14 × --spacing), and the root font size is 13px, so the rail is
 * 45.5px — publishing a px constant here would reintroduce exactly
 * the dock mismatch this module exists to remove.
 */
export const SIDEBAR_COLLAPSED_WIDTH = "calc(var(--spacing) * 14)";
/**
 * CSS variable the sidebar publishes its effective width on, so fixed
 * chrome that must dock against it (the terminal drawer) follows the
 * real width — resized, collapsed, or 70vw-capped — instead of assuming
 * the 240px default / 56px rail from a viewport breakpoint.
 */
export const SIDEBAR_WIDTH_VAR = "--rally-sidebar-width";
/**
 * Transition duration for width changes, published alongside the width:
 * the panel animation duration normally (collapse/expand/keyboard steps
 * animate sidebar and docked chrome together, flush throughout), 0ms
 * while drag-resizing so docked chrome tracks the pointer exactly.
 */
export const SIDEBAR_TRANSITION_VAR = "--rally-sidebar-transition-duration";

/** Effective sidebar width as a CSS length, exactly as the aside renders. */
export function sidebarCssWidth(collapsed: boolean, width: number): string {
  return collapsed
    ? SIDEBAR_COLLAPSED_WIDTH
    : `min(${clampSidebarWidth(width)}px, 70vw)`;
}

export function clampSidebarWidth(value: number): number {
  if (!Number.isFinite(value)) return SIDEBAR_DEFAULT_WIDTH;
  return Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, Math.round(value)));
}

export function storedSidebarWidth(): number {
  try {
    const stored = Number(window.localStorage.getItem(SIDEBAR_WIDTH_KEY));
    if (stored > 0) return clampSidebarWidth(stored);
  } catch {
    // Storage can be unavailable; fall back to the default.
  }
  return SIDEBAR_DEFAULT_WIDTH;
}

export function persistSidebarWidth(width: number): void {
  try {
    window.localStorage.setItem(SIDEBAR_WIDTH_KEY, String(clampSidebarWidth(width)));
  } catch {
    // Persisting is best effort.
  }
}
