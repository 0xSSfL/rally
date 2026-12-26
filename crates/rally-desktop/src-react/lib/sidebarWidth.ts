/** Left sidebar width: drag/keyboard resize, persisted across restarts. */
export const SIDEBAR_WIDTH_KEY = "rally.sidebar-width";
export const SIDEBAR_DEFAULT_WIDTH = 240;
export const SIDEBAR_MIN_WIDTH = 180;
export const SIDEBAR_MAX_WIDTH = 420;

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
