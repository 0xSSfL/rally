/**
 * Dormant sweep: hibernate sleeping desktop surfaces to give memory back.
 *
 * Audit summary (2026-12-28, main 261117d) — what actually stays resident:
 * - Right-panel panes: every visited tab stays mounted hidden forever
 *   (`visited` set in components/details.tsx), and the Browser pane mounts
 *   at launch for the default-on agent attach. A mounted Browser pane owns
 *   native WebKit guests (user + agent) — the heaviest desktop holder.
 *   Changes/Team panes also keep polling while hidden.
 * - Terminal drawer: xterm surfaces (5000-line scrollback each) plus one
 *   WebSocket per pane stay alive while the drawer is hidden; the PTYs
 *   themselves are server-owned and replay on reattach (lib/terminal.ts),
 *   so the xterm half can be dropped safely.
 * - Chat transcripts: only the active thread's messages are held
 *   (pages/ThreadPage.tsx via useRemote); there is no cross-thread
 *   transcript cache to drop. The sessions list is metadata only.
 * - Server side (not swept from here): the plugin sidecar (bun process,
 *   crates/rally-plugin) and persistent PTY daemon
 *   (crates/rally-persistent-pty) outlive the GUI by design.
 *
 * This module owns the sweep preferences (its own localStorage key, not
 * lib/prefs.ts), the pure eligibility decision, and the last-sweep record
 * the settings UI reports. The sweep itself lives where the surfaces live:
 * components/details.tsx unmounts sleeping right-panel panes and
 * hibernates terminal xterms via hooks/useTerminalSession.ts.
 *
 * Hard rules, enforced by `dormantEligible` even for a manual sweep: a
 * visible, focused, busy, approval-blocked or audio-playing surface is
 * never swept. "Audio playing" is checked in the host document; audio
 * inside the native browser guest is not observable from the host (no
 * shell command reports it), so the browser pane is `manualOnly`: the
 * automatic sweep never touches it, and only an explicit "Sweep now"
 * (still subject to the hard rules) may close it — losing its inactive
 * tabs and any unsaved form state in its pages.
 */

export interface DormantPrefs {
  enabled: boolean;
  idleMinutes: number;
}

export const DORMANT_PREFS_KEY = "rally.dormant-sweep";
export const DORMANT_LAST_SWEEP_KEY = "rally.dormant-sweep.last";
export const DORMANT_SWEEP_NOW_EVENT = "rally:dormant-sweep-now";
export const DEFAULT_DORMANT_PREFS: DormantPrefs = {
  enabled: true,
  idleMinutes: 30,
};
export const DORMANT_MIN_IDLE_MINUTES = 1;
export const DORMANT_MAX_IDLE_MINUTES = 24 * 60;

export interface DormantStorage {
  getItem: (key: string) => string | null;
  setItem: (key: string, value: string) => void;
}

function browserStorage(): DormantStorage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

export function clampIdleMinutes(value: unknown): number {
  const minutes = typeof value === "number" ? value : Number(value);
  if (!Number.isFinite(minutes)) return DEFAULT_DORMANT_PREFS.idleMinutes;
  return Math.min(
    DORMANT_MAX_IDLE_MINUTES,
    Math.max(DORMANT_MIN_IDLE_MINUTES, Math.round(minutes)),
  );
}

/** Parse persisted prefs; anything malformed degrades to the defaults. */
export function parseDormantPrefs(raw: string | null | undefined): DormantPrefs {
  if (!raw) return { ...DEFAULT_DORMANT_PREFS };
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return { ...DEFAULT_DORMANT_PREFS };
    }
    const record = parsed as { enabled?: unknown; idleMinutes?: unknown };
    return {
      enabled:
        typeof record.enabled === "boolean"
          ? record.enabled
          : DEFAULT_DORMANT_PREFS.enabled,
      idleMinutes: clampIdleMinutes(record.idleMinutes),
    };
  } catch {
    return { ...DEFAULT_DORMANT_PREFS };
  }
}

// ---------------------------------------------------------------------------
// Prefs store (useSyncExternalStore-compatible, cached snapshot)
// ---------------------------------------------------------------------------

let prefsSnapshot: DormantPrefs | null = null;
const prefsSubscribers = new Set<() => void>();

export function getDormantPrefs(
  storage: DormantStorage | null = browserStorage(),
): DormantPrefs {
  if (prefsSnapshot) return prefsSnapshot;
  let raw: string | null = null;
  try {
    raw = storage?.getItem(DORMANT_PREFS_KEY) ?? null;
  } catch {
    raw = null;
  }
  prefsSnapshot = parseDormantPrefs(raw);
  return prefsSnapshot;
}

export function setDormantPrefs(
  partial: Partial<DormantPrefs>,
  storage: DormantStorage | null = browserStorage(),
): DormantPrefs {
  const next: DormantPrefs = {
    enabled:
      typeof partial.enabled === "boolean"
        ? partial.enabled
        : getDormantPrefs(storage).enabled,
    idleMinutes:
      partial.idleMinutes === undefined
        ? getDormantPrefs(storage).idleMinutes
        : clampIdleMinutes(partial.idleMinutes),
  };
  prefsSnapshot = next;
  try {
    storage?.setItem(DORMANT_PREFS_KEY, JSON.stringify(next));
  } catch {
    // Persisting is best effort; the in-memory prefs still apply.
  }
  for (const listener of prefsSubscribers) listener();
  return next;
}

export function subscribeDormantPrefs(listener: () => void): () => void {
  prefsSubscribers.add(listener);
  return () => {
    prefsSubscribers.delete(listener);
  };
}

// ---------------------------------------------------------------------------
// Eligibility (pure)
// ---------------------------------------------------------------------------

export interface DormantCandidate {
  /** Stable surface id, e.g. a right-panel tab id or "terminal". */
  id: string;
  /** Last time the surface was visible/focused (ms epoch). Unknown = 0. */
  lastActiveAt: number;
  /** Currently shown to the user (active tab + open panel / open drawer). */
  visible: boolean;
  /** Keyboard focus is inside the surface. */
  focused: boolean;
  /** The owning session is running, or an agent is using the surface. */
  busy: boolean;
  /** A permission/question is waiting on the user. */
  pendingApproval: boolean;
  /** Audio/video is playing (host document media; see module note). */
  audioPlaying: boolean;
  /**
   * Only an explicit manual sweep may hibernate this surface; the
   * automatic sweep never does. Set for the browser pane, whose guest
   * audio/state the host cannot observe (see module note).
   */
  manualOnly?: boolean;
}

export interface DormantContext {
  enabled: boolean;
  idleMinutes: number;
  now: number;
  /**
   * Manual "Sweep now": bypasses the enabled flag and the idle threshold,
   * never the hard rules (visible/focused/busy/approval/audio).
   */
  force?: boolean;
}

export function dormantEligible(
  candidate: DormantCandidate,
  context: DormantContext,
): boolean {
  // Hard rules first: these hold even for a manual sweep.
  if (candidate.visible || candidate.focused) return false;
  if (candidate.busy || candidate.pendingApproval) return false;
  if (candidate.audioPlaying) return false;
  if (candidate.manualOnly && !context.force) return false;
  if (context.force) return true;
  if (!context.enabled) return false;
  // Unknown or future activity timestamps fail closed: never sweep a
  // surface whose idleness we cannot prove.
  if (!(candidate.lastActiveAt > 0) || candidate.lastActiveAt > context.now) {
    return false;
  }
  const idleMs = clampIdleMinutes(context.idleMinutes) * 60_000;
  return context.now - candidate.lastActiveAt >= idleMs;
}

/** Ids of the candidates a sweep may hibernate right now. */
export function planDormantSweep(
  candidates: readonly DormantCandidate[],
  context: DormantContext,
): string[] {
  return candidates
    .filter((candidate) => dormantEligible(candidate, context))
    .map((candidate) => candidate.id);
}

// ---------------------------------------------------------------------------
// Last-sweep record (what the settings UI reports)
// ---------------------------------------------------------------------------

export interface DormantSweepRecord {
  at: number;
  /** Surface ids hibernated, e.g. ["browser", "changes", "terminal"]. */
  freed: string[];
  /**
   * Host JS heap (performance.memory) around the sweep, when the runtime
   * exposes it. Absent = unmeasured, never estimated. Note this excludes
   * the native browser guests, usually the larger share.
   */
  heapBeforeBytes?: number;
  heapAfterBytes?: number;
}

/** Sweeps recorded within this window merge into one record (panes and
 * terminal are swept by different owners on the same tick). */
export const DORMANT_SWEEP_MERGE_MS = 10_000;

export function mergeDormantSweep(
  previous: DormantSweepRecord | null,
  next: DormantSweepRecord,
): DormantSweepRecord {
  if (!previous || next.at - previous.at > DORMANT_SWEEP_MERGE_MS) return next;
  return {
    at: next.at,
    freed: [...new Set([...previous.freed, ...next.freed])],
    heapBeforeBytes: previous.heapBeforeBytes ?? next.heapBeforeBytes,
    heapAfterBytes: next.heapAfterBytes ?? previous.heapAfterBytes,
  };
}

export function parseDormantSweepRecord(
  raw: string | null | undefined,
): DormantSweepRecord | null {
  if (!raw) return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return null;
    }
    const record = parsed as Partial<DormantSweepRecord>;
    if (typeof record.at !== "number" || !Array.isArray(record.freed)) {
      return null;
    }
    return {
      at: record.at,
      freed: record.freed.filter(
        (id): id is string => typeof id === "string" && id.length > 0,
      ),
      ...(typeof record.heapBeforeBytes === "number"
        ? { heapBeforeBytes: record.heapBeforeBytes }
        : {}),
      ...(typeof record.heapAfterBytes === "number"
        ? { heapAfterBytes: record.heapAfterBytes }
        : {}),
    };
  } catch {
    return null;
  }
}

let lastSweepSnapshot: DormantSweepRecord | null | undefined;
const lastSweepSubscribers = new Set<() => void>();

export function getLastDormantSweep(
  storage: DormantStorage | null = browserStorage(),
): DormantSweepRecord | null {
  if (lastSweepSnapshot !== undefined) return lastSweepSnapshot;
  let raw: string | null = null;
  try {
    raw = storage?.getItem(DORMANT_LAST_SWEEP_KEY) ?? null;
  } catch {
    raw = null;
  }
  lastSweepSnapshot = parseDormantSweepRecord(raw);
  return lastSweepSnapshot;
}

export function recordDormantSweep(
  record: DormantSweepRecord,
  storage: DormantStorage | null = browserStorage(),
): DormantSweepRecord {
  const merged = mergeDormantSweep(getLastDormantSweep(storage), record);
  lastSweepSnapshot = merged;
  try {
    storage?.setItem(DORMANT_LAST_SWEEP_KEY, JSON.stringify(merged));
  } catch {
    // Best effort; the in-memory record still reports this session.
  }
  for (const listener of lastSweepSubscribers) listener();
  return merged;
}

export function subscribeLastDormantSweep(listener: () => void): () => void {
  lastSweepSubscribers.add(listener);
  return () => {
    lastSweepSubscribers.delete(listener);
  };
}

// ---------------------------------------------------------------------------
// Host probes + manual trigger
// ---------------------------------------------------------------------------

/** Ask every sweep owner (right panel, terminal) to sweep now. */
export function requestDormantSweepNow(): void {
  window.dispatchEvent(new CustomEvent(DORMANT_SWEEP_NOW_EVENT));
}

/**
 * True while any host-document media element is playing. Media inside the
 * native browser guest is not reachable from here (see module note).
 */
export function hostAudioPlaying(
  doc: Pick<Document, "querySelectorAll"> = document,
): boolean {
  for (const media of doc.querySelectorAll("audio, video")) {
    const element = media as HTMLMediaElement;
    if (!element.paused && !element.ended) return true;
  }
  return false;
}

/** Host JS heap in bytes when performance.memory exists, else undefined. */
export function jsHeapBytes(): number | undefined {
  const memory = (
    performance as Performance & {
      memory?: { usedJSHeapSize?: unknown };
    }
  ).memory;
  return typeof memory?.usedJSHeapSize === "number"
    ? memory.usedJSHeapSize
    : undefined;
}
