/**
 * Voice dictation client: typed wrappers over the Tauri-local voice
 * commands (`src-tauri/src/voice.rs`), plus the pure state machine the
 * composer drives.
 *
 * Dictation runs in the desktop shell via rally-voice, exactly like the
 * TUI — never on the rally server (its `/api/experimental/voice/*` is an
 * unimplemented stub). In the browser preview there is no shell, so every
 * command rejects with kind `unavailable` and the UI says so honestly
 * instead of pretending a microphone exists.
 *
 * Models are managed in Settings (install / select / remove, language,
 * auto-send). Nothing here downloads implicitly: starting dictation with
 * no usable model rejects with kind `no_model`, and the composer shows
 * {@link NO_MODEL_NOTIFICATION} with an action opening
 * {@link VOICE_SETTINGS_PATH}.
 */
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

/** True inside the Tauri desktop shell; false in the browser preview. */
export function voiceNativeAvailable(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export const VOICE_DESKTOP_REQUIRED_MESSAGE =
  "Voice dictation needs the rally desktop app — it is not available in the browser preview.";

/** Settings route where voice models are installed and managed. */
export const VOICE_SETTINGS_PATH = "/settings/voice";

/** Exact notification copy when the mic is clicked with no model installed. */
export const NO_MODEL_NOTIFICATION = "no voice model installed";

/** Notification + Settings action for the no-model case. */
export function noModelNotification(): {
  message: string;
  actionLabel: string;
  path: string;
} {
  return {
    message: NO_MODEL_NOTIFICATION,
    actionLabel: "Open Settings",
    path: VOICE_SETTINGS_PATH,
  };
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

export type VoiceErrorKind =
  | "no_model"
  | "busy"
  | "config"
  | "unavailable"
  | "cancelled"
  | "error";

/** A voice command failure the UI can branch on (mirrors the Rust error). */
export class VoiceError extends Error {
  readonly kind: VoiceErrorKind;

  constructor(kind: VoiceErrorKind, message: string) {
    super(message);
    this.name = "VoiceError";
    this.kind = kind;
  }
}

const VOICE_ERROR_KINDS: readonly string[] = [
  "no_model",
  "busy",
  "config",
  "unavailable",
  "cancelled",
  "error",
];

/** Normalise an invoke rejection (structured object, string, anything). */
export function parseVoiceError(error: unknown): VoiceError {
  if (error instanceof VoiceError) return error;
  if (typeof error === "object" && error !== null) {
    const { kind, message } = error as { kind?: unknown; message?: unknown };
    if (typeof message === "string" && message.length > 0) {
      return new VoiceError(
        typeof kind === "string" && VOICE_ERROR_KINDS.includes(kind)
          ? (kind as VoiceErrorKind)
          : "error",
        message,
      );
    }
  }
  if (typeof error === "string" && error.length > 0) {
    return new VoiceError("error", error);
  }
  return new VoiceError("error", "Voice dictation failed.");
}

/** True when dictation cannot start because no usable model is installed. */
export function isNoModelError(error: unknown): boolean {
  return parseVoiceError(error).kind === "no_model";
}

// ---------------------------------------------------------------------------
// Payloads (mirror src-tauri/src/voice.rs)
// ---------------------------------------------------------------------------

export interface VoiceModelInfo {
  id: string;
  name: string;
  filename: string;
  /** Exact pinned download size in bytes. */
  bytes: number;
  /** Upstream estimate of RAM while loaded, in MB. */
  estimatedRamMb: number;
  /** Verified install: size and SHA-256 match the pinned catalog entry. */
  installed: boolean;
  /** The model dictation would use (native backend only). */
  selected: boolean;
  // Catalog metadata (newer backends). All optional so a payload from an
  // older shell still renders instead of crashing the settings page.
  /** Inference engine, e.g. `whisper.cpp`. */
  engine?: string | null;
  /** Language codes or names, e.g. `["en", "fr", "ar"]`. */
  languages?: string[] | null;
  /** Licence of the model weights, e.g. `MIT`. */
  licence?: string | null;
  /** The catalog's recommended pick for most people. */
  recommended?: boolean | null;
  /** Human speed summary, e.g. `Fast on CPU`. */
  speedLabel?: string | null;
  /** Human accuracy summary, e.g. `Good accuracy`. */
  qualityLabel?: string | null;
  /** Honest Darija caveat for this model, when one applies. */
  darijaNote?: string | null;
}

/**
 * A model on the benchmark track: being evaluated (accuracy, speed,
 * Darija, licence) but not installable or selectable yet. Shown in the
 * catalog for transparency; there is deliberately no install action.
 */
export interface VoiceCandidateInfo {
  id: string;
  name: string;
  /** `stt` (speech-to-text) or `tts` (text-to-speech). */
  kind?: string | null;
  engine?: string | null;
  /** Language codes or names; Darija may arrive as `ary` or `darija`. */
  languages?: string[] | null;
  licence?: string | null;
  /** Why it is not installable yet / what is being validated. */
  statusNote?: string | null;
  installable?: boolean;
  /** Human size summary, e.g. `~600 MB`. */
  sizeLabel?: string | null;
}

export interface VoiceState {
  models: VoiceModelInfo[];
  selectedModel: string;
  language: VoiceLanguage;
  autoSend: boolean;
  backend: "native" | "python" | string;
  nativeAvailable: boolean;
  modelDir: string | null;
  downloading: string | null;
  configError: string | null;
  /** Benchmark-track models; absent on older backends. */
  candidates?: VoiceCandidateInfo[] | null;
}

export interface VoiceSettings {
  selectedModel: string;
  language: VoiceLanguage;
  autoSend: boolean;
}

export type VoiceLanguage = "auto" | "en" | "ar" | "fr";

export const VOICE_LANGUAGES: readonly { value: VoiceLanguage; label: string }[] = [
  { value: "auto", label: "Auto-detect" },
  { value: "en", label: "English (en)" },
  { value: "ar", label: "Arabic (ar)" },
  { value: "fr", label: "French (fr)" },
];

/** Shown wherever the language is chosen; Darija has no whisper code. */
export const DARIJA_LANGUAGE_NOTE =
  "Darija is transcribed as Arabic (ar); quality on Darija speech is unvalidated.";

// ---------------------------------------------------------------------------
// Model catalog browsing (pure; drives the Settings voice catalog)
// ---------------------------------------------------------------------------

/** Language filter chips in the voice model catalog. */
export type VoiceCatalogLanguageFilter = "all" | "en" | "fr" | "ar" | "darija";

export const VOICE_CATALOG_LANGUAGE_FILTERS: readonly {
  value: VoiceCatalogLanguageFilter;
  label: string;
}[] = [
  { value: "all", label: "All" },
  { value: "en", label: "English" },
  { value: "fr", label: "Français" },
  { value: "ar", label: "Arabic" },
  { value: "darija", label: "Darija" },
];

/**
 * Honest caveat shown under the Darija filter: the installable stock
 * Whisper models only reach Darija through Arabic and are weak on it.
 */
export const DARIJA_CATALOG_NOTE =
  "Stock Whisper models transcribe Darija as Arabic (ar) and are weak on " +
  "Darija speech — that quality is unvalidated. Dedicated Darija models " +
  "stay on the benchmark track below until they are measured.";

type CatalogLanguage = Exclude<VoiceCatalogLanguageFilter, "all">;

const CATALOG_LANGUAGE_LABELS: Record<CatalogLanguage, string> = {
  en: "English",
  fr: "Français",
  ar: "Arabic",
  darija: "Darija",
};

/** Extra search terms per language, so "french" finds a `fr` model. */
const CATALOG_LANGUAGE_SEARCH_TERMS: Record<CatalogLanguage, string> = {
  en: "english en",
  fr: "français francais french fr",
  ar: "arabic ar",
  darija: "darija moroccan ary",
};

/** Lowercase and strip diacritics, so "francais" matches "Français". */
function normalizeCatalogText(text: string): string {
  return text
    .toLowerCase()
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "");
}

/**
 * Canonical catalog languages for a payload `languages` list. Entries may
 * be codes (`en`, `fr`, `ar`, `ary`) or names (`English`, `Moroccan
 * Darija`); unrecognised entries are ignored here and shown as-is by
 * {@link formatVoiceLanguages}. `ary` (the ISO code for Moroccan Arabic)
 * is Darija, not generic Arabic — it is checked before the `ar` prefix.
 */
function catalogLanguages(
  languages: readonly string[] | null | undefined,
): Set<CatalogLanguage> {
  const found = new Set<CatalogLanguage>();
  if (!Array.isArray(languages)) return found;
  for (const entry of languages) {
    if (typeof entry !== "string") continue;
    const value = normalizeCatalogText(entry.trim());
    if (!value) continue;
    if (value === "ary" || value.includes("darija") || value.includes("moroccan")) {
      found.add("darija");
    } else if (value === "en" || value.startsWith("en-") || value.includes("english")) {
      found.add("en");
    } else if (
      value === "fr" ||
      value.startsWith("fr-") ||
      value.includes("francais") ||
      value.includes("french")
    ) {
      found.add("fr");
    } else if (value === "ar" || value.startsWith("ar-") || value.includes("arabic")) {
      found.add("ar");
    }
  }
  return found;
}

/**
 * Display label for a payload language entry: known codes/names become
 * `English` / `Français` / `Arabic` / `Darija`, anything else is shown
 * exactly as the backend sent it.
 */
export function voiceLanguageLabel(entry: string): string {
  const [language] = catalogLanguages([entry]);
  return language ? CATALOG_LANGUAGE_LABELS[language] : entry;
}

/**
 * `English · Français · Arabic` for a payload language list, de-duplicated,
 * or null when the payload carries no language metadata (older backends).
 */
export function formatVoiceLanguages(
  languages: readonly string[] | null | undefined,
): string | null {
  if (!Array.isArray(languages)) return null;
  const labels: string[] = [];
  for (const entry of languages) {
    if (typeof entry !== "string" || !entry.trim()) continue;
    const label = voiceLanguageLabel(entry.trim());
    if (!labels.includes(label)) labels.push(label);
  }
  return labels.length > 0 ? labels.join(" · ") : null;
}

/** Every whitespace-separated search token must appear in the haystack. */
function matchesCatalogQuery(query: string, parts: (string | null | undefined)[]): boolean {
  const tokens = normalizeCatalogText(query).split(/\s+/).filter(Boolean);
  if (tokens.length === 0) return true;
  const haystack = normalizeCatalogText(parts.filter(Boolean).join(" "));
  return tokens.every((token) => haystack.includes(token));
}

function languageSearchTerms(languages: readonly string[] | null | undefined): string {
  return [...catalogLanguages(languages)]
    .map((language) => CATALOG_LANGUAGE_SEARCH_TERMS[language])
    .join(" ");
}

/**
 * Whether an installable model belongs under a language chip. Darija
 * matches a model with a real Darija entry, or an Arabic model carrying
 * a `darijaNote` (stock Whisper reaches Darija only through Arabic).
 * A model with no language metadata at all (older backend) is never
 * hidden by the filter — unknown is not "unsupported".
 */
export function voiceModelMatchesLanguage(
  model: VoiceModelInfo,
  filter: VoiceCatalogLanguageFilter,
): boolean {
  if (filter === "all") return true;
  const languages = catalogLanguages(model.languages);
  if (
    languages.size === 0 &&
    (!Array.isArray(model.languages) || model.languages.length === 0)
  ) {
    return true;
  }
  if (filter === "darija") {
    return (
      languages.has("darija") ||
      (languages.has("ar") && Boolean(model.darijaNote?.trim()))
    );
  }
  return languages.has(filter);
}

/**
 * Whether a benchmark candidate belongs under a language chip. Unlike
 * installable models, candidates are a new payload field, so missing
 * language metadata only matches "All" rather than claiming support.
 */
export function voiceCandidateMatchesLanguage(
  candidate: VoiceCandidateInfo,
  filter: VoiceCatalogLanguageFilter,
): boolean {
  if (filter === "all") return true;
  return catalogLanguages(candidate.languages).has(filter);
}

/** Installable models matching the catalog search + language chip. */
export function filterVoiceModels(
  models: readonly VoiceModelInfo[],
  query: string,
  filter: VoiceCatalogLanguageFilter,
): VoiceModelInfo[] {
  return models.filter(
    (model) =>
      voiceModelMatchesLanguage(model, filter) &&
      matchesCatalogQuery(query, [
        model.id,
        model.name,
        model.engine,
        model.licence,
        model.speedLabel,
        model.qualityLabel,
        model.darijaNote,
        model.recommended ? "recommended" : null,
        formatVoiceLanguages(model.languages),
        languageSearchTerms(model.languages),
        Array.isArray(model.languages) ? model.languages.join(" ") : null,
      ]),
  );
}

/** Benchmark candidates matching the catalog search + language chip. */
export function filterVoiceCandidates(
  candidates: readonly VoiceCandidateInfo[] | null | undefined,
  query: string,
  filter: VoiceCatalogLanguageFilter,
): VoiceCandidateInfo[] {
  if (!Array.isArray(candidates)) return [];
  return candidates.filter(
    (candidate) =>
      voiceCandidateMatchesLanguage(candidate, filter) &&
      matchesCatalogQuery(query, [
        candidate.id,
        candidate.name,
        candidate.kind,
        candidate.engine,
        candidate.licence,
        candidate.statusNote,
        candidate.sizeLabel,
        formatVoiceLanguages(candidate.languages),
        languageSearchTerms(candidate.languages),
        Array.isArray(candidate.languages) ? candidate.languages.join(" ") : null,
      ]),
  );
}

export interface DictationStarted {
  session: number;
  /** `voice.autoSend` captured at start. */
  autoSend: boolean;
}

export type DictationEventKind =
  | "started"
  | "level"
  | "transcribing"
  | "transcript"
  | "no_speech"
  | "cancelled"
  | "error";

/** One `voice-dictation` event. Terminal kinds end the session. */
export interface DictationEvent {
  session: number;
  kind: DictationEventKind;
  level: number | null;
  text: string | null;
  message: string | null;
  autoSend: boolean;
}

export interface VoiceDownloadProgress {
  model: string;
  kind: "downloading" | "verifying" | "installed" | "cancelled" | "error";
  received: number | null;
  total: number | null;
  message: string | null;
}

export const DICTATION_EVENT = "voice-dictation";
export const VOICE_DOWNLOAD_EVENT = "voice-model-download";

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

async function voiceInvoke<T>(
  command: string,
  args?: Record<string, unknown>,
): Promise<T> {
  if (!voiceNativeAvailable()) {
    throw new VoiceError("unavailable", VOICE_DESKTOP_REQUIRED_MESSAGE);
  }
  try {
    return await invoke<T>(command, args);
  } catch (error) {
    throw parseVoiceError(error);
  }
}

/** Catalog + verified installed/selected state, language, auto-send. */
export function getVoiceState(): Promise<VoiceState> {
  return voiceInvoke<VoiceState>("voice_models");
}

/**
 * Explicitly download and install one model. Call only after the user
 * confirmed the size; progress arrives via {@link onVoiceDownloadProgress}.
 * Resolves with the refreshed state. Does not select the model.
 */
export function downloadVoiceModel(id: string): Promise<VoiceState> {
  return voiceInvoke<VoiceState>("voice_model_download", { id });
}

/** Stop the download in flight; resolves false when none was running. */
export function cancelVoiceModelDownload(): Promise<boolean> {
  return voiceInvoke<boolean>("voice_model_download_cancel");
}

/** Remove an installed model from disk; resolves with refreshed state. */
export function removeVoiceModel(id: string): Promise<VoiceState> {
  return voiceInvoke<VoiceState>("voice_model_remove", { id });
}

/** Use an installed, verified model for dictation (persisted). */
export function selectVoiceModel(id: string): Promise<VoiceState> {
  return voiceInvoke<VoiceState>("voice_model_select", { id });
}

/** Persist `voice.language`. Cancels any dictation in flight. */
export function setVoiceLanguage(language: VoiceLanguage): Promise<VoiceSettings> {
  return voiceInvoke<VoiceSettings>("voice_set_language", { language });
}

/** Persist `voice.autoSend`. Never flips a recording already in flight. */
export function setVoiceAutoSend(enabled: boolean): Promise<VoiceSettings> {
  return voiceInvoke<VoiceSettings>("voice_set_auto_send", { enabled });
}

/**
 * Begin recording. Rejects with kind `no_model` when no usable model is
 * installed (show {@link noModelNotification()}), `busy` when a session is
 * already active, `unavailable` in the browser preview. Session events
 * arrive via {@link onDictationEvent}.
 */
export function startDictation(): Promise<DictationStarted> {
  return voiceInvoke<DictationStarted>("voice_dictation_start");
}

/**
 * Stop capturing and transcribe what was heard. Pass the session id from
 * {@link startDictation}; a stale id resolves false and does nothing.
 */
export function finishDictation(session: number | null = null): Promise<boolean> {
  return voiceInvoke<boolean>("voice_dictation_finish", { session });
}

/**
 * Discard the recording or in-flight transcription. Cancel wins over
 * finish: the terminal event is `cancelled`, no transcript is delivered.
 */
export function cancelDictation(session: number | null = null): Promise<boolean> {
  return voiceInvoke<boolean>("voice_dictation_cancel", { session });
}

/**
 * Subscribe to dictation events. In the browser preview this resolves to a
 * no-op unlisten, so the composer can mount unconditionally.
 */
export async function onDictationEvent(
  handler: (event: DictationEvent) => void,
): Promise<UnlistenFn> {
  if (!voiceNativeAvailable()) return () => undefined;
  return listen<DictationEvent>(DICTATION_EVENT, (event) => handler(event.payload));
}

/** Subscribe to model-download progress (no-op in the browser preview). */
export async function onVoiceDownloadProgress(
  handler: (progress: VoiceDownloadProgress) => void,
): Promise<UnlistenFn> {
  if (!voiceNativeAvailable()) return () => undefined;
  return listen<VoiceDownloadProgress>(VOICE_DOWNLOAD_EVENT, (event) =>
    handler(event.payload),
  );
}

// ---------------------------------------------------------------------------
// Dictation state machine (pure; mirrors the TUI's toggle semantics)
// ---------------------------------------------------------------------------

export type DictationPhase = "idle" | "recording" | "transcribing";

export interface DictationState {
  phase: DictationPhase;
  /** Session whose events are accepted; stale events are dropped. */
  session: number | null;
  /** Latest input level, 0..1, for the meter. */
  level: number;
  autoSend: boolean;
}

export const INITIAL_DICTATION_STATE: DictationState = {
  phase: "idle",
  session: null,
  level: 0,
  autoSend: false,
};

/**
 * What a mic click (or the dictate shortcut) does now: start when idle,
 * finish (transcribe) while recording, cancel while transcribing.
 * Escape always cancels, in either active phase.
 */
export function dictationToggleAction(
  state: DictationState,
): "start" | "finish" | "cancel" {
  switch (state.phase) {
    case "recording":
      return "finish";
    case "transcribing":
      return "cancel";
    default:
      return "start";
  }
}

/** Fold a successful {@link startDictation} into the state. */
export function beginDictation(
  state: DictationState,
  started: DictationStarted,
): DictationState {
  return {
    ...state,
    phase: "recording",
    session: started.session,
    level: 0,
    autoSend: started.autoSend,
  };
}

export type DictationEffect =
  | { type: "none" }
  | { type: "transcript"; text: string; autoSend: boolean; session: number }
  | { type: "no_speech"; session: number }
  | { type: "cancelled"; session: number }
  | { type: "error"; message: string; session: number };

/**
 * Fold one backend event into the state. Events from any other session
 * (replaced, cancelled, already terminal) are ignored, so a late
 * transcript can never land in a prompt it was not dictated to. Terminal
 * events return to idle and surface exactly one effect.
 */
export function reduceDictationEvent(
  state: DictationState,
  event: DictationEvent,
): { state: DictationState; effect: DictationEffect } {
  if (state.session === null || event.session !== state.session) {
    return { state, effect: { type: "none" } };
  }
  const session = event.session;
  const idle: DictationState = { ...INITIAL_DICTATION_STATE, autoSend: state.autoSend };
  switch (event.kind) {
    case "started":
      return { state: { ...state, phase: "recording" }, effect: { type: "none" } };
    case "level":
      return {
        state: {
          ...state,
          level: Math.min(1, Math.max(0, event.level ?? 0)),
        },
        effect: { type: "none" },
      };
    case "transcribing":
      return {
        state: { ...state, phase: "transcribing", level: 0 },
        effect: { type: "none" },
      };
    case "transcript": {
      const text = (event.text ?? "").trim();
      if (text.length === 0) {
        return { state: idle, effect: { type: "no_speech", session } };
      }
      return {
        state: idle,
        effect: { type: "transcript", text, autoSend: event.autoSend, session },
      };
    }
    case "no_speech":
      return { state: idle, effect: { type: "no_speech", session } };
    case "cancelled":
      return { state: idle, effect: { type: "cancelled", session } };
    case "error":
      return {
        state: idle,
        effect: {
          type: "error",
          message: event.message ?? "Voice dictation failed.",
          session,
        },
      };
    default:
      return { state, effect: { type: "none" } };
  }
}

// ---------------------------------------------------------------------------
// Transcript delivery (pure)
// ---------------------------------------------------------------------------

/** Where a recording belongs: the draft and context it was spoken over. */
export interface DictationOrigin {
  draft: string;
  caret: number;
  /** Conversation/tab identity; a transcript never crosses contexts. */
  contextKey: string | null;
}

export function captureDictationOrigin(
  draft: string,
  caret: number,
  contextKey: string | null = null,
): DictationOrigin {
  return { draft, caret, contextKey };
}

/**
 * Why a finished transcript must be discarded, or null to deliver it.
 * Editing the draft (or switching conversation) while dictating means the
 * words no longer belong where they were spoken — same rule as the TUI.
 */
export function transcriptDiscardReason(
  origin: DictationOrigin,
  current: { draft: string; contextKey?: string | null },
): "draft_changed" | "context_changed" | null {
  if ((current.contextKey ?? null) !== origin.contextKey) return "context_changed";
  if (current.draft !== origin.draft) return "draft_changed";
  return null;
}

/**
 * Insert a transcript at the caret. A separating space goes in only when
 * the character before the caret is not whitespace, so dictated words
 * never glue onto typed ones (and never gain a double space).
 */
export function insertTranscript(
  draft: string,
  caret: number,
  transcript: string,
): { text: string; caret: number; inserted: boolean } {
  const text = transcript.trim();
  const at = Math.min(Math.max(0, caret), draft.length);
  if (text.length === 0) return { text: draft, caret: at, inserted: false };
  const attached = at > 0 && !/\s/.test(draft[at - 1]);
  const insertion = attached ? ` ${text}` : text;
  return {
    text: draft.slice(0, at) + insertion + draft.slice(at),
    caret: at + insertion.length,
    inserted: true,
  };
}

/** Human download size, e.g. `77.7 MB`, `148 MB`, `487.6 MB`. */
export function formatModelSize(bytes: number): string {
  if (bytes < 1_000_000) return `${Math.round(bytes / 1_000)} KB`;
  const mb = Math.round(bytes / 100_000) / 10;
  return `${Number.isInteger(mb) ? mb : mb.toFixed(1)} MB`;
}
