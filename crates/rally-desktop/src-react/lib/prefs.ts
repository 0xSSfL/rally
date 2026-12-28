/**
 * Persisted client preferences ("settings honesty" pass, audit W2).
 *
 * Every field here is a real, device-local preference: it is stored in
 * localStorage, survives navigation/reload, and has a consumer. Fields whose
 * consumer lives in another component (notifications, sidebar, composer,
 * reasoning folds) are read through {@link getPrefs} / {@link usePrefs};
 * fields this module can apply itself (reduce motion)
 * are applied by {@link applyClientPrefs} on every change and on
 * {@link initPrefs}.
 *
 * Do not add a field here without wiring its consumer — a persisted toggle
 * that changes nothing is the bug this module exists to fix.
 *
 * Two preferences live outside the blob under their own keys, because other
 * components consume them through a small standalone contract:
 * `rally.submitMode` ({@link getSubmitMode}) and
 * `rally.notificationPrivacy` ({@link getNotificationPrivacy}). Changing
 * either dispatches a `rally:prefs-changed` window event so the composer
 * and notification surfaces react live.
 */
import { useSyncExternalStore } from "react";

export type ThreadSort = "recent" | "name" | "status";

/**
 * When event sounds may play (lib/sounds.ts owns the exact rule):
 * `"never"` silences every event sound, `"background"` (default) plays
 * turn-finished only when Rally is unfocused or another thread is open
 * while error/approval always play, and `"always"` plays every enabled
 * event even while watching that thread. Settings Preview ignores this.
 */
export type SoundWhen = "never" | "background" | "always";

export interface Prefs {
  /**
   * Legacy mirror of appearance `mode === "system"` (lib/appearance.ts
   * owns light/dark and keeps this in sync). This module never flips
   * `data-theme` itself — doing so fought imported themes.
   */
  followSystemTheme: boolean;
  /** Suppress CSS animations/transitions app-wide (see applyClientPrefs). */
  reduceMotion: boolean;
  /** Master switch for in-app toasts + desktop notifications. */
  notifications: boolean;
  /** Notify when a thread finishes a turn (`session.idle`). Needs `notifications`. */
  completionAlerts: boolean;
  /**
   * Master switch for generated notification sounds (lib/sounds.ts).
   * Independent of `notifications`: sound-only (no toasts) is a valid setup.
   */
  sounds: boolean;
  /** When event sounds may play; see {@link SoundWhen}. Needs `sounds`. */
  soundWhen: SoundWhen;
  /** Sound when a turn finishes (`session.idle`). Needs `sounds`. */
  soundDone: boolean;
  /** Sound when a turn fails (`session.execution.failed`). Needs `sounds`. */
  soundError: boolean;
  /**
   * Sound when work blocks on an answer (`permission.asked` /
   * `form.created`). Needs `sounds`.
   */
  soundApproval: boolean;
  /**
   * Reserved for incoming messages: no such event exists yet, so there is
   * deliberately no settings row for it. Kept so stored prefs round-trip.
   */
  soundMessage: boolean;
  /** Sound volume, 0–1. */
  soundVolume: number;
  /** Whether the left thread sidebar starts expanded. */
  showSidebar: boolean;
  /** Sidebar thread ordering. */
  threadSort: ThreadSort;
  /**
   * Legacy mirror of {@link SubmitMode}: true when Enter sends. Kept in
   * sync by {@link setSubmitMode} / {@link setPref} so older consumers and
   * the migration in {@link readSubmitMode} keep working. New code should
   * read {@link getSubmitMode} instead.
   */
  sendWithEnter: boolean;
  /** Show the collapsed "Thinking" reasoning fold in transcripts. */
  showReasoning: boolean;
  /**
   * Preferred model for new threads, as a catalog model id (`ModelInfo.id`,
   * the composer's convention — never the provider-side `modelID`); ""
   * means the server default. Always persisted together with
   * {@link Prefs.defaultModelProvider}: a bare id is ambiguous when two
   * providers offer the same id (a local preset must never resolve to a
   * same-named cloud model).
   */
  defaultModel: string;
  /**
   * Provider of {@link Prefs.defaultModel}; "" only for a legacy stored
   * pref that predates the pair (resolved only when unambiguous — see
   * lib/modelSelection.ts) or when no default model is set.
   */
  defaultModelProvider: string;
  /**
   * Text-to-speech read-aloud on replies. On by default (voice is
   * enabled by default); turning it off hides the read-aloud button.
   */
  readAloud: boolean;
}

export const DEFAULT_PREFS: Readonly<Prefs> = {
  followSystemTheme: false,
  reduceMotion: false,
  notifications: true,
  completionAlerts: true,
  sounds: true,
  soundWhen: "background",
  soundDone: true,
  soundError: true,
  soundApproval: true,
  soundMessage: true,
  soundVolume: 0.5,
  showSidebar: true,
  threadSort: "recent",
  sendWithEnter: true,
  // Reasoning folds are shown today, so the honest default is on.
  showReasoning: true,
  defaultModel: "",
  defaultModelProvider: "",
  readAloud: true,
};

export const PREFS_STORAGE_KEY = "rally.prefs.v1";
export const PREFS_EVENT = "rally:prefs";

/**
 * How the composer submits: `"enter"` sends on Enter (Shift+Enter inserts
 * a newline); `"mod-enter"` sends on Ctrl/Cmd+Enter and Enter inserts a
 * newline.
 */
export type SubmitMode = "enter" | "mod-enter";

export const SUBMIT_MODE_STORAGE_KEY = "rally.submitMode";
export const NOTIFICATION_PRIVACY_STORAGE_KEY = "rally.notificationPrivacy";
/** Window event dispatched whenever submit mode / notification privacy change. */
export const PREFS_CHANGED_EVENT = "rally:prefs-changed";

const THREAD_SORTS: readonly ThreadSort[] = ["recent", "name", "status"];
const SOUND_WHENS: readonly SoundWhen[] = ["never", "background", "always"];

function bool(value: unknown, fallback: boolean): boolean {
  return typeof value === "boolean" ? value : fallback;
}

/** A finite number clamped into 0–1, else the fallback. */
function unitInterval(value: unknown, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value)
    ? Math.min(1, Math.max(0, value))
    : fallback;
}

/**
 * Validate an untrusted stored value into a complete {@link Prefs}.
 * Unknown keys are dropped, wrong-typed values fall back to defaults, so a
 * corrupt or older stored blob can never crash or half-apply settings.
 */
export function parsePrefs(raw: unknown): Prefs {
  const source =
    raw !== null && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  return {
    followSystemTheme: bool(source.followSystemTheme, DEFAULT_PREFS.followSystemTheme),
    reduceMotion: bool(source.reduceMotion, DEFAULT_PREFS.reduceMotion),
    notifications: bool(source.notifications, DEFAULT_PREFS.notifications),
    completionAlerts: bool(source.completionAlerts, DEFAULT_PREFS.completionAlerts),
    sounds: bool(source.sounds, DEFAULT_PREFS.sounds),
    soundWhen: SOUND_WHENS.includes(source.soundWhen as SoundWhen)
      ? (source.soundWhen as SoundWhen)
      : DEFAULT_PREFS.soundWhen,
    soundDone: bool(source.soundDone, DEFAULT_PREFS.soundDone),
    soundError: bool(source.soundError, DEFAULT_PREFS.soundError),
    soundApproval: bool(source.soundApproval, DEFAULT_PREFS.soundApproval),
    soundMessage: bool(source.soundMessage, DEFAULT_PREFS.soundMessage),
    soundVolume: unitInterval(source.soundVolume, DEFAULT_PREFS.soundVolume),
    showSidebar: bool(source.showSidebar, DEFAULT_PREFS.showSidebar),
    threadSort: THREAD_SORTS.includes(source.threadSort as ThreadSort)
      ? (source.threadSort as ThreadSort)
      : DEFAULT_PREFS.threadSort,
    sendWithEnter: bool(source.sendWithEnter, DEFAULT_PREFS.sendWithEnter),
    showReasoning: bool(source.showReasoning, DEFAULT_PREFS.showReasoning),
    defaultModel:
      typeof source.defaultModel === "string"
        ? source.defaultModel
        : DEFAULT_PREFS.defaultModel,
    // Legacy blobs have no provider: "" (unambiguous-only resolution).
    defaultModelProvider:
      typeof source.defaultModelProvider === "string"
        ? source.defaultModelProvider
        : DEFAULT_PREFS.defaultModelProvider,
    readAloud: bool(source.readAloud, DEFAULT_PREFS.readAloud),
  };
}

/** Minimal storage surface, injectable so the store logic is unit-testable. */
export interface PrefsStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem?(key: string): void;
}

function safeGet(storage: PrefsStorage | null, key: string): string | null {
  try {
    return storage?.getItem(key) ?? null;
  } catch {
    return null;
  }
}

function safeSet(storage: PrefsStorage | null, key: string, value: string): void {
  try {
    storage?.setItem(key, value);
  } catch {
    // Ignore quota / privacy-mode failures; the in-memory value still applies.
  }
}

function safeRemove(storage: PrefsStorage | null, key: string, fallback: string): void {
  try {
    if (storage?.removeItem) storage.removeItem(key);
    else storage?.setItem(key, fallback);
  } catch {
    // See safeSet.
  }
}

/**
 * Read the submit mode from injected storage (unit-testable core of
 * {@link getSubmitMode}).
 *
 * Migration: an explicit `rally.submitMode` wins. Otherwise the legacy
 * `sendWithEnter` boolean in the prefs blob maps `true → "enter"` and
 * `false → "mod-enter"` (Enter used to insert a newline with sending via
 * the button; Mod+Enter is the closest equivalent that keeps Enter as a
 * newline), and the migrated value is persisted under the new key. With
 * neither present the default is `"enter"`, matching the old default.
 */
export function readSubmitMode(storage: PrefsStorage | null): SubmitMode {
  const explicit = safeGet(storage, SUBMIT_MODE_STORAGE_KEY);
  if (explicit === "enter" || explicit === "mod-enter") return explicit;
  try {
    const raw = safeGet(storage, PREFS_STORAGE_KEY);
    const blob: unknown = raw ? JSON.parse(raw) : null;
    if (blob !== null && typeof blob === "object") {
      const legacy = (blob as Record<string, unknown>).sendWithEnter;
      if (typeof legacy === "boolean") {
        const migrated: SubmitMode = legacy ? "enter" : "mod-enter";
        safeSet(storage, SUBMIT_MODE_STORAGE_KEY, migrated);
        return migrated;
      }
    }
  } catch {
    // Corrupt blob: fall through to the default.
  }
  return "enter";
}

export function writeSubmitMode(storage: PrefsStorage | null, mode: SubmitMode): void {
  safeSet(storage, SUBMIT_MODE_STORAGE_KEY, mode);
}

/**
 * Read notification privacy from injected storage. `"1"` means hide reply
 * previews in notifications; anything else (including absent) shows them.
 */
export function readNotificationPrivacy(storage: PrefsStorage | null): boolean {
  return safeGet(storage, NOTIFICATION_PRIVACY_STORAGE_KEY) === "1";
}

export function writeNotificationPrivacy(
  storage: PrefsStorage | null,
  hidePreviews: boolean,
): void {
  safeSet(storage, NOTIFICATION_PRIVACY_STORAGE_KEY, hidePreviews ? "1" : "0");
}

function browserStorage(): PrefsStorage | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    // Storage may be unavailable in a hardened webview.
    return null;
  }
}

export interface PrefsStore {
  get(): Prefs;
  set<K extends keyof Prefs>(key: K, value: Prefs[K]): Prefs;
  update(patch: Partial<Prefs>): Prefs;
  reset(): Prefs;
  subscribe(listener: () => void): () => void;
}

/**
 * A prefs store over injected storage. `onChange` runs after every effective
 * change (the app store passes {@link applyClientPrefs} + a window event).
 * Setting a key to its current value is a no-op and does not notify.
 */
export function createPrefsStore(
  storage: PrefsStorage | null,
  onChange?: (prefs: Prefs) => void,
): PrefsStore {
  let current: Prefs = (() => {
    try {
      const raw = storage?.getItem(PREFS_STORAGE_KEY);
      return parsePrefs(raw ? (JSON.parse(raw) as unknown) : null);
    } catch {
      return { ...DEFAULT_PREFS };
    }
  })();
  const listeners = new Set<() => void>();

  const commit = (next: Prefs): Prefs => {
    const parsed = parsePrefs(next);
    if (JSON.stringify(parsed) === JSON.stringify(current)) return current;
    current = parsed;
    try {
      storage?.setItem(PREFS_STORAGE_KEY, JSON.stringify(current));
    } catch {
      // Ignore quota / privacy-mode failures; the in-memory value still applies.
    }
    for (const listener of listeners) listener();
    onChange?.(current);
    return current;
  };

  return {
    get: () => current,
    set: (key, value) => commit({ ...current, [key]: value }),
    update: (patch) => commit({ ...current, ...patch }),
    reset: () => commit({ ...DEFAULT_PREFS }),
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

// ---------------------------------------------------------------------------
// Applying the prefs this module owns: reduce motion. (Follow-system
// theme is only a mirror here; lib/appearance.ts owns data-theme.)
// ---------------------------------------------------------------------------

const REDUCE_MOTION_CLASS = "rally-reduce-motion";
const REDUCE_MOTION_STYLE_ID = "rally-reduce-motion-style";
const REDUCE_MOTION_CSS = `
html.${REDUCE_MOTION_CLASS} *,
html.${REDUCE_MOTION_CLASS} *::before,
html.${REDUCE_MOTION_CLASS} *::after {
  animation-duration: 0.01ms !important;
  animation-iteration-count: 1 !important;
  transition-duration: 0.01ms !important;
  scroll-behavior: auto !important;
}`;

/**
 * Reflect prefs onto the document. Reduce motion is a class on <html> plus
 * an injected stylesheet (so it works without index.css knowing about it;
 * the existing `prefers-reduced-motion` media query keeps working too).
 * Other prefs are mirrored as data attributes for debugging/CSS hooks;
 * their real consumers read the store. Deliberately does NOT touch
 * `data-theme`/`rally.theme`: appearance (or an active imported theme)
 * owns those, and a prefs change must never flip them.
 */
export function applyClientPrefs(prefs: Prefs): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;

  root.classList.toggle(REDUCE_MOTION_CLASS, prefs.reduceMotion);
  root.dataset.reduceMotion = String(prefs.reduceMotion);
  root.dataset.followSystemTheme = String(prefs.followSystemTheme);
  root.dataset.sendWithEnter = String(prefs.sendWithEnter);
  root.dataset.submitMode = getSubmitMode();
  root.dataset.notificationPrivacy = String(getNotificationPrivacy());
  root.dataset.showReasoning = String(prefs.showReasoning);
  if (prefs.reduceMotion && !document.getElementById(REDUCE_MOTION_STYLE_ID)) {
    const style = document.createElement("style");
    style.id = REDUCE_MOTION_STYLE_ID;
    style.textContent = REDUCE_MOTION_CSS;
    document.head.append(style);
  }
}

// ---------------------------------------------------------------------------
// The app-wide singleton store.
// ---------------------------------------------------------------------------

const store = createPrefsStore(browserStorage(), (prefs) => {
  applyClientPrefs(prefs);
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent<Prefs>(PREFS_EVENT, { detail: prefs }));
  }
});

export function getPrefs(): Prefs {
  return store.get();
}

// In-memory fallbacks for a hardened webview without localStorage, so a
// change still applies for the rest of the session.
let memorySubmitMode: SubmitMode | null = null;
let memoryNotificationPrivacy: boolean | null = null;

function dispatchPrefsChanged(): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(
    new CustomEvent(PREFS_CHANGED_EVENT, {
      detail: {
        submitMode: getSubmitMode(),
        notificationPrivacy: getNotificationPrivacy(),
      },
    }),
  );
}

/** Current submit mode; see {@link readSubmitMode} for the migration. */
export function getSubmitMode(): SubmitMode {
  const storage = browserStorage();
  return storage ? readSubmitMode(storage) : (memorySubmitMode ?? "enter");
}

/**
 * Persist the submit mode, keep the legacy `sendWithEnter` mirror in sync,
 * and notify listeners (`rally:prefs-changed`) so the composer reacts live.
 */
export function setSubmitMode(mode: SubmitMode): void {
  if (mode !== "enter" && mode !== "mod-enter") return;
  memorySubmitMode = mode;
  writeSubmitMode(browserStorage(), mode);
  store.set("sendWithEnter", mode === "enter");
  applyClientPrefs(getPrefs());
  dispatchPrefsChanged();
}

/** Whether reply previews are hidden in notifications. Default: shown. */
export function getNotificationPrivacy(): boolean {
  const storage = browserStorage();
  return storage
    ? readNotificationPrivacy(storage)
    : (memoryNotificationPrivacy ?? false);
}

/** Persist notification privacy (`"1"` = hide previews) and notify live. */
export function setNotificationPrivacy(hidePreviews: boolean): void {
  memoryNotificationPrivacy = hidePreviews;
  writeNotificationPrivacy(browserStorage(), hidePreviews);
  applyClientPrefs(getPrefs());
  dispatchPrefsChanged();
}

function syncSubmitModeFromLegacy(sendWithEnter: boolean): void {
  const mode: SubmitMode = sendWithEnter ? "enter" : "mod-enter";
  memorySubmitMode = mode;
  writeSubmitMode(browserStorage(), mode);
  dispatchPrefsChanged();
}

export function setPref<K extends keyof Prefs>(key: K, value: Prefs[K]): Prefs {
  const next = store.set(key, value);
  // A legacy write to sendWithEnter is a submit-mode change too.
  if (key === "sendWithEnter" && typeof value === "boolean") {
    syncSubmitModeFromLegacy(value);
  }
  return next;
}

export function updatePrefs(patch: Partial<Prefs>): Prefs {
  const next = store.update(patch);
  if (typeof patch.sendWithEnter === "boolean") {
    syncSubmitModeFromLegacy(patch.sendWithEnter);
  }
  return next;
}

export function resetPrefs(): Prefs {
  const next = store.reset();
  // "Restore device defaults" covers the standalone keys too, not just
  // the blob: submit returns to Enter, previews are shown again.
  memorySubmitMode = null;
  memoryNotificationPrivacy = null;
  const storage = browserStorage();
  safeRemove(storage, SUBMIT_MODE_STORAGE_KEY, "enter");
  safeRemove(storage, NOTIFICATION_PRIVACY_STORAGE_KEY, "0");
  applyClientPrefs(getPrefs());
  dispatchPrefsChanged();
  return next;
}

export function subscribePrefs(listener: () => void): () => void {
  return store.subscribe(listener);
}

/** React binding: re-renders when any pref changes. */
export function usePrefs(): Prefs {
  return useSyncExternalStore(subscribePrefs, getPrefs, getPrefs);
}

function subscribePrefsChanged(listener: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  window.addEventListener(PREFS_CHANGED_EVENT, listener);
  return () => window.removeEventListener(PREFS_CHANGED_EVENT, listener);
}

/** React binding: re-renders when the submit mode changes. */
export function useSubmitMode(): SubmitMode {
  return useSyncExternalStore(subscribePrefsChanged, getSubmitMode, getSubmitMode);
}

/** React binding: re-renders when notification privacy changes. */
export function useNotificationPrivacy(): boolean {
  return useSyncExternalStore(
    subscribePrefsChanged,
    getNotificationPrivacy,
    getNotificationPrivacy,
  );
}

/**
 * Apply persisted prefs at startup. Call next to initAppearance()/
 * initFontSize() in routes/__root.tsx; without it, reduce-motion only
 * takes effect once something imports this module and changes a pref.
 */
export function initPrefs(): void {
  applyClientPrefs(getPrefs());
}
