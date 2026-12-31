import { describe, expect, it, vi } from "vitest";

import { DEFAULT_PREFS, type Prefs } from "./prefs";
import {
  clampVolume,
  createSoundArbiter,
  installAudioUnlock,
  osNotificationSilent,
  playSound,
  previewSound,
  shouldPlaySound,
  suppressDoneAfterError,
  whenAllows,
  SOUND_KINDS,
  toneSpec,
  type SoundContext,
  type SoundKind,
} from "./sounds";

function prefs(patch: Partial<Prefs> = {}): Prefs {
  return { ...DEFAULT_PREFS, ...patch };
}

/** Unfocused: every kind may play under the default background rule. */
const AWAY: SoundContext = { windowFocused: false };
/** Focused on the event's own thread: done/message stay silent. */
const WATCHING: SoundContext = { windowFocused: true, isActiveSession: true };

/** A fresh arbiter per play, so dedupe/burst state never leaks across tests. */
function freshArbiter() {
  return createSoundArbiter({ coalesceMs: 0 });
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

describe("whenAllows", () => {
  it("never silences everything, always allows everything", () => {
    for (const kind of SOUND_KINDS) {
      expect(whenAllows(kind, "never", AWAY)).toBe(false);
      expect(whenAllows(kind, "never", WATCHING)).toBe(false);
      expect(whenAllows(kind, "always", AWAY)).toBe(true);
      expect(whenAllows(kind, "always", WATCHING)).toBe(true);
    }
  });

  it("background: error/approval always, done/message only away", () => {
    // Watching the event's own thread: only failed/blocked work dings.
    expect(whenAllows("error", "background", WATCHING)).toBe(true);
    expect(whenAllows("approval", "background", WATCHING)).toBe(true);
    expect(whenAllows("done", "background", WATCHING)).toBe(false);
    expect(whenAllows("message", "background", WATCHING)).toBe(false);
    // Focused but another thread open: done/message play.
    const otherThread: SoundContext = {
      windowFocused: true,
      isActiveSession: false,
    };
    expect(whenAllows("done", "background", otherThread)).toBe(true);
    expect(whenAllows("message", "background", otherThread)).toBe(true);
    // Unfocused plays even if that thread is the open one.
    const unfocusedActive: SoundContext = {
      windowFocused: false,
      isActiveSession: true,
    };
    for (const kind of SOUND_KINDS) {
      expect(whenAllows(kind, "background", unfocusedActive)).toBe(true);
      expect(whenAllows(kind, "background", AWAY)).toBe(true);
    }
  });
});

describe("shouldPlaySound", () => {
  it("defaults (background) allow every kind while away", () => {
    for (const kind of SOUND_KINDS) {
      expect(shouldPlaySound(kind, prefs(), AWAY)).toBe(true);
    }
    // …but not done/message while watching that thread.
    expect(shouldPlaySound("done", prefs(), WATCHING)).toBe(false);
    expect(shouldPlaySound("error", prefs(), WATCHING)).toBe(true);
    expect(shouldPlaySound("approval", prefs(), WATCHING)).toBe(true);
  });

  it("soundWhen never/always override the context", () => {
    for (const kind of SOUND_KINDS) {
      expect(shouldPlaySound(kind, prefs({ soundWhen: "never" }), AWAY)).toBe(
        false,
      );
      expect(
        shouldPlaySound(kind, prefs({ soundWhen: "always" }), WATCHING),
      ).toBe(true);
    }
  });

  it("master switch silences everything", () => {
    for (const kind of SOUND_KINDS) {
      expect(shouldPlaySound(kind, prefs({ sounds: false }), AWAY)).toBe(false);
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
      expect(shouldPlaySound(kind, prefs(gates[kind]), AWAY)).toBe(false);
      for (const other of SOUND_KINDS) {
        if (other !== kind) {
          expect(shouldPlaySound(other, prefs(gates[kind]), AWAY)).toBe(true);
        }
      }
    }
  });

  it("zero volume silences everything", () => {
    expect(shouldPlaySound("done", prefs({ soundVolume: 0 }), AWAY)).toBe(false);
  });
});

describe("playSound", () => {
  it("schedules the spec's tones on the context", async () => {
    const { context, oscillators } = fakeContext();
    await expect(
      playSound("done", prefs(), AWAY, {
        createContext: () => context,
        arbiter: freshArbiter(),
      }),
    ).resolves.toBe("sounded");
    expect(oscillators).toHaveLength(toneSpec("done").length);
    expect(oscillators[0]!.frequency.value).toBe(toneSpec("done")[0]!.frequency);
    expect(oscillators[0]!.startedAt).toBe(10);
    expect(oscillators[1]!.startedAt).toBeCloseTo(10.09);
    expect(oscillators[1]!.stoppedAt).toBeGreaterThan(oscillators[1]!.startedAt!);
  });

  it("resolves suppressed (OS-silent) and does not touch the context when gated off", async () => {
    const createContext = vi.fn(() => fakeContext().context);
    await expect(
      playSound("done", prefs({ sounds: false }), AWAY, { createContext }),
    ).resolves.toBe("suppressed");
    await expect(
      playSound("error", prefs({ soundError: false }), AWAY, { createContext }),
    ).resolves.toBe("suppressed");
    // soundWhen: never, and done while watching that thread.
    await expect(
      playSound("error", prefs({ soundWhen: "never" }), AWAY, { createContext }),
    ).resolves.toBe("suppressed");
    await expect(
      playSound("done", prefs(), WATCHING, { createContext }),
    ).resolves.toBe("suppressed");
    // Volume 0 is a deliberate suppression too, not a render failure.
    await expect(
      playSound("done", prefs({ soundVolume: 0 }), AWAY, { createContext }),
    ).resolves.toBe("suppressed");
    expect(createContext).not.toHaveBeenCalled();
  });

  it("resolves render-failed (OS may speak), never throws, without an AudioContext or when creation fails", async () => {
    await expect(
      playSound("done", prefs(), AWAY, {
        createContext: () => null,
        arbiter: freshArbiter(),
      }),
    ).resolves.toBe("render-failed");
    await expect(
      playSound("done", prefs(), AWAY, {
        createContext: () => {
          throw new Error("no audio");
        },
        arbiter: freshArbiter(),
      }),
    ).resolves.toBe("render-failed");
    // No deps in the test environment: no window.AudioContext, still silent.
    await expect(playSound("message", prefs(), AWAY, { arbiter: freshArbiter() })).resolves.toBe("render-failed");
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
      playSound("done", prefs(), AWAY, {
        createContext: () => fake.context,
        arbiter: freshArbiter(),
      }),
    ).resolves.toBe("sounded");
    expect(resume).toHaveBeenCalledOnce();
    expect(fake.oscillators.length).toBeGreaterThan(0);
  });

  it("drops the sound when resume leaves the context suspended", async () => {
    const { context, oscillators } = fakeContext({
      state: "suspended",
      resume: async () => undefined, // resolves, but state stays suspended
    });
    await expect(
      playSound("done", prefs(), AWAY, {
        createContext: () => context,
        arbiter: freshArbiter(),
      }),
    ).resolves.toBe("render-failed");
    expect(oscillators).toHaveLength(0);
  });

  it("drops the sound when resume never settles (timeout)", async () => {
    const { context, oscillators } = fakeContext({
      state: "suspended",
      resume: () => new Promise<void>(() => undefined),
    });
    await expect(
      playSound("done", prefs(), AWAY, {
        createContext: () => context,
        resumeTimeoutMs: 10,
        arbiter: freshArbiter(),
      }),
    ).resolves.toBe("render-failed");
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
      playSound("done", prefs(), AWAY, {
        createContext: () => rejecting.context,
        arbiter: freshArbiter(),
      }),
    ).resolves.toBe("render-failed");
    expect(rejecting.oscillators).toHaveLength(0);

    const closed = fakeContext({ state: "closed" });
    await expect(
      playSound("done", prefs(), AWAY, {
        createContext: () => closed.context,
        arbiter: freshArbiter(),
      }),
    ).resolves.toBe("render-failed");
    expect(closed.oscillators).toHaveLength(0);
  });
});

describe("previewSound", () => {
  it("plays regardless of toggles, respecting volume", async () => {
    const { context, oscillators } = fakeContext();
    const off = prefs({
      sounds: false,
      soundDone: false,
      soundWhen: "never",
      soundVolume: 0.5,
    });
    await expect(
      previewSound("done", off, { createContext: () => context }),
    ).resolves.toBe(true);
    expect(oscillators.length).toBeGreaterThan(0);
  });

  it("prefers the native player and never touches WebAudio when it works", async () => {
    const createContext = vi.fn(() => fakeContext().context);
    const nativePlay = vi.fn(async () => true);
    await expect(
      previewSound("approval", prefs({ soundVolume: 0.75 }), {
        createContext,
        nativePlay,
      }),
    ).resolves.toBe(true);
    expect(nativePlay).toHaveBeenCalledWith("approval", 0.75);
    expect(createContext).not.toHaveBeenCalled();
  });

  it("surfaces native failure instead of claiming WebAudio success", async () => {
    // In the shell, native failure must reach the UI/OS fallback:
    // WebAudio may be running-but-silent, so scheduling into it
    // and reporting success would hide the failure again.
    const { context, oscillators } = fakeContext();
    await expect(
      previewSound("done", prefs({ soundVolume: 0.75 }), {
        createContext: () => context,
        nativePlay: async () => false,
      }),
    ).resolves.toBe(false);
    await expect(
      previewSound("done", prefs({ soundVolume: 0.75 }), {
        createContext: () => context,
        nativePlay: async () => {
          throw new Error("no player");
        },
      }),
    ).resolves.toBe(false);
    expect(oscillators).toHaveLength(0);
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

  it("is a suppressed outcome: the done OS notification stays silent", () => {
    // The caller maps a suppressed done to the "suppressed" outcome
    // (Notifications.tsx), never to "render-failed".
    expect(suppressDoneAfterError(10_000, 12_000)).toBe(true);
    expect(osNotificationSilent("suppressed")).toBe(true);
  });
});

describe("osNotificationSilent", () => {
  it("silent for sounded and suppressed, unsilent only on render failure", () => {
    expect(osNotificationSilent("sounded")).toBe(true);
    // never/off/volume-0/coalesced/deduped/burst/done-after-error all
    // resolve "suppressed" (covered above) and must not let the OS
    // ding override the user's settings or double the winning tone.
    expect(osNotificationSilent("suppressed")).toBe(true);
    expect(osNotificationSilent("render-failed")).toBe(false);
  });
});

describe("createSoundArbiter", () => {
  /** Arbiter on a manual clock/scheduler: flush() runs the coalesce timer. */
  function manualArbiter() {
    let now = 0;
    const timers: Array<() => void> = [];
    const arbiter = createSoundArbiter({
      now: () => now,
      schedule: (fn) => {
        timers.push(fn);
      },
    });
    return {
      arbiter,
      advance: (ms: number) => {
        now += ms;
      },
      flush: () => {
        for (const fn of timers.splice(0)) fn();
      },
    };
  }
  const plays = () => vi.fn(async () => true);

  it("coalesces a burst to the single highest-priority tone; losers are suppressed", async () => {
    const { arbiter, flush } = manualArbiter();
    const done = plays();
    const approval = plays();
    const error = plays();
    const results = Promise.all([
      arbiter.request("done", "ses_1", done),
      arbiter.request("approval", "ses_2", approval),
      arbiter.request("error", "ses_3", error),
    ]);
    flush();
    await expect(results).resolves.toEqual(["suppressed", "suppressed", "sounded"]);
    expect(done).not.toHaveBeenCalled();
    expect(approval).not.toHaveBeenCalled();
    expect(error).toHaveBeenCalledOnce();
  });

  it("breaks priority ties by earliest request", async () => {
    const { arbiter, flush } = manualArbiter();
    const first = plays();
    const second = plays();
    const results = Promise.all([
      arbiter.request("done", "ses_1", first),
      arbiter.request("done", "ses_2", second),
    ]);
    flush();
    await expect(results).resolves.toEqual(["sounded", "suppressed"]);
    expect(first).toHaveBeenCalledOnce();
    expect(second).not.toHaveBeenCalled();
  });

  it("dedupes the same event for the same session, then allows it again", async () => {
    const { arbiter, advance, flush } = manualArbiter();
    const first = arbiter.request("approval", "ses_1", plays());
    flush();
    await expect(first).resolves.toBe("sounded");
    advance(1_000);
    // Same kind+session within the dedupe window: silent, no flush needed.
    await expect(arbiter.request("approval", "ses_1", plays())).resolves.toBe("suppressed");
    // A different session is a different event.
    const other = arbiter.request("approval", "ses_2", plays());
    flush();
    await expect(other).resolves.toBe("sounded");
    advance(3_001); // 4_001ms after ses_1 sounded
    const again = arbiter.request("approval", "ses_1", plays());
    flush();
    await expect(again).resolves.toBe("sounded");
  });

  it("drops a duplicate that is still pending", async () => {
    const { arbiter, flush } = manualArbiter();
    const play = plays();
    const first = arbiter.request("done", "ses_1", play);
    await expect(arbiter.request("done", "ses_1", plays())).resolves.toBe("suppressed");
    flush();
    await expect(first).resolves.toBe("sounded");
    expect(play).toHaveBeenCalledOnce();
  });

  it("suppresses lower priority right after higher, not the reverse", async () => {
    const { arbiter, advance, flush } = manualArbiter();
    const error = arbiter.request("error", "ses_1", plays());
    flush();
    await expect(error).resolves.toBe("sounded");
    advance(500);
    await expect(arbiter.request("done", "ses_2", plays())).resolves.toBe("suppressed");
    await expect(arbiter.request("approval", "ses_2", plays())).resolves.toBe("suppressed");
    advance(800); // past the suppression window
    const done = arbiter.request("done", "ses_2", plays());
    flush();
    await expect(done).resolves.toBe("sounded");
    // Higher after lower plays immediately (approval after done).
    advance(500);
    const approval = arbiter.request("approval", "ses_3", plays());
    flush();
    await expect(approval).resolves.toBe("sounded");
  });

  it("burst-caps to suppressed, lets errors through, and recovers after the window", async () => {
    const { arbiter, advance, flush } = manualArbiter();
    for (const session of ["ses_1", "ses_2", "ses_3"]) {
      const result = arbiter.request("done", session, plays());
      flush();
      await expect(result).resolves.toBe("sounded");
      advance(100);
    }
    // Cap reached: the next done is dropped…
    const capped = arbiter.request("done", "ses_4", plays());
    flush();
    await expect(capped).resolves.toBe("suppressed");
    // …but an error still sounds.
    const error = arbiter.request("error", "ses_4", plays());
    flush();
    await expect(error).resolves.toBe("sounded");
    // After the rolling window drains, done plays again.
    advance(10_001);
    const recovered = arbiter.request("done", "ses_5", plays());
    flush();
    await expect(recovered).resolves.toBe("sounded");
  });

  it("a tone that never sounded does not dedupe or cap the next ask", async () => {
    const { arbiter, flush } = manualArbiter();
    const failed = arbiter.request("done", "ses_1", async () => false);
    flush();
    await expect(failed).resolves.toBe("render-failed");
    const retry = arbiter.request("done", "ses_1", plays());
    flush();
    await expect(retry).resolves.toBe("sounded");
  });

  it("a coalesced-away request can be re-asked later", async () => {
    const { arbiter, advance, flush } = manualArbiter();
    const results = Promise.all([
      arbiter.request("done", "ses_1", plays()),
      arbiter.request("error", "ses_2", plays()),
    ]);
    flush();
    await expect(results).resolves.toEqual(["suppressed", "sounded"]);
    advance(1_300); // past lower-after-higher suppression
    const again = arbiter.request("done", "ses_1", plays());
    flush();
    await expect(again).resolves.toBe("sounded");
  });
});

describe("installAudioUnlock", () => {
  function fakeTarget() {
    const listeners = new Map<string, Set<() => void>>();
    return {
      target: {
        addEventListener: (type: string, listener: () => void) => {
          if (!listeners.has(type)) listeners.set(type, new Set());
          listeners.get(type)!.add(listener);
        },
        removeEventListener: (type: string, listener: () => void) => {
          listeners.get(type)?.delete(listener);
        },
      },
      dispatch: (type: string) => {
        for (const listener of [...(listeners.get(type) ?? [])]) listener();
      },
      count: () =>
        [...listeners.values()].reduce((sum, set) => sum + set.size, 0),
    };
  }
  const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

  it("resumes on the first click/key, then stops listening", async () => {
    const fake = fakeContext({ state: "suspended" });
    const mutable = fake.context as unknown as {
      state: string;
      resume: () => Promise<void>;
    };
    const resume = vi.fn(async () => {
      mutable.state = "running";
    });
    mutable.resume = resume;
    const { target, dispatch, count } = fakeTarget();
    installAudioUnlock({ target, createContext: () => fake.context });
    expect(count()).toBe(2); // pointerdown + keydown
    dispatch("keydown");
    await tick();
    expect(resume).toHaveBeenCalledOnce();
    expect(count()).toBe(0);
    dispatch("pointerdown");
    await tick();
    expect(resume).toHaveBeenCalledOnce();
  });

  it("is idempotent and stays armed when resume is refused", async () => {
    const fake = fakeContext({ state: "suspended" });
    const mutable = fake.context as unknown as {
      state: string;
      resume: () => Promise<void>;
    };
    let refuse = true;
    mutable.resume = vi.fn(async () => {
      if (refuse) throw new Error("autoplay blocked");
      mutable.state = "running";
    });
    const { target, dispatch, count } = fakeTarget();
    const uninstall = installAudioUnlock({
      target,
      createContext: () => fake.context,
    });
    installAudioUnlock({ target, createContext: () => fake.context });
    expect(count()).toBe(2); // second install added nothing
    dispatch("pointerdown");
    await tick();
    expect(count()).toBe(2); // refused: still armed for the next gesture
    refuse = false;
    dispatch("pointerdown");
    await tick();
    expect(count()).toBe(0);
    uninstall(); // safe after auto-uninstall
  });

  it("stops listening when there is no AudioContext to unlock", async () => {
    const { target, dispatch, count } = fakeTarget();
    installAudioUnlock({ target, createContext: () => null });
    dispatch("pointerdown");
    await tick();
    expect(count()).toBe(0);
  });
});
