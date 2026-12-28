import { describe, expect, it, vi } from "vitest";

import { DEFAULT_PREFS, type Prefs } from "./prefs";
import {
  clampVolume,
  playSound,
  previewSound,
  shouldPlaySound,
  suppressDoneAfterError,
  SOUND_KINDS,
  toneSpec,
  type SoundKind,
} from "./sounds";

function prefs(patch: Partial<Prefs> = {}): Prefs {
  return { ...DEFAULT_PREFS, ...patch };
}

/** Minimal fake AudioContext recording scheduled oscillators. */
function fakeContext(
  overrides: { state?: string; resume?: () => Promise<void> } = {},
) {
  const oscillators: Array<{
    type: string;
    frequency: { value: number };
    startedAt: number | null;
    stoppedAt: number | null;
  }> = [];
  const context = {
    state: overrides.state ?? "running",
    currentTime: 10,
    destination: {},
    resume: vi.fn(overrides.resume ?? (async () => undefined)),
    createOscillator: () => {
      const oscillator = {
        type: "sine",
        frequency: { value: 0 },
        startedAt: null as number | null,
        stoppedAt: null as number | null,
        connect: vi.fn(),
        start: (at: number) => {
          oscillator.startedAt = at;
        },
        stop: (at: number) => {
          oscillator.stoppedAt = at;
        },
      };
      oscillators.push(oscillator);
      return oscillator;
    },
    createGain: () => ({
      gain: {
        setValueAtTime: vi.fn(),
        linearRampToValueAtTime: vi.fn(),
        exponentialRampToValueAtTime: vi.fn(),
      },
      connect: vi.fn(),
    }),
  };
  return { context: context as unknown as AudioContext, oscillators };
}

describe("toneSpec", () => {
  it("gives every kind a short, quiet, well-formed tone sequence", () => {
    for (const kind of SOUND_KINDS) {
      const tones = toneSpec(kind);
      expect(tones.length).toBeGreaterThan(0);
      for (const tone of tones) {
        expect(tone.frequency).toBeGreaterThan(100);
        expect(tone.frequency).toBeLessThan(2000);
        expect(tone.start).toBeGreaterThanOrEqual(0);
        expect(tone.duration).toBeGreaterThan(0);
        // Whole sound stays under half a second: a nudge, not an alarm.
        expect(tone.start + tone.duration).toBeLessThan(0.5);
        expect(tone.level).toBeGreaterThan(0);
        expect(tone.level).toBeLessThanOrEqual(1);
      }
    }
  });

  it("shapes each kind distinctly", () => {
    const [doneFirst, doneSecond] = toneSpec("done");
    expect(doneSecond!.frequency).toBeGreaterThan(doneFirst!.frequency); // rising
    const [errorFirst, errorSecond] = toneSpec("error");
    expect(errorSecond!.frequency).toBeLessThan(errorFirst!.frequency); // falling
    expect(errorFirst!.frequency).toBeLessThan(300); // low
    expect(toneSpec("approval")).toHaveLength(2);
    expect(toneSpec("message")).toHaveLength(1);
    // No two kinds share a spec.
    const specs = SOUND_KINDS.map((kind) => JSON.stringify(toneSpec(kind)));
    expect(new Set(specs).size).toBe(SOUND_KINDS.length);
  });

  it("is pure: repeated calls return equal specs", () => {
    for (const kind of SOUND_KINDS) {
      expect(toneSpec(kind)).toEqual(toneSpec(kind));
    }
  });
});

describe("clampVolume", () => {
  it("clamps into 0–1 and falls back on garbage", () => {
    expect(clampVolume(0.5)).toBe(0.5);
    expect(clampVolume(0)).toBe(0);
    expect(clampVolume(1)).toBe(1);
    expect(clampVolume(2)).toBe(1);
    expect(clampVolume(-1)).toBe(0);
    expect(clampVolume(Number.NaN)).toBe(0.5);
    expect(clampVolume("loud")).toBe(0.5);
    expect(clampVolume(undefined)).toBe(0.5);
  });
});

describe("shouldPlaySound", () => {
  it("defaults allow every kind", () => {
    for (const kind of SOUND_KINDS) {
      expect(shouldPlaySound(kind, prefs())).toBe(true);
    }
  });

  it("master switch silences everything", () => {
    for (const kind of SOUND_KINDS) {
      expect(shouldPlaySound(kind, prefs({ sounds: false }))).toBe(false);
    }
  });

  it("each per-event toggle gates only its kind", () => {
    const gates: Record<SoundKind, Partial<Prefs>> = {
      done: { soundDone: false },
      error: { soundError: false },
      approval: { soundApproval: false },
      message: { soundMessage: false },
    };
    for (const kind of SOUND_KINDS) {
      expect(shouldPlaySound(kind, prefs(gates[kind]))).toBe(false);
      for (const other of SOUND_KINDS) {
        if (other !== kind) {
          expect(shouldPlaySound(other, prefs(gates[kind]))).toBe(true);
        }
      }
    }
  });

  it("zero volume silences everything", () => {
    expect(shouldPlaySound("done", prefs({ soundVolume: 0 }))).toBe(false);
  });
});

describe("playSound", () => {
  it("schedules the spec's tones on the context", async () => {
    const { context, oscillators } = fakeContext();
    await expect(
      playSound("done", prefs(), { createContext: () => context }),
    ).resolves.toBe(true);
    expect(oscillators).toHaveLength(toneSpec("done").length);
    expect(oscillators[0]!.frequency.value).toBe(toneSpec("done")[0]!.frequency);
    expect(oscillators[0]!.startedAt).toBe(10);
    expect(oscillators[1]!.startedAt).toBeCloseTo(10.09);
    expect(oscillators[1]!.stoppedAt).toBeGreaterThan(oscillators[1]!.startedAt!);
  });

  it("does not touch the context when gated off", async () => {
    const createContext = vi.fn(() => fakeContext().context);
    await expect(
      playSound("done", prefs({ sounds: false }), { createContext }),
    ).resolves.toBe(false);
    await expect(
      playSound("error", prefs({ soundError: false }), { createContext }),
    ).resolves.toBe(false);
    expect(createContext).not.toHaveBeenCalled();
  });

  it("never throws without an AudioContext or when creation fails", async () => {
    await expect(
      playSound("done", prefs(), { createContext: () => null }),
    ).resolves.toBe(false);
    await expect(
      playSound("done", prefs(), {
        createContext: () => {
          throw new Error("no audio");
        },
      }),
    ).resolves.toBe(false);
    // No deps in the test environment: no window.AudioContext, still silent.
    await expect(playSound("message", prefs())).resolves.toBe(false);
  });

  it("resumes a suspended context and schedules only once running", async () => {
    const fake = fakeContext({ state: "suspended" });
    const mutable = fake.context as unknown as {
      state: string;
      resume: () => Promise<void>;
    };
    const resume = vi.fn(async () => {
      mutable.state = "running";
    });
    mutable.resume = resume;
    await expect(
      playSound("done", prefs(), { createContext: () => fake.context }),
    ).resolves.toBe(true);
    expect(resume).toHaveBeenCalledOnce();
    expect(fake.oscillators.length).toBeGreaterThan(0);
  });

  it("drops the sound when resume leaves the context suspended", async () => {
    const { context, oscillators } = fakeContext({
      state: "suspended",
      resume: async () => undefined, // resolves, but state stays suspended
    });
    await expect(
      playSound("done", prefs(), { createContext: () => context }),
    ).resolves.toBe(false);
    expect(oscillators).toHaveLength(0);
  });

  it("drops the sound when resume never settles (timeout)", async () => {
    const { context, oscillators } = fakeContext({
      state: "suspended",
      resume: () => new Promise<void>(() => undefined),
    });
    await expect(
      playSound("done", prefs(), {
        createContext: () => context,
        resumeTimeoutMs: 10,
      }),
    ).resolves.toBe(false);
    expect(oscillators).toHaveLength(0);
  });

  it("drops the sound when resume rejects or the context is closed", async () => {
    const rejecting = fakeContext({
      state: "suspended",
      resume: async () => {
        throw new Error("autoplay blocked");
      },
    });
    await expect(
      playSound("done", prefs(), { createContext: () => rejecting.context }),
    ).resolves.toBe(false);
    expect(rejecting.oscillators).toHaveLength(0);

    const closed = fakeContext({ state: "closed" });
    await expect(
      playSound("done", prefs(), { createContext: () => closed.context }),
    ).resolves.toBe(false);
    expect(closed.oscillators).toHaveLength(0);
  });
});

describe("previewSound", () => {
  it("plays regardless of toggles, respecting volume", async () => {
    const { context, oscillators } = fakeContext();
    const off = prefs({ sounds: false, soundDone: false, soundVolume: 0.5 });
    await expect(
      previewSound("done", off, { createContext: () => context }),
    ).resolves.toBe(true);
    expect(oscillators.length).toBeGreaterThan(0);
  });

  it("stays silent at zero volume", async () => {
    const createContext = vi.fn(() => fakeContext().context);
    await expect(
      previewSound("done", prefs({ soundVolume: 0 }), { createContext }),
    ).resolves.toBe(false);
    expect(createContext).not.toHaveBeenCalled();
  });
});

describe("suppressDoneAfterError", () => {
  it("suppresses done within the window after an error, not after", () => {
    expect(suppressDoneAfterError(undefined, 10_000)).toBe(false);
    expect(suppressDoneAfterError(10_000, 10_000)).toBe(true);
    expect(suppressDoneAfterError(10_000, 14_999)).toBe(true);
    expect(suppressDoneAfterError(10_000, 15_000)).toBe(false);
    expect(suppressDoneAfterError(10_000, 60_000)).toBe(false);
  });
});
