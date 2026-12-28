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
 *
 * Idle time alone does not bound memory (twenty surfaces opened inside
 * the idle window all stay warm), so the automatic sweep also enforces
 * LRU caps — at most `maxWarmPanes` right-panel panes and
 * `maxWarmTerminals` terminal xterms stay warm; the least recently used
 * beyond the cap are hibernated even if idle for less than the idle
 * threshold. Protected surfaces (visible/busy/browser/…) count toward
 * the cap but are never evicted by it, so the warm count can exceed the
 * cap while they are protected. A memory-pressure tier (JS heap ratio
 * from `performance.memory`, device class from `navigator.deviceMemory`,
 * each only where the runtime exposes it) shortens the idle threshold
 * to 10 minutes under high pressure, evicting LRU-first, with hysteresis
 * so the tier does not flap around one threshold. In a runtime exposing
 * neither signal (WebKitGTK today) the tier is inert and reports itself
 * unmeasurable rather than guessing.
 */

export interface DormantPrefs {
  enabled: boolean;
  idleMinutes: number;
  /** LRU cap: right-panel panes kept warm (mounted) at most. */
  maxWarmPanes: number;
  /** LRU cap: terminal xterm surfaces kept warm at most. */
  maxWarmTerminals: number;
  /** Shorten the idle threshold under measured memory pressure. */
  memoryPressureEnabled: boolean;
}

export const DORMANT_PREFS_KEY = "rally.dormant-sweep";
export const DORMANT_LAST_SWEEP_KEY = "rally.dormant-sweep.last";
export const DORMANT_SWEEP_NOW_EVENT = "rally:dormant-sweep-now";
export const DEFAULT_DORMANT_PREFS: DormantPrefs = {
  enabled: true,
  idleMinutes: 30,
  maxWarmPanes: 3,
  maxWarmTerminals: 4,
  memoryPressureEnabled: true,
};
export const DORMANT_MIN_IDLE_MINUTES = 1;
export const DORMANT_MAX_IDLE_MINUTES = 24 * 60;
export const DORMANT_MIN_WARM_CAP = 1;
/** Above every pane the panel can mount; effectively "no cap". */
export const DORMANT_MAX_WARM_PANES = 12;
/** 9 tabs × 4 split panes; effectively "no cap". */
export const DORMANT_MAX_WARM_TERMINALS = 36;
/** Idle threshold under high memory pressure (never above the user's). */
export const DORMANT_PRESSURE_IDLE_MINUTES = 10;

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

export function clampWarmCap(
  value: unknown,
  fallback: number,
  max: number,
): number {
  const cap = typeof value === "number" ? value : Number(value);
  if (!Number.isFinite(cap)) return fallback;
  return Math.min(max, Math.max(DORMANT_MIN_WARM_CAP, Math.round(cap)));
}

/** Parse persisted prefs; anything malformed degrades to the defaults. */
export function parseDormantPrefs(raw: string | null | undefined): DormantPrefs {
  if (!raw) return { ...DEFAULT_DORMANT_PREFS };
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return { ...DEFAULT_DORMANT_PREFS };
    }
    const record = parsed as Partial<Record<keyof DormantPrefs, unknown>>;
    return {
      enabled:
        typeof record.enabled === "boolean"
          ? record.enabled
          : DEFAULT_DORMANT_PREFS.enabled,
      idleMinutes: clampIdleMinutes(record.idleMinutes),
      maxWarmPanes: clampWarmCap(
        record.maxWarmPanes,
        DEFAULT_DORMANT_PREFS.maxWarmPanes,
        DORMANT_MAX_WARM_PANES,
      ),
      maxWarmTerminals: clampWarmCap(
        record.maxWarmTerminals,
        DEFAULT_DORMANT_PREFS.maxWarmTerminals,
        DORMANT_MAX_WARM_TERMINALS,
      ),
      memoryPressureEnabled:
        typeof record.memoryPressureEnabled === "boolean"
          ? record.memoryPressureEnabled
          : DEFAULT_DORMANT_PREFS.memoryPressureEnabled,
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
  const current = getDormantPrefs(storage);
  const next: DormantPrefs = {
    enabled:
      typeof partial.enabled === "boolean" ? partial.enabled : current.enabled,
    idleMinutes:
      partial.idleMinutes === undefined
        ? current.idleMinutes
        : clampIdleMinutes(partial.idleMinutes),
    maxWarmPanes:
      partial.maxWarmPanes === undefined
        ? current.maxWarmPanes
        : clampWarmCap(
            partial.maxWarmPanes,
            DEFAULT_DORMANT_PREFS.maxWarmPanes,
            DORMANT_MAX_WARM_PANES,
          ),
    maxWarmTerminals:
      partial.maxWarmTerminals === undefined
        ? current.maxWarmTerminals
        : clampWarmCap(
            partial.maxWarmTerminals,
            DEFAULT_DORMANT_PREFS.maxWarmTerminals,
            DORMANT_MAX_WARM_TERMINALS,
          ),
    memoryPressureEnabled:
      typeof partial.memoryPressureEnabled === "boolean"
        ? partial.memoryPressureEnabled
        : current.memoryPressureEnabled,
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

/** Which LRU cap a surface counts against. */
export type DormantKind = "pane" | "terminal";

export interface DormantCandidate {
  /** Stable surface id, e.g. a right-panel tab id or a terminal pane id. */
  id: string;
  /** Cap bucket; defaults to "pane". */
  kind?: DormantKind;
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
  /**
   * Warm but never hibernatable (e.g. an ephemeral terminal whose shell
   * would die with its socket, or an exited terminal holding its final
   * output). Counts toward the LRU cap; never swept, even manually.
   */
  exempt?: boolean;
}

export interface DormantContext {
  enabled: boolean;
  idleMinutes: number;
  now: number;
  /**
   * Manual "Sweep now": bypasses the enabled flag, the idle threshold
   * and the caps, never the hard rules
   * (visible/focused/busy/approval/audio/exempt).
   */
  force?: boolean;
  /** LRU caps; absent = no cap for that kind. */
  maxWarmPanes?: number;
  maxWarmTerminals?: number;
  /** Measured high memory pressure: idle threshold drops to 10 min. */
  memoryPressure?: boolean;
}

/** Idle threshold actually applied, after the memory-pressure tier. */
export function effectiveIdleMinutes(
  idleMinutes: number,
  memoryPressure: boolean | undefined,
): number {
  const idle = clampIdleMinutes(idleMinutes);
  return memoryPressure
    ? Math.min(idle, DORMANT_PRESSURE_IDLE_MINUTES)
    : idle;
}

/** The never-sweep rules: absolute, including manual sweep and caps. */
function hardBlocked(candidate: DormantCandidate, force: boolean): boolean {
  if (candidate.visible || candidate.focused) return true;
  if (candidate.busy || candidate.pendingApproval) return true;
  if (candidate.audioPlaying) return true;
  if (candidate.exempt) return true;
  if (candidate.manualOnly && !force) return true;
  return false;
}

export function dormantEligible(
  candidate: DormantCandidate,
  context: DormantContext,
): boolean {
  // Hard rules first: these hold even for a manual sweep.
  if (hardBlocked(candidate, Boolean(context.force))) return false;
  if (context.force) return true;
  if (!context.enabled) return false;
  // Unknown or future activity timestamps fail closed: never sweep a
  // surface whose idleness we cannot prove.
  if (!(candidate.lastActiveAt > 0) || candidate.lastActiveAt > context.now) {
    return false;
  }
  const idleMs =
    effectiveIdleMinutes(context.idleMinutes, context.memoryPressure) *
    60_000;
  return context.now - candidate.lastActiveAt >= idleMs;
}

/**
 * Ids of the candidates a sweep may hibernate right now, LRU-first
 * (least recently used first; ties keep candidate order).
 *
 * Automatic sweep = idle-eligible ∪ LRU-cap excess: per kind, the
 * `maxWarm*` most recently used warm surfaces are kept and the rest are
 * eligible even if idle for less than the threshold. Protected
 * surfaces count toward the cap but are never evicted by it. Cap
 * eviction additionally requires a provable last-used timestamp
 * (finite, > 0, not in the future): an unknown/future/NaN timestamp
 * ranks as most-recent and is never cap-evicted, even when such
 * surfaces alone exceed the cap and spill into the excess tail —
 * they count toward the cap like protected surfaces, so provable
 * LRU surfaces beyond them still go.
 */
export function planDormantSweep(
  candidates: readonly DormantCandidate[],
  context: DormantContext,
): string[] {
  const eligible = new Set<string>();
  for (const candidate of candidates) {
    if (dormantEligible(candidate, context)) eligible.add(candidate.id);
  }
  if (!context.force && context.enabled) {
    const caps: Record<DormantKind, number | undefined> = {
      pane: context.maxWarmPanes,
      terminal: context.maxWarmTerminals,
    };
    for (const kind of ["pane", "terminal"] as const) {
      const cap = caps[kind];
      if (cap === undefined) continue;
      const warm = candidates
        .map((candidate, index) => ({ candidate, index }))
        .filter(({ candidate }) => (candidate.kind ?? "pane") === kind);
      if (warm.length <= cap) continue;
      const provable = (candidate: DormantCandidate) =>
        Number.isFinite(candidate.lastActiveAt) &&
        candidate.lastActiveAt > 0 &&
        candidate.lastActiveAt <= context.now;
      const recency = (candidate: DormantCandidate) =>
        provable(candidate)
          ? candidate.lastActiveAt
          : Number.POSITIVE_INFINITY;
      // Most recently used first; the tail beyond the cap is excess.
      const ranked = [...warm].sort(
        (a, b) =>
          recency(b.candidate) - recency(a.candidate) || a.index - b.index,
      );
      for (const { candidate } of ranked.slice(Math.max(0, cap))) {
        // Never cap-evict on an unprovable timestamp (unknown/future/
        // NaN): fail closed even in the excess tail.
        if (provable(candidate) && !hardBlocked(candidate, false)) {
          eligible.add(candidate.id);
        }
      }
    }
  }
  return candidates
    .map((candidate, index) => ({ candidate, index }))
    .filter(({ candidate }) => eligible.has(candidate.id))
    .sort(
      (a, b) =>
        a.candidate.lastActiveAt - b.candidate.lastActiveAt ||
        a.index - b.index,
    )
    .map(({ candidate }) => candidate.id);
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

// ---------------------------------------------------------------------------
// Memory pressure (measured where the runtime allows, inert where not)
// ---------------------------------------------------------------------------

export type MemoryPressureLevel = "normal" | "high";

export interface MemoryPressureSignals {
  /** performance.memory.usedJSHeapSize, when exposed. */
  heapUsedBytes?: number;
  /** performance.memory.jsHeapSizeLimit, when exposed. */
  heapLimitBytes?: number;
  /** navigator.deviceMemory (GiB, coarse device class), when exposed. */
  deviceMemoryGb?: number;
}

/**
 * Heap-ratio thresholds with hysteresis: enter high pressure at 75% of
 * the JS heap limit, leave it only below 60%, so a heap hovering near
 * one line cannot flap the idle threshold every sweep tick. A
 * low-memory device class (deviceMemory ≤ 2 GiB) lowers both lines —
 * the same heap is a larger share of a small machine. With no heap
 * signal, a ≤2 GiB device class alone reads as high pressure (a static
 * trait, so no hysteresis applies); with neither signal the level is
 * normal and the tier is inert — never estimated.
 */
export const PRESSURE_ENTER_HEAP_RATIO = 0.75;
export const PRESSURE_EXIT_HEAP_RATIO = 0.6;
export const PRESSURE_LOW_DEVICE_ENTER_RATIO = 0.6;
export const PRESSURE_LOW_DEVICE_EXIT_RATIO = 0.45;
export const PRESSURE_LOW_DEVICE_GB = 2;

export function assessMemoryPressure(
  signals: MemoryPressureSignals,
  previous: MemoryPressureLevel,
): MemoryPressureLevel {
  const lowDevice =
    signals.deviceMemoryGb !== undefined &&
    signals.deviceMemoryGb <= PRESSURE_LOW_DEVICE_GB;
  const { heapUsedBytes, heapLimitBytes } = signals;
  if (
    heapUsedBytes === undefined ||
    heapLimitBytes === undefined ||
    !(heapLimitBytes > 0)
  ) {
    return lowDevice ? "high" : "normal";
  }
  const ratio = heapUsedBytes / heapLimitBytes;
  const enter = lowDevice
    ? PRESSURE_LOW_DEVICE_ENTER_RATIO
    : PRESSURE_ENTER_HEAP_RATIO;
  const exit = lowDevice
    ? PRESSURE_LOW_DEVICE_EXIT_RATIO
    : PRESSURE_EXIT_HEAP_RATIO;
  if (previous === "high") return ratio >= exit ? "high" : "normal";
  return ratio >= enter ? "high" : "normal";
}

/** Live host signals; each field absent where the runtime hides it. */
export function memoryPressureSignals(): MemoryPressureSignals {
  const memory = (
    performance as Performance & {
      memory?: { usedJSHeapSize?: unknown; jsHeapSizeLimit?: unknown };
    }
  ).memory;
  const deviceMemory = (
    navigator as Navigator & { deviceMemory?: unknown }
  ).deviceMemory;
  return {
    ...(typeof memory?.usedJSHeapSize === "number"
      ? { heapUsedBytes: memory.usedJSHeapSize }
      : {}),
    ...(typeof memory?.jsHeapSizeLimit === "number"
      ? { heapLimitBytes: memory.jsHeapSizeLimit }
      : {}),
    ...(typeof deviceMemory === "number"
      ? { deviceMemoryGb: deviceMemory }
      : {}),
  };
}

let pressureLevel: MemoryPressureLevel = "normal";

/**
 * Current pressure level, advancing the hysteresis state from live
 * signals. Called by the sweep owners each tick; the settings UI peeks
 * with `assessMemoryPressure(memoryPressureSignals(), peek…())` so
 * rendering never mutates the state.
 */
export function currentMemoryPressure(): MemoryPressureLevel {
  pressureLevel = assessMemoryPressure(memoryPressureSignals(), pressureLevel);
  return pressureLevel;
}

export function peekMemoryPressure(): MemoryPressureLevel {
  return pressureLevel;
}
