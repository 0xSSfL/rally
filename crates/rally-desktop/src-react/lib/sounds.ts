import { invoke } from "@tauri-apps/api/core";

/**
 * Original notification sounds, generated with WebAudio oscillators.
 *
 * No audio assets ship with the app (zero bundle cost, nothing to
 * licence): each kind is a short sequence of sine/triangle tones with a
 * soft attack/decay envelope, kept deliberately quiet and brief so it
 * reads as a nudge, not an alarm. The tone shapes are pure data
 * ({@link toneSpec}) so they are unit-testable without an AudioContext;
 * {@link playSound} is the only impure part and never throws — a missing
 * AudioContext (hardened webview) simply means silence, and a suspended
 * one (autoplay policy) is resumed and awaited briefly; tones are only
 * scheduled into a running context, never queued into a suspended one
 * where they would burst out late on the next user gesture.
 * {@link installAudioUnlock} resumes the context on the first click/key
 * anywhere, so the first real event is not the one that discovers the
 * autoplay policy.
 *
 * Policy (the ChatGPT/Codex pattern): the `soundWhen` pref decides when
 * a sound may play at all — `never`, `background` (default:
 * turn-finished only while Rally is unfocused or another thread is
 * open; error/approval always, because work is failed or blocked), or
 * `always`. Every event then goes through one arbiter
 * ({@link createSoundArbiter}): requests landing together coalesce to
 * the single highest-priority tone (error > approval > done >
 * message), repeats of the same event for the same session dedupe,
 * and a burst cap bounds how many tones a busy minute can produce.
 * One event, one sound — playSound resolves a tri-state
 * {@link SoundOutcome} and the caller keeps the OS notification
 * silent for `sounded` and `suppressed` alike, letting it speak only
 * on a genuine `render-failed` (see {@link osNotificationSilent}).
 */
import type { Prefs, SoundWhen } from "./prefs";

export type { SoundWhen };

export type SoundKind = "done" | "error" | "approval" | "message";

/**
 * How one event's sound request ended — the distinction the OS
 * notification's `silent` flag needs:
 * - `sounded`: the Rally tone was scheduled; the OS must not add a
 *   second sound for the same event.
 * - `suppressed`: deliberately no tone — prefs gate it (`never`,
 *   master/per-event off, volume 0, `soundWhen` background while
 *   watching), arbitration coalesced/deduped/capped it behind another
 *   tone, or a done was suppressed after an error. The user's
 *   settings / the tone that did play already cover the event, so
 *   the OS notification stays silent too; an OS ding here would
 *   override an explicit "never"/off/volume-0 choice.
 * - `render-failed`: a tone was wanted and won arbitration but could
 *   not render (no AudioContext, suspended/closed, render threw).
 *   Only then may the OS notification speak, as the fallback sound.
 */
export type SoundOutcome = "sounded" | "suppressed" | "render-failed";

/** OS notification silence for an outcome: silent unless rendering
 * genuinely failed (see {@link SoundOutcome}). Pure. */
export function osNotificationSilent(outcome: SoundOutcome): boolean {
  return outcome !== "render-failed";
}

export const SOUND_KINDS: readonly SoundKind[] = [
  "done",
  "error",
  "approval",
  "message",
];

/** One generated tone. Times are seconds relative to the sound's start. */
export interface Tone {
  /** Oscillator frequency in Hz. */
  frequency: number;
  /** Offset from the start of the sound, in seconds. */
  start: number;
  /** Tone length in seconds (including its decay). */
  duration: number;
  waveform: OscillatorType;
  /** Peak gain relative to the master volume, 0–1. */
  level: number;
}

/**
 * The tone sequence for each kind. Pure and total: same input, same
 * tones, no AudioContext involved.
 *
 * - `done`: soft rising two-note (E5 → A5) — a turn finished.
 * - `error`: low falling two-note (A3 → F3), triangle for a duller edge.
 * - `approval`: two short, brighter notes (F♯5 → B5) — work is blocked
 *   on an answer (permission/question), so it must cut through a little.
 * - `message`: one short, soft blip (G5).
 */
export function toneSpec(kind: SoundKind): readonly Tone[] {
  switch (kind) {
    case "done":
      return [
        { frequency: 659.25, start: 0, duration: 0.16, waveform: "sine", level: 0.8 },
        { frequency: 880, start: 0.09, duration: 0.24, waveform: "sine", level: 0.7 },
      ];
    case "error":
      return [
        { frequency: 220, start: 0, duration: 0.18, waveform: "triangle", level: 0.9 },
        { frequency: 174.61, start: 0.13, duration: 0.3, waveform: "triangle", level: 0.9 },
      ];
    case "approval":
      return [
        { frequency: 739.99, start: 0, duration: 0.12, waveform: "sine", level: 0.85 },
        { frequency: 987.77, start: 0.14, duration: 0.18, waveform: "sine", level: 0.85 },
      ];
    case "message":
      return [
        { frequency: 783.99, start: 0, duration: 0.14, waveform: "sine", level: 0.6 },
      ];
  }
}

/** The per-event pref gating each kind. */
type SoundKindPref = "soundDone" | "soundError" | "soundApproval" | "soundMessage";

const SOUND_PREF: Record<SoundKind, SoundKindPref> = {
  done: "soundDone",
  error: "soundError",
  approval: "soundApproval",
  message: "soundMessage",
};

/** Clamp an untrusted volume into 0–1; non-finite values fall back to 0.5. */
export function clampVolume(volume: unknown): number {
  if (typeof volume !== "number" || !Number.isFinite(volume)) return 0.5;
  return Math.min(1, Math.max(0, volume));
}

/**
 * Where the person is relative to the event, for the `soundWhen` rule.
 * `isActiveSession` means the event's own thread is the one on screen;
 * an event with no session (or an unknown one) is never the active one.
 */
export interface SoundContext {
  /** The Rally window has focus (and is visible). */
  windowFocused: boolean;
  /** The event's thread is the thread currently open. */
  isActiveSession?: boolean;
  /** The event's session, for arbiter dedupe. */
  sessionID?: string;
}

/**
 * The `soundWhen` rule alone. `never` silences everything; `always`
 * allows everything; `background` (default) always allows error and
 * approval — work failed or is blocked on an answer — while done and
 * message play only when Rally is unfocused or a different thread is
 * open, so watching an answer land never dings at you. Pure.
 */
export function whenAllows(
  kind: SoundKind,
  when: SoundWhen,
  context: SoundContext,
): boolean {
  if (when === "never") return false;
  if (when === "always") return true;
  if (kind === "error" || kind === "approval") return true;
  return !context.windowFocused || context.isActiveSession !== true;
}

/**
 * Whether `kind` may play under `prefs` in `context`: master switch
 * on, that event's toggle on, non-zero volume, and the `soundWhen`
 * rule allows it here. Pure, so gating is unit-testable.
 */
export function shouldPlaySound(
  kind: SoundKind,
  prefs: Pick<Prefs, "sounds" | "soundWhen" | "soundVolume" | SoundKindPref>,
  context: SoundContext,
): boolean {
  return (
    prefs.sounds === true &&
    prefs[SOUND_PREF[kind]] === true &&
    clampVolume(prefs.soundVolume) > 0 &&
    whenAllows(kind, prefs.soundWhen, context)
  );
}

/**
 * Peak gain at volume 1. The old 0.16 put 75% volume near -20 dBFS
 * under an exponential decay — the owner clicked Preview at 75% and
 * heard nothing. 0.55 peaks near -10 dBFS at 75%: clearly audible,
 * still a nudge, like the native player's render.
 */
const PEAK_GAIN = 0.55;

// One lazily-created context, reused for every sound. Creating it before
// any user gesture leaves it `suspended` under autoplay policies, so it
// is created on first use and resumed (best-effort) on each play.
let sharedContext: AudioContext | null = null;

function defaultContext(): AudioContext | null {
  if (sharedContext) return sharedContext;
  try {
    const Ctor =
      typeof window === "undefined"
        ? undefined
        : (window.AudioContext ??
          (window as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext);
    if (!Ctor) return null;
    sharedContext = new Ctor();
    return sharedContext;
  } catch {
    return null;
  }
}

/** Injectable context factory, so playback logic is unit-testable. */
export interface SoundDeps {
  createContext?: () => AudioContext | null;
  /** Injectable native player, so playback logic is unit-testable. */
  nativePlay?: (kind: SoundKind, volume: number) => Promise<boolean>;
  /** How long to wait for a suspended context to resume (ms). */
  resumeTimeoutMs?: number;
}

/** Default resume wait: long enough for a gesture unlock, short enough
 * that a refused resume drops the sound instead of delaying it. */
export const SOUND_RESUME_TIMEOUT_MS = 300;

/**
 * True when `context` is running, resuming it first if suspended. The
 * resume is awaited with a timeout; a context still not running after
 * that (autoplay policy, closed) returns false and the sound is dropped.
 */
async function ensureRunning(
  context: AudioContext,
  timeoutMs: number,
): Promise<boolean> {
  if (context.state === "running") return true;
  if (context.state === "closed") return false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    await Promise.race([
      context.resume(),
      new Promise<never>((_resolve, reject) => {
        timer = setTimeout(
          () => reject(new Error("AudioContext resume timed out")),
          timeoutMs,
        );
      }),
    ]);
  } catch {
    return false;
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
  // Re-read: resume() may have flipped the state (TS narrowing above
  // cannot see that).
  return (context.state as AudioContextState) === "running";
}

/**
 * Native playback through the desktop shell (`play_notification_sound`
 * in src-tauri/src/sound.rs): synthesizes the tone and plays it with
 * the system player (pw-play/paplay/…). WebAudio oscillators are
 * silent on some WebKitGTK/AppImage builds — context `running`,
 * tones scheduled, nothing audible — so native is tried first in
 * the Tauri shell. WebAudio runs only when native is unavailable
 * (browser dev); a native failure surfaces, never masked.
 */
type NativeOutcome = "played" | "failed" | "unavailable";

async function nativeRender(
  kind: SoundKind,
  volume: number,
  deps?: SoundDeps,
): Promise<NativeOutcome> {
  if (deps?.nativePlay) {
    try {
      return (await deps.nativePlay(kind, volume)) ? "played" : "failed";
    } catch {
      return "failed";
    }
  }
  // An injected AudioContext (tests) means WebAudio is the subject.
  if (deps?.createContext) return "unavailable";
  if (typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) {
    return "unavailable";
  }
  try {
    await invoke("play_notification_sound", { kind, volume });
    return "played";
  } catch {
    return "failed";
  }
}

async function render(
  kind: SoundKind,
  volume: number,
  deps?: SoundDeps,
): Promise<boolean> {
  const native = await nativeRender(kind, volume, deps);
  if (native === "played") return true;
  // Native was available but failed: surface it. Falling back to
  // WebAudio here would schedule tones into the very
  // running-but-silent context this path exists to bypass, report
  // success, and keep the OS notification silent. WebAudio is
  // only for when native is unavailable (browser dev).
  if (native === "failed") return false;
  try {
    const context = deps?.createContext ? deps.createContext() : defaultContext();
    if (!context) return false;
    const running = await ensureRunning(
      context,
      deps?.resumeTimeoutMs ?? SOUND_RESUME_TIMEOUT_MS,
    );
    if (!running) return false;
    const startAt = context.currentTime;
    for (const tone of toneSpec(kind)) {
      const oscillator = context.createOscillator();
      const gain = context.createGain();
      oscillator.type = tone.waveform;
      oscillator.frequency.value = tone.frequency;
      const peak = PEAK_GAIN * volume * tone.level;
      const t0 = startAt + tone.start;
      const t1 = t0 + tone.duration;
      // Soft attack, exponential decay — no clicks, no harsh onset.
      gain.gain.setValueAtTime(0, t0);
      gain.gain.linearRampToValueAtTime(peak, t0 + 0.015);
      gain.gain.exponentialRampToValueAtTime(0.0001, t1);
      oscillator.connect(gain);
      gain.connect(context.destination);
      oscillator.start(t0);
      oscillator.stop(t1 + 0.02);
    }
    return true;
  } catch {
    return false;
  }
}

/** Arbitration priority: higher wins when events land together. */
export const SOUND_PRIORITY: Record<SoundKind, number> = {
  error: 3,
  approval: 2,
  done: 1,
  message: 0,
};

/** Requests landing within this window coalesce to one tone. Short
 * enough to feel instant, long enough for a burst of session events
 * (several threads finishing at once) to arrive as one decision. */
export const SOUND_COALESCE_MS = 300;

/** The same event for the same session does not re-ding within this. */
export const SOUND_DEDUPE_MS = 4_000;

/** A lower-priority tone this soon after a higher one is suppressed:
 * the approval ding already said "look here"; a done ding right
 * behind it adds noise, not information. Higher after lower plays. */
export const SOUND_PRIORITY_SUPPRESS_MS = 1_200;

/** Burst cap: at most this many tones per rolling window. Errors
 * bypass the cap — a failure must never be the tone that got capped —
 * but still count toward it. */
export const SOUND_BURST_MAX = 3;
export const SOUND_BURST_WINDOW_MS = 10_000;

export interface SoundArbiter {
  /**
   * Ask to play `kind` for `sessionID`. `play` renders the tone and
   * resolves whether it actually sounded; it is only called if this
   * request wins arbitration. Resolves `sounded`, `suppressed`
   * (coalesced away / deduped / priority- or burst-capped), or
   * `render-failed` (won, but `play` reported or threw a failure).
   */
  request(
    kind: SoundKind,
    sessionID: string | undefined,
    play: () => Promise<boolean>,
  ): Promise<SoundOutcome>;
}

interface PendingSound {
  kind: SoundKind;
  key: string;
  requestedAt: number;
  play: () => Promise<boolean>;
  resolve: (outcome: SoundOutcome) => void;
}

/**
 * One-event-one-sound arbitration. Requests collect for
 * {@link SOUND_COALESCE_MS}, then exactly one — the highest priority,
 * earliest on a tie — may sound; the rest resolve `suppressed`. On top of
 * that: same kind+session dedupe ({@link SOUND_DEDUPE_MS}, counted
 * from when a tone actually sounded, so a coalesced-away request can
 * be re-asked), lower-after-higher suppression
 * ({@link SOUND_PRIORITY_SUPPRESS_MS}), and the burst cap. A winner
 * whose render fails (no/suspended AudioContext) un-marks itself, so
 * dedupe and the cap only ever count tones that sounded — and the
 * caller learns `render-failed`, so the OS notification may speak
 * as the fallback (suppressed requests keep it silent).
 *
 * `now`/`schedule` are injectable so arbitration is unit-testable
 * without real timers.
 */
export function createSoundArbiter(deps?: {
  now?: () => number;
  coalesceMs?: number;
  schedule?: (fn: () => void, ms: number) => void;
}): SoundArbiter {
  const now = deps?.now ?? Date.now;
  const coalesceMs = deps?.coalesceMs ?? SOUND_COALESCE_MS;
  const schedule =
    deps?.schedule ?? ((fn, ms) => void setTimeout(fn, ms));
  let pending: PendingSound[] = [];
  let flushScheduled = false;
  /** When each kind+session last sounded, for dedupe. */
  const lastSoundedAt = new Map<string, number>();
  /** Recent sounded tones, for priority suppression + burst cap. */
  let sounded: Array<{ kind: SoundKind; at: number }> = [];

  const prune = (at: number) => {
    sounded = sounded.filter((entry) => at - entry.at < SOUND_BURST_WINDOW_MS);
    if (lastSoundedAt.size > 64) {
      for (const [key, soundedAt] of lastSoundedAt) {
        if (at - soundedAt >= SOUND_DEDUPE_MS) lastSoundedAt.delete(key);
      }
    }
  };

  const flush = () => {
    flushScheduled = false;
    const batch = pending;
    pending = [];
    if (batch.length === 0) return;
    const at = now();
    prune(at);
    const ranked = [...batch].sort(
      (a, b) =>
        SOUND_PRIORITY[b.kind] - SOUND_PRIORITY[a.kind] ||
        a.requestedAt - b.requestedAt,
    );
    // First candidate the burst cap allows wins; errors bypass it.
    const winner = ranked.find(
      (candidate) =>
        candidate.kind === "error" || sounded.length < SOUND_BURST_MAX,
    );
    for (const candidate of batch) {
      if (candidate !== winner) candidate.resolve("suppressed");
    }
    if (!winner) return;
    // Mark before rendering so a batch landing during the render
    // arbitrates against this tone; un-mark if it never sounded.
    const mark = { kind: winner.kind, at };
    sounded.push(mark);
    lastSoundedAt.set(winner.key, at);
    const unmark = () => {
      sounded = sounded.filter((entry) => entry !== mark);
      if (lastSoundedAt.get(winner.key) === at) {
        lastSoundedAt.delete(winner.key);
      }
    };
    winner.play().then(
      (played) => {
        if (!played) unmark();
        winner.resolve(played ? "sounded" : "render-failed");
      },
      () => {
        unmark();
        winner.resolve("render-failed");
      },
    );
  };

  return {
    request(kind, sessionID, play) {
      const at = now();
      prune(at);
      const key = `${kind}:${sessionID ?? ""}`;
      const last = lastSoundedAt.get(key);
      if (last !== undefined && at - last < SOUND_DEDUPE_MS) {
        return Promise.resolve("suppressed");
      }
      if (pending.some((candidate) => candidate.key === key)) {
        return Promise.resolve("suppressed");
      }
      const outranked = sounded.some(
        (entry) =>
          at - entry.at < SOUND_PRIORITY_SUPPRESS_MS &&
          SOUND_PRIORITY[entry.kind] > SOUND_PRIORITY[kind],
      );
      if (outranked) return Promise.resolve("suppressed");
      return new Promise<SoundOutcome>((resolve) => {
        pending.push({ kind, key, requestedAt: at, play, resolve });
        if (!flushScheduled) {
          flushScheduled = true;
          schedule(flush, coalesceMs);
        }
      });
    },
  };
}

/** The app-wide arbiter every real event goes through. */
const sharedArbiter = createSoundArbiter();

export interface PlaySoundDeps extends SoundDeps {
  /** Injectable arbiter, so playback logic is unit-testable. */
  arbiter?: SoundArbiter;
}

/**
 * Play `kind` if the prefs allow it here (master + per-event + volume
 * + `soundWhen`) and it wins arbitration against near-simultaneous
 * events. Resolves the tri-state {@link SoundOutcome}: a prefs gate
 * is `suppressed` (never/off/volume-0/watching — the OS notification
 * stays silent, honoring the choice), arbitration losses are
 * `suppressed`, and only a wanted tone that could not render is
 * `render-failed` (the OS may speak). Never throws.
 */
export async function playSound(
  kind: SoundKind,
  prefs: Prefs,
  context: SoundContext,
  deps?: PlaySoundDeps,
): Promise<SoundOutcome> {
  if (!shouldPlaySound(kind, prefs, context)) return "suppressed";
  const arbiter = deps?.arbiter ?? sharedArbiter;
  return arbiter.request(kind, context.sessionID, () =>
    render(kind, clampVolume(prefs.soundVolume), deps),
  );
}

/** Minimal event-target surface {@link installAudioUnlock} needs. */
export interface UnlockTarget {
  addEventListener(
    type: string,
    listener: () => void,
    options?: { capture?: boolean; passive?: boolean },
  ): void;
  removeEventListener(
    type: string,
    listener: () => void,
    options?: { capture?: boolean },
  ): void;
}

let unlockInstalled = false;

/**
 * Unlock the shared AudioContext on the first click or keypress
 * anywhere (capture phase, so it beats the gesture's own handlers):
 * create it inside the gesture and resume it, then stop listening
 * once it is running. Without this, a context first created by an
 * event while the window sits unfocused stays suspended under
 * autoplay policy and that first tone is dropped. A refused resume
 * keeps listening for the next gesture; no AudioContext at all stops
 * listening (nothing to unlock). Idempotent; returns an uninstaller.
 */
export function installAudioUnlock(
  deps?: SoundDeps & { target?: UnlockTarget },
): () => void {
  if (unlockInstalled) return () => undefined;
  const target =
    deps?.target ??
    (typeof window === "undefined" ? undefined : (window as UnlockTarget));
  if (!target) return () => undefined;
  unlockInstalled = true;
  const uninstall = () => {
    target.removeEventListener("pointerdown", onGesture, { capture: true });
    target.removeEventListener("keydown", onGesture, { capture: true });
    unlockInstalled = false;
  };
  const onGesture = () => {
    const context = deps?.createContext ? deps.createContext() : defaultContext();
    if (!context) {
      uninstall();
      return;
    }
    if (context.state === "running") {
      uninstall();
      return;
    }
    void context
      .resume()
      .then(() => {
        if ((context.state as AudioContextState) === "running") uninstall();
      })
      .catch(() => undefined); // refused: stay armed for the next gesture
  };
  target.addEventListener("pointerdown", onGesture, {
    capture: true,
    passive: true,
  });
  target.addEventListener("keydown", onGesture, { capture: true });
  return uninstall;
}

/**
 * Play `kind` for the settings Preview buttons: ignores the master,
 * per-event and `soundWhen` settings (you preview precisely to decide
 * whether to enable a sound) and bypasses arbitration (an explicit
 * click is not a burst), but respects the volume slider. Never throws.
 */
export async function previewSound(
  kind: SoundKind,
  prefs: Pick<Prefs, "soundVolume">,
  deps?: SoundDeps,
): Promise<boolean> {
  const volume = clampVolume(prefs.soundVolume);
  if (volume <= 0) return false;
  return render(kind, volume, deps);
}

/** Window in which a `done` sound right after an `error` sound for the
 * same session is suppressed: a failed turn also goes idle, and the
 * cheerful done tone must not follow the error tone. */
export const ERROR_DONE_SUPPRESS_MS = 5_000;

/**
 * True when a done sound at `now` should be suppressed because an error
 * sound for the same session played at `lastErrorAt` (undefined = never).
 * The caller reports that as the `suppressed` outcome, so the done
 * event's OS notification stays silent behind the error tone.
 */
export function suppressDoneAfterError(
  lastErrorAt: number | undefined,
  now: number,
  windowMs: number = ERROR_DONE_SUPPRESS_MS,
): boolean {
  return lastErrorAt !== undefined && now - lastErrorAt < windowMs;
}
