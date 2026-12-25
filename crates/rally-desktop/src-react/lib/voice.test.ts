import { describe, expect, it } from "vitest";

import {
  beginDictation,
  captureDictationOrigin,
  dictationToggleAction,
  filterVoiceCandidates,
  filterVoiceModels,
  formatModelSize,
  formatVoiceLanguages,
  getVoiceState,
  INITIAL_DICTATION_STATE,
  insertTranscript,
  isNoModelError,
  NO_MODEL_NOTIFICATION,
  noModelNotification,
  parseVoiceError,
  reduceDictationEvent,
  startDictation,
  transcriptDiscardReason,
  VoiceError,
  voiceNativeAvailable,
  type DictationEvent,
  type DictationState,
  type VoiceCandidateInfo,
  type VoiceModelInfo,
} from "./voice";

function event(partial: Partial<DictationEvent>): DictationEvent {
  return {
    session: 7,
    kind: "started",
    level: null,
    text: null,
    message: null,
    autoSend: false,
    ...partial,
  };
}

const recording: DictationState = beginDictation(INITIAL_DICTATION_STATE, {
  session: 7,
  autoSend: false,
});

describe("dictationToggleAction", () => {
  it("starts when idle, finishes while recording, cancels while transcribing", () => {
    expect(dictationToggleAction(INITIAL_DICTATION_STATE)).toBe("start");
    expect(dictationToggleAction(recording)).toBe("finish");
    const transcribing = reduceDictationEvent(
      recording,
      event({ kind: "transcribing" }),
    ).state;
    expect(transcribing.phase).toBe("transcribing");
    expect(dictationToggleAction(transcribing)).toBe("cancel");
  });
});

describe("reduceDictationEvent", () => {
  it("tracks level, clamped to 0..1", () => {
    const loud = reduceDictationEvent(recording, event({ kind: "level", level: 1.4 }));
    expect(loud.state.level).toBe(1);
    expect(loud.effect).toEqual({ type: "none" });
    const quiet = reduceDictationEvent(recording, event({ kind: "level", level: -0.2 }));
    expect(quiet.state.level).toBe(0);
  });

  it("delivers a transcript once and returns to idle", () => {
    const { state, effect } = reduceDictationEvent(
      recording,
      event({ kind: "transcript", text: "  salam labas  ", autoSend: true }),
    );
    expect(state.phase).toBe("idle");
    expect(state.session).toBeNull();
    expect(effect).toEqual({
      type: "transcript",
      text: "salam labas",
      autoSend: true,
      session: 7,
    });
    // A duplicate terminal event for the same session is dropped.
    const again = reduceDictationEvent(state, event({ kind: "transcript", text: "again" }));
    expect(again.effect).toEqual({ type: "none" });
  });

  it("treats an empty transcript as no speech", () => {
    const { state, effect } = reduceDictationEvent(
      recording,
      event({ kind: "transcript", text: "   " }),
    );
    expect(state.phase).toBe("idle");
    expect(effect).toEqual({ type: "no_speech", session: 7 });
  });

  it("ignores stale-session events entirely", () => {
    const stale = reduceDictationEvent(
      recording,
      event({ session: 6, kind: "transcript", text: "late words" }),
    );
    expect(stale.state).toBe(recording);
    expect(stale.effect).toEqual({ type: "none" });
    const idle = reduceDictationEvent(
      INITIAL_DICTATION_STATE,
      event({ kind: "transcript", text: "nobody asked" }),
    );
    expect(idle.effect).toEqual({ type: "none" });
  });

  it("surfaces cancelled, no_speech and error as terminal effects", () => {
    expect(reduceDictationEvent(recording, event({ kind: "cancelled" })).effect).toEqual({
      type: "cancelled",
      session: 7,
    });
    expect(reduceDictationEvent(recording, event({ kind: "no_speech" })).effect).toEqual({
      type: "no_speech",
      session: 7,
    });
    const failed = reduceDictationEvent(
      recording,
      event({ kind: "error", message: "arecord: no such device" }),
    );
    expect(failed.state.phase).toBe("idle");
    expect(failed.effect).toEqual({
      type: "error",
      message: "arecord: no such device",
      session: 7,
    });
  });
});

describe("insertTranscript", () => {
  it("inserts into an empty draft without a leading space", () => {
    expect(insertTranscript("", 0, "salam")).toEqual({
      text: "salam",
      caret: 5,
      inserted: true,
    });
  });

  it("adds a separating space when glued to a word", () => {
    expect(insertTranscript("hello", 5, "world")).toEqual({
      text: "hello world",
      caret: 11,
      inserted: true,
    });
  });

  it("does not double an existing space or newline", () => {
    expect(insertTranscript("hello ", 6, "world").text).toBe("hello world");
    expect(insertTranscript("hello\n", 6, "world").text).toBe("hello\nworld");
  });

  it("inserts at a mid-draft caret and trims the transcript", () => {
    expect(insertTranscript("hello world", 5, "  brave  ")).toEqual({
      text: "hello brave world",
      caret: 11,
      inserted: true,
    });
  });

  it("leaves the draft untouched for an empty transcript and clamps caret", () => {
    expect(insertTranscript("hello", 99, "  ")).toEqual({
      text: "hello",
      caret: 5,
      inserted: false,
    });
  });
});

describe("transcriptDiscardReason", () => {
  const origin = captureDictationOrigin("draft text", 10, "thread-1");

  it("delivers when draft and context are unchanged", () => {
    expect(
      transcriptDiscardReason(origin, { draft: "draft text", contextKey: "thread-1" }),
    ).toBeNull();
  });

  it("discards when the draft was edited while dictating", () => {
    expect(
      transcriptDiscardReason(origin, { draft: "draft text!", contextKey: "thread-1" }),
    ).toBe("draft_changed");
  });

  it("discards when the conversation changed", () => {
    expect(
      transcriptDiscardReason(origin, { draft: "draft text", contextKey: "thread-2" }),
    ).toBe("context_changed");
  });
});

describe("voice errors", () => {
  it("maps the structured no_model error", () => {
    const error = parseVoiceError({
      kind: "no_model",
      message: "no voice model installed: selected model `base` is not installed",
    });
    expect(error).toBeInstanceOf(VoiceError);
    expect(error.kind).toBe("no_model");
    expect(isNoModelError(error)).toBe(true);
    expect(isNoModelError({ kind: "busy", message: "already active" })).toBe(false);
  });

  it("normalises string and unknown rejections", () => {
    expect(parseVoiceError("boom").kind).toBe("error");
    expect(parseVoiceError("boom").message).toBe("boom");
    expect(parseVoiceError(undefined).kind).toBe("error");
    expect(parseVoiceError({ kind: "weird", message: "hmm" }).kind).toBe("error");
  });

  it("no-model notification is exact and points at Settings voice", () => {
    expect(NO_MODEL_NOTIFICATION).toBe("no voice model installed");
    expect(noModelNotification()).toEqual({
      message: "no voice model installed",
      actionLabel: "Open Settings",
      path: "/settings/voice",
    });
  });
});

describe("browser preview gating", () => {
  it("reports unavailable and rejects commands honestly", async () => {
    // vitest runs without a Tauri shell: no __TAURI_INTERNALS__.
    expect(voiceNativeAvailable()).toBe(false);
    await expect(getVoiceState()).rejects.toMatchObject({ kind: "unavailable" });
    await expect(startDictation()).rejects.toMatchObject({ kind: "unavailable" });
  });
});

describe("formatModelSize", () => {
  it("formats the pinned catalog sizes", () => {
    expect(formatModelSize(77_691_713)).toBe("77.7 MB");
    expect(formatModelSize(147_951_465)).toBe("148 MB");
    expect(formatModelSize(487_601_967)).toBe("487.6 MB");
  });
});

function catalogModel(partial: Partial<VoiceModelInfo>): VoiceModelInfo {
  return {
    id: "small-q5",
    name: "Whisper Small (Q5)",
    filename: "ggml-small-q5_1.bin",
    bytes: 190_000_000,
    estimatedRamMb: 600,
    installed: false,
    selected: false,
    engine: "whisper.cpp",
    languages: ["en", "fr", "ar"],
    licence: "MIT",
    recommended: true,
    speedLabel: "Fast",
    qualityLabel: "Good",
    darijaNote: "Darija via Arabic (ar); unvalidated.",
    ...partial,
  };
}

const catalogCandidates: VoiceCandidateInfo[] = [
  {
    id: "parakeet",
    name: "Parakeet",
    kind: "stt",
    engine: "ONNX",
    languages: ["en"],
    licence: "CC-BY-4.0",
    statusNote: "Benchmarking English accuracy.",
    sizeLabel: "~600 MB",
  },
  {
    id: "wav2vec2-darija",
    name: "wav2vec2 Darija",
    kind: "stt",
    engine: "ONNX",
    languages: ["ary"],
    licence: "Apache-2.0",
    statusNote: "Benchmarking Darija accuracy.",
    sizeLabel: "~360 MB",
  },
  {
    id: "kokoro",
    name: "Kokoro",
    kind: "tts",
    engine: "ONNX",
    languages: ["en", "fr"],
    licence: "Apache-2.0",
    statusNote: "Benchmarking voice quality.",
    sizeLabel: "~330 MB",
  },
];

describe("voice catalog filtering", () => {
  const models = [
    catalogModel({}),
    catalogModel({
      id: "tiny",
      name: "Whisper Tiny",
      recommended: false,
      darijaNote: null,
    }),
    // Older-backend payload: no catalog metadata at all.
    catalogModel({
      id: "base",
      name: "Whisper Base",
      engine: undefined,
      languages: undefined,
      licence: undefined,
      recommended: undefined,
      speedLabel: undefined,
      qualityLabel: undefined,
      darijaNote: undefined,
    }),
  ];

  it("filters installable models by language chip", () => {
    expect(filterVoiceModels(models, "", "en").map((m) => m.id)).toEqual([
      "small-q5",
      "tiny",
      "base",
    ]);
    expect(filterVoiceModels(models, "", "fr").map((m) => m.id)).toContain(
      "small-q5",
    );
    // An Arabic model without a darijaNote is not a Darija model; the
    // metadata-less legacy model is never hidden by the filter.
    expect(filterVoiceModels(models, "", "darija").map((m) => m.id)).toEqual([
      "small-q5",
      "base",
    ]);
  });

  it("searches name, engine, licence, traits and language names", () => {
    expect(filterVoiceModels(models, "whisper.cpp mit", "all")).toHaveLength(2);
    expect(filterVoiceModels(models, "recommended", "all").map((m) => m.id)).toEqual([
      "small-q5",
    ]);
    expect(filterVoiceModels(models, "french", "all").map((m) => m.id)).toContain(
      "small-q5",
    );
    expect(filterVoiceModels(models, "francais", "all").map((m) => m.id)).toContain(
      "small-q5",
    );
    expect(filterVoiceModels(models, "no-such-model", "all")).toEqual([]);
  });

  it("filters benchmark candidates, with ary counting as Darija not Arabic", () => {
    expect(
      filterVoiceCandidates(catalogCandidates, "", "darija").map((c) => c.id),
    ).toEqual(["wav2vec2-darija"]);
    expect(
      filterVoiceCandidates(catalogCandidates, "", "ar").map((c) => c.id),
    ).toEqual([]);
    expect(
      filterVoiceCandidates(catalogCandidates, "tts", "fr").map((c) => c.id),
    ).toEqual(["kokoro"]);
    // Absent candidate data (older backend) is an empty list, not a crash.
    expect(filterVoiceCandidates(undefined, "", "all")).toEqual([]);
    expect(filterVoiceCandidates(null, "darija", "darija")).toEqual([]);
  });

  it("formats payload languages for display", () => {
    expect(formatVoiceLanguages(["en", "fr", "ar", "ary"])).toBe(
      "English · Français · Arabic · Darija",
    );
    expect(formatVoiceLanguages(["English", "en", "Moroccan Darija"])).toBe(
      "English · Darija",
    );
    expect(formatVoiceLanguages(["de"])).toBe("de");
    expect(formatVoiceLanguages(undefined)).toBeNull();
    expect(formatVoiceLanguages([])).toBeNull();
  });
});
