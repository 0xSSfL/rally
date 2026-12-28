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
 */
import type { Prefs } from "./prefs";

export type SoundKind = "done" | "error" | "approval" | "message";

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
 * Whether `kind` may play under `prefs`: master switch on, that event's
 * toggle on, and a non-zero volume. Pure, so gating is unit-testable.
 */
export function shouldPlaySound(
  kind: SoundKind,
  prefs: Pick<Prefs, "sounds" | "soundVolume" | SoundKindPref>,
): boolean {
  return (
    prefs.sounds === true &&
    prefs[SOUND_PREF[kind]] === true &&
    clampVolume(prefs.soundVolume) > 0
  );
}

/**
 * Peak gain at volume 1. Deliberately low: even at full volume these are
 * background nudges, and the default volume (0.5) peaks around 0.08.
 */
const PEAK_GAIN = 0.16;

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

async function render(
  kind: SoundKind,
  volume: number,
  deps?: SoundDeps,
): Promise<boolean> {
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

/**
 * Play `kind` if the prefs allow it (master + per-event + volume).
 * Resolves whether tones were actually scheduled. Never throws.
 */
export async function playSound(
  kind: SoundKind,
  prefs: Prefs,
  deps?: SoundDeps,
): Promise<boolean> {
  if (!shouldPlaySound(kind, prefs)) return false;
  return render(kind, clampVolume(prefs.soundVolume), deps);
}

/**
 * Play `kind` for the settings Preview buttons: ignores the master and
 * per-event toggles (you preview precisely to decide whether to enable
 * a sound), but respects the volume slider. Never throws.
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
 */
export function suppressDoneAfterError(
  lastErrorAt: number | undefined,
  now: number,
  windowMs: number = ERROR_DONE_SUPPRESS_MS,
): boolean {
  return lastErrorAt !== undefined && now - lastErrorAt < windowMs;
}
