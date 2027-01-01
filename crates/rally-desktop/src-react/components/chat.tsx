/** Chat primitives: the centered hero, the transcript and the composer. */
import { Link, useNavigate } from "@tanstack/react-router";
import {
  memo,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ChangeEvent,
  type ClipboardEvent,
  type DragEvent,
  type FormEvent,
  type KeyboardEvent,
  type ReactNode,
  type SyntheticEvent,
} from "react";

import {
  activeProjectDirectory,
  api,
  getSession,
  getUsageLimits,
  listActiveSessions,
  listAgents,
  listChildSessions,
  listProjects,
  listCommands,
  listProviders,
  listSessionInbox,
  listSkills,
  mediaUrl,
  type AgentInfo,
  type FileSystemEntry,
  type MessageInfo,
  type MessagePartInfo,
  type ModelInfo,
  type ModelRef,
  type ProjectInfo,
  type ProviderInfo,
  type SessionInfo,
  type SkillInfo,
  type StoredFileAttachment,
} from "../lib/api";
import {
  attachmentToPromptFile,
  classifyAttachment,
  clipboardFiles,
  fileToAttachment,
  fileUriFor,
  formatAttachmentSize,
  isUnsupportedImageFile,
  MAX_ATTACHMENT_BYTES,
  pasteNeedsNativeImage,
  storedFileImageSrc,
  uriListAttachments,
  validateAttachment,
  type ComposerAttachment,
  type PromptFileInput,
} from "../lib/attachments";
import { shouldAttachPastedText } from "../lib/pastedText";
import {
  canRestoreThreadScroll,
  canSaveThreadScroll,
  readThreadScroll,
  resolveThreadScrollRestore,
  writeThreadScroll,
} from "../lib/threadScroll";
import { useActiveSession } from "../lib/activeSession";
import { copyText, readClipboardImageFile } from "../lib/clipboard";
import { safeDisplayText } from "../lib/displayEscape";
import { downloadTextFile } from "../lib/exportSession";
import {
  actionErrorMessage,
  isShareAbort,
  messageShareFilename,
  messageSharePayload,
  messageToMarkdown,
  validateEditedPrompt,
} from "../lib/messageActions";
import { sendPromptWithDelivery } from "../lib/steer";
import { forkSession } from "../lib/turns";
import {
  deriveTurnMetrics,
  formatTurnDuration,
  turnMetricsDetails,
  turnMetricsSummary,
  type TurnMetrics,
} from "../lib/turnMetrics";
import { BROWSER_REQUESTED_EVENT, isExplicitBrowserRequest } from "../lib/browserIntent";
import {
  mergeQueueRows,
  promptAttemptId,
  unconfirmedPending,
  type PromptAttempt,
} from "../lib/promptQueue";
import { pushPromptHistory, readPromptHistory } from "../lib/composer";
import { composerLayout } from "../lib/composerLayout";
import {
  cycleVariant,
  normalizeVariant,
  persistLastModel,
  persistVariant,
  readLastModel,
  readPersistedVariant,
  resolveVariant,
  variantForModelChange,
  variantIds,
  variantLabel,
  variantShortLabel,
  type ModelVariantChoice,
} from "../lib/modelVariants";
import {
  addContextChips,
  buildSelectionChip,
  cleanQuoteText,
  PENDING_CHIP_LIMIT,
  CONTEXT_CHIP_EVENT,
  drainPendingContextChips,
  formatChipsForPrompt,
  type ContextChip,
} from "../lib/contextChips";
import { splitQuoteBlocks } from "../lib/quoteBlocks";
import {
  addStashEntry,
  DRAFT_PRIVACY_NOTE,
  readDraft,
  readStash,
  removeStashEntry,
  stashPreview,
  writeDraft,
  writeStash,
  type StashEntry,
} from "../lib/draftStash";
import {
  insertMention,
  mentionToken,
  recentMentions,
  rememberMention,
  replaceToken,
  searchProjectFiles,
} from "../lib/mentions";
import {
  eventPayload,
  useDismiss,
  useRemote,
  useServerEvents,
  useServerReconnect,
} from "../lib/hooks";
import { fileUrl } from "../lib/files";
import { generatedImageRelativePath } from "../lib/imageGeneration";
import { resolveModelSelection } from "../lib/modelSelection";
import { getPrefs, getSubmitMode, usePrefs } from "../lib/prefs";
import {
  failoverLine,
  fetchProviderHealth,
  healthForModel,
  healthStateLabel,
  parseFailoverNotice,
  reasonLabel,
  retryLabel,
  type ProviderFailover,
  type ProviderHealth,
} from "../lib/providerHealth";
import { mergeSlashCommands, parseServerCommand } from "../lib/skillsPlugins";
import {
  clampMatchIndex,
  findRanges,
  stepMatchIndex,
} from "../lib/findInConversation";
import {
  isFreeModel,
  modelQuotaBadge,
  modelQuotaDetail,
  quotaBadgeVisible,
  parseUsageLimits,
  type ModelCostTier,
  type QuotaBadge,
  type UsageLimits,
} from "../lib/usage";
import {
  applyLiveFragmentEvent,
  childEventUpdate,
  childStatusLabel,
  deriveChildStatus,
  diffFiles,
  diffTotals,
  exitInfo,
  formatDuration,
  inputRows,
  isBackgroundAck,
  isSubagentTool,
  isToolActive,
  mergeLiveFragments,
  nestedInputSummary,
  nestedToolCalls,
  normalizeToolPart,
  parseSyntheticImage,
  parseSyntheticShell,
  parseSyntheticSubagent,
  planTurnBlocks,
  pruneLiveFragments,
  questionAnswers,
  statusLabel,
  subagentInput,
  isImageViewTool,
  summarizeToolGroup,
  subagentSpawn,
  toolDurationMs,
  toolOutputFiles,
  toolOutputText,
  toolSummary,
  viewedImageFiles,
  toolTodos,
  withProgressMetadata,
  type ChildStatus,
  type LiveFragmentOverlay,
  type NormalizedTool,
  type SyntheticImageResult,
  type SyntheticShellResult,
  type AssistantGroupEntry,
  type TurnBlock,
  type SyntheticState,
  type ToolStatus,
} from "../lib/toolpart";
import { Icon, type IconName } from "./icons";
import { providerDisplayName } from "../lib/format";
import { ProviderLogo } from "./ProviderLogo";
import { PromptQueue, type QueuedPrompt } from "./PromptQueue";
import { QuotaWaitBanner } from "./QuotaWaitBanner";
import {
  composerOwnsSession,
  parseRetryScheduled,
  waitEndedBy,
  type QuotaWait,
} from "../lib/quotaWait";
import { Suggestions, type Suggestion, type SuggestionSection } from "./Suggestions";
import {
  beginDictation,
  cancelDictation,
  captureDictationOrigin,
  dictationToggleAction,
  finishDictation,
  INITIAL_DICTATION_STATE,
  insertTranscript,
  isNoModelError,
  noModelNotification,
  onDictationEvent,
  parseVoiceError,
  reduceDictationEvent,
  startDictation,
  transcriptDiscardReason,
  voiceNativeAvailable,
  VOICE_DESKTOP_REQUIRED_MESSAGE,
  type DictationEvent,
  type DictationOrigin,
  type DictationState,
} from "../lib/voice";
import { BidiText, Markdown } from "./Markdown";
import {
  SelectionToolbar,
  SELECTION_INSERT_EVENT,
  type SelectionInsertDetail,
} from "./selectionToolbar";
import { showLocalToast } from "./Notifications";
import { QuoteChipCard } from "./quoteChip";

export function Hero({ projectName }: { projectName?: string } = {}) {
  return (
    <div className="group/draft-hero relative mx-auto w-full max-w-[var(--chat-content-max-width)] px-6 text-center">
      <h1 className="flex w-full flex-col items-center justify-center gap-2 text-center font-normal text-xl text-foreground tracking-tight sm:text-2xl">
        <span className="max-w-full">Where should we begin{projectName ? <> in <span className="font-medium">{projectName}</span></> : ""}?</span>
      </h1>

    </div>
  );
}

export interface SendPayload {
  text: string;
  /**
   * Client-generated prompt id (lib/promptQueue.ts): receivers that send
   * to an existing session must pass it as the prompt `id` so a retry of
   * the same draft reconciles on the server instead of queueing a
   * duplicate. Receivers creating a fresh session per attempt must NOT
   * reuse it across sessions (the server conflicts an id admitted to a
   * different session).
   */
  promptId: string;
  /**
   * The picked model, with `variant` set when a non-Default reasoning
   * effort is chosen (lib/modelVariants.ts). Receivers must apply it
   * (create / setSessionModel) before prompting and surface a rejection
   * with the draft kept — never downgrade the variant silently.
   */
  model: ModelRef | null;
  files: PromptFileInput[];
  agents: PromptAgentInput[];
  skills: PromptSkillInput[];
  /**
   * Set when the draft invokes a known server slash command (`/name args`):
   * the receiver executes it via `POST /api/session/{id}/command` with
   * `text` as arguments instead of sending a prompt. `text` above stays
   * the full draft (title/history/pending display).
   */
  command?: { name: string; text: string };
}

/** A picked `@agent`, with the mention's offsets in the sent text. */
export interface PromptAgentInput {
  name: string;
  mention: { start: number; end: number; text: string };
}

/** A picked `@skill`/`$skill`, with the mention's offsets in the sent text. */
export interface PromptSkillInput {
  id: string;
  mention: { start: number; end: number; text: string };
}

type Trigger = "/" | "@" | "$";

interface DraftToken {
  trigger: Trigger;
  /** Index of the trigger character. */
  start: number;
  /** End of the word, so acceptance replaces the whole token. */
  end: number;
  /** Text between the trigger and the caret, used for filtering. */
  query: string;
}

/** The `/ @ $` token around the caret, if the caret sits inside one. */
function tokenAt(value: string, caret: number): DraftToken | null {
  const at = Math.min(Math.max(caret, 0), value.length);
  let start = at;
  while (start > 0 && !/\s/.test(value[start - 1] ?? "")) start -= 1;
  const trigger = value[start];
  if (trigger !== "/" && trigger !== "@" && trigger !== "$") return null;
  let end = at;
  while (end < value.length && !/\s/.test(value[end] ?? "")) end += 1;
  return { trigger, start, end, query: value.slice(start + 1, at) };
}

/** Remove one occurrence of `token` (plus one adjoining space) from text. */
function removeTokenText(value: string, token: string): { text: string; removedAt: number } {
  const index = value.indexOf(token);
  if (index < 0) return { text: value, removedAt: -1 };
  let start = index;
  let end = index + token.length;
  if (value[end] === " ") end += 1;
  else if (start > 0 && value[start - 1] === " ") start -= 1;
  return { text: value.slice(0, start) + value.slice(end), removedAt: start };
}

/** Substring first, then subsequence; null means "no match". */
function matchScore(query: string, candidate: string): number | null {
  const needle = query.toLowerCase();
  if (needle.length === 0) return 0;
  const haystack = candidate.toLowerCase();
  const index = haystack.indexOf(needle);
  if (index === 0) return 3;
  if (index > 0) return 2;
  let at = 0;
  for (const char of haystack) {
    if (char === needle[at]) at += 1;
    if (at === needle.length) return 1;
  }
  return null;
}

function filterSuggestions(items: Suggestion[], query: string): Suggestion[] {
  const scored: Array<{ item: Suggestion; score: number; order: number }> = [];
  items.forEach((item, order) => {
    const score = matchScore(query, `${item.label} ${item.hint ?? ""}`);
    if (score !== null) scored.push({ item, score, order });
  });
  scored.sort((a, b) => b.score - a.score || a.order - b.order);
  return scored.map((entry) => entry.item);
}

// ---------------------------------------------------------------------------
// Model picker
// ---------------------------------------------------------------------------

interface ModelOption {
  id: string;
  name: string;
  providerID: string;
  /** Declared input kinds (`text`, `image`, `pdf`, …); undefined = unknown. */
  capabilitiesInput?: string[];
  /** Provider-side model id when it differs from the catalog id. */
  modelID?: string;
  /** Cost tiers from the catalog row, when the server sent them. */
  cost?: ModelCostTier[];
  /** Free by the evidence rule in lib/usage.ts (zero cost / `free` token). */
  free?: boolean;
  /** Catalog reasoning-effort variants in catalog order, when offered. */
  variants?: { id: string }[];
}

/** Virtual group id for the cross-provider Free group. */
const FREE_GROUP_ID = "__free";

interface ModelGroup {
  /** Provider id; "" is the Default group. */
  id: string;
  name: string;
  models: ModelOption[];
}

function toModelOption(model: ModelInfo): ModelOption {
  const cost = Array.isArray(model.cost) ? (model.cost as ModelCostTier[]) : undefined;
  return {
    id: model.id,
    name: model.name ?? model.id,
    providerID: model.providerID ?? "",
    capabilitiesInput: model.capabilities?.input,
    modelID: model.modelID,
    variants: model.variants,
    cost,
    free: isFreeModel({
      id: model.id,
      modelID: model.modelID,
      providerID: model.providerID,
      name: model.name,
      cost,
    }),
  };
}

/**
 * Group models by provider, Default first. The Default group always leads
 * with the "Default model" row so clearing the choice stays one click away.
 * Free models (lib/usage.ts `isFreeModel`) also get their own labelled
 * cross-provider "Free" group right after Default — they still appear
 * under their provider, so nothing is hidden, but the free route is one
 * glance away before a send dies on a free-tier limit.
 */
function buildModelGroups(models: ModelInfo[], providers: ProviderInfo[]): ModelGroup[] {
  const providerName = (id: string): string =>
    providers.find((provider) => provider.id === id)?.name ?? id;
  const options = models.map(toModelOption);
  const groups: ModelGroup[] = [
    {
      id: "",
      name: "Default",
      models: [
        { id: "", name: "Default model", providerID: "" },
        ...options.filter((option) => !option.providerID),
      ],
    },
  ];
  const free = options.filter((option) => option.free);
  if (free.length > 0) {
    groups.push({ id: FREE_GROUP_ID, name: "Free", models: free });
  }
  const byProvider = new Map<string, ModelOption[]>();
  for (const option of options) {
    if (!option.providerID) continue;
    const entries = byProvider.get(option.providerID) ?? [];
    entries.push(option);
    byProvider.set(option.providerID, entries);
  }
  for (const [id, entries] of byProvider) {
    groups.push({ id, name: providerName(id), models: entries });
  }
  return groups;
}

/** Visible chip only for warning/danger quota; free/ok is tooltip detail. */
function QuotaBadgeChip({ badge }: { badge: QuotaBadge }) {
  const tones = {
    free: "border-success/40 text-success",
    ok: "border-border/60 text-muted",
    warning: "border-warning/40 text-warning",
    danger: "border-danger/40 text-danger",
  } as const;
  return (
    <span
      dir="ltr"
      title={badge.title}
      className={`bidi-isolate shrink-0 rounded border px-1 py-px text-3xs ${tones[badge.tone]}`}
    >
      {badge.label}
    </span>
  );
}

interface CommandEntry {
  name: string;
  hint: string;
  icon: IconName;
  /** Server command (`GET /api/command`): accepting inserts `/name `; sending executes it. */
  server?: boolean;
}

const COMMANDS: readonly CommandEntry[] = [
  { name: "new", hint: "New thread", icon: "plus" },
  { name: "settings", hint: "Open settings", icon: "settings" },
  { name: "skills", hint: "Manage skills in Settings", icon: "spark" },
  { name: "plugins", hint: "Manage plugins in Settings", icon: "plug" },
  { name: "model", hint: "Choose a model", icon: "cube" },
  { name: "effort", hint: "Cycle reasoning effort", icon: "bolt" },
  { name: "terminal", hint: "Open terminal (Ctrl+J switches chat/terminal)", icon: "terminal" },
  { name: "clear", hint: "Clear the draft", icon: "x" },
  { name: "help", hint: "Show commands", icon: "info" },
];

interface SuggestionSet {
  title: string;
  items: Suggestion[];
  /** Grouped rendering (the `@` menu); `items` stays the flat keyboard list. */
  sections?: SuggestionSection[];
  /** Muted line under the list: counts, hints, or why the list is empty. */
  status?: string;
  loading: boolean;
}

/** Inline dictation feedback shown under the draft (aria-live). */
interface DictationNotice {
  tone: "info" | "error";
  message: string;
  actionLabel?: string;
  actionPath?: string;
}

/** Draft snapshot a recording belongs to, selection included. */
interface DictationOriginSnapshot {
  origin: DictationOrigin;
  selectionStart: number;
  selectionEnd: number;
}

/** `m:ss` for the listening timer. */
function formatDictationElapsed(ms: number): string {
  const seconds = Math.floor(ms / 1000);
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

export interface ComposerProps {
  /**
   * Send the payload. Return/resolve `false` (or throw) when the send
   * failed: the composer then keeps the draft and attachments. Returning
   * nothing counts as success (previews).
   */
  onSend: (payload: SendPayload) => boolean | void | Promise<boolean | void>;
  models?: ModelInfo[];
  disabled?: boolean;
  autoFocus?: boolean;
  /**
   * Show the dictation mic. Voice is enabled by default in every
   * composer; pass false only for inert previews (e.g. behind Settings).
   */
  voiceEnabled?: boolean;
  /**
   * Identity of the conversation this composer writes to (session id, or
   * a stable home key). A transcript never crosses contexts: changing it
   * cancels dictation in flight.
   */
  contextKey?: string;
  /** Working directory of the open project, used to scope `@` file search. */
  directory?: string;
  /** A turn is running: the send button becomes a stop button. */
  busy?: boolean;
  onStop?: () => void | Promise<void>;
  /** Prompts waiting in the server inbox, shown above the draft. */
  queued?: QueuedPrompt[];
  onCancelQueued?: (id: string) => void;
  /**
   * Ids of prompts already delivered into the transcript. A pending
   * follow-up delivered before the inbox ever listed it (steered into
   * the running turn, drained after it failed) is confirmed by this,
   * so it never lingers as a duplicate queued row.
   */
  deliveredPromptIds?: ReadonlySet<string>;
  /**
   * False when this composer is mounted but not usable — inert under the
   * Settings modal, or an unfocused tile. Window listeners (quote /
   * selection insert, context-chip drain, menu dismissal) must not claim
   * events meant for the visible UI: `inert` blocks focus and clicks,
   * not window listeners.
   */
  interactive?: boolean;
}

export function Composer({
  onSend,
  models = [],
  disabled = false,
  autoFocus = false,
  voiceEnabled = true,
  contextKey,
  directory,
  busy = false,
  onStop,
  queued = [],
  onCancelQueued,
  deliveredPromptIds,
  interactive = true,
}: ComposerProps) {
  const navigate = useNavigate();
  // State stays local so typing never re-renders the transcript or sidebar.
  // Restore this thread's persisted draft (see lib/draftStash.ts).
  const [text, setText] = useState(() => (contextKey ? readDraft(contextKey) : ""));
  const [caret, setCaret] = useState(0);
  // Reasoning effort: a catalog variant id, or null = Default. The offered
  // ids come from the selected model (lib/modelVariants.ts), never a
  // hard-coded ladder — DeepSeek offers low/high/max, with no medium.
  const [variant, setVariant] = useState<ModelVariantChoice>(null);
  const [modelId, setModelId] = useState("");
  const [modelProviderId, setModelProviderId] = useState("");
  // The open thread's model, published by the route bridge (undefined on the
  // home composer). Adopt it whenever the session or its model changes, so
  // the trigger names the model that will actually answer instead of always
  // saying "Default model". A manual pick survives re-renders and session
  // refreshes because the effect only re-runs when those values change.
  const activeSession = useActiveSession();
  const sessionId = activeSession?.id;
  const sessionModelId = activeSession?.model?.id ?? "";
  const sessionModelProviderId = activeSession?.model?.providerID ?? "";
  const sessionModelVariant = activeSession?.model?.variant ?? null;
  // A manual pick wins over a late-arriving session value (the sessions list
  // can load after the composer mounts); switching threads resets it.
  const modelTouchedRef = useRef(false);
  const modelSessionRef = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (modelSessionRef.current !== sessionId) {
      modelSessionRef.current = sessionId;
      modelTouchedRef.current = false;
    }
    if (modelTouchedRef.current) return;
    // No session model (home composer): fall back to the Settings default
    // model preference. It persists provider+model together and resolves
    // as that pair — ids are not unique across providers, so a bare-id
    // first match could route a local preset to a same-named cloud model.
    // A legacy bare id that is ambiguous is refused (null) and the last
    // picked model (also a pair) is used instead of guessing.
    const lastModel = sessionModelId ? null : readLastModel();
    const prefs = getPrefs();
    const defaultSelection =
      !sessionModelId && prefs.defaultModel
        ? resolveModelSelection(models, prefs.defaultModel, prefs.defaultModelProvider)
        : null;
    const fallbackId =
      sessionModelId || defaultSelection?.modelId || lastModel?.id || "";
    const fallbackProviderId =
      sessionModelProviderId ||
      defaultSelection?.providerId ||
      (fallbackId === lastModel?.id ? lastModel.providerID : "") ||
      "";
    if (sessionModelId && sessionModelProviderId) {
      persistLastModel(sessionModelProviderId, sessionModelId);
    }
    setModelId(fallbackId);
    setModelProviderId(fallbackProviderId);
    if (sessionModelId) {
      // The session's own variant is the truth for this thread (a missing
      // or "default" variant is Default), even before the catalog loads.
      setVariant(normalizeVariant(sessionModelVariant));
    } else if (fallbackId) {
      // Home composer: restore this model's remembered effort, validated
      // against the catalog once it is known (a stale id resets to
      // Default; it is never mapped to a near effort or sent as-is).
      const catalogEntry = models.find(
        (model) =>
          model.id === fallbackId &&
          (!fallbackProviderId || model.providerID === fallbackProviderId),
      );
      const persisted = readPersistedVariant(
        fallbackProviderId,
        fallbackId,
        catalogEntry ? catalogEntry.variants : undefined,
      );
      setVariant((current) =>
        persisted.present
          ? persisted.variant
          : catalogEntry
            ? resolveVariant(current, catalogEntry.variants)
            : current,
      );
    } else {
      setVariant(null);
    }
  }, [sessionId, sessionModelId, sessionModelProviderId, sessionModelVariant, models]);
  const [modelOpen, setModelOpen] = useState(false);
  const [providerHealth, setProviderHealth] = useState<ProviderHealth | null>(null);
  const [healthOpen, setHealthOpen] = useState(false);
  const [healthNow, setHealthNow] = useState(() => Date.now());
  // Poll while mounted so a failover during this session lights the chip
  // without a remount; the tick keeps the countdown honest.
  useEffect(() => {
    let cancelled = false;
    const load = () => {
      fetchProviderHealth()
        .then((health) => {
          if (!cancelled) setProviderHealth(health);
        })
        .catch(() => {
          if (!cancelled) setProviderHealth(null);
        });
      setHealthNow(Date.now());
    };
    load();
    const timer = window.setInterval(load, 15_000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [sessionId]);
  // Queued-until-reset wait (`session.retry.scheduled`): the backend sleeps
  // until the provider-declared reset, then auto-continues. Narrate it with
  // a live countdown instead of a silent busy spinner; it ends when the
  // turn resumes/finishes/is interrupted, or goes stale past its reset.
  // Tick the health chip's countdown every second while a cooldown is
  // pending (the 15s poll alone would leave the seconds label stale).
  useEffect(() => {
    if (!providerHealth?.nextChangeAt || providerHealth.nextChangeAt <= Date.now()) return;
    const timer = window.setInterval(() => setHealthNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [providerHealth?.nextChangeAt]);
  const [quotaWait, setQuotaWait] = useState<QuotaWait | null>(null);
  const [dismissedLimitAt, setDismissedLimitAt] = useState<number | null>(null);
  useEffect(() => {
    setQuotaWait(null);
    setDismissedLimitAt(null);
  }, [sessionId]);
  useServerEvents((event) => {
    if (!sessionId) return;
    const payload = eventPayload(event);
    if (payload.sessionID !== sessionId) return;
    if (event.type === "session.retry.scheduled") {
      const wait = parseRetryScheduled(payload);
      if (wait) setQuotaWait(wait);
    } else if (waitEndedBy(event.type)) {
      setQuotaWait(null);
    }
  });
  // Busy dropping means the turn ended some way the end events did not
  // cover (or arrived before this composer subscribed): the wait is over.
  useEffect(() => {
    if (!busy) setQuotaWait(null);
  }, [busy]);
  useEffect(() => {
    if (!quotaWait) return;
    const stale = window.setTimeout(
      () => setQuotaWait((current) => (current?.at === quotaWait.at ? null : current)),
      Math.max(0, quotaWait.at - Date.now()) + 120_000,
    );
    return () => window.clearTimeout(stale);
  }, [quotaWait]);
  const [effortOpen, setEffortOpen] = useState(false);
  const [effortIndex, setEffortIndex] = useState(0);
  // Density follows the composer's measured width (sidebar + right panel
  // can leave ~320px at a 1160px window), never the viewport alone.
  const composerRootRef = useRef<HTMLDivElement>(null);
  const [composerWidth, setComposerWidth] = useState(672);
  useEffect(() => {
    const node = composerRootRef.current;
    if (!node) return;
    const observer = new ResizeObserver((entries) => {
      const width = entries[0]?.contentRect.width;
      if (width) setComposerWidth(width);
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, []);
  const layout = composerLayout(composerWidth);
  const [modelSearch, setModelSearch] = useState("");
  const [activeProviderId, setActiveProviderId] = useState("");
  const [activeModelIndex, setActiveModelIndex] = useState(0);
  const [sending, setSending] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);
  const [dismissed, setDismissed] = useState(false);
  const [history, setHistory] = useState<string[]>(readPromptHistory);
  const [historyIndex, setHistoryIndex] = useState<number | null>(null);
  const [historyDraft, setHistoryDraft] = useState("");
  // Attachments (pasted / dropped / picked / `@`-mentioned files) plus the
  // agents and skills picked from the `@`/`$` menus. Their tokens live in
  // the draft text; at send time the offsets are re-found in the final
  // text, so editing a token away simply drops that entry.
  const [attachments, setAttachments] = useState<ComposerAttachment[]>([]);
  // Context chips (picked browser element / terminal excerpt): removable
  // rows above the draft, folded into the prompt text at send time.
  const [contextChips, setContextChips] = useState<ContextChip[]>([]);
  const contextChipsRef = useRef(contextChips);
  contextChipsRef.current = contextChips;
  // Prompt stash (park/recall), persisted alongside per-thread drafts.
  const [stash, setStash] = useState<StashEntry[]>(readStash);
  const [stashOpen, setStashOpen] = useState(false);
  const [plusOpen, setPlusOpen] = useState(false);
  const [plusIndex, setPlusIndex] = useState(0);
  const [pickedAgents, setPickedAgents] = useState<Array<{ name: string; token: string }>>([]);
  const [pickedSkills, setPickedSkills] = useState<Array<{ id: string; token: string }>>([]);
  /** Inline composer error: rejected attachments, failed sends. */
  const [composerError, setComposerError] = useState<string | null>(null);
  // Follow-ups sent while a turn runs: shown immediately as pending rows
  // until the server inbox (or the transcript, once delivered) confirms
  // them by prompt id, so a short queued message never visually vanishes
  // between send and inbox refresh — and never shows twice. Matching by
  // text count duplicated/hid rows when identical texts drained.
  const [pendingQueued, setPendingQueued] = useState<QueuedPrompt[]>([]);
  // Synchronous send guard: the `sending` state only blocks a second
  // submit after a re-render, so Enter+click (or key repeat) in the same
  // tick could send the same draft twice as two queued rows.
  const sendingRef = useRef(false);
  // Idempotency id of the last unconfirmed attempt: retrying the kept
  // draft after a failed/lost send reuses it and reconciles server-side.
  const promptAttemptRef = useRef<PromptAttempt | null>(null);
  const [queueNotice, setQueueNotice] = useState<string | null>(null);
  // Attachment names per queued id, enriched from the inbox payload (the
  // route only passes id+text down; payload.files carries the names).
  const [queuedFiles, setQueuedFiles] = useState<Record<string, string[]>>({});
  const queuedFilesTriedRef = useRef(new Set<string>());
  // Bumped to re-run the enrichment effect after a failed/incomplete fetch,
  // since its other dependencies are intentionally stable (see below).
  const [queuedFilesRetryNonce, setQueuedFilesRetryNonce] = useState(0);
  const queuedFilesRetryRef = useRef({ key: "", attempts: 0 });
  const [dragActive, setDragActive] = useState(false);
  const dragDepthRef = useRef(0);
  const attachmentSeqRef = useRef(0);
  const pastedTextSeqRef = useRef(0);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const areaRef = useRef<HTMLTextAreaElement>(null);
  const formRef = useRef<HTMLFormElement>(null);
  const modelTriggerRef = useRef<HTMLButtonElement>(null);
  const modelPickerRef = useRef<HTMLDivElement>(null);
  const modelSearchRef = useRef<HTMLInputElement>(null);
  const modelListRef = useRef<HTMLDivElement>(null);

  // Dictation (desktop shell only; the browser preview says so honestly).
  // The ref mirrors the state so the event subscription, mounted once,
  // always reduces against the current session.
  const voiceNative = voiceNativeAvailable();
  const [dictation, setDictationState] = useState<DictationState>(INITIAL_DICTATION_STATE);
  const dictationRef = useRef<DictationState>(INITIAL_DICTATION_STATE);
  const setDictation = useCallback((next: DictationState) => {
    dictationRef.current = next;
    setDictationState(next);
  }, []);
  const [dictationNotice, setDictationNotice] = useState<DictationNotice | null>(null);
  const [dictationStarting, setDictationStarting] = useState(false);
  const [dictationElapsedMs, setDictationElapsedMs] = useState(0);
  const dictationOriginRef = useRef<DictationOriginSnapshot | null>(null);
  const dictationStartingRef = useRef(false);
  const dictationCancelStartRef = useRef(false);
  const dictationStartedAtRef = useRef<number | null>(null);
  // Events that arrive while `startDictation` is still in flight (the
  // backend pump starts before the command resolves) are replayed once
  // the session id is known, instead of being dropped as stale.
  const dictationBufferedEventsRef = useRef<DictationEvent[]>([]);
  const composerMountedRef = useRef(true);
  const textRef = useRef(text);
  textRef.current = text;
  const caretRef = useRef(caret);
  caretRef.current = caret;
  const attachmentsRef = useRef(attachments);
  attachmentsRef.current = attachments;
  /** Serializes attachment batches so rapid pastes cannot overwrite. */
  const addFilesQueueRef = useRef<Promise<void>>(Promise.resolve());
  const contextKeyRef = useRef(contextKey);
  contextKeyRef.current = contextKey;
  const submitRef = useRef<(valueOverride?: string) => Promise<void>>(async () => undefined);
  const placeCaretRef = useRef<(position: number) => void>(() => undefined);

  // The token under the caret decides both the catalog to load and the menu.
  // `@` uses its own parser (word boundaries, quoted paths); `/` and `$` keep
  // the simple word scan.
  const mention = mentionToken(text, caret);
  const token = mention ? null : tokenAt(text, caret);
  const tokenKey = mention ? `@:${mention.query}` : token ? `${token.trigger}:${token.query}` : "";
  const mentionActive = mention !== null;
  const skillActive = mentionActive || token?.trigger === "$";
  const filesActive = mentionActive && mention.query.length >= 1;

  // The search directory resolves once per project: the session's directory
  // when the route knows it, else the active project's. The server resolves
  // `location[directory]`, so searching without one would scan its own cwd
  // and return unrelated files.
  const [projectDirectory, setProjectDirectory] = useState<string | undefined>(directory);
  useEffect(() => {
    if (directory) {
      setProjectDirectory(directory);
      return;
    }
    let cancelled = false;
    void Promise.resolve(activeProjectDirectory()).then((resolved) => {
      if (!cancelled) setProjectDirectory(resolved);
    });
    return () => {
      cancelled = true;
    };
  }, [directory]);

  // Debounce the file query so typing does not fire one request per keystroke.
  const [fileQuery, setFileQuery] = useState("");
  useEffect(() => {
    if (!mentionActive) {
      setFileQuery("");
      return;
    }
    const query = mention?.query ?? "";
    const timer = window.setTimeout(() => setFileQuery(query), 120);
    return () => window.clearTimeout(timer);
  }, [mentionActive, mention?.query]);

  // Catalogs load lazily, once, when their trigger is typed; never polled.
  const { data: agents, loading: agentsLoading } = useRemote<AgentInfo[]>(
    () => (mentionActive ? listAgents() : Promise.resolve([])),
    [],
    [mentionActive],
  );
  const { data: skills, loading: skillsLoading } = useRemote<SkillInfo[]>(
    () => (skillActive ? listSkills() : Promise.resolve([])),
    [],
    [skillActive],
  );
  // Server slash commands (config/plugin provided) join the local GUI
  // commands in the `/` menu; local names win a clash (lib/skillsPlugins).
  const slashActive = token?.trigger === "/";
  const { data: serverCommands, loading: serverCommandsLoading } = useRemote(
    () => (slashActive ? listCommands() : Promise.resolve([])),
    [],
    [slashActive],
  );
  // Names of server commands seen in the `/` menu, retained after the menu
  // closes (the catalog above resets when inactive) so sending `/name args`
  // can execute it on the session instead of sending it as prompt text.
  // Local GUI commands are excluded: they always win a name clash.
  const [serverCommandNames, setServerCommandNames] = useState<ReadonlySet<string>>(
    new Set(),
  );
  useEffect(() => {
    if (!slashActive || serverCommandsLoading) return;
    const local = new Set(COMMANDS.map((command) => command.name.toLowerCase()));
    setServerCommandNames(
      new Set(
        serverCommands
          .map((command) => command.name.replace(/^\//, "").trim())
          .filter((name) => name && !local.has(name.toLowerCase())),
      ),
    );
  }, [slashActive, serverCommandsLoading, serverCommands]);
  const { data: projects, loading: projectsLoading } = useRemote<ProjectInfo[]>(
    () => (mentionActive ? listProjects() : Promise.resolve([])),
    [],
    [mentionActive],
  );
  const { data: files, loading: filesLoading } = useRemote<FileSystemEntry[]>(
    () =>
      filesActive && projectDirectory
        ? searchProjectFiles(projectDirectory, fileQuery)
        : Promise.resolve([]),
    [],
    [filesActive, projectDirectory, fileQuery],
  );
  // Provider names are only needed while the picker is open.
  const { data: providers } = useRemote<ProviderInfo[]>(
    () => (modelOpen ? listProviders() : Promise.resolve([])),
    [],
    [modelOpen],
  );
  // Provider-reported usage limits (Go meters / workspace budgets), fetched
  // on mount for the usage banner and refreshed when the picker opens. The
  // server answers null when no provider reports limits; free models then
  // say "Free · limit unknown" in the tooltip only (see lib/usage.ts).
  const [usageLimits, setUsageLimits] = useState<UsageLimits | null>(null);
  const [dismissedUsageBanner, setDismissedUsageBanner] = useState<string | null>(null);
  useEffect(() => {
    let cancelled = false;
    const refresh = () => {
      void getUsageLimits()
        .then((raw) => {
          if (!cancelled) setUsageLimits(parseUsageLimits(raw));
        })
        .catch(() => undefined);
    };
    refresh();
    const timer = window.setInterval(refresh, 60_000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [modelOpen]);

  // Confirm pending rows by prompt id once the inbox lists them or the
  // transcript shows them delivered; a pending row neither confirms
  // expires instead of lingering as a duplicate.
  useEffect(() => {
    if (pendingQueued.length === 0) return;
    setPendingQueued((current) => {
      const next = unconfirmedPending(current, queued, deliveredPromptIds);
      // Identity-stable when nothing confirmed: `queued` is rebuilt by
      // the route every render, and a fresh array here would loop.
      return next.length === current.length ? current : next;
    });
    const timers = pendingQueued.map((pending) =>
      window.setTimeout(
        () =>
          setPendingQueued((current) => current.filter((item) => item.id !== pending.id)),
        10_000,
      ),
    );
    return () => timers.forEach((timer) => window.clearTimeout(timer));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [queued, deliveredPromptIds]);

  // Enrich queued rows with attachment names from the inbox payload.
  //
  // The dependency is the joined ids, not the `queued` array: the route
  // rebuilds that array (and its objects) on every render, so depending on
  // its identity ran this effect's cleanup — cancelling the in-flight
  // fetch — on every render, and the chip never appeared. Ids are only
  // marked tried once a fetch succeeds and actually returns that row, so a
  // cancelled/failed fetch (or a row the inbox does not list yet) is
  // retried instead of being blocked forever.
  const queuedUnknownIdsKey = queued
    .filter((item) => item.files === undefined)
    .map((item) => item.id)
    .join("\u0000");
  useEffect(() => {
    if (!contextKey || contextKey === "home" || queuedUnknownIdsKey === "") return;
    const unknown = queued.filter(
      (item) => item.files === undefined && !queuedFilesTriedRef.current.has(item.id),
    );
    if (unknown.length === 0) return;
    const retryKey = `${contextKey}\u0000${queuedUnknownIdsKey}`;
    if (queuedFilesRetryRef.current.key !== retryKey) {
      queuedFilesRetryRef.current = { key: retryKey, attempts: 0 };
    }
    let cancelled = false;
    let retryTimer: number | undefined;
    const scheduleRetry = () => {
      if (cancelled) return;
      const retry = queuedFilesRetryRef.current;
      if (retry.key !== retryKey || retry.attempts >= 5) return;
      const delay = Math.min(500 * 2 ** retry.attempts, 4_000);
      retry.attempts += 1;
      retryTimer = window.setTimeout(() => {
        if (!cancelled) setQueuedFilesRetryNonce((nonce) => nonce + 1);
      }, delay);
    };
    void listSessionInbox(contextKey)
      .then((items) => {
        if (cancelled) return;
        const present = new Set(items.map((item) => item.id));
        for (const item of unknown) {
          if (present.has(item.id)) queuedFilesTriedRef.current.add(item.id);
        }
        const found: Record<string, string[]> = {};
        for (const item of items) {
          const files = (item.payload as { files?: unknown } | undefined)?.files;
          if (!Array.isArray(files)) continue;
          const names = files.flatMap((file) => {
            if (file === null || typeof file !== "object") return [];
            const record = file as Record<string, unknown>;
            const name =
              typeof record.name === "string"
                ? record.name
                : typeof record.uri === "string"
                  ? record.uri
                  : null;
            return name ? [name] : [];
          });
          if (names.length > 0) found[item.id] = names;
        }
        if (Object.keys(found).length > 0) {
          setQueuedFiles((current) => ({ ...current, ...found }));
        }
        // Rows the inbox did not return yet stay untried; retry for them.
        if (unknown.some((item) => !present.has(item.id))) {
          scheduleRetry();
        } else if (queuedFilesRetryRef.current.key === retryKey) {
          queuedFilesRetryRef.current.attempts = 0;
        }
      })
      .catch(() => {
        // Nothing was marked tried, so the retry re-fetches the same ids.
        scheduleRetry();
      });
    return () => {
      cancelled = true;
      if (retryTimer !== undefined) window.clearTimeout(retryTimer);
    };
    // `queued` is read through `queuedUnknownIdsKey`: its identity changes
    // every render, but the ids (all this effect needs) do not.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [contextKey, queuedUnknownIdsKey, queuedFilesRetryNonce]);

  const queueItems: QueuedPrompt[] = mergeQueueRows(
    queued.map((item) => ({
      ...item,
      files: item.files ?? queuedFiles[item.id],
    })),
    pendingQueued,
    deliveredPromptIds,
  );

  // No server API edits a queued prompt in place: load its text back into
  // the composer (below any existing draft, so nothing typed is lost) and
  // cancel the queued row. Queued attachments cannot carry over; say so.
  const editQueued = (item: QueuedPrompt) => {
    if (item.text === undefined) return;
    const draft = textRef.current;
    const next = draft.trim().length > 0 ? `${draft.replace(/\s+$/, "")}\n\n${item.text}` : item.text;
    setText(next);
    setCaret(next.length);
    setDismissed(true);
    setQueueNotice(
      item.files && item.files.length > 0
        ? "Queued prompt loaded for editing — its attachments were not carried over. Re-attach them before sending."
        : "Queued prompt loaded for editing. Send it when ready.",
    );
    onCancelQueued?.(item.id);
    placeCaretRef.current(next.length);
  };

  const modelGroups = buildModelGroups(models, providers);
  const providerCount = modelGroups.filter(
    (group) => group.id !== "" && group.id !== FREE_GROUP_ID,
  ).length;
  const selectedModelOption = modelGroups
    .flatMap((group) => group.models)
    .find(
      (option) =>
        option.id === modelId &&
        (modelProviderId === "" || option.providerID === modelProviderId),
    );
  const selectedQuotaBadge = modelQuotaBadge(
    selectedModelOption ?? {
      id: modelId,
      name: modelId,
      providerID: modelProviderId,
    },
    usageLimits,
  );
  const selectedModelName =
    selectedModelOption?.name ??
    // A session model missing from the catalog still shows its real id;
    // "Default model" is only for a genuinely unset choice.
    (modelId || "Default model");
  // Effort options are exactly the selected model's catalog variants,
  // Default first. The control hides when the model offers none (the
  // Default model included) — unless a non-Default variant is already
  // chosen (e.g. adopted from the session), so it can always be reset.
  const selectedVariantIds =
    modelId === "" ? [] : variantIds(selectedModelOption?.variants);
  const effortOptions: ModelVariantChoice[] = [null, ...selectedVariantIds];
  const showEffortControl = selectedVariantIds.length > 0 || variant !== null;
  const selectedHealth = healthForModel(
    providerHealth,
    selectedModelOption?.providerID ?? (modelProviderId || undefined),
    modelId || undefined,
  );
  const healthActionable = selectedHealth !== undefined && !selectedHealth.available;

  // Modality warning: only when the selected model's declared input
  // kinds are known and an attached image/PDF/audio is not among them.
  // Unknown capabilities (including the Default model) never warn.
  // Image/PDF reach the model as an error placeholder; audio still
  // reaches the agent as a file reference it can process with tools.
  const modelInputKinds = modelId === "" ? undefined : selectedModelOption?.capabilitiesInput;
  const modelAccepts = (kind: string) =>
    modelInputKinds === undefined ||
    modelInputKinds.some((entry) => entry === kind || entry.startsWith(`${kind}/`));
  const unsupportedAttachmentKinds =
    modelInputKinds === undefined
      ? []
      : [...new Set(attachments.map((attachment) => attachment.kind))].filter(
          (kind) => (kind === "image" || kind === "pdf") && !modelAccepts(kind),
        );
  const visionWarning =
    unsupportedAttachmentKinds.length > 0
      ? `${selectedModelName} does not accept ${unsupportedAttachmentKinds
          .map((kind) => (kind === "pdf" ? "PDF" : "image"))
          .join(" or ")} input — the attachment will reach the model as an error placeholder, not the file itself.`
      : attachments.some((attachment) => attachment.kind === "audio") && !modelAccepts("audio")
        ? `${selectedModelName} does not accept audio input directly — the audio will be sent as a file reference the agent can process with its tools.`
        : null;

  // Token search: every whitespace-separated token must appear somewhere in
  // the model's name/id/provider, so name and version match in either
  // order ("5.2 glm" finds "GLM 5.2"). "free" also matches free models.
  const searchTokens = modelSearch.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const filteredGroups =
    searchTokens.length === 0
      ? modelGroups
      : modelGroups
          .map((group) => ({
            ...group,
            models: group.models.filter((option) => {
              const haystack =
                `${option.name} ${option.id} ${option.modelID ?? ""} ` +
                `${option.providerID} ${group.name}${option.free ? " free" : ""}`.toLowerCase();
              return searchTokens.every((token) => haystack.includes(token));
            }),
          }))
          .filter((group) => group.models.length > 0);
  const activeGroup =
    filteredGroups.find((group) => group.id === activeProviderId) ?? filteredGroups[0];
  const activeModelPosition = activeGroup
    ? Math.min(activeModelIndex, activeGroup.models.length - 1)
    : -1;
  const activeModel =
    activeModelPosition >= 0 ? activeGroup?.models[activeModelPosition] : undefined;

  let suggestionSet: SuggestionSet = { title: "", items: [], loading: false };
  if (token?.trigger === "/") {
    const merged = mergeSlashCommands(COMMANDS, serverCommands).map(
      (command): CommandEntry =>
        "icon" in command
          ? command
          : { name: command.name, hint: command.hint, icon: "command", server: true },
    );
    suggestionSet = {
      title: "Commands",
      items: filterSuggestions(
        merged.map((command) => ({
          // Server commands keep a distinct id so accepting one inserts
          // `/name ` for arguments; sending then executes it on the
          // session (POST /api/session/{id}/command), not as a prompt.
          id: command.server ? `server:${command.name}` : command.name,
          label: `/${command.name}`,
          hint: command.hint,
          icon: command.icon,
          kind: "command",
        })),
        token.query,
      ),
      status: serverCommandsLoading ? "Loading server commands…" : undefined,
      loading: serverCommandsLoading,
    };
  } else if (mentionActive) {
    // Project files lead, then the catalogs. With no query yet, recent files
    // stand in for the search (an empty query returns nothing server-side).
    const filePaths =
      mention && mention.query.length >= 1
        ? files
            .slice(0, 20)
            .map((file) => ({ path: file.path, directory: file.type === "directory" }))
        : recentMentions().map((path) => ({ path, directory: path.endsWith("/") }));
    const fileItems = filePaths.map(
      ({ path, directory }): Suggestion => ({
        id: `file:${path}`,
        label: path,
        hint: directory ? "directory" : "file",
        icon: directory ? "folder" : "file",
        kind: "mention",
        insert: path,
      }),
    );
    const catalogItems = [
      ...agents.map(
        (agent): Suggestion => ({
          id: `agent:${agent.id}`,
          label: agent.name ?? agent.id,
          hint: agent.description ?? "agent",
          icon: "bot",
          kind: "mention",
          insert: agent.name ?? agent.id,
        }),
      ),
      ...skills.map(
        (skill): Suggestion => ({
          // The pick carries the skill id (what the server loads by),
          // never the display name, which may differ.
          id: `skill:${skill.id ?? skill.name}`,
          label: skill.name,
          hint:
            skill.id && skill.id !== skill.name
              ? `${skill.id} · ${skill.description ?? "skill"}`
              : (skill.description ?? "skill"),
          icon: "spark",
          kind: "mention",
          insert: skill.id ?? skill.name,
        }),
      ),
      ...projects.map(
        (project): Suggestion => ({
          id: `project:${project.id}`,
          label: project.name ?? project.worktree ?? project.id,
          hint: project.worktree ?? "project",
          icon: "folder",
          kind: "mention",
          insert: project.name ?? project.worktree ?? project.id,
        }),
      ),
    ];
    const sections: SuggestionSection[] = [
      { id: "files", title: mention?.query ? "Project files" : "Recent files", items: fileItems },
      {
        id: "catalogs",
        title: "Agents & skills",
        items: filterSuggestions(catalogItems, mention?.query ?? ""),
      },
    ];
    suggestionSet = {
      title: "Mentions",
      sections,
      items: sections.flatMap((section) => section.items),
      status: !projectDirectory
        ? "Open a project to mention its files"
        : mention && mention.query.length >= 1
          ? filesLoading
            ? "Searching…"
            : `${fileItems.length} file${fileItems.length === 1 ? "" : "s"}`
          : fileItems.length > 0
            ? "Recently mentioned"
            : "Type to search project files",
      loading: agentsLoading || skillsLoading || projectsLoading || filesLoading,
    };
  } else if (token?.trigger === "$") {
    const items = filterSuggestions(
      skills.map(
        (skill): Suggestion => ({
          // `$` picks insert the skill id, not the display name.
          id: `skill:${skill.id ?? skill.name}`,
          label: skill.name,
          hint:
            skill.id && skill.id !== skill.name
              ? `${skill.id} · ${skill.description ?? "skill"}`
              : (skill.description ?? "skill"),
          icon: "spark",
          kind: "skill",
          insert: skill.id ?? skill.name,
        }),
      ),
      token.query,
    );
    suggestionSet = {
      title: "Skills",
      items,
      // An empty $ menu must say where skills come from, not just vanish:
      // the menu stays open below so this guidance is actually seen.
      status: skillsLoading
        ? "Loading skills…"
        : skills.length === 0
          ? "No skills installed — add one in Settings → Skills (/skills), restart rally, then pick it here with $."
          : items.length === 0
            ? `No skill matches “${token.query}” — manage skills in Settings → Skills (/skills).`
            : `${skills.length} skill${skills.length === 1 ? "" : "s"} · manage in Settings → Skills`,
      loading: skillsLoading,
    };
  }

  const suggestionsOpen =
    (mention !== null || token !== null) &&
    !dismissed &&
    !disabled &&
    // The $ menu opens even when empty so its guidance status is visible.
    (suggestionSet.items.length > 0 || suggestionSet.loading || token?.trigger === "$");
  const activeSuggestion =
    suggestionSet.items.length > 0
      ? suggestionSet.items[Math.min(activeIndex, suggestionSet.items.length - 1)]
      : undefined;

  // A new token (or a narrower query) starts the highlight at the top again.
  useEffect(() => {
    setActiveIndex(0);
  }, [tokenKey]);

  useDismiss(interactive && modelOpen, () => setModelOpen(false));
  useDismiss(interactive && effortOpen, () => setEffortOpen(false));
  useDismiss(interactive && healthOpen, () => setHealthOpen(false));
  useEffect(() => {
    if (!interactive || !effortOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (target instanceof Element && target.closest("[data-effort-menu]")) return;
      setEffortOpen(false);
    };
    window.addEventListener("pointerdown", onPointerDown);
    return () => window.removeEventListener("pointerdown", onPointerDown);
  }, [interactive, effortOpen]);
  // Textarea height follows content and reflows when bars open/close.
  useEffect(() => { resize(); }, [text, composerWidth]);

  // A pointer outside the composer closes the suggestion menu (a click on a
  // suggestion row is inside the form and must still accept it); losing the
  // window closes it too, so it never reopens stale.
  useEffect(() => {
    if (!interactive || !suggestionsOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (formRef.current?.contains(target)) return;
      setDismissed(true);
    };
    const onBlur = () => setDismissed(true);
    window.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("blur", onBlur);
    };
  }, [interactive, suggestionsOpen]);

  // Focus the search as soon as the picker mounts, so typing filters directly.
  useEffect(() => {
    if (!modelOpen) return;
    modelSearchRef.current?.focus();
  }, [modelOpen]);

  // useDismiss handles Escape; a pointer down outside the picker closes it too.
  useEffect(() => {
    if (!interactive || !modelOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (modelPickerRef.current?.contains(target)) return;
      if (modelTriggerRef.current?.contains(target)) return;
      setModelOpen(false);
    };
    window.addEventListener("pointerdown", onPointerDown);
    return () => window.removeEventListener("pointerdown", onPointerDown);
  }, [interactive, modelOpen]);

  // Keep the keyboard highlight inside the right pane's scroll view.
  useEffect(() => {
    if (!modelOpen) return;
    const node = modelListRef.current?.querySelector<HTMLElement>(
      `[data-model-index="${activeModelPosition}"]`,
    );
    node?.scrollIntoView({ block: "nearest" });
  }, [modelOpen, activeProviderId, activeModelPosition, modelSearch]);

  const openModelPicker = () => {
    setModelSearch("");
    const matchesChoice = (option: ModelOption) =>
      option.id === modelId &&
      (modelProviderId === "" || option.providerID === modelProviderId);
    const groupIndex = Math.max(
      0,
      modelGroups.findIndex((group) => group.models.some(matchesChoice)),
    );
    const group = modelGroups[groupIndex];
    setActiveProviderId(group?.id ?? "");
    const optionIndex = group ? group.models.findIndex(matchesChoice) : -1;
    setActiveModelIndex(optionIndex >= 0 ? optionIndex : 0);
    setModelOpen(true);
  };

  const chooseModel = (option: ModelOption) => {
    modelTouchedRef.current = true;
    setModelId(option.id);
    setModelProviderId(option.providerID);
    if (option.id) persistLastModel(option.providerID, option.id);
    // Effort follows the model, never a silent mapping: the new model's
    // remembered choice wins, else the current variant is kept only when
    // offered, else Default (the Default model offers none). Re-picking
    // the current model leaves the session's variant untouched.
    if (option.id !== modelId || option.providerID !== modelProviderId) {
      setVariant(
        variantForModelChange(
          variant,
          option.variants,
          option.id
            ? readPersistedVariant(option.providerID, option.id, option.variants)
            : { present: false, variant: null },
        ),
      );
    }
    setEffortOpen(false);
    setModelOpen(false);
    modelTriggerRef.current?.focus();
  };

  const onModelTriggerKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (event.key === "Escape") {
      if (!modelOpen) return;
      event.preventDefault();
      setModelOpen(false);
      return;
    }
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      if (modelOpen) {
        if (activeModel) chooseModel(activeModel);
      } else {
        openModelPicker();
      }
      return;
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (!modelOpen) {
        openModelPicker();
        return;
      }
      const count = activeGroup?.models.length ?? 0;
      if (count === 0) return;
      const delta = event.key === "ArrowDown" ? 1 : -1;
      setActiveModelIndex((index) => (index + delta + count) % count);
    }
  };

  const onModelSearchKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      setModelOpen(false);
      modelTriggerRef.current?.focus();
      return;
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const count = activeGroup?.models.length ?? 0;
      if (count === 0) return;
      const delta = event.key === "ArrowDown" ? 1 : -1;
      setActiveModelIndex((index) => (index + delta + count) % count);
      return;
    }
    if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
      event.preventDefault();
      if (filteredGroups.length === 0) return;
      const current = Math.max(
        0,
        filteredGroups.findIndex((group) => group.id === activeGroup?.id),
      );
      const delta = event.key === "ArrowRight" ? 1 : -1;
      const group = filteredGroups[(current + delta + filteredGroups.length) % filteredGroups.length];
      if (group) {
        setActiveProviderId(group.id);
        setActiveModelIndex(0);
      }
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      if (activeModel) chooseModel(activeModel);
    }
  };

  // After clicking a pane, any printable key goes back to the search box.
  const onModelPickerKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.target === modelSearchRef.current) return;
    if (event.key.length !== 1 || event.key === " ") return;
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    event.preventDefault();
    modelSearchRef.current?.focus();
    setModelSearch((current) => current + event.key);
  };

  const resize = () => {
    const area = areaRef.current;
    if (!area) return;
    area.style.height = "auto";
    area.style.height = `${Math.min(area.scrollHeight, 200)}px`;
  };

  const placeCaret = (position: number) => {
    window.requestAnimationFrame(() => {
      const area = areaRef.current;
      if (!area) return;
      area.focus();
      area.setSelectionRange(position, position);
      setCaret(position);
      resize();
    });
  };

  /**
   * Attach picked/pasted/dropped files. Each file is validated; the
   * chip (with preview for images) is the only placeholder — no literal
   * "[Image 1]" text is inserted into the composer. Rejections surface
   * once, inline; valid files in the same batch still attach.
   */
  const addFilesNow = async (incoming: File[]) => {
    if (incoming.length === 0) return;
    const errors: string[] = [];
    const added: ComposerAttachment[] = [];
    for (const original of incoming) {
      // Clipboard images can arrive nameless; give them a usable name.
      const fallbackExt = original.type.split("/")[1]?.replace(/[^a-z0-9]/gi, "") || "bin";
      const file = original.name
        ? original
        : new File([original], `attachment.${fallbackExt}`, { type: original.type });
      const problem = validateAttachment(file.name, file.type, file.size);
      if (problem) {
        errors.push(problem);
        continue;
      }
      try {
        const attachment = await fileToAttachment(file);
        attachmentSeqRef.current += 1;
        added.push({
          ...attachment,
          id: attachment.id || `attachment-${attachmentSeqRef.current}`,
        });
      } catch {
        errors.push(`Could not read “${file.name}”.`);
      }
    }
    if (added.length > 0) {
      const nextAttachments = [...attachmentsRef.current, ...added];
      attachmentsRef.current = nextAttachments;
      setAttachments(nextAttachments);
    }
    if (errors.length > 0) {
      // One surface only: the inline composer error. A toast repeating
      // the same text is noise (owner report, 2026-12-31).
      setComposerError(errors.join(" "));
    } else if (added.length > 0) {
      setComposerError(null);
    }
  };

  /** Attach `file://` clipboard entries (copied files) by reference. */
  const addUriAttachments = (entries: ReturnType<typeof uriListAttachments>) => {
    if (entries.length === 0) return;
    const added = entries.map((entry) => {
      attachmentSeqRef.current += 1;
      return {
        id: `attachment-${attachmentSeqRef.current}`,
        name: entry.name,
        mime: entry.mime,
        size: 0,
        kind: entry.kind,
        fileUri: entry.fileUri,
      } satisfies ComposerAttachment;
    });
    const nextAttachments = [...attachmentsRef.current, ...added];
    attachmentsRef.current = nextAttachments;
    setAttachments(nextAttachments);
    setComposerError(null);
  };

  const addFiles = (incoming: File[]) => {
    addFilesQueueRef.current = addFilesQueueRef.current
      .then(() => addFilesNow(incoming))
      .catch(() => undefined);
  };

  /** Remove a chip; its token text goes with it when still present. */
  const removeAttachment = (id: string) => {
    const attachment = attachmentsRef.current.find((entry) => entry.id === id);
    const nextAttachments = attachmentsRef.current.filter((entry) => entry.id !== id);
    attachmentsRef.current = nextAttachments;
    setAttachments(nextAttachments);
    if (attachment?.token) {
      const { text: nextText, removedAt } = removeTokenText(
        textRef.current,
        attachment.token,
      );
      if (removedAt >= 0) {
        textRef.current = nextText;
        setText(nextText);
        const nextCaret = Math.min(caretRef.current, nextText.length);
        caretRef.current = nextCaret;
        setCaret(nextCaret);
      }
    }
  };

  const onPaste = (event: ClipboardEvent<HTMLTextAreaElement>) => {
    // WebKitGTK can carry a clipboard image in `items` only, with
    // `files` empty; clipboardFiles merges both (see lib/attachments).
    const files = clipboardFiles(event.clipboardData);
    const types = Array.from(event.clipboardData.types);
    const uriList = event.clipboardData.getData("text/uri-list");
    const uriEntries = uriListAttachments(uriList);
    const pastedText = event.clipboardData.getData("text/plain");
    // Native fallback: WebKitGTK delivers screenshot pastes with an
    // empty clipboardData, some apps advertise an image beside text,
    // and BMP/HEIC files need GTK conversion to PNG. The desktop
    // shell reads the system clipboard; copied-file URIs are the
    // fallback when no image target exists. Text is never lost: if
    // no image materializes, the pasted text is inserted as-is.
    const nativeImagePaste = (fallbackFiles: File[]) => {
      event.preventDefault();
      void readClipboardImageFile().then((file) => {
        if (file) {
          addFiles([file]);
          // Mixed copied-file paste (image + MP3/PDF): the native read
          // only yields the image; attach the rest by reference too.
          addUriAttachments(uriEntries.filter((entry) => entry.kind !== "image"));
          return;
        }
        if (uriEntries.length > 0) {
          addUriAttachments(uriEntries);
          return;
        }
        if (fallbackFiles.length > 0) {
          addFiles(fallbackFiles);
          return;
        }
        if (pastedText && !uriList) {
          const base = textRef.current;
          const start = Math.min(areaRef.current?.selectionStart ?? caretRef.current, base.length);
          const end = Math.min(areaRef.current?.selectionEnd ?? start, base.length);
          const nextText = base.slice(0, start) + pastedText + base.slice(end);
          textRef.current = nextText;
          setText(nextText);
          placeCaret(start + pastedText.length);
          return;
        }
        if (types.length > 0) {
          showLocalToast({
            title: "Could not paste the image",
            body: "The clipboard advertised an image but Rally could not read it. Attach it with the paperclip button instead.",
            tone: "warning",
          });
        }
      });
    };
    if (files.length > 0) {
      if (files.some((file) => isUnsupportedImageFile(file))) {
        const supported = files.filter((file) => !isUnsupportedImageFile(file));
        if (supported.length > 0) addFiles(supported);
        nativeImagePaste(files.filter((file) => isUnsupportedImageFile(file)));
        return;
      }
      event.preventDefault();
      addFiles(files);
      return;
    }
    if (pasteNeedsNativeImage(types, uriList)) {
      nativeImagePaste([]);
      return;
    }
    // Copied audio/PDF files arrive as uri-list with no image target.
    if (uriEntries.length > 0) {
      event.preventDefault();
      addUriAttachments(uriEntries);
      return;
    }
    // A huge plain-text paste would make the composer crawl; attach it
    // as a text file instead. The agent still gets the full text, and
    // the chip can be removed like any other attachment.
    const pasted = event.clipboardData.getData("text/plain");
    if (!shouldAttachPastedText(pasted)) return;
    const pastedBytes = new Blob([pasted]).size;
    // Never destroy a paste: one too large to attach (or binary-ish,
    // which the server would refuse as text) stays inline instead.
    if (pastedBytes > MAX_ATTACHMENT_BYTES || pasted.includes("\0")) {
      showLocalToast({
        title: "Large paste kept inline",
        body:
          pastedBytes > MAX_ATTACHMENT_BYTES
            ? `It is ${formatAttachmentSize(pastedBytes)}, over the ${formatAttachmentSize(MAX_ATTACHMENT_BYTES)} attachment limit, so it was pasted into the composer instead.`
            : "It contains binary data, so it was pasted into the composer instead of attaching as text.",
        tone: "warning",
      });
      return;
    }
    event.preventDefault();
    // Monotonic sequence, claimed synchronously, so rapid pastes and
    // removed chips can never produce two identically named files.
    pastedTextSeqRef.current += 1;
    const seq = pastedTextSeqRef.current;
    const name = seq === 1 ? "pasted-text.txt" : `pasted-text-${seq}.txt`;
    addFiles([new File([pasted], name, { type: "text/plain" })]);
    showLocalToast({
      title: "Large paste attached as a file",
      body: `${name} (${formatAttachmentSize(pastedBytes)}) — the composer stays fast and the agent still receives the full text.`,
      tone: "info",
    });
  };

  const dragHasFiles = (event: DragEvent) =>
    Array.from(event.dataTransfer.types).includes("Files");

  const onDragEnter = (event: DragEvent) => {
    if (!dragHasFiles(event)) return;
    event.preventDefault();
    dragDepthRef.current += 1;
    setDragActive(true);
  };

  const onDragOver = (event: DragEvent) => {
    if (!dragHasFiles(event)) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = "copy";
    setDragActive(true);
  };

  const onDragLeave = (event: DragEvent) => {
    if (!dragHasFiles(event)) return;
    dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
    if (dragDepthRef.current === 0) setDragActive(false);
  };

  const onDrop = (event: DragEvent) => {
    if (!dragHasFiles(event)) return;
    event.preventDefault();
    dragDepthRef.current = 0;
    setDragActive(false);
    addFiles(clipboardFiles(event.dataTransfer));
  };

  const onFileInputChange = (event: ChangeEvent<HTMLInputElement>) => {
    const files = Array.from(event.currentTarget.files ?? []);
    // Reset so picking the same file again still fires a change.
    event.currentTarget.value = "";
    addFiles(files);
  };

  // Quoting (a reply's "Quote in reply", or the transcript selection
  // toolbar's Ask/Quote) attaches a removable Selection chip above the
  // draft — never raw `> ` markdown inside the editable text. The
  // blockquote is folded into the prompt only at send time
  // (formatChipsForPrompt), and quoting the same text twice dedupes to
  // one chip. Only the interactive, visible composer answers: an inert
  // one under Settings or a hidden preview must not swallow the quote.
  useEffect(() => {
    if (!interactive) return;
    const attachQuote = (text: string, source: "selection" | "comment") => {
      if (!formRef.current || formRef.current.getClientRects().length === 0) return;
      const chip = buildSelectionChip(text, {
        preformatted: source === "comment",
        source,
      });
      if (!chip) return;
      const current = contextChipsRef.current;
      const duplicate = current.some(
        (entry) => entry.kind === chip.kind && entry.detail === chip.detail,
      );
      if (!duplicate && current.length >= PENDING_CHIP_LIMIT) {
        showLocalToast({
          title: "Context limit reached",
          body: `Remove an attached chip first — at most ${PENDING_CHIP_LIMIT} can ride along.`,
          tone: "warning",
        });
        return;
      }
      setContextChips((entries) => addContextChips(entries, [chip]));
      setDismissed(true);
      placeCaret(caretRef.current);
    };
    const onQuote = (event: Event) => {
      const detail = (event as CustomEvent<string>).detail ?? "";
      if (detail) attachQuote(detail, "selection");
    };
    const onSelectionInsert = (event: Event) => {
      const detail = (event as CustomEvent<SelectionInsertDetail>).detail;
      if (detail?.text) attachQuote(detail.text, detail.kind ?? "selection");
    };
    window.addEventListener("rally:quote", onQuote);
    window.addEventListener(SELECTION_INSERT_EVENT, onSelectionInsert);
    return () => {
      window.removeEventListener("rally:quote", onQuote);
      window.removeEventListener(SELECTION_INSERT_EVENT, onSelectionInsert);
    };
    // placeCaret is stable enough through its closure over refs.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [interactive]);

  // --- Draft persistence + prompt stash (lib/draftStash.ts) --------------
  // Drafts are per contextKey (session id, or "home"); a composer without
  // one (previews) neither reads nor writes them. Loading happens on key
  // change so switching threads restores that thread's draft; saving is
  // debounced and flushed on unmount so the last keystrokes survive.
  const draftKey = contextKey ?? null;
  const loadedDraftKeyRef = useRef<string | null>(contextKey ?? null);
  useEffect(() => {
    if (loadedDraftKeyRef.current === draftKey) return;
    loadedDraftKeyRef.current = draftKey;
    if (!draftKey) return;
    const draft = readDraft(draftKey);
    textRef.current = draft;
    caretRef.current = draft.length;
    setText(draft);
    setCaret(draft.length);
    setDismissed(true);
  }, [draftKey]);
  useEffect(() => {
    if (!draftKey || loadedDraftKeyRef.current !== draftKey) return;
    const timer = window.setTimeout(() => writeDraft(draftKey, text), 300);
    return () => window.clearTimeout(timer);
  }, [text, draftKey]);
  useEffect(
    () => () => {
      if (loadedDraftKeyRef.current) {
        writeDraft(loadedDraftKeyRef.current, textRef.current);
      }
    },
    [],
  );

  const persistStash = (next: StashEntry[]) => {
    setStash(next);
    writeStash(next);
  };
  /** Park the current draft in the stash and clear the composer. */
  const stashCurrent = () => {
    if (textRef.current.trim() === "") return;
    persistStash(addStashEntry(stash, textRef.current));
    setStashOpen(false);
    textRef.current = "";
    setText("");
    setCaret(0);
    placeCaret(0);
  };
  /** Recall a stashed prompt; a non-empty current draft is stashed first. */
  const recallStash = (entry: StashEntry) => {
    let next = removeStashEntry(stash, entry.id);
    if (textRef.current.trim() !== "" && textRef.current !== entry.text) {
      next = addStashEntry(next, textRef.current);
    }
    persistStash(next);
    textRef.current = entry.text;
    setText(entry.text);
    setCaret(entry.text.length);
    setDismissed(true);
    setStashOpen(false);
    placeCaret(entry.text.length);
  };

  // --- Context chips (lib/contextChips.ts) --------------------------------
  // Browser element picks and terminal excerpts arrive through the pending
  // list + event bridge; draining the list is what prevents duplicates.
  // Only the visible composer drains, so a hidden preview cannot swallow a
  // chip meant for the real composer.
  useEffect(() => {
    if (!interactive) return;
    const drain = () => {
      if (formRef.current && formRef.current.getClientRects().length === 0) return;
      const pending = drainPendingContextChips();
      if (pending.length > 0) {
        setContextChips((current) => addContextChips(current, pending));
      }
    };
    drain();
    window.addEventListener(CONTEXT_CHIP_EVENT, drain);
    return () => window.removeEventListener(CONTEXT_CHIP_EVENT, drain);
  }, [interactive]);

  /** Explicit effort pick: apply it and remember it for this model. */
  const selectVariant = (next: ModelVariantChoice) => {
    modelTouchedRef.current = true;
    setVariant(next);
    if (modelId) {
      persistVariant(
        modelProviderId || selectedModelOption?.providerID || "",
        modelId,
        next,
      );
    }
  };

  const cycleEffort = () => {
    if (selectedVariantIds.length === 0) {
      // Nothing to cycle: say so instead of inventing an effort.
      setComposerError(
        modelId === ""
          ? "Pick a model first — the Default model has no reasoning-effort options here."
          : `${selectedModelName} offers no reasoning-effort options.`,
      );
      return;
    }
    // Default -> catalog ids in order -> Default (wraps after max).
    selectVariant(cycleVariant(variant, selectedModelOption?.variants));
  };

  /**
   * Run a `/` command. Returns true when the command already moved focus or
   * navigated, so the caller does not put the caret back in the textarea.
   */
  const runCommand = (name: string): boolean => {
    switch (name) {
      case "new":
        void navigate({ to: "/" });
        return true;
      case "settings":
        void navigate({ to: "/settings" });
        return true;
      case "skills":
        void navigate({ to: "/settings/$section", params: { section: "skills" } });
        return true;
      case "plugins":
        void navigate({ to: "/settings/$section", params: { section: "plugins" } });
        return true;
      case "model":
        openModelPicker();
        return true;
      case "effort":
        cycleEffort();
        return false;
      case "terminal":
        window.dispatchEvent(new Event("rally:toggle-terminal"));
        return false;
      case "clear":
        setText("");
        setCaret(0);
        attachmentsRef.current = [];
        setAttachments([]);
        setContextChips([]);
        setPickedAgents([]);
        setPickedSkills([]);
        setComposerError(null);
        return false;
      case "help":
        setText("/");
        setCaret(1);
        return false;
      default:
        return false;
    }
  };

  const applySuggestion = (item: Suggestion) => {
    if (item.kind === "command") {
      if (!token) return;
      if (item.id.startsWith("server:")) {
        // Server command: leave `/name ` in the draft so the user can add
        // arguments; sending executes it via POST /api/session/{id}/command
        // (see submit), it is not sent as prompt text.
        const inserted = `/${item.id.slice("server:".length)} `;
        let tokenEnd = token.end;
        while (text[tokenEnd] === " ") tokenEnd += 1;
        const next = text.slice(0, token.start) + inserted + text.slice(tokenEnd);
        const nextCaret = token.start + inserted.length;
        setText(next);
        setCaret(nextCaret);
        placeCaret(nextCaret);
        return;
      }
      const next = text.slice(0, token.start) + text.slice(token.end);
      setText(next);
      setCaret(token.start);
      const movedFocus = runCommand(item.id);
      if (!movedFocus) placeCaret(token.start);
      return;
    }
    if (mention) {
      // Files are inserted as `@path` (quoted when needed) and remembered;
      // agents, skills and projects keep their bare `@name`.
      const isFile = item.id.startsWith("file:");
      const value = item.insert ?? item.label;
      const insertion = isFile ? insertMention(value) : `@${value}`;
      if (isFile) {
        rememberMention(value);
        // Also attach the file itself, so it is sent as a file input with
        // the `@path` token as its mention — not just as prompt text.
        if (projectDirectory) {
          const isDirectory = item.hint === "directory" || value.endsWith("/");
          attachmentSeqRef.current += 1;
          const attachment: ComposerAttachment = {
            id: `mention-${attachmentSeqRef.current}`,
            name: value,
            mime: "",
            size: 0,
            kind: isDirectory ? "text" : classifyAttachment(value, ""),
            fileUri: fileUriFor(
              projectDirectory,
              isDirectory && !value.endsWith("/") ? `${value}/` : value,
            ),
            token: insertion,
          };
          const nextAttachments = [...attachmentsRef.current, attachment];
          attachmentsRef.current = nextAttachments;
          setAttachments(nextAttachments);
        }
      } else if (item.id.startsWith("agent:")) {
        setPickedAgents((current) =>
          current.some((agent) => agent.name === value)
            ? current
            : [...current, { name: value, token: insertion }],
        );
      } else if (item.id.startsWith("skill:")) {
        setPickedSkills((current) =>
          current.some((skill) => skill.id === value)
            ? current
            : [...current, { id: value, token: insertion }],
        );
      }
      // `replaceToken` appends its own separator space, so consume any
      // spaces already following the token — otherwise accepting a mention
      // in front of typed text leaves a double space before that text.
      let mentionEnd = mention.end;
      while (text[mentionEnd] === " ") mentionEnd += 1;
      const next = replaceToken(text, { ...mention, end: mentionEnd }, insertion);
      setText(next.text);
      setCaret(next.caret);
      placeCaret(next.caret);
      return;
    }
    if (!token) return;
    const skillId = item.insert ?? item.label;
    const inserted = `$${skillId} `;
    setPickedSkills((current) =>
      current.some((skill) => skill.id === skillId)
        ? current
        : [...current, { id: skillId, token: `$${skillId}` }],
    );
    // Same double-space guard as the mention branch above.
    let tokenEnd = token.end;
    while (text[tokenEnd] === " ") tokenEnd += 1;
    const next = text.slice(0, token.start) + inserted + text.slice(tokenEnd);
    const nextCaret = token.start + inserted.length;
    setText(next);
    setCaret(nextCaret);
    placeCaret(nextCaret);
  };

  const recallHistory = (direction: -1 | 1) => {
    if (history.length === 0) return;
    let nextIndex: number | null;
    let value: string;
    if (direction === -1) {
      if (historyIndex === null) {
        setHistoryDraft(text);
        nextIndex = history.length - 1;
      } else {
        nextIndex = Math.max(0, historyIndex - 1);
      }
      value = history[nextIndex] ?? "";
    } else {
      if (historyIndex === null) return;
      if (historyIndex >= history.length - 1) {
        nextIndex = null;
        value = historyDraft;
      } else {
        nextIndex = historyIndex + 1;
        value = history[nextIndex] ?? "";
      }
    }
    setHistoryIndex(nextIndex);
    setText(value);
    setCaret(value.length);
    // A recalled slash prompt should not immediately reopen the popover.
    setDismissed(true);
    placeCaret(value.length);
  };

  const modelRef = (): ModelRef | null => {
    if (modelId === "") return null;
    // Provider is part of the selection; only infer it from the catalog
    // when the id is unambiguous — never a first match across providers.
    const providerID =
      modelProviderId ||
      resolveModelSelection(models, modelId, "")?.providerId ||
      "";
    // Non-Default effort rides on the ref; Default omits the variant,
    // which the server treats as no overlay. A chosen variant is sent
    // as-is — if the server rejects it, the send fails honestly instead
    // of silently running at a downgraded effort.
    return variant === null
      ? { id: modelId, providerID }
      : { id: modelId, providerID, variant };
  };

  const submit = async (valueOverride?: string) => {
    const value = (valueOverride ?? text).trim();
    // Attachment-only sends are allowed: the text may be empty (or just
    // the attachment tokens) when files are attached. Context chips fold
    // in after the typed text, so mention offsets in `value` stay valid.
    const chipsText = formatChipsForPrompt(contextChipsRef.current);
    const sentText = [value, chipsText].filter(Boolean).join("\n\n");
    if (
      (value.length === 0 && attachments.length === 0 && chipsText === "") ||
      sending ||
      sendingRef.current ||
      disabled
    )
      return;
    // Build file inputs, searching each token after the previous match so
    // duplicate tokens (`@a.ts @a.ts`) map to successive mentions.
    let searchFrom = 0;
    const files = attachments.map((attachment) => {
      const file = attachmentToPromptFile(attachment, value, searchFrom);
      if (attachment.token) {
        const index = value.indexOf(attachment.token, searchFrom);
        if (index >= 0) searchFrom = index + attachment.token.length;
      }
      return file;
    });
    const mentionOf = (token: string) => {
      const start = value.indexOf(token);
      return start >= 0 ? { start, end: start + token.length, text: token } : null;
    };
    const agents = pickedAgents.flatMap((agent) => {
      const mention = mentionOf(agent.token);
      return mention ? [{ name: agent.name, mention }] : [];
    });
    const skills = pickedSkills.flatMap((skill) => {
      const mention = mentionOf(skill.token);
      return mention ? [{ id: skill.id, mention }] : [];
    });
    // A leading known server command executes on the session; context
    // chips fold into its arguments the way they fold into a prompt.
    const invocation = parseServerCommand(value, serverCommandNames);
    const command = invocation
      ? {
          name: invocation.name,
          text: [invocation.text, chipsText].filter(Boolean).join("\n\n"),
        }
      : undefined;
    if (isExplicitBrowserRequest(sentText)) {
      // Reveal panel + agent tab; dispatching never moves composer focus.
      window.dispatchEvent(new CustomEvent(BROWSER_REQUESTED_EVENT));
    }
    // One id per draft attempt, reused on retry of the kept draft so the
    // server reconciles instead of queueing the same prompt twice.
    const attempt = promptAttemptId(
      promptAttemptRef.current,
      JSON.stringify([
        contextKey ?? "",
        sentText,
        attachments.map((a) => [a.id, a.name, a.size]),
        agents.map((a) => a.name),
        skills.map((sk) => sk.id),
        command ? [command.name, command.text] : null,
      ]),
    );
    promptAttemptRef.current = attempt;
    // Claim the send synchronously, before any await: a second Enter or
    // click sees the ref, not the possibly stale `sending` state.
    sendingRef.current = true;
    setSending(true);
    setComposerError(null);
    try {
      const result = await onSend({
        text: sentText,
        promptId: attempt.id,
        model: modelRef(),
        files,
        agents,
        skills,
        ...(command ? { command } : {}),
      });
      if (result === false) {
        // Keep the draft and attachments so nothing is lost on failure.
        setComposerError("Could not send the message — your draft and attachments are kept.");
        return;
      }
      // Confirmed: the next send of even identical text is a new prompt.
      promptAttemptRef.current = null;
      if (busy && !command) {
        // The turn is running, so this lands in the server inbox; show it
        // now under its prompt id and let the inbox/transcript
        // confirmation replace the pending row (never a second copy).
        setPendingQueued((current) =>
          current.some((item) => item.id === attempt.id)
            ? current
            : [
                ...current,
                {
                  id: attempt.id,
                  text: sentText.length > 0 ? sentText : undefined,
                  files: attachments.map((attachment) => attachment.name),
                  pending: true,
                },
              ],
        );
      }
      if (value.length > 0) setHistory(pushPromptHistory(value));
      setHistoryIndex(null);
      setHistoryDraft("");
      setText("");
      setCaret(0);
      attachmentsRef.current = [];
      setAttachments([]);
      setContextChips([]);
      if (draftKey) writeDraft(draftKey, "");
      setPickedAgents([]);
      setPickedSkills([]);
      setDismissed(false);
      const area = areaRef.current;
      if (area) area.style.height = "auto";
    } catch {
      setComposerError("Could not send the message — your draft and attachments are kept.");
    } finally {
      sendingRef.current = false;
      setSending(false);
      // Disabling the textarea while sending drops focus to <body>; restore
      // it so explicit browser reveal (and normal sends) never steal caret.
      requestAnimationFrame(() => { if (document.activeElement === document.body) areaRef.current?.focus(); });
    }
  };

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    void submit();
  };


  // --- Voice dictation -------------------------------------------------
  // Toggle semantics mirror the TUI: idle starts, recording finishes
  // (transcribes), transcribing cancels; Escape always cancels.
  submitRef.current = submit;
  placeCaretRef.current = placeCaret;

  const handleDictationEvent = useCallback(
    (event: DictationEvent) => {
      if (dictationStartingRef.current && dictationRef.current.session === null) {
        dictationBufferedEventsRef.current.push(event);
        return;
      }
      const { state, effect } = reduceDictationEvent(dictationRef.current, event);
      if (state !== dictationRef.current) setDictation(state);
      if (effect.type === "none") return;
      const snapshot = dictationOriginRef.current;
      dictationOriginRef.current = null;
      dictationStartedAtRef.current = null;
      switch (effect.type) {
        case "transcript": {
          const discard = snapshot
            ? transcriptDiscardReason(snapshot.origin, {
                draft: textRef.current,
                contextKey: contextKeyRef.current ?? null,
              })
            : "context_changed";
          if (!snapshot || discard) {
            setDictationNotice({
              tone: "info",
              message:
                discard === "draft_changed"
                  ? "Transcript discarded — the draft changed while dictating."
                  : "Transcript discarded — the conversation changed while dictating.",
            });
            return;
          }
          // Insert at the caret the recording started from, replacing any
          // selection that was active then.
          const base =
            snapshot.origin.draft.slice(0, snapshot.selectionStart) +
            snapshot.origin.draft.slice(snapshot.selectionEnd);
          const inserted = insertTranscript(base, snapshot.selectionStart, effect.text);
          setText(inserted.text);
          setCaret(inserted.caret);
          setDismissed(true);
          placeCaretRef.current(inserted.caret);
          if (effect.autoSend) {
            setDictationNotice(null);
            void submitRef.current(inserted.text);
          } else {
            setDictationNotice({ tone: "info", message: "Transcript inserted." });
          }
          return;
        }
        case "no_speech":
          setDictationNotice({ tone: "info", message: "No speech detected." });
          return;
        case "cancelled":
          setDictationNotice({ tone: "info", message: "Dictation cancelled." });
          return;
        case "error":
          setDictationNotice({ tone: "error", message: effect.message });
          return;
      }
    },
    [setDictation],
  );

  const cancelActiveDictation = useCallback(
    async (noticeMessage = "Dictation cancelled.") => {
      if (dictationStartingRef.current) {
        // The start command has not resolved yet; cancel as soon as it does.
        dictationCancelStartRef.current = true;
        setDictationNotice({ tone: "info", message: noticeMessage });
        return;
      }
      const session = dictationRef.current.session;
      if (session === null) return;
      try {
        await cancelDictation(session);
      } catch (caught) {
        if (dictationRef.current.session === session) {
          setDictationNotice({ tone: "error", message: parseVoiceError(caught).message });
        }
        return;
      }
      // The backend also emits a terminal `cancelled` event; resetting here
      // makes Escape feel immediate and that event is then dropped as stale.
      if (dictationRef.current.session === session) {
        dictationOriginRef.current = null;
        dictationStartedAtRef.current = null;
        setDictation(INITIAL_DICTATION_STATE);
        setDictationNotice({ tone: "info", message: noticeMessage });
      }
    },
    [setDictation],
  );

  const toggleDictation = async () => {
    if (!voiceEnabled || disabled || sending) return;
    const action = dictationToggleAction(dictationRef.current);
    if (action === "cancel") {
      await cancelActiveDictation();
      return;
    }
    if (action === "finish") {
      const session = dictationRef.current.session;
      if (session === null) return;
      try {
        const finished = await finishDictation(session);
        if (dictationRef.current.session !== session) return;
        if (finished) {
          if (dictationRef.current.phase === "recording") {
            setDictation({ ...dictationRef.current, phase: "transcribing", level: 0 });
          }
        } else {
          dictationOriginRef.current = null;
          dictationStartedAtRef.current = null;
          setDictation(INITIAL_DICTATION_STATE);
          setDictationNotice({ tone: "info", message: "Dictation already ended." });
        }
      } catch (caught) {
        if (dictationRef.current.session === session) {
          setDictationNotice({ tone: "error", message: parseVoiceError(caught).message });
        }
      }
      return;
    }
    // Start. In the browser preview there is no shell and no microphone:
    // say so instead of faking a recording.
    if (!voiceNative) {
      setDictationNotice({ tone: "error", message: VOICE_DESKTOP_REQUIRED_MESSAGE });
      return;
    }
    if (dictationStartingRef.current) return;
    const area = areaRef.current;
    const selectionStart = area?.selectionStart ?? caret;
    const selectionEnd = area?.selectionEnd ?? selectionStart;
    const snapshot: DictationOriginSnapshot = {
      origin: captureDictationOrigin(text, selectionStart, contextKey ?? null),
      selectionStart,
      selectionEnd,
    };
    dictationStartingRef.current = true;
    dictationCancelStartRef.current = false;
    dictationBufferedEventsRef.current = [];
    setDictationStarting(true);
    setDictationNotice(null);
    try {
      const started = await startDictation();
      if (!composerMountedRef.current || dictationCancelStartRef.current) {
        void cancelDictation(started.session).catch(() => undefined);
        return;
      }
      dictationOriginRef.current = snapshot;
      dictationStartedAtRef.current = Date.now();
      setDictationElapsedMs(0);
      setDictation(beginDictation(dictationRef.current, started));
      const buffered = dictationBufferedEventsRef.current;
      dictationBufferedEventsRef.current = [];
      dictationStartingRef.current = false;
      for (const event of buffered) handleDictationEvent(event);
    } catch (caught) {
      dictationBufferedEventsRef.current = [];
      if (!composerMountedRef.current) return;
      if (isNoModelError(caught)) {
        const notification = noModelNotification();
        showLocalToast({
          title: notification.message,
          body: "Install a voice model in Settings to use dictation.",
          tone: "warning",
          actionLabel: notification.actionLabel,
          actionPath: notification.path,
        });
        setDictationNotice({
          tone: "error",
          message: notification.message,
          actionLabel: notification.actionLabel,
          actionPath: notification.path,
        });
      } else {
        setDictationNotice({ tone: "error", message: parseVoiceError(caught).message });
      }
    } finally {
      dictationStartingRef.current = false;
      if (composerMountedRef.current) setDictationStarting(false);
    }
  };

  // Subscribe once while voice is enabled; unmounting (or disabling voice)
  // cancels any recording so a transcript can never land in a composer
  // that is no longer on screen.
  useEffect(() => {
    composerMountedRef.current = true;
    if (!voiceEnabled) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void onDictationEvent(handleDictationEvent).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      composerMountedRef.current = false;
      unlisten?.();
      dictationCancelStartRef.current = true;
      const session = dictationRef.current.session;
      if (session !== null) void cancelDictation(session).catch(() => undefined);
    };
  }, [voiceEnabled, handleDictationEvent]);

  // Switching conversation cancels dictation: its words belong to the
  // thread they were spoken over.
  const dictationContextRef = useRef(contextKey);
  useEffect(() => {
    if (dictationContextRef.current === contextKey) return;
    dictationContextRef.current = contextKey;
    if (dictationRef.current.phase !== "idle" || dictationStartingRef.current) {
      void cancelActiveDictation("Dictation cancelled — the conversation changed.");
    }
  }, [contextKey, cancelActiveDictation]);

  // Listening timer.
  useEffect(() => {
    if (dictation.phase !== "recording") return;
    const tick = () => {
      if (dictationStartedAtRef.current !== null) {
        setDictationElapsedMs(Date.now() - dictationStartedAtRef.current);
      }
    };
    tick();
    const timer = window.setInterval(tick, 250);
    return () => window.clearInterval(timer);
  }, [dictation.phase]);

  const onChange = (event: ChangeEvent<HTMLTextAreaElement>) => {
    setDictationNotice(null);
    setComposerError(null);
    setQueueNotice(null);
    setText(event.currentTarget.value);
    setCaret(event.currentTarget.selectionStart ?? event.currentTarget.value.length);
    setDismissed(false);
    setHistoryIndex(null);
  };

  const onSelect = (event: SyntheticEvent<HTMLTextAreaElement>) => {
    setCaret(event.currentTarget.selectionStart ?? 0);
  };

  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    // Dictation keys win over the suggestion menu: Ctrl+D toggles
    // (start / finish / cancel), Escape cancels an active recording.
    if (
      voiceEnabled &&
      event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      event.key.toLowerCase() === "d"
    ) {
      event.preventDefault();
      void toggleDictation();
      return;
    }
    if (
      voiceEnabled &&
      event.key === "Escape" &&
      (dictationRef.current.phase !== "idle" || dictationStartingRef.current)
    ) {
      event.preventDefault();
      void cancelActiveDictation();
      return;
    }
    if (suggestionsOpen) {
      if (event.key === "Escape") {
        event.preventDefault();
        setDismissed(true);
        return;
      }
      if (suggestionSet.items.length > 0) {
        if (event.key === "ArrowDown") {
          event.preventDefault();
          setActiveIndex((index) => (index + 1) % suggestionSet.items.length);
          return;
        }
        if (event.key === "ArrowUp") {
          event.preventDefault();
          setActiveIndex(
            (index) => (index - 1 + suggestionSet.items.length) % suggestionSet.items.length,
          );
          return;
        }
        if (event.key === "Tab" || (event.key === "Enter" && !event.shiftKey)) {
          event.preventDefault();
          if (activeSuggestion) applySuggestion(activeSuggestion);
          return;
        }
      }
    }
    if (event.key === "ArrowUp" && (historyIndex !== null || text.length === 0 || caret === 0)) {
      event.preventDefault();
      recallHistory(-1);
      return;
    }
    if (event.key === "ArrowDown" && historyIndex !== null) {
      event.preventDefault();
      recallHistory(1);
      return;
    }
    if (event.key === "Enter" && !event.shiftKey) {
      // Read the mode on each keydown so a Settings change applies at once.
      // "enter": Enter sends. "mod-enter": Enter is a newline and
      // Ctrl/Cmd+Enter sends (Ctrl/Cmd+Enter also sends in "enter" mode).
      const mod = event.ctrlKey || event.metaKey;
      if (mod || getSubmitMode() === "enter") {
        event.preventDefault();
        void submit();
      }
    }
  };

  return (
    <div ref={composerRootRef} data-composer-density={layout.density} className="relative flex w-full max-w-[var(--chat-content-max-width)] flex-col gap-1.5">
      {/* Gate on this composer owning the active session: sessionId is
          global, onStop is per-composer — rendering in every composer
          would let Cancel queue stop the wrong thread. */}
      {composerOwnsSession(contextKey, sessionId) && (
        <QuotaWaitBanner
          wait={quotaWait}
          busy={busy}
          healthRow={
            !quotaWait && dismissedLimitAt !== null && dismissedLimitAt === selectedHealth?.retryAt
              ? undefined
              : selectedHealth
          }
          failover={
            providerHealth?.lastFailover && providerHealth.lastFailover.sessionId === sessionId
              ? providerHealth.lastFailover
              : undefined
          }
          waitForReset={providerHealth?.waitForReset}
          onCancelQueue={onStop}
          onDismissLimit={() => setDismissedLimitAt(selectedHealth?.retryAt ?? null)}
        />
      )}
      <PromptQueue items={queueItems} onCancel={onCancelQueued} onEdit={editQueued} />
      {queueNotice && (
        <p role="status" className="px-1 text-xs text-muted">
          {queueNotice}
        </p>
      )}
        {voiceEnabled && (
          <div
            aria-live="polite"
            role="status"
            className={
              dictationStarting || dictation.phase !== "idle" || dictationNotice
                ? "flex min-h-8 min-w-0 items-center gap-2 overflow-hidden rounded-xl border border-border bg-surface/60 px-2.5 py-1.5 text-xs"
                : "sr-only"
            }
          >
            {dictationStarting ? (
              <>
                <Icon name="loader" className="size-3.5 shrink-0 animate-spin text-muted" />
                <span className="text-muted">Starting dictation…</span>
              </>
            ) : dictation.phase === "recording" ? (
              <>
                <span aria-hidden="true" className="size-2 shrink-0 animate-pulse rounded-full bg-danger" />
                <span className="text-foreground">
                  Listening…{" "}
                  <span aria-hidden="true" dir="ltr" className="bidi-isolate tabular-nums">
                    {formatDictationElapsed(dictationElapsedMs)}
                  </span>
                </span>
                {/* Decorative: inside the live region, an updating meter
                    value would be announced over and over. */}
                <span
                  aria-hidden="true"
                  className="h-1.5 w-24 shrink-0 overflow-hidden rounded-full bg-raised"
                >
                  <span
                    aria-hidden="true"
                    className="block h-full rounded-full bg-danger transition-[width] duration-100"
                    style={{ width: `${Math.round(dictation.level * 100)}%` }}
                  />
                </span>
                {layout.density === "wide" && <span className="truncate text-muted">text appears when you finish</span>}
                {layout.density === "wide" && <span aria-hidden="true" className="ml-auto shrink-0 whitespace-nowrap text-3xs text-muted">Ctrl+D finish · Esc cancel</span>}
              </>
            ) : dictation.phase === "transcribing" ? (
              <>
                <Icon name="loader" className="size-3.5 shrink-0 animate-spin text-muted" />
                <span className="text-muted">Transcribing…</span>
                <span aria-hidden="true" className="ml-auto text-3xs text-muted">Esc cancel</span>
              </>
            ) : dictationNotice ? (
              <>
                <span className={dictationNotice.tone === "error" ? "text-danger" : "text-muted"}>
                  {dictationNotice.message}
                </span>
                {dictationNotice.actionLabel && dictationNotice.actionPath && (
                  <button
                    type="button"
                    onClick={() => {
                      const settings = /^\/settings\/(.+)$/.exec(
                        dictationNotice.actionPath ?? "",
                      );
                      if (settings) {
                        void navigate({
                          to: "/settings/$section",
                          params: { section: settings[1] },
                        });
                      }
                    }}
                    className="shrink-0 rounded-md border border-border bg-canvas px-2 py-0.5 text-11 font-medium text-accent outline-none hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary"
                  >
                    {dictationNotice.actionLabel}
                  </button>
                )}
              </>
            ) : null}
          </div>
        )}
      {selectedQuotaBadge &&
        quotaBadgeVisible(selectedQuotaBadge) &&
        dismissedUsageBanner !== selectedQuotaBadge.label && (
          <div
            role="status"
            aria-label="Usage limit"
            className={`flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 rounded-xl border px-3 py-2 text-xs ${
              selectedQuotaBadge.tone === "danger"
                ? "border-danger/40 bg-danger/10 text-foreground"
                : "border-warning/40 bg-warning/10 text-foreground"
            }`}
          >
            <Icon name="alertTriangle" className="size-[18px] shrink-0" />
            <span className="min-w-0 flex-1">
              <span className="font-medium">{selectedQuotaBadge.label}</span>
              <span className="block truncate text-muted" title={selectedQuotaBadge.title}>
                {selectedQuotaBadge.title}
              </span>
            </span>
            <button
              type="button"
              onClick={openModelPicker}
              className="shrink-0 rounded-md border border-border bg-canvas px-2 py-1 font-medium outline-none hover:bg-raised focus-visible:ring-2 focus-visible:ring-accent"
            >
              Choose fallback model
            </button>
            <button
              type="button"
              onClick={() => void navigate({ to: "/usage" })}
              className="shrink-0 rounded-md px-2 py-1 font-medium text-muted outline-none hover:bg-raised hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
            >
              Usage
            </button>
            <button
              type="button"
              aria-label="Dismiss usage limit banner"
              onClick={() => setDismissedUsageBanner(selectedQuotaBadge.label)}
              className="grid size-7 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-raised hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
            >
              <Icon name="x" className="size-4" />
            </button>
          </div>
        )}
      <form
        ref={formRef}
        onSubmit={onSubmit}
        onDragEnter={onDragEnter}
        onDragOver={onDragOver}
        onDragLeave={onDragLeave}
        onDrop={onDrop}
        className="relative w-full rounded-composer border border-composer-border bg-surface shadow-card outline-none focus-within:border-primary/70 focus-within:ring-1 focus-within:ring-primary/20"
      >
        {dragActive && (
          <div
            aria-hidden="true"
            className="pointer-events-none absolute inset-0 z-30 flex items-center justify-center gap-2 rounded-composer border-2 border-dashed border-primary bg-surface/90 text-sm font-medium text-foreground"
          >
            <Icon name="paperclip" className="size-[18px]" />
            Drop files to attach
          </div>
        )}
        <div data-chat-composer-body="true" className={`relative pb-2 pt-3.5 ${layout.density === "tight" ? "px-2.5" : "px-4"}`}>
          {contextChips.length > 0 && (
            <ul aria-label="Attached context" className="mb-2 flex max-h-44 flex-wrap items-start gap-1.5 overflow-y-auto">
              {contextChips.map((chip) => {
                const remove = () =>
                  setContextChips((current) =>
                    current.filter((entry) => entry.id !== chip.id),
                  );
                if (chip.kind === "selection") {
                  const selections = contextChips.filter(
                    (entry) => entry.kind === "selection" && entry.source !== "comment",
                  );
                  const number = selections.findIndex((entry) => entry.id === chip.id) + 1;
                  const title =
                    chip.source === "comment"
                      ? "Comment"
                      : selections.length > 1
                        ? `Selection ${number}`
                        : "Selection";
                  return (
                    <QuoteChipCard
                      key={chip.id}
                      snippet={chip.snippet ?? chip.label}
                      title={title}
                      onRemove={remove}
                    />
                  );
                }
                return (
                  <li
                    key={chip.id}
                    title={chip.detail}
                    className="flex max-w-full items-center gap-1.5 rounded-lg border border-border bg-canvas py-1 pl-2 pr-1.5 text-xs text-foreground"
                  >
                    <Icon
                      name={chip.kind === "terminal" ? "terminal" : "globe"}
                      className="size-3.5 shrink-0 text-muted"
                    />
                    <span dir="ltr" className="bidi-isolate max-w-56 truncate font-medium">
                      {chip.label}
                    </span>
                    {chip.kind === "browser-element" && (
                      <span className="shrink-0 rounded bg-raised px-1 py-px text-3xs text-muted">
                        untrusted
                      </span>
                    )}
                    <button
                      type="button"
                      onClick={remove}
                      aria-label={`Remove ${chip.label}`}
                      title={`Remove ${chip.label}`}
                      className="grid size-5 shrink-0 place-items-center rounded text-muted outline-none hover:bg-raised hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary"
                    >
                      <Icon name="x" className="size-3.5" />
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
          {attachments.length > 0 && (
            <ul aria-label="Attachments" className="mb-2 flex flex-wrap gap-1.5">
              {attachments.map((attachment) => {
                const label =
                  attachment.token?.startsWith("@") ? attachment.token : attachment.name;
                return (
                  <li
                    key={attachment.id}
                    className="flex max-w-full items-center gap-1.5 rounded-lg border border-border bg-canvas py-1 pl-1 pr-1.5 text-xs text-foreground"
                  >
                    {attachment.kind === "image" && attachment.dataUrl ? (
                      <img
                        src={attachment.dataUrl}
                        alt=""
                        className="size-8 shrink-0 rounded object-cover"
                      />
                    ) : (
                      <span className="grid size-8 shrink-0 place-items-center rounded bg-raised text-muted">
                        <Icon
                          name={attachment.kind === "image" ? "image" : attachment.kind === "audio" ? "volume" : "file"}
                          className="size-4"
                        />
                      </span>
                    )}
                    <span className="flex min-w-0 flex-col">
                      <span
                        dir="ltr"
                        title={label}
                        className="bidi-isolate max-w-44 truncate font-medium"
                      >
                        {label}
                      </span>
                      {attachment.size > 0 && (
                        <span dir="ltr" className="bidi-isolate text-3xs text-muted">
                          {formatAttachmentSize(attachment.size)}
                        </span>
                      )}
                    </span>
                    <button
                      type="button"
                      onClick={() => removeAttachment(attachment.id)}
                      aria-label={`Remove ${label}`}
                      title={`Remove ${label}`}
                      className="grid size-5 shrink-0 place-items-center rounded text-muted outline-none hover:bg-raised hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary"
                    >
                      <Icon name="x" className="size-3.5" />
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
          <div className="relative">
            <textarea
              ref={areaRef}
              value={text}
              onChange={onChange}
              onSelect={onSelect}
              onKeyDown={onKeyDown}
              onPaste={onPaste}
              onInput={resize}
              rows={2}
              autoFocus={autoFocus}
              disabled={disabled || sending}
              dir="auto"
              aria-label="Message"
              aria-expanded={suggestionsOpen}
              aria-autocomplete="list"
              placeholder="Ask anything. @ files, $ skills, / commands"
              className="block max-h-[200px] min-h-12 w-full resize-none overflow-y-auto bg-transparent text-base text-foreground outline-none placeholder:text-muted-foreground disabled:opacity-60"
            />
            {suggestionsOpen && (
              <Suggestions
                title={suggestionSet.title}
                trigger={mention ? "@" : token?.trigger}
                items={suggestionSet.items}
                sections={suggestionSet.sections}
                status={suggestionSet.status}
                activeIndex={activeIndex}
                loading={suggestionSet.loading}
                onAccept={applySuggestion}
                onHover={setActiveIndex}
              />
            )}
          </div>
          {composerError && (
            <p role="alert" className="mt-2 text-xs text-danger">
              {composerError}
            </p>
          )}
          {visionWarning && (
            <p role="status" className="mt-2 flex items-start gap-1.5 text-xs text-warning">
              <Icon name="alertTriangle" className="mt-px size-3.5 shrink-0" />
              <span>{visionWarning}</span>
            </p>
          )}
          <div className="mt-2 flex min-w-0 flex-nowrap items-center gap-1.5">
            <div className="relative shrink-0">
              <button
                type="button"
                onClick={() => { setPlusIndex(0); setPlusOpen((open) => !open); }}
                disabled={disabled || sending}
                aria-label="Add to message"
                aria-haspopup="menu"
                aria-expanded={plusOpen}
                title="Add to message"
                className="grid size-8 shrink-0 place-items-center rounded-lg border border-border bg-canvas text-muted outline-none transition-colors hover:bg-raised hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary disabled:opacity-40"
              >
                <Icon name="paperclip" className="size-[18px]" />
              </button>
              {plusOpen && (() => {
                const insert = (prompt: string) => {
                  setPlusOpen(false);
                  setText((current) => current.trim() ? `${current.trimEnd()} ${prompt}` : prompt);
                  window.setTimeout(() => areaRef.current?.focus(), 0);
                };
                const actions = [
                  { icon: "paperclip" as const, title: "Add photos or files", hint: "Attach from this computer", run: () => { setPlusOpen(false); fileInputRef.current?.click(); } },
                  { icon: "folder" as const, title: "Project files", hint: "Mention a file with @", run: () => insert("@") },
                  { icon: "image" as const, title: "Create image", hint: "Ask the agent to generate one", run: () => insert("Create an image of ") },
                  { icon: "globe" as const, title: "Web search", hint: "Search the web with sources", run: () => insert("Search the web for ") },
                  { icon: "search" as const, title: "Research report", hint: "Deeper research, cited summary", run: () => insert("Research this deeply and write a cited report: ") },
                  { icon: "file" as const, title: "Document", hint: "Draft a document in the project", run: () => insert("Draft a document about ") },
                ];
                return (
                  <div role="menu" aria-label="Add to message" onKeyDown={(event) => {
                    if (event.key === "ArrowDown" || event.key === "ArrowUp") { event.preventDefault(); setPlusIndex((i) => (i + (event.key === "ArrowDown" ? 1 : -1) + actions.length) % actions.length); }
                    else if (event.key === "Enter") { event.preventDefault(); actions[plusIndex]?.run(); }
                    else if (event.key === "Escape") { setPlusOpen(false); areaRef.current?.focus(); }
                  }} className="absolute bottom-full left-0 z-40 mb-2 w-72 max-w-[calc(100vw-2rem)] overflow-hidden rounded-2xl border border-border bg-surface p-1.5 shadow-xl">
                    {actions.map((action, index) => (
                      <button key={action.title} type="button" role="menuitem" autoFocus={index === plusIndex} onMouseEnter={() => setPlusIndex(index)} onClick={action.run} className={`flex w-full items-center gap-3 rounded-xl px-2.5 py-2 text-left outline-none ${index === plusIndex ? "bg-raised" : ""}`}>
                        <Icon name={action.icon} className="size-4 shrink-0 text-muted" />
                        <span className="min-w-0"><span className="block text-sm text-foreground">{action.title}</span><span className="block truncate text-xs text-muted">{action.hint}</span></span>
                      </button>
                    ))}
                  </div>
                );
              })()}
            </div>
            <input
              ref={fileInputRef}
              type="file"
              multiple
              hidden
              aria-hidden="true"
              tabIndex={-1}
              onChange={onFileInputChange}
            />
            <button
              type="button"
              onClick={() => setStashOpen((open) => !open)}
              disabled={disabled || sending}
              aria-label={
                stash.length > 0
                  ? `Prompt stash, ${stash.length} stashed`
                  : "Prompt stash"
              }
              aria-haspopup="dialog"
              aria-expanded={stashOpen}
              title="Stash this draft or recall a stashed prompt"
              className="relative grid size-8 shrink-0 place-items-center rounded-lg border border-border bg-canvas text-muted outline-none transition-colors hover:bg-raised hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary disabled:opacity-40"
            >
              <Icon name="archive" className="size-[18px]" />
              {stash.length > 0 && (
                <span className="absolute -right-1 -top-1 grid min-w-4 place-items-center rounded-full bg-accent px-0.5 text-3xs font-medium text-onaccent">
                  {stash.length}
                </span>
              )}
            </button>
            <button
              ref={modelTriggerRef}
              type="button"
              onClick={() => (modelOpen ? setModelOpen(false) : openModelPicker())}
              onKeyDown={onModelTriggerKeyDown}
              aria-label={`Model: ${modelQuotaDetail(selectedModelName, selectedQuotaBadge)} via ${providerDisplayName(selectedModelOption?.providerID ?? modelProviderId)}`}
              title={modelQuotaDetail(selectedModelName, selectedQuotaBadge)}
              aria-haspopup="dialog"
              aria-expanded={modelOpen}
              className="flex h-8 min-w-0 max-w-64 flex-[0_1_auto] items-center gap-1.5 rounded-lg border border-border bg-canvas px-2.5 text-2xs whitespace-nowrap text-muted outline-none transition-colors hover:bg-raised hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary"
            >
              <ProviderLogo
                providerId={selectedModelOption?.providerID ?? modelProviderId}
                displayName={providerDisplayName(
                  selectedModelOption?.providerID ?? modelProviderId,
                )}
                size={16}
              />
              <span dir="ltr" className="bidi-isolate min-w-0 truncate">{selectedModelName}</span>
              {layout.showQuotaBadge && selectedQuotaBadge && quotaBadgeVisible(selectedQuotaBadge) && (
                <QuotaBadgeChip badge={selectedQuotaBadge} />
              )}
              <Icon name="chevronDown" className="size-3.5 shrink-0" />
            </button>
            {showEffortControl && (
            <div data-effort-menu="true" className="relative shrink-0">
              <button
                type="button"
                onClick={() => {
                  setEffortIndex(Math.max(0, effortOptions.indexOf(variant)));
                  setEffortOpen((open) => !open);
                  setModelOpen(false);
                }}
                onKeyDown={(event) => {
                  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                    event.preventDefault();
                    setEffortIndex(Math.max(0, effortOptions.indexOf(variant)));
                    setEffortOpen(true);
                  }
                }}
                aria-haspopup="listbox"
                aria-expanded={effortOpen}
                aria-label={`Reasoning effort: ${variantLabel(variant)}`}
                className="flex h-8 items-center gap-1 whitespace-nowrap rounded-lg border border-border bg-canvas px-2.5 text-2xs text-muted outline-none transition-colors hover:bg-raised hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary"
                title={`Reasoning effort: ${variantLabel(variant)}`}
              >
                <Icon name="bolt" className="size-3.5 shrink-0" />
                {layout.effortLabel === "full"
                  ? `effort: ${variantShortLabel(variant)}`
                  : layout.effortLabel === "short"
                    ? variantShortLabel(variant)
                    : null}
                <Icon name="chevronDown" className="size-3.5 shrink-0" />
              </button>
              {effortOpen && (
                <div
                  role="listbox"
                  aria-label="Reasoning effort"
                  onKeyDown={(event) => {
                    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                      event.preventDefault();
                      const delta = event.key === "ArrowDown" ? 1 : -1;
                      setEffortIndex(
                        (index) =>
                          (index + delta + effortOptions.length) % effortOptions.length,
                      );
                    } else if (event.key === "Enter" || event.key === " ") {
                      event.preventDefault();
                      // Default (null) is a real choice, not "no selection".
                      if (effortIndex >= 0 && effortIndex < effortOptions.length) {
                        selectVariant(effortOptions[effortIndex] ?? null);
                      }
                      setEffortOpen(false);
                      areaRef.current?.focus();
                    }
                  }}
                  className="absolute bottom-full left-0 z-40 mb-2 w-52 max-w-[calc(100vw-2rem)] overflow-hidden rounded-xl border border-border bg-surface p-1 shadow-xl"
                >
                  {effortOptions.map((option, index) => (
                    <button
                      key={option ?? "default"}
                      type="button"
                      role="option"
                      aria-selected={option === variant}
                      autoFocus={index === effortIndex}
                      onMouseEnter={() => setEffortIndex(index)}
                      onClick={() => {
                        selectVariant(option);
                        setEffortOpen(false);
                        areaRef.current?.focus();
                      }}
                      className={`flex min-h-8 w-full items-center gap-2 rounded-md px-2 text-left text-xs whitespace-nowrap ${
                        index === effortIndex ? "bg-accent/15 text-accent" : "text-foreground hover:bg-raised"
                      }`}
                    >
                      <Icon name="bolt" className="size-3.5 shrink-0" />
                      <span className="flex-1">{variantLabel(option)}</span>
                      {option === variant && <Icon name="check" className="size-3.5 shrink-0" />}
                    </button>
                  ))}
                </div>
              )}
            </div>
            )}
            {healthActionable && selectedHealth && (
              <div data-health-menu="true" className="relative shrink-0">
                <button
                  type="button"
                  onClick={() => setHealthOpen((open) => !open)}
                  aria-haspopup="dialog"
                  aria-expanded={healthOpen}
                  aria-label={`Provider health: ${healthStateLabel(selectedHealth.state)}${retryLabel(selectedHealth.retryAt, healthNow) ? `, ${retryLabel(selectedHealth.retryAt, healthNow)}` : ""}`}
                  title="Provider health"
                  className="flex h-8 items-center gap-1.5 whitespace-nowrap rounded-lg border border-warning/40 bg-warning/10 px-2.5 text-2xs text-warning outline-none transition-colors hover:bg-warning/15 focus-visible:ring-1 focus-visible:ring-primary"
                >
                  <span aria-hidden="true" className="size-2 rounded-full bg-warning" />
                  {healthStateLabel(selectedHealth.state)}
                  {layout.density !== "tight" && retryLabel(selectedHealth.retryAt, healthNow)
                    ? ` · ${retryLabel(selectedHealth.retryAt, healthNow)}`
                    : ""}
                </button>
                {healthOpen && (
                  <div
                    role="dialog"
                    aria-label="Provider health"
                    className="absolute bottom-full left-0 z-40 mb-2 w-72 max-w-[calc(100vw-2rem)] rounded-xl border border-border bg-surface p-3 shadow-xl"
                  >
                    <p className="text-xs font-medium text-foreground">
                      {selectedHealth.providerID}
                      {selectedHealth.account ? ` · account ${selectedHealth.account}` : ""} /{" "}
                      {selectedHealth.modelID}
                    </p>
                    <dl className="mt-2 grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-xs text-muted">
                      <dt>Health</dt>
                      <dd>{healthStateLabel(selectedHealth.state)}</dd>
                      {retryLabel(selectedHealth.retryAt, healthNow) && (
                        <>
                          <dt>Retry</dt>
                          <dd>{retryLabel(selectedHealth.retryAt, healthNow)}</dd>
                        </>
                      )}
                      <dt>Next fallback</dt>
                      <dd>
                        {selectedHealth.nextFallback
                          ? `${selectedHealth.nextFallback} (configured chain)`
                          : providerHealth?.failoverEnabled
                            ? "policy tier (decided at switch time)"
                            : "failover off"}
                      </dd>
                      {selectedHealth.quota && (
                        <>
                          <dt>Quota</dt>
                          <dd>
                            {selectedHealth.quota.remaining !== undefined
                              ? `${Math.round(selectedHealth.quota.remaining).toLocaleString()} left · `
                              : ""}
                            source {selectedHealth.quota.source}
                            {selectedHealth.quota.stale ? " · stale" : ""}
                          </dd>
                        </>
                      )}
                    </dl>
                  </div>
                )}
              </div>
            )}
            {voiceEnabled && (
              <button
                type="button"
                onClick={() => void toggleDictation()}
                disabled={disabled || sending}
                aria-pressed={dictation.phase !== "idle" || dictationStarting}
                aria-disabled={!voiceNative && dictation.phase === "idle" ? true : undefined}
                aria-label={
                  dictationStarting
                    ? "Starting dictation"
                    : dictation.phase === "recording"
                      ? "Finish dictation"
                      : dictation.phase === "transcribing"
                        ? "Cancel transcription"
                        : voiceNative
                          ? "Start dictation"
                          : "Voice dictation unavailable in the browser preview"
                }
                title={
                  dictationStarting
                    ? "Starting dictation…"
                    : dictation.phase === "recording"
                      ? "Finish dictation (Ctrl+D) · Esc cancels"
                      : dictation.phase === "transcribing"
                        ? "Cancel transcription (Ctrl+D or Esc)"
                        : voiceNative
                          ? "Dictate (Ctrl+D)"
                          : VOICE_DESKTOP_REQUIRED_MESSAGE
                }
                className={`ml-auto flex size-8 shrink-0 items-center justify-center rounded-full border outline-none transition-colors focus-visible:ring-2 focus-visible:ring-primary disabled:opacity-40 ${
                  dictation.phase === "recording"
                    ? "border-danger/40 bg-danger/10 text-danger hover:bg-danger/15"
                    : dictation.phase === "transcribing" || dictationStarting
                      ? "border-border bg-raised text-foreground"
                      : voiceNative
                        ? "border-border bg-canvas text-muted hover:bg-raised hover:text-foreground"
                        : "border-border bg-canvas text-muted opacity-60 hover:bg-raised hover:text-foreground"
                }`}
              >
                {dictation.phase === "transcribing" || dictationStarting ? (
                  <Icon name="loader" className="size-4 animate-spin" />
                ) : (
                  <Icon name="mic" className="size-[18px]" />
                )}
              </button>
            )}
            {busy && onStop ? (
              <button
                type="button"
                onClick={() => void onStop()}
                aria-label="Stop"
                title="Stop the running turn"
                className={`flex size-8 shrink-0 items-center justify-center rounded-full border border-border bg-canvas text-foreground outline-none transition-colors hover:border-danger hover:text-danger focus-visible:ring-2 focus-visible:ring-primary ${voiceEnabled ? "" : "ml-auto"}`}
              >
                <Icon name="stop" className="size-4" />
              </button>
            ) : (
              <button
                type="submit"
                disabled={
                  (text.trim().length === 0 &&
                    attachments.length === 0 &&
                    contextChips.length === 0) ||
                  sending ||
                  disabled
                }
                aria-label="Send message"
                title="Send message"
                className={`flex size-8 shrink-0 items-center justify-center rounded-full bg-accent text-onaccent outline-none transition-colors enabled:hover:opacity-90 focus-visible:ring-2 focus-visible:ring-primary disabled:bg-border disabled:text-muted ${voiceEnabled ? "" : "ml-auto"}`}
              >
                <Icon name="send" strokeWidth={2.2} className="size-4" />
              </button>
            )}
          </div>
        </div>
      </form>
      {stashOpen && (
        <div
          role="dialog"
          aria-label="Prompt stash"
          className="absolute bottom-full left-0 z-40 mb-2 flex max-h-80 w-80 max-w-[calc(100vw-2rem)] flex-col overflow-hidden rounded-xl border border-border bg-surface shadow-xl"
        >
          <div className="flex items-center gap-2 border-b border-border px-3 py-2">
            <span className="flex-1 text-xs font-medium text-foreground">Prompt stash</span>
            <button
              type="button"
              onClick={stashCurrent}
              disabled={text.trim() === ""}
              className="rounded-md border border-border bg-canvas px-2 py-1 text-2xs text-muted outline-none hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary disabled:opacity-40"
            >
              Stash current draft
            </button>
            <button
              type="button"
              onClick={() => setStashOpen(false)}
              aria-label="Close prompt stash"
              className="grid size-6 place-items-center rounded text-muted outline-none hover:bg-raised hover:text-foreground"
            >
              <Icon name="x" className="size-3.5" />
            </button>
          </div>
          <div className="min-h-0 overflow-y-auto p-1">
            {stash.length === 0 ? (
              <p className="px-2 py-2 text-2xs text-muted">
                Nothing stashed yet. Stash a draft to park it and recall it later.
              </p>
            ) : (
              stash.map((entry) => (
                <div
                  key={entry.id}
                  className="flex items-start gap-1 rounded-md px-1 py-1 hover:bg-raised"
                >
                  <button
                    type="button"
                    onClick={() => recallStash(entry)}
                    title="Recall (a non-empty current draft is stashed first)"
                    className="min-w-0 flex-1 text-left outline-none"
                  >
                    <span dir="auto" className="block truncate text-xs text-foreground">
                      {stashPreview(entry.text)}
                    </span>
                    <span className="block text-3xs text-muted">
                      {new Date(entry.createdAt).toLocaleString()}
                    </span>
                  </button>
                  <button
                    type="button"
                    onClick={() => persistStash(removeStashEntry(stash, entry.id))}
                    aria-label={`Delete stashed prompt: ${stashPreview(entry.text, 40)}`}
                    className="grid size-6 shrink-0 place-items-center rounded text-muted outline-none hover:bg-canvas hover:text-foreground"
                  >
                    <Icon name="trash" className="size-3.5" />
                  </button>
                </div>
              ))
            )}
          </div>
          <p className="border-t border-border px-3 py-2 text-3xs text-muted">
            {DRAFT_PRIVACY_NOTE} Drafts restore per thread after a restart.
          </p>
        </div>
      )}
      {modelOpen && (
        <div
          ref={modelPickerRef}
          role="dialog"
          aria-label="Choose a model"
          onKeyDown={onModelPickerKeyDown}
          style={{ width: layout.pickerWidth }}
          className="absolute bottom-full left-0 z-40 mb-2 flex max-w-[calc(100vw-2rem)] flex-col overflow-hidden rounded-xl border border-border bg-surface shadow-xl"
        >
          <div className="border-b border-border p-2">
            <input
              ref={modelSearchRef}
              value={modelSearch}
              onChange={(event) => setModelSearch(event.currentTarget.value)}
              onKeyDown={onModelSearchKeyDown}
              placeholder={`Search ${models.length} models, ${providerCount} providers…`}
              aria-label="Search models"
              className="h-8 w-full rounded-md border border-border bg-canvas px-2.5 text-xs text-foreground outline-none placeholder:text-muted focus:border-primary/70 focus-visible:ring-1 focus-visible:ring-primary"
            />
          </div>
          <div className="flex min-h-0">
            <div
              role="listbox"
              aria-label="Providers"
              style={{ width: layout.providerColumnWidth }}
              className="max-h-64 shrink-0 overflow-y-auto border-r border-border p-1"
            >
              {filteredGroups.length === 0 ? (
                <p className="px-2 py-2 text-2xs text-muted">No matches</p>
              ) : (
                filteredGroups.map((group) => {
                  const active = group.id === activeGroup?.id;
                  return (
                    <button
                      key={group.id || "default"}
                      type="button"
                      role="option"
                      aria-selected={active}
                      onClick={() => {
                        setActiveProviderId(group.id);
                        setActiveModelIndex(0);
                        modelSearchRef.current?.focus();
                      }}
                      className={`flex min-h-6 w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs ${
                        active ? "bg-accent/15 text-accent" : "text-foreground hover:bg-raised"
                      }`}
                    >
                      <ProviderLogo providerId={group.id} displayName={providerDisplayName(group.id)} />
                      <span dir="ltr" className="bidi-isolate min-w-0 flex-1 truncate">{group.name}</span>
                      <span className="shrink-0 text-3xs text-muted">{group.models.length}</span>
                    </button>
                  );
                })
              )}
            </div>
            <div
              ref={modelListRef}
              role="listbox"
              aria-label="Models"
              className="max-h-64 min-w-0 flex-1 overflow-y-auto p-1"
            >
              {activeGroup ? (
                activeGroup.models.map((option, index) => {
                  const selected = option.id === modelId && option.providerID === modelProviderId;
                  const active = index === activeModelPosition;
                  const badge = modelQuotaBadge(option, usageLimits);
                  return (
                    <button
                      key={option.id || "default"}
                      type="button"
                      role="option"
                      aria-selected={selected}
                      aria-label={modelQuotaDetail(
                        activeGroup?.id === FREE_GROUP_ID && option.providerID
                          ? `${option.name} · ${option.providerID}`
                          : option.name,
                        badge,
                      )}
                      title={modelQuotaDetail(option.name, badge)}
                      data-model-index={index}
                      onMouseEnter={() => setActiveModelIndex(index)}
                      onClick={() => chooseModel(option)}
                      className={`flex min-h-6 w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs ${
                        active ? "bg-accent/15 text-accent" : "text-foreground hover:bg-raised"
                      }`}
                    >
                      <ProviderLogo
                        providerId={option.providerID}
                        displayName={providerDisplayName(option.providerID)}
                        size={16}
                      />
                      <span dir="ltr" className="bidi-isolate min-w-0 flex-1 truncate">
                        {option.name}
                        {activeGroup?.id === FREE_GROUP_ID && option.providerID && (
                          <span className="text-muted"> · {option.providerID}</span>
                        )}
                      </span>
                      {badge && quotaBadgeVisible(badge) && <QuotaBadgeChip badge={badge} />}
                      {selected && <Icon name="check" className="size-3.5 shrink-0" />}
                    </button>
                  );
                })
              ) : (
                <p className="px-2 py-2 text-2xs text-muted">No models</p>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

function assistantText(message: MessageInfo): string {
  const parts = message.content ?? [];
  return parts
    .filter((part) => part.type === "text" && typeof part.text === "string")
    .map((part) => part.text ?? "")
    .join("\n");
}

/** Local `HH:MM` for a message timestamp. */
function clock(ms: number | undefined): string | null {
  if (!ms) return null;
  return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

function MessageTime({ ms }: { ms: number | undefined }) {
  const label = clock(ms);
  if (!label) return null;
  return (
    <time dateTime={new Date(ms!).toISOString()} dir="ltr" className="bidi-isolate text-3xs text-muted">
      {label}
    </time>
  );
}

/** One small square action in a message's action row. */
function ActionButton({
  icon,
  label,
  title,
  active = false,
  disabled = false,
  ariaHasPopup,
  ariaExpanded,
  onClick,
}: {
  icon: IconName;
  label: string;
  /** Tooltip; defaults to the label. May explain more (or why disabled). */
  title?: string;
  active?: boolean;
  disabled?: boolean;
  ariaHasPopup?: "menu";
  ariaExpanded?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={title ?? label}
      aria-pressed={active}
      aria-haspopup={ariaHasPopup}
      aria-expanded={ariaExpanded}
      disabled={disabled}
      onClick={onClick}
      className={`grid size-7 place-items-center rounded outline-none transition-colors hover:bg-surface hover:text-foreground focus-visible:ring-1 focus-visible:ring-accent disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:bg-transparent disabled:hover:text-muted ${
        active ? "text-accent" : "text-muted"
      }`}
    >
      <Icon name={icon} className="size-4" />
    </button>
  );
}

type Feedback = "up" | "down";
const FEEDBACK_KEY = "rally.message-feedback";

function readFeedback(): Record<string, Feedback> {
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(FEEDBACK_KEY) ?? "{}");
    return parsed !== null && typeof parsed === "object" ? (parsed as Record<string, Feedback>) : {};
  } catch {
    return {};
  }
}

function saveFeedback(id: string, value: Feedback | null): void {
  try {
    const all = readFeedback();
    if (value) all[id] = value;
    else delete all[id];
    window.localStorage.setItem(FEEDBACK_KEY, JSON.stringify(all));
  } catch {
    // Feedback is a local nicety; losing it is not an error.
  }
}

/** Rough Markdown → plain text, for pasting a reply somewhere without syntax. */
function plainText(markdown: string): string {
  return markdown
    .replace(/```[\w+-]*\n?/g, "")
    .replace(/`([^`]*)`/g, "$1")
    .replace(/\*\*([^*]*)\*\*/g, "$1")
    .replace(/[*_#>]/g, "")
    .trim();
}

/**
 * The row under a reply: copy, feedback, read-aloud and a menu. Feedback is
 * stored locally (the server has no rating endpoint), and the menu offers the
 * two things that are genuinely useful: quoting the reply and a plain-text copy.
 */
function MessageActions({
  message,
  text,
  metrics,
  hideElapsed = false,
}: {
  message: MessageInfo;
  text: string;
  /** Whole-turn metrics (elapsed, tok/s, tokens, cost); see lib/turnMetrics. */
  metrics?: TurnMetrics;
  /** The Worked-for header already shows elapsed; don't repeat it here. */
  hideElapsed?: boolean;
}) {
  const [copied, setCopied] = useState(false);
  const [metricsOpen, setMetricsOpen] = useState(false);
  const [feedback, setFeedback] = useState<Feedback | null>(
    () => readFeedback()[message.id] ?? null,
  );
  const [speaking, setSpeaking] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [shareOpen, setShareOpen] = useState(false);
  const [shareFeedback, setShareFeedback] = useState<
    "copied" | "downloaded" | "shared" | "failed" | null
  >(null);
  const readAloud = usePrefs().readAloud;
  const canSpeak =
    readAloud && typeof window !== "undefined" && "speechSynthesis" in window;

  const copy = (value: string) => {
    void copyText(value).then((ok) => {
      if (!ok) return;
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    });
  };
  const rate = (value: Feedback) => {
    const next = feedback === value ? null : value;
    setFeedback(next);
    saveFeedback(message.id, next);
  };
  const speak = () => {
    if (!canSpeak) return;
    if (speaking) {
      window.speechSynthesis.cancel();
      setSpeaking(false);
      return;
    }
    const utterance = new SpeechSynthesisUtterance(plainText(text));
    utterance.onend = () => setSpeaking(false);
    utterance.onerror = () => setSpeaking(false);
    window.speechSynthesis.cancel();
    window.speechSynthesis.speak(utterance);
    setSpeaking(true);
  };
  const quote = () => {
    window.dispatchEvent(new CustomEvent<string>("rally:quote", { detail: text }));
  };
  // Share has no public-link backend: copy / download / native sheet only,
  // the same honest routes as the user-message share menu.
  const canNativeShare =
    typeof navigator !== "undefined" && typeof navigator.share === "function";
  const shareCopy = () => {
    void copyText(text).then((ok) => setShareFeedback(ok ? "copied" : "failed"));
  };
  const shareDownload = () => {
    try {
      downloadTextFile(
        messageShareFilename(text),
        messageToMarkdown({ text, createdMs: message.time?.created }),
      );
      setShareFeedback("downloaded");
    } catch {
      setShareFeedback("failed");
    }
  };
  const shareNative = () => {
    void navigator
      .share(messageSharePayload(text))
      .then(() => setShareFeedback("shared"))
      .catch((cause: unknown) => {
        if (isShareAbort(cause)) setShareOpen(false);
        else setShareFeedback("failed");
      });
  };
  const metricsSummary = metrics ? turnMetricsSummary(metrics, { hideElapsed }) : "";
  const metricsDetailLines = metrics ? turnMetricsDetails(metrics) : [];

  return (
    <div className="relative flex flex-wrap items-center gap-0.5">
      <ActionButton icon={copied ? "check" : "copy"} label={copied ? "Copied" : "Copy"} onClick={() => copy(text)} />
      <ActionButton icon="thumbsUp" label="Good response" active={feedback === "up"} onClick={() => rate("up")} />
      <ActionButton icon="thumbsDown" label="Bad response" active={feedback === "down"} onClick={() => rate("down")} />
      {canSpeak && (
        <ActionButton
          icon="volume"
          label={speaking ? "Stop reading" : "Read aloud"}
          active={speaking}
          onClick={speak}
        />
      )}
      <ActionButton
        icon={shareFeedback && shareFeedback !== "failed" ? "check" : "share"}
        label="Share message"
        title="Share message (copy or download — no public link)"
        ariaHasPopup="menu"
        ariaExpanded={shareOpen}
        onClick={() => {
          setMenuOpen(false);
          setShareFeedback(null);
          setShareOpen((open) => !open);
        }}
      />
      <ActionButton
        icon="more"
        label="More actions"
        ariaHasPopup="menu"
        ariaExpanded={menuOpen}
        onClick={() => {
          setShareOpen(false);
          setMenuOpen((open) => !open);
        }}
      />
      <span className="ms-1 shrink-0 whitespace-nowrap">
        <MessageTime ms={message.time?.completed ?? message.time?.created} />
      </span>
      {metricsSummary && (
        <button
          type="button"
          aria-expanded={metricsOpen}
          aria-label={`Turn metrics: ${metricsSummary}. ${metricsDetailLines.join(" ")}`}
          title={metricsDetailLines.join("\n")}
          onClick={() => setMetricsOpen((open) => !open)}
          className="ms-1.5 rounded px-1 py-0.5 text-2xs tabular-nums text-muted outline-none transition-colors hover:bg-surface hover:text-foreground focus-visible:ring-1 focus-visible:ring-accent"
        >
          {metricsSummary}
        </button>
      )}
      {metricsOpen && metricsDetailLines.length > 0 && (
        <div className="w-full rounded-lg border border-border/60 bg-canvas/60 px-3 py-2 text-xs text-muted">
          {metricsDetailLines.map((line) => (
            <p key={line} className="tabular-nums [overflow-wrap:anywhere]">
              {line}
            </p>
          ))}
        </div>
      )}
      {shareOpen && (
        <>
          <div className="fixed inset-0 z-10" onClick={() => setShareOpen(false)} />
          <div
            role="menu"
            aria-label="Share message"
            className="absolute bottom-full left-0 z-20 mb-1 w-56 rounded-lg border border-border bg-raised p-1 shadow-xl"
          >
            <button
              type="button"
              role="menuitem"
              onClick={shareCopy}
              className="flex min-h-6 w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground hover:bg-surface"
            >
              <Icon
                name={shareFeedback === "copied" ? "check" : "copy"}
                className="size-3.5 shrink-0 text-muted"
              />
              {shareFeedback === "copied" ? "Copied" : "Copy message text"}
            </button>
            <button
              type="button"
              role="menuitem"
              onClick={shareDownload}
              className="flex min-h-6 w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground hover:bg-surface"
            >
              <Icon
                name={shareFeedback === "downloaded" ? "check" : "download"}
                className="size-3.5 shrink-0 text-muted"
              />
              {shareFeedback === "downloaded" ? "Downloaded" : "Download .md (this message)"}
            </button>
            {canNativeShare && (
              <button
                type="button"
                role="menuitem"
                onClick={shareNative}
                className="flex min-h-6 w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground hover:bg-surface"
              >
                <Icon
                  name={shareFeedback === "shared" ? "check" : "share"}
                  className="size-3.5 shrink-0 text-muted"
                />
                {shareFeedback === "shared" ? "Shared" : "Share…"}
              </button>
            )}
            {shareFeedback === "failed" && (
              <span role="alert" className="block px-2 py-1 text-2xs text-danger">
                That didn&apos;t work — try another option.
              </span>
            )}
            <span className="block px-2 py-1 text-2xs text-muted">
              No public link — rally has no share-link backend yet.
            </span>
          </div>
        </>
      )}
      {menuOpen && (
        <>
          <div className="fixed inset-0 z-10" onClick={() => setMenuOpen(false)} />
          <div
            role="menu"
            className="absolute bottom-full left-0 z-20 mb-1 w-44 rounded-lg border border-border bg-raised p-1 shadow-xl"
          >
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                quote();
                setMenuOpen(false);
              }}
              className="flex min-h-6 w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground hover:bg-surface"
            >
              Quote in reply
            </button>
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                copy(plainText(text));
                setMenuOpen(false);
              }}
              className="flex min-h-6 w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground hover:bg-surface"
            >
              Copy as plain text
            </button>
          </div>
        </>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Transcript: tool cards, subagent cards, synthetic results
//
// Parts render in content (stream) order — reasoning, text and tool calls
// interleaved exactly as the model produced them. Tool-part shape handling
// lives in lib/toolpart.ts; this section owns presentation and the live
// child-session state behind subagent cards.
// ---------------------------------------------------------------------------

/**
 * Tiny keyed external store: SSE updates for one child/tool re-render only
 * the card subscribed to that key, not the whole transcript.
 */
interface KeyedStore<T> {
  get: (id: string) => T | undefined;
  set: (id: string, value: T) => void;
  patch: (id: string, partial: Partial<T>) => void;
  subscribe: (id: string, listener: () => void) => () => void;
  keys: () => string[];
}

function createKeyedStore<T extends object>(): KeyedStore<T> {
  const values = new Map<string, T>();
  const listeners = new Map<string, Set<() => void>>();
  const notify = (id: string) => {
    for (const listener of [...(listeners.get(id) ?? [])]) listener();
  };
  return {
    get: (id) => values.get(id),
    set: (id, value) => {
      if (values.get(id) === value) return;
      values.set(id, value);
      notify(id);
    },
    patch: (id, partial) => {
      values.set(id, { ...(values.get(id) ?? ({} as T)), ...partial });
      notify(id);
    },
    subscribe: (id, listener) => {
      const set = listeners.get(id) ?? new Set();
      set.add(listener);
      listeners.set(id, set);
      return () => {
        set.delete(listener);
      };
    },
    keys: () => [...values.keys()],
  };
}

function useKeyedValue<T extends object>(store: KeyedStore<T>, id: string): T | undefined {
  return useSyncExternalStore(
    useCallback((listener: () => void) => store.subscribe(id, listener), [store, id]),
    useCallback(() => store.get(id), [store, id]),
  );
}

/** Tick once a second while `active`, for elapsed-time labels. */
function useNow(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [active]);
  return now;
}

/** Live state of one child (subagent) session, seeded over REST, patched by SSE. */
interface ChildLive {
  session?: SessionInfo;
  /** From GET /api/session/active; undefined when that lookup failed. */
  active?: boolean;
  activity?: string;
  snippet?: string;
  waitingApproval?: boolean;
  liveWorking?: boolean;
  liveTerminal?: "done" | "failed" | "cancelled";
}

type ChildStore = KeyedStore<ChildLive>;
type ProgressStore = KeyedStore<Record<string, unknown>>;

/** Latest synthetic result per child, derived from the transcript itself. */
interface SyntheticInfo {
  state: SyntheticState;
  agent?: string;
  time?: number;
}

function StatusIndicator({ status }: { status: ToolStatus }) {
  if (status === "streaming" || status === "running") {
    return (
      <span
        aria-hidden="true"
        className="size-3 shrink-0 animate-spin rounded-full border border-muted border-t-transparent"
      />
    );
  }
  if (status === "completed") {
    return <Icon name="check" className="size-3 shrink-0 text-success" />;
  }
  if (status === "error") {
    return <Icon name="x" className="size-3 shrink-0 text-danger" />;
  }
  return <Icon name="circle" className="size-3 shrink-0 text-muted" />;
}

function Chip({
  children,
  tone = "muted",
}: {
  children: ReactNode;
  tone?: "muted" | "success" | "danger" | "warning";
}) {
  const tones = {
    muted: "border-border/60 text-muted",
    success: "border-success/40 text-success",
    danger: "border-danger/40 text-danger",
    warning: "border-warning/40 text-warning",
  } as const;
  return (
    <span
      dir="ltr"
      className={`bidi-isolate shrink-0 rounded border px-1 py-px font-mono text-3xs ${tones[tone]}`}
    >
      {children}
    </span>
  );
}

const PRE_CLASS =
  "bidi-isolate max-h-44 overflow-auto whitespace-pre-wrap break-words rounded-md bg-surface px-2.5 py-2 text-left font-mono text-11 leading-[1.5] text-foreground/90";

interface LightboxImage {
  src: string;
  name?: string;
}

type OpenImage = (image: LightboxImage) => void;

/** Full-screen image viewer: click anywhere or press Escape to close. */
function ImageLightbox({
  image,
  onClose,
}: {
  image: LightboxImage;
  onClose: () => void;
}) {
  useEffect(() => {
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onClose]);
  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={image.name ?? "Image"}
      onClick={onClose}
      className="fixed inset-0 z-50 flex flex-col items-center justify-center gap-3 bg-black/85 p-6"
    >
      <button
        type="button"
        onClick={onClose}
        aria-label="Close image"
        className="absolute right-4 top-4 grid size-9 place-items-center rounded-full bg-white/10 text-white outline-none hover:bg-white/20 focus-visible:ring-2 focus-visible:ring-white"
      >
        <Icon name="x" className="size-5" />
      </button>
      <img
        src={image.src}
        alt={image.name ?? "Attached image"}
        className="max-h-[85vh] max-w-[92vw] rounded-lg object-contain"
      />
      {image.name && (
        <p dir="ltr" className="bidi-isolate max-w-[92vw] truncate text-sm text-white/85">
          {image.name}
        </p>
      )}
    </div>
  );
}

/**
 * A real, loadable href for a stored file, or null when the transcript
 * only knows its name/path (a mention, a workspace path): those get a
 * copy-path action instead of a dead link. Exported for tests.
 */
export function storedFileHref(file: StoredFileAttachment): string | null {
  if (file.data && file.mime) return `data:${file.mime};base64,${file.data}`;
  const uri = file.uri?.trim();
  if (!uri) return null;
  if (uri.startsWith("media:")) {
    const hash = uri.slice("media:".length);
    return hash ? mediaUrl(hash) : null;
  }
  if (/^(https?:|data:|blob:)/.test(uri)) return uri;
  return null;
}

/**
 * One stored attachment in the transcript as a file card: icon, name and
 * an `Open ⌄` menu whose entries are only the actions that are real for
 * this file (view image / open link / download / copy path). Images keep
 * their inline preview above the card row.
 */
function StoredFileView({
  file,
  onOpenImage,
  grouped = false,
}: {
  file: StoredFileAttachment;
  onOpenImage: OpenImage;
  /** Inside a grouped multi-file card: no own border/radius. */
  grouped?: boolean;
}) {
  const [menuOpen, setMenuOpen] = useState(false);
  const [copied, setCopied] = useState(false);
  const wrapRef = useRef<HTMLSpanElement>(null);
  useDismiss(menuOpen, () => setMenuOpen(false));
  useEffect(() => {
    if (!menuOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      if (!wrapRef.current?.contains(event.target as Node)) setMenuOpen(false);
    };
    document.addEventListener("pointerdown", onPointerDown);
    return () => document.removeEventListener("pointerdown", onPointerDown);
  }, [menuOpen]);

  const src = (file.mime ?? "").startsWith("image/") ? storedFileImageSrc(file) : null;
  const href = storedFileHref(file);
  const name = file.name ?? file.uri ?? "Attached file";
  const isImage = src !== null;
  const copyPath = () => {
    void copyText(file.uri ?? name).then((ok) => {
      if (!ok) return;
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    });
  };
  const menuItemClass =
    "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-start text-xs text-foreground outline-none hover:bg-raised focus-visible:ring-1 focus-visible:ring-accent";
  return (
    <div
      className={`flex w-full min-w-0 max-w-md flex-col gap-2 ${
        grouped ? "px-3 py-2.5" : "rounded-xl border border-border bg-canvas px-3 py-2.5"
      }`}
    >
      {src && (
        <button
          type="button"
          onClick={() => onOpenImage({ src, name: file.name })}
          aria-label={`View ${name}`}
          className="block max-w-full self-start overflow-hidden rounded-lg outline-none focus-visible:ring-2 focus-visible:ring-primary"
        >
          <img
            src={src}
            alt={name}
            className="max-h-64 w-auto max-w-full rounded-lg border border-border/60 object-contain"
          />
        </button>
      )}
      <div className="flex min-w-0 items-center gap-2.5">
        <span className="grid size-8 shrink-0 place-items-center rounded-lg bg-surface text-muted">
          <Icon name={isImage ? "image" : "file"} className="size-4" />
        </span>
        <span className="min-w-0 flex-1">
          <span dir="ltr" title={name} className="bidi-isolate block truncate text-xs font-medium text-foreground">
            {name}
          </span>
          {file.mime && (
            <span dir="ltr" className="bidi-isolate block truncate text-3xs text-muted">
              {file.mime}
            </span>
          )}
        </span>
        <span ref={wrapRef} className="relative shrink-0">
          <button
            type="button"
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            aria-label={`Open ${name}`}
            onClick={() => {
              setCopied(false);
              setMenuOpen((open) => !open);
            }}
            className="flex h-7 items-center gap-1 rounded-md px-2 text-xs font-medium text-muted outline-none transition-colors hover:bg-surface hover:text-foreground focus-visible:ring-1 focus-visible:ring-accent"
          >
            Open
            <Icon
              name="chevronDown"
              className={`size-3.5 transition-transform ${menuOpen ? "rotate-180" : ""}`}
            />
          </button>
          {menuOpen && (
            <span
              role="menu"
              aria-label={`Open ${name}`}
              className="absolute end-0 top-full z-30 mt-1 block w-52 rounded-lg border border-border bg-surface p-1 shadow-lg"
            >
              {src && (
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    onOpenImage({ src, name: file.name });
                  }}
                  className={menuItemClass}
                >
                  <Icon name="image" className="size-3.5 shrink-0 text-muted" />
                  View image
                </button>
              )}
              {href && (
                <a
                  role="menuitem"
                  href={href}
                  target="_blank"
                  rel="noreferrer"
                  onClick={() => setMenuOpen(false)}
                  className={menuItemClass}
                >
                  <Icon name="external" className="size-3.5 shrink-0 text-muted" />
                  Open in new tab
                </a>
              )}
              {href && (
                <a
                  role="menuitem"
                  href={href}
                  download={file.name ?? undefined}
                  onClick={() => setMenuOpen(false)}
                  className={menuItemClass}
                >
                  <Icon name="download" className="size-3.5 shrink-0 text-muted" />
                  Download
                </a>
              )}
              <button type="button" role="menuitem" onClick={copyPath} className={menuItemClass}>
                <Icon
                  name={copied ? "check" : "copy"}
                  className="size-3.5 shrink-0 text-muted"
                />
                {copied ? "Copied" : file.uri ? "Copy path" : "Copy name"}
              </button>
            </span>
          )}
        </span>
      </div>
    </div>
  );
}

/**
 * A user message's attachments: one file is a lone card; several group
 * into one card list with an `N items` footer.
 */
function UserFileList({
  files,
  onOpenImage,
}: {
  files: StoredFileAttachment[];
  onOpenImage: OpenImage;
}) {
  if (files.length === 1) {
    return <StoredFileView file={files[0]!} onOpenImage={onOpenImage} />;
  }
  return (
    <div className="w-full min-w-0 max-w-md rounded-xl border border-border bg-canvas">
      <div className="divide-y divide-border/60">
        {files.map((file, index) => (
          <StoredFileView
            key={`${file.name ?? file.uri ?? "file"}:${index}`}
            file={file}
            onOpenImage={onOpenImage}
            grouped
          />
        ))}
      </div>
      <p className="border-t border-border/60 px-3 py-1.5 text-2xs text-muted">
        {files.length} items
      </p>
    </div>
  );
}

/** Normalize an assistant `file` part (flat or nested) to a stored file. */
function storedFileFromPart(part: Record<string, unknown>): StoredFileAttachment {
  const nested =
    part.file !== null && typeof part.file === "object"
      ? (part.file as Record<string, unknown>)
      : part;
  const str = (...values: unknown[]): string | undefined =>
    values.find((value): value is string => typeof value === "string" && value.length > 0);
  return {
    data: str(nested.data),
    mime: str(nested.mime, nested.mediaType, nested.contentType),
    uri: str(nested.uri, nested.url),
    name: str(nested.name, nested.filename),
    ...(nested.source !== undefined
      ? { source: nested.source as StoredFileAttachment["source"] }
      : {}),
    ...(nested.mention !== undefined
      ? { mention: nested.mention as StoredFileAttachment["mention"] }
      : {}),
  };
}

/** Expanded detail shared by tool cards: rich sections, input, output. */
function ToolDetail({
  tool,
  onOpenImage,
}: {
  tool: NormalizedTool;
  onOpenImage: OpenImage;
}) {
  const todos = toolTodos(tool);
  const nested = nestedToolCalls(tool);
  const questions = questionAnswers(tool);
  const files = diffFiles(tool);
  const output = toolOutputText(tool);
  const outputFiles = toolOutputFiles(tool);
  const exit = exitInfo(tool);
  const rows = inputRows(tool).filter((row) => {
    // Rows already rendered richly above would duplicate as raw JSON.
    if (todos.length > 0 && row.key === "todos") return false;
    if (questions.length > 0 && row.key === "questions") return false;
    return true;
  });
  const facts: string[] = [];
  const matches = tool.metadata.matches;
  if (typeof matches === "number") facts.push(`${matches} match${matches === 1 ? "" : "es"}`);
  else if (Array.isArray(matches)) facts.push(`${matches.length} matches`);
  if (typeof tool.metadata.count === "number") facts.push(`${tool.metadata.count} files`);
  if (typeof tool.metadata.provider === "string") facts.push(`via ${tool.metadata.provider}`);
  if (tool.name === "experimental_image_generate") {
    if (typeof tool.metadata.model === "string") facts.push(tool.metadata.model);
    if (typeof tool.metadata.path === "string") {
      facts.push(`saves to ${tool.metadata.path} (+ real extension)`);
    }
  }
  if (exit?.truncated) facts.push("output truncated");
  if (typeof tool.metadata.pid === "number") facts.push(`pid ${tool.metadata.pid}`);
  const executeError =
    typeof tool.metadata.error === "string"
      ? tool.metadata.error
      : tool.metadata.error !== null &&
          typeof tool.metadata.error === "object" &&
          typeof (tool.metadata.error as Record<string, unknown>).message === "string"
        ? ((tool.metadata.error as Record<string, unknown>).message as string)
        : undefined;

  return (
    <div className="flex flex-col gap-2 py-2 ps-6">
      {facts.length > 0 && <p className="text-3xs text-muted">{facts.join(" · ")}</p>}
      {executeError && <p className="text-3xs text-danger">{executeError}</p>}

      {todos.length > 0 && (
        <ul className="flex flex-col gap-0.5">
          {todos.map((todo, index) => (
            <li key={index} className="flex items-start gap-1.5 text-xs">
              {todo.status === "completed" ? (
                <Icon name="check" className="mt-0.5 size-3 shrink-0 text-success" />
              ) : todo.status === "in_progress" ? (
                <span
                  aria-hidden="true"
                  className="mt-1 size-2 shrink-0 animate-pulse rounded-full bg-warning"
                />
              ) : todo.status === "cancelled" ? (
                <Icon name="x" className="mt-0.5 size-3 shrink-0 text-muted" />
              ) : (
                <Icon name="circle" className="mt-0.5 size-3 shrink-0 text-muted" />
              )}
              <span
                dir="auto"
                className={
                  todo.status === "completed" || todo.status === "cancelled"
                    ? "text-muted line-through"
                    : "text-foreground/90"
                }
              >
                {todo.content}
              </span>
              <span className="shrink-0 text-3xs text-muted">{todo.status.replace(/_/g, " ")}</span>
            </li>
          ))}
        </ul>
      )}

      {nested.length > 0 && (
        <ul className="flex flex-col gap-0.5">
          {nested.map((call, index) => (
            <li key={index} className="flex min-w-0 items-center gap-1.5 text-xs">
              <Icon name={call.icon} className="size-3 shrink-0 text-muted" />
              <span className="shrink-0 font-medium text-foreground/80">{call.label}</span>
              {nestedInputSummary(call.input) && (
                <span dir="ltr" className="bidi-isolate min-w-0 flex-1 truncate font-mono text-3xs text-muted">
                  {nestedInputSummary(call.input)}
                </span>
              )}
              <span className="ml-auto flex shrink-0 items-center gap-1 text-3xs text-muted">
                <StatusIndicator status={call.status} />
                {call.status === "unknown" && call.rawStatus
                  ? `Unknown (${call.rawStatus})`
                  : call.status}
              </span>
            </li>
          ))}
        </ul>
      )}

      {questions.length > 0 && (
        <div className="flex flex-col gap-1">
          {questions.map((entry, index) => (
            <div key={index} className="text-xs">
              {(entry.header || entry.question) && (
                <p dir="auto" className="text-foreground/90">
                  {entry.header && <span className="font-medium">{entry.header}: </span>}
                  {entry.question}
                </p>
              )}
              {entry.answers.length > 0 ? (
                <p dir="auto" className="text-muted">
                  → {entry.answers.join(", ")}
                </p>
              ) : (
                <p className="text-muted">No answer recorded.</p>
              )}
            </div>
          ))}
        </div>
      )}

      {files.length > 0 && (
        <ul className="flex flex-col gap-1">
          {files.map((file) => (
            <li key={file.file} className="min-w-0">
              <div className="flex items-center gap-1.5 text-xs">
                <span dir="ltr" className="bidi-isolate min-w-0 truncate font-mono text-foreground/90">
                  {file.file}
                </span>
                {file.status && <span className="shrink-0 text-3xs text-muted">{file.status}</span>}
                {(file.additions !== undefined || file.deletions !== undefined) && (
                  <span dir="ltr" className="bidi-isolate ml-auto shrink-0 font-mono text-3xs">
                    <span className="text-success">+{file.additions ?? 0}</span>{" "}
                    <span className="text-danger">−{file.deletions ?? 0}</span>
                  </span>
                )}
              </div>
              {file.patch && (
                <pre dir="ltr" className={`${PRE_CLASS} mt-0.5 max-h-40`}>
                  {file.patch}
                </pre>
              )}
            </li>
          ))}
        </ul>
      )}

      {rows.length > 0 && (
        <dl className="flex flex-col gap-0.5">
          {rows.map((row) => (
            <div key={row.key} className={row.multiline ? "flex flex-col gap-0.5" : "flex gap-1.5"}>
              <dt className="shrink-0 font-mono text-3xs text-muted">{row.key}</dt>
              {row.multiline ? (
                <dd>
                  <pre dir="ltr" className={`${PRE_CLASS} max-h-36`}>
                    {row.value.trimEnd()}
                  </pre>
                </dd>
              ) : (
                <dd dir="ltr" className="bidi-isolate min-w-0 break-all font-mono text-11 text-foreground/90">
                  {row.value}
                </dd>
              )}
            </div>
          ))}
        </dl>
      )}
      {tool.inputRaw !== null && (
        <pre dir="ltr" className={`${PRE_CLASS} max-h-36`}>
          {tool.inputRaw.trimEnd()}
        </pre>
      )}

      {output && (
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <span className="font-mono text-3xs text-muted">output</span>
            <button
              type="button"
              aria-label="Copy tool output"
              title="Copy output"
              onClick={() => void copyText(output)}
              className="ml-auto flex min-h-5 items-center rounded px-1.5 text-3xs text-muted outline-none hover:bg-raised hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary"
            >
              Copy
            </button>
          </div>
          <pre dir="ltr" className={`${PRE_CLASS} mt-0.5 max-h-44`}>
            {output.trimEnd()}
          </pre>
        </div>
      )}
      {outputFiles.map((file, index) => {
        const uri = file.uri ?? "";
        const isImage = (file.mime ?? "").startsWith("image/");
        const linkable = /^(https?:|data:|blob:)/.test(uri);
        return (
          <div key={index} className="flex flex-col gap-1">
            {isImage && linkable ? (
              <button
                type="button"
                onClick={() => onOpenImage({ src: uri, name: file.name })}
                aria-label={`View ${file.name ?? "tool output image"}`}
                className="block max-w-full overflow-hidden rounded outline-none focus-visible:ring-2 focus-visible:ring-primary"
              >
                <img
                  src={uri}
                  alt={file.name ?? "Tool output image"}
                  className="max-h-64 w-auto max-w-full rounded border border-border/60 object-contain"
                />
              </button>
            ) : null}
            <span dir="ltr" className="bidi-isolate min-w-0 truncate font-mono text-3xs text-muted">
              {linkable ? (
                <a href={uri} target="_blank" rel="noreferrer" className="text-accent hover:underline">
                  {file.name ?? uri}
                </a>
              ) : (
                (file.name ?? uri)
              )}
              {file.mime ? ` · ${file.mime}` : ""}
            </span>
          </div>
        );
      })}

      {rows.length === 0 &&
        tool.inputRaw === null &&
        !output &&
        outputFiles.length === 0 &&
        todos.length === 0 &&
        nested.length === 0 &&
        questions.length === 0 &&
        files.length === 0 && <p className="text-3xs text-muted">No details recorded.</p>}
    </div>
  );
}

/**
 * The full raw payload behind a tool row, for the raw-output modal:
 * input, output, metadata and status exactly as normalized from the
 * server part (never re-derived or trimmed). Exported for tests.
 */
export function rawToolPayload(tool: NormalizedTool): Record<string, unknown> {
  return {
    tool: tool.name,
    id: tool.id || undefined,
    status: tool.rawStatus || tool.status,
    input: tool.input ?? tool.inputRaw ?? undefined,
    output: toolOutputText(tool) || undefined,
    content: tool.content.length > 0 ? tool.content : undefined,
    metadata: Object.keys(tool.metadata).length > 0 ? tool.metadata : undefined,
    error: tool.error ?? undefined,
    executed: tool.executed,
    time: tool.time,
  };
}

/** True for the web-search tool, however namespaced (`mcp__x__websearch`). */
function isWebSearchTool(tool: NormalizedTool): boolean {
  return tool.name === "websearch" || tool.name.endsWith("__websearch") || tool.name.endsWith(".websearch");
}

/** Row label: a running web search says so, with the query as its summary. */
function toolRowLabel(tool: NormalizedTool): string {
  if (isWebSearchTool(tool) && isToolActive(tool.status)) return "Searching the web";
  return tool.label;
}

/** Modal with the tool's full raw JSON: copy, close, scroll. */
function RawToolModal({ tool, onClose }: { tool: NormalizedTool; onClose: () => void }) {
  const [copied, setCopied] = useState(false);
  const json = useMemo(() => {
    try {
      return JSON.stringify(rawToolPayload(tool), null, 2);
    } catch {
      return String(rawToolPayload(tool));
    }
  }, [tool]);
  useEffect(() => {
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onClose]);
  const title = `Raw ${tool.name} tool output`;
  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label={title}
        onClick={(event) => event.stopPropagation()}
        className="flex max-h-[85vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-border bg-surface shadow-2xl"
      >
        <div className="flex items-center gap-2 border-b border-border/60 px-4 py-3">
          <h2 dir="ltr" className="bidi-isolate min-w-0 flex-1 truncate text-sm font-medium text-foreground">
            {title}
          </h2>
          <button
            type="button"
            aria-label="Copy raw tool output"
            title="Copy raw JSON"
            onClick={() =>
              void copyText(json).then((ok) => {
                if (!ok) return;
                setCopied(true);
                window.setTimeout(() => setCopied(false), 1200);
              })
            }
            className="grid size-7 shrink-0 place-items-center rounded text-muted outline-none hover:bg-raised hover:text-foreground focus-visible:ring-1 focus-visible:ring-accent"
          >
            <Icon name={copied ? "check" : "copy"} className="size-4" />
          </button>
          <button
            type="button"
            aria-label="Close raw tool output"
            title="Close"
            autoFocus
            onClick={onClose}
            className="grid size-7 shrink-0 place-items-center rounded text-muted outline-none hover:bg-raised hover:text-foreground focus-visible:ring-1 focus-visible:ring-accent"
          >
            <Icon name="x" className="size-4" />
          </button>
        </div>
        <pre
          dir="ltr"
          className="bidi-isolate min-h-0 flex-1 overflow-auto whitespace-pre-wrap break-words px-4 py-3 text-left font-mono text-11 leading-[1.55] text-foreground/90"
        >
          {json}
        </pre>
      </div>
    </div>
  );
}

/** The `{ }` raw-output button that sits at the end of a tool row. */
function RawToolButton({ tool }: { tool: NormalizedTool }) {
  const [open, setOpen] = useState(false);
  const close = useCallback(() => setOpen(false), []);
  return (
    <>
      <button
        type="button"
        aria-label={`Raw ${tool.name} tool output`}
        title="Raw tool output (JSON)"
        onClick={() => setOpen(true)}
        className="mt-0.5 grid size-6 shrink-0 place-items-center rounded font-mono text-3xs text-muted opacity-70 outline-none transition-opacity hover:bg-surface hover:text-foreground hover:opacity-100 focus-visible:opacity-100 focus-visible:ring-1 focus-visible:ring-accent"
      >
        {"{ }"}
      </button>
      {open && <RawToolModal tool={tool} onClose={close} />}
    </>
  );
}

/**
 * One tool call as a plain activity row: what ran, its status, timing and
 * exit/diff facts, the error message when it failed, details expanding
 * inline, and a raw-JSON button. No card, no border. Output is only
 * mounted as text, never as HTML.
 */
function ToolCard({
  tool: rawTool,
  progressStore,
  onOpenImage,
}: {
  tool: NormalizedTool;
  progressStore: ProgressStore;
  onOpenImage: OpenImage;
}) {
  const progress = useKeyedValue(progressStore, rawTool.id);
  const tool = withProgressMetadata(rawTool, progress);
  const active = isToolActive(tool.status);
  const now = useNow(active);
  const summary = toolSummary(tool);
  const duration = toolDurationMs(tool, now);
  const exit = exitInfo(tool);
  const diff = diffTotals(tool);
  const ack = isBackgroundAck(tool);
  const failed = tool.status === "error";

  return (
    <div className="flex min-w-0 items-start gap-1">
      <details className="group/tool min-w-0 flex-1">
        <summary
          className={`flex min-h-7 cursor-pointer select-none items-center gap-2 py-1 text-xs [&::-webkit-details-marker]:hidden ${
            failed ? "text-danger" : "text-muted"
          }`}
        >
          <Icon name={tool.icon} className="size-3.5 shrink-0 opacity-80" />
          <span
            className={`shrink-0 font-medium ${
              failed ? "font-semibold text-danger" : "text-foreground/80"
            }`}
          >
            {toolRowLabel(tool)}
          </span>
          {summary ? (
            <span dir="ltr" className="bidi-isolate min-w-0 flex-1 truncate text-left font-mono text-11">
              {summary}
            </span>
          ) : (
            <span className="flex-1" />
          )}
          {diff && (
            <span dir="ltr" className="bidi-isolate shrink-0 font-mono text-11">
              <span className="text-success">+{diff.additions}</span>{" "}
              <span className="text-danger">−{diff.deletions}</span>
            </span>
          )}
          {exit && (
            <span
              dir="ltr"
              className={`bidi-isolate shrink-0 font-mono text-11 ${exit.ok ? "text-success" : "text-danger"}`}
            >
              {exit.label}
            </span>
          )}
          {duration !== null && (
            <span dir="ltr" className="bidi-isolate shrink-0 font-mono text-11 tabular-nums">
              {formatDuration(duration)}
            </span>
          )}
          <span className={`flex shrink-0 items-center gap-1 ${failed ? "text-danger" : "text-muted"}`}>
            <StatusIndicator status={ack ? "running" : tool.status} />
            {ack || tool.status !== "completed" ? (
              ack ? "Started · background" : statusLabel(tool)
            ) : (
              <span className="sr-only">Completed</span>
            )}
          </span>
          <Icon
            name="chevronRight"
            className="size-3 shrink-0 opacity-60 transition-transform group-open/tool:rotate-90"
          />
        </summary>
        <ToolDetail tool={tool} onOpenImage={onOpenImage} />
        {failed && tool.error && (
          <p dir="auto" className="py-1 ps-6 text-xs text-danger">
            {tool.error.message}
            {tool.error.type ? <span className="text-danger/70"> ({tool.error.type})</span> : null}
          </p>
        )}
      </details>
      <RawToolButton tool={tool} />
    </div>
  );
}

/**
 * Thumbnails for one viewed image. The server's read result carries no
 * file URI (text only), so workspace images load through the
 * authenticated fs.read route; content URIs pass through when present.
 */
function ViewedImageThumbs({
  tool,
  directory,
  onOpenImage,
}: {
  tool: NormalizedTool;
  directory?: string;
  onOpenImage: OpenImage;
}) {
  const files = viewedImageFiles(tool);
  const inputPath =
    typeof tool.input?.path === "string"
      ? tool.input.path
      : typeof tool.input?.filePath === "string"
        ? tool.input.filePath
        : undefined;
  const relative = generatedImageRelativePath(directory, inputPath);
  const [src, setSrc] = useState<string | null>(null);
  useEffect(() => {
    if (!src && files[0]?.uri) setSrc(files[0].uri);
  }, [src, files]);
  useEffect(() => {
    if (src || !directory || !relative) return;
    let live = true;
    fileUrl(directory, relative)
      .then((url) => live && setSrc(url))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [src, directory, relative]);
  const name = inputPath?.split("/").pop() ?? files[0]?.name ?? "Viewed image";
  if (!src) {
    return (
      <p className="py-0.5 text-xs text-muted" title={inputPath}>
        {name}
      </p>
    );
  }
  return (
    <div className="flex !w-auto shrink-0 flex-wrap gap-2 py-0.5">
      <button
        type="button"
        onClick={() => onOpenImage({ src, name })}
        aria-label={`View ${name}`}
        title={name}
        className="block overflow-hidden rounded-lg outline-none focus-visible:ring-2 focus-visible:ring-primary"
      >
        <img
          src={src}
          alt={name}
          className="h-24 w-auto max-w-40 rounded-lg border border-border/60 object-cover"
        />
      </button>
    </div>
  );
}

/**
 * A consecutive run of tool calls/thoughts behind one muted summary row
 * (tiny icon, counts, chevron — no `+`, no box). Expanding shows plain
 * indented activity rows with generous spacing; each row keeps its own
 * inline detail. Running work names the active tool on the summary row
 * itself (a running web search reads `Searching the web · <query>`);
 * failed work turns the row red without auto-expanding over narration.
 */
function ToolGroup({
  entries,
  stores,
  onOpenImage,
  directory,
}: {
  entries: Array<AssistantGroupEntry<MessagePartInfo>>;
  stores: TranscriptStores;
  onOpenImage: OpenImage;
  directory?: string;
}) {
  const [expanded, setExpanded] = useState(false);
  const regionID = useId();
  const tools = entries.flatMap((entry) => (entry.kind === "tool" ? [entry.tool] : []));
  const summary = summarizeToolGroup(
    tools,
    entries.filter((entry) => entry.kind === "thought").length,
  );
  const activeTool = tools.find((tool) => isToolActive(tool.status));
  const failed = summary.failed > 0;
  return (
    <div className="min-w-0">
      <button
        type="button"
        aria-expanded={expanded}
        aria-controls={expanded ? regionID : undefined}
        aria-label={`${expanded ? "Collapse" : "Expand"} ${summary.title}${summary.labels ? `: ${summary.labels}` : ""}${summary.statusText ? `. ${summary.statusText}` : ""}`}
        onClick={() => setExpanded((value) => !value)}
        className={`flex min-h-8 w-full cursor-pointer select-none items-center gap-2 py-1 text-left text-xs outline-none focus-visible:ring-2 focus-visible:ring-primary ${
          failed ? "text-danger" : "text-muted hover:text-foreground"
        }`}
      >
        <Icon
          name={tools[0]?.icon ?? "spark"}
          className="size-3.5 shrink-0 opacity-80"
        />
        <span
          className={`shrink-0 font-medium ${
            failed ? "font-semibold text-danger" : "text-foreground/75"
          }`}
        >
          {summary.title}
        </span>
        {activeTool ? (
          <span className="flex min-w-0 flex-1 items-center gap-1.5">
            <StatusIndicator status={activeTool.status} />
            <span className="shrink-0">{toolRowLabel(activeTool)}</span>
            {toolSummary(activeTool) && (
              <span dir="ltr" className="bidi-isolate min-w-0 truncate text-left font-mono text-11">
                {toolSummary(activeTool)}
              </span>
            )}
          </span>
        ) : summary.statusText ? (
          <span
            className={`flex min-w-0 flex-1 items-center gap-1 ${failed ? "text-danger" : "text-muted"}`}
          >
            <StatusIndicator status={summary.status} />
            <span className="truncate">{summary.statusText}</span>
          </span>
        ) : (
          <span className="flex-1" />
        )}
        <Icon
          name="chevronRight"
          className={`size-3.5 shrink-0 opacity-60 transition-transform ${expanded ? "rotate-90" : ""}`}
        />
      </button>
      {expanded && (
        <div id={regionID} className="ms-[7px] flex flex-wrap gap-2 border-s border-border/60 py-1.5 ps-4 [&>*]:w-full">
          {entries.map((entry) => {
            if (entry.kind === "thought") {
              return (
                <details
                  key={`thought:${"messageId" in entry ? entry.messageId : ""}:${entry.index}`}
                  className="group/thought text-xs text-muted"
                >
                  <summary className="flex min-h-7 cursor-pointer select-none items-center gap-2 py-1 outline-none focus-visible:ring-2 focus-visible:ring-primary [&::-webkit-details-marker]:hidden">
                    <Icon name="spark" className="size-3.5 shrink-0 opacity-80" />
                    <span className="font-medium text-foreground/75">Thinking</span>
                    <Icon
                      name="chevronRight"
                      className="size-3 shrink-0 opacity-60 transition-transform group-open/thought:rotate-90"
                    />
                  </summary>
                  <div className="py-1.5 ps-6">
                    {entry.text ? <Markdown text={entry.text} size="compact" /> : <p>Thinking…</p>}
                  </div>
                </details>
              );
            }
            const { tool, index } = entry;
            if (isImageViewTool(tool)) {
              return (
                <ViewedImageThumbs
                  key={tool.id || `${"messageId" in entry ? entry.messageId : ""}:${index}`}
                  tool={tool}
                  directory={directory}
                  onOpenImage={onOpenImage}
                />
              );
            }
            if (isSubagentTool(tool)) {
              const childID = subagentSpawn(tool)?.childID;
              return (
                <SubagentCard
                  key={tool.id || `${"messageId" in entry ? entry.messageId : ""}:${index}`}
                  tool={tool}
                  childStore={stores.childStore}
                  synthetic={childID ? stores.syntheticByChild.get(childID) : undefined}
                />
              );
            }
            return (
              <ToolCard
                key={tool.id || `${"messageId" in entry ? entry.messageId : ""}:${index}`}
                tool={tool}
                progressStore={stores.progressStore}
                onOpenImage={onOpenImage}
              />
            );
          })}
        </div>
      )}
    </div>
  );
}

const CHILD_STATUS_TONES: Record<ChildStatus, string> = {
  working: "text-warning",
  waiting: "text-warning",
  done: "text-success",
  failed: "text-danger",
  cancelled: "text-muted",
  unknown: "text-muted",
};

/**
 * A spawned subagent as its own card. A completed spawn part only means the
 * child exists; the status here comes from the child session, the active
 * set, live SSE activity and the synthetic result — or stays honestly
 * "Status unknown" when none of those say anything.
 */
function SubagentCard({
  tool,
  childStore,
  synthetic,
}: {
  tool: NormalizedTool;
  childStore: ChildStore;
  synthetic?: SyntheticInfo;
}) {
  const spawn = subagentSpawn(tool);
  const childID = spawn?.childID ?? "";
  const live = useKeyedValue(childStore, childID);
  const input = subagentInput(tool);
  const status: ChildStatus =
    tool.status === "error"
      ? "failed"
      : deriveChildStatus({
          active: live?.active,
          syntheticState: synthetic?.state,
          outcome: live?.session?.outcome,
          waitingApproval: live?.waitingApproval,
          liveWorking: live?.liveWorking,
          liveTerminal: live?.liveTerminal,
        });
  const ticking = status === "working" || status === "waiting" || isToolActive(tool.status);
  const now = useNow(ticking);

  const name =
    input.name ??
    live?.session?.metadata?.agentName ??
    input.agent ??
    synthetic?.agent ??
    live?.session?.agent ??
    "Subagent";
  const agent = input.agent ?? live?.session?.agent ?? synthetic?.agent;
  const description =
    input.description ??
    (live?.session?.title && live.session.title !== name ? live.session.title : undefined);
  const startedAt = live?.session?.time.created ?? tool.time.ran ?? tool.time.created;
  const endedAt =
    status === "done" || status === "failed" || status === "cancelled"
      ? (synthetic?.time ?? live?.session?.time.idle)
      : undefined;
  const elapsed =
    startedAt !== undefined
      ? endedAt !== undefined
        ? Math.max(0, endedAt - startedAt)
        : ticking
          ? Math.max(0, now - startedAt)
          : null
      : null;
  const activity =
    live?.activity ??
    (status === "working"
      ? "Working…"
      : status === "unknown" && live?.active === false
        ? "Not currently running"
        : undefined);
  const output = toolOutputText(tool);

  return (
    <div className="min-w-0">
      <div
        className={`flex min-h-7 items-center gap-2 py-1 text-xs ${
          status === "failed" ? "text-danger" : "text-muted"
        }`}
      >
        <Icon name="bot" className="size-3.5 shrink-0 text-accent" />
        {childID ? (
          <Link
            to="/thread/$id"
            params={{ id: childID }}
            className="min-w-0 truncate font-medium text-foreground/90 hover:text-accent hover:underline"
            title={`Open ${name}'s thread`}
          >
            {name}
          </Link>
        ) : (
          <span className="min-w-0 truncate font-medium text-foreground/90">{name}</span>
        )}
        {agent && agent !== name && <Chip>{agent}</Chip>}
        {description && (
          <span dir="auto" className="min-w-0 flex-1 truncate text-left">
            {description}
          </span>
        )}
        {!description && <span className="flex-1" />}
        {elapsed !== null && (
          <span dir="ltr" className="bidi-isolate shrink-0 font-mono tabular-nums">
            {formatDuration(elapsed)}
          </span>
        )}
        <span className={`flex shrink-0 items-center gap-1 ${CHILD_STATUS_TONES[status]}`}>
          {status === "working" || status === "waiting" ? (
            <span
              aria-hidden="true"
              className="size-2.5 animate-spin rounded-full border border-current border-t-transparent"
            />
          ) : status === "done" ? (
            <Icon name="check" className="size-3" />
          ) : status === "failed" ? (
            <Icon name="x" className="size-3" />
          ) : (
            <Icon name="circle" className="size-3" />
          )}
          {isToolActive(tool.status) && !childID
            ? statusLabel(tool)
            : childStatusLabel(status)}
        </span>
        <RawToolButton tool={tool} />
        {childID && (
          <Link
            to="/thread/$id"
            params={{ id: childID }}
            className="flex shrink-0 items-center gap-0.5 text-accent hover:underline"
          >
            Open thread
            <Icon name="arrowRight" className="size-3" />
          </Link>
        )}
      </div>
      {(activity || live?.snippet) && status !== "done" && (
        <div className="py-1 ps-6">
          {activity && <p className="text-3xs text-muted">{activity}</p>}
          {live?.snippet && (
            <p dir="auto" className="truncate text-xs text-foreground/70">
              {live.snippet}
            </p>
          )}
        </div>
      )}
      {(input.prompt || output) && (
        <details className="group/sub">
          <summary className="flex min-h-6 cursor-pointer select-none items-center gap-1 py-0.5 ps-6 text-3xs text-muted [&::-webkit-details-marker]:hidden">
            <Icon
              name="chevronDown"
              className="size-3 opacity-60 transition-transform group-open/sub:rotate-180"
            />
            Prompt &amp; spawn details
          </summary>
          <div className="flex flex-col gap-1.5 pb-1.5 ps-6">
            {input.prompt && (
              <pre dir="auto" className={`${PRE_CLASS} whitespace-pre-wrap`}>
                {input.prompt}
              </pre>
            )}
            {output && (
              <pre dir="ltr" className={PRE_CLASS}>
                {output}
              </pre>
            )}
          </div>
        </details>
      )}
      {tool.status === "error" && tool.error && (
        <p dir="auto" className="py-1 ps-6 text-xs text-danger">
          {tool.error.message}
        </p>
      )}
    </div>
  );
}

/** One collapsed provider-failover line; details expand on click. */
function FailoverNoticeCard({ event }: { event: ProviderFailover }) {
  const [open, setOpen] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  // Tick while the original provider is still cooling down so the retry
  // countdown in the line stays live; stop once it has reset.
  useEffect(() => {
    if (!event.retryAt || event.retryAt <= Date.now()) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [event.retryAt]);
  return (
    <div className="min-w-0 max-w-full overflow-hidden rounded-lg border border-border/60 bg-canvas/60 px-3 py-2 text-xs text-muted [overflow-wrap:anywhere]">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen((value) => !value)}
        className="flex w-full items-center gap-2 text-left outline-none focus-visible:ring-2 focus-visible:ring-accent"
      >
        <span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-warning" />
        <span className="min-w-0 flex-1 truncate">{failoverLine(event, now)}</span>
        <span aria-hidden="true">{open ? "▾" : "▸"}</span>
      </button>
      {open && (
        <dl className="mt-2 grid min-w-0 grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1">
          <dt>From</dt>
          <dd>
            {event.fromProvider}/{event.fromModel}
            {event.fromAccount ? ` · account ${event.fromAccount}` : ""}
          </dd>
          <dt>Serving</dt>
          <dd>
            {event.toProvider}/{event.toModel}
            {event.toAccount ? ` · account ${event.toAccount}` : ""}
          </dd>
          <dt>Reason</dt>
          <dd>
            {reasonLabel(event.reason)}
            {event.errorKind ? ` · ${event.errorKind}` : ""}
          </dd>
          {retryLabel(event.retryAt, now) && (
            <>
              <dt>Retry</dt>
              <dd>{retryLabel(event.retryAt, now)}</dd>
            </>
          )}
        </dl>
      )}
    </div>
  );
}

/** A synthetic subagent result (or a grouped run of follow-up results). */
function SyntheticResultCard({
  childID,
  agent,
  state,
  results,
}: {
  childID?: string;
  agent?: string;
  state: SyntheticState;
  results: Array<{ message: MessageInfo; body: string }>;
}) {
  const status: ChildStatus =
    state === "completed"
      ? "done"
      : state === "error"
        ? "failed"
        : state === "cancelled"
          ? "cancelled"
          : "unknown";
  const last = results[results.length - 1];
  return (
    <article
      className={`min-w-0 overflow-hidden rounded-lg border bg-canvas/60 ${
        status === "failed" ? "border-danger/40" : "border-border/60"
      }`}
    >
      <div className="flex min-h-7 items-center gap-2 px-2 py-1 text-3xs text-muted">
        <Icon name="bot" className="size-3.5 shrink-0 text-accent" />
        <span className="font-medium text-foreground/90">
          {agent ? `${agent} result` : "Subagent result"}
        </span>
        {results.length > 1 && <Chip>{results.length} updates</Chip>}
        <span className="flex-1" />
        <MessageTime ms={last?.message.time?.created} />
        <span
          className={`flex shrink-0 items-center gap-1 rounded border border-border/60 px-1.5 py-px ${CHILD_STATUS_TONES[status]}`}
        >
          {status === "done" ? (
            <Icon name="check" className="size-3" />
          ) : status === "failed" ? (
            <Icon name="x" className="size-3" />
          ) : (
            <Icon name="circle" className="size-3" />
          )}
          {childStatusLabel(status)}
        </span>
        {childID && (
          <Link
            to="/thread/$id"
            params={{ id: childID }}
            className="flex shrink-0 items-center gap-0.5 text-accent hover:underline"
          >
            Open thread
            <Icon name="arrowRight" className="size-3" />
          </Link>
        )}
      </div>
      <div className="flex flex-col gap-2 border-t border-border/50 px-3 py-2">
        {results.map(({ message, body }) =>
          body ? (
            <div key={message.id} dir="auto" className="min-w-0 text-sm leading-relaxed text-foreground">
              <Markdown text={body} size="compact" />
            </div>
          ) : (
            <p key={message.id} className="text-xs text-muted">
              No result text recorded.
            </p>
          ),
        )}
      </div>
    </article>
  );
}

/**
 * A finished image-generation job (synthetic `<image>` notice): status in
 * words, the server's outcome text verbatim — the failure reason on error,
 * never a generic label — an inline preview when the saved image is
 * inside the session workspace (authenticated `fs.read` route, click for
 * the lightbox), and the saved path with a copy action as secondary.
 */
function ImageResultCard({
  result,
  message,
  directory,
  onOpenImage,
}: {
  result: SyntheticImageResult;
  message: MessageInfo;
  directory?: string;
  onOpenImage: OpenImage;
}) {
  const relative =
    result.state === "completed"
      ? generatedImageRelativePath(directory, result.path)
      : null;
  const [previewSrc, setPreviewSrc] = useState<string | null>(null);
  const [previewFailed, setPreviewFailed] = useState(false);
  useEffect(() => {
    let live = true;
    setPreviewSrc(null);
    setPreviewFailed(false);
    if (directory && relative) {
      fileUrl(directory, relative)
        .then((url) => live && setPreviewSrc(url))
        .catch(() => live && setPreviewFailed(true));
    }
    return () => {
      live = false;
    };
  }, [directory, relative]);
  const status: ChildStatus =
    result.state === "completed"
      ? "done"
      : result.state === "error"
        ? "failed"
        : result.state === "cancelled"
          ? "cancelled"
          : "unknown";
  return (
    <article
      className={`min-w-0 overflow-hidden rounded-lg border bg-canvas/60 ${
        status === "failed" ? "border-danger/40" : "border-border/60"
      }`}
    >
      <div className="flex min-h-7 items-center gap-2 px-2 py-1 text-3xs text-muted">
        <Icon name="image" className="size-3.5 shrink-0 text-accent" />
        <span className="font-medium text-foreground/90">Image generation</span>
        {result.model && <Chip>{result.model}</Chip>}
        <span className="flex-1" />
        <MessageTime ms={message.time?.created} />
        <span
          className={`flex shrink-0 items-center gap-1 rounded border border-border/60 px-1.5 py-px ${CHILD_STATUS_TONES[status]}`}
        >
          {status === "done" ? (
            <Icon name="check" className="size-3" />
          ) : status === "failed" ? (
            <Icon name="x" className="size-3" />
          ) : (
            <Icon name="circle" className="size-3" />
          )}
          {status === "unknown" && result.rawState
            ? `Unknown status (${result.rawState})`
            : childStatusLabel(status)}
        </span>
      </div>
      <div className="flex flex-col gap-1.5 border-t border-border/50 px-3 py-2">
        <p
          dir="auto"
          role={status === "failed" ? "alert" : undefined}
          className={`whitespace-pre-wrap text-sm leading-relaxed ${
            status === "failed" ? "text-danger" : "text-foreground"
          }`}
        >
          {result.body}
        </p>
        {previewSrc && !previewFailed && result.path && (
          <button
            type="button"
            onClick={() =>
              onOpenImage({ src: previewSrc, name: result.path!.split("/").pop() })
            }
            aria-label="View generated image"
            className="block max-w-full overflow-hidden rounded-lg outline-none focus-visible:ring-2 focus-visible:ring-primary"
          >
            <img
              src={previewSrc}
              alt="Generated image"
              onError={() => setPreviewFailed(true)}
              className="max-h-96 w-auto max-w-full rounded-lg border border-border/60 object-contain"
            />
          </button>
        )}
        {result.path && status === "done" && (
          <div className="flex min-w-0 items-center gap-1.5">
            <span
              dir="ltr"
              title={result.path}
              className="bidi-isolate min-w-0 truncate font-mono text-11 text-muted"
            >
              {result.path}
            </span>
            <ActionButton
              icon="copy"
              label="Copy image path"
              onClick={() => void copyText(result.path!)}
            />
          </div>
        )}
      </div>
    </article>
  );
}

/**
 * A finished shell command (synthetic `<shell>` notice): one collapsed
 * tool-card row — command, outcome chips (timeout / exit code / signal /
 * cancelled / truncated) — with the output behind an expand toggle.
 * The raw wrapper the model saw must never render as chat text.
 * Command and output go through safeDisplayText so credentials stay
 * masked and control/bidi characters show as visible notation.
 */
export function ShellResultCard({
  result,
  message,
}: {
  result: SyntheticShellResult;
  message: MessageInfo;
}) {
  const [expanded, setExpanded] = useState(false);
  const failed =
    result.state === "error" ||
    result.timedOut ||
    (result.exit !== undefined && result.exit !== 0);
  const chips: string[] = [];
  if (result.timedOut)
    chips.push(
      result.timeoutSeconds !== undefined
        ? `Timed out after ${result.timeoutSeconds}s`
        : "Timed out",
    );
  if (result.exit !== undefined)
    chips.push(`Exit ${result.exit}${result.signal ? ` (${result.signal})` : ""}`);
  else if (result.signal) chips.push(result.signal);
  if (result.state === "cancelled" || result.killed) chips.push("Cancelled");
  if (result.truncated) chips.push("Output truncated");
  const command = result.command ? safeDisplayText(result.command) : undefined;
  const lines = result.body ? result.body.split("\n").length : 0;
  return (
    <article
      className={`min-w-0 overflow-hidden rounded-lg border bg-canvas/60 ${
        failed ? "border-danger/40" : "border-border/60"
      }`}
    >
      <button
        type="button"
        aria-expanded={expanded}
        aria-label={`${result.byUser ? "You ran" : "Ran command"}${command ? `: ${command}` : ""}. ${expanded ? "Collapse" : "Expand"} output`}
        onClick={() => setExpanded(!expanded)}
        className="flex min-h-7 w-full cursor-pointer items-center gap-2 px-2 py-1 text-start text-3xs text-muted outline-none transition-colors hover:text-foreground focus-visible:ring-2 focus-visible:ring-primary"
      >
        <Icon name="terminal" className="size-3.5 shrink-0 text-accent" />
        <span className="shrink-0 font-medium text-foreground/90">
          {result.byUser ? "You ran" : "Ran command"}
        </span>
        {command && (
          <span
            dir="ltr"
            title={command}
            className="bidi-isolate min-w-0 truncate font-mono text-11"
          >
            {command}
          </span>
        )}
        <span className="flex-1" />
        {chips.map((chip) => (
          <span
            key={chip}
            className={`shrink-0 rounded border px-1.5 py-px ${
              failed
                ? "border-danger/40 text-danger"
                : "border-border/60 text-muted"
            }`}
          >
            {chip}
          </span>
        ))}
        <MessageTime ms={message.time?.created} />
        <Icon
          name="chevronRight"
          className={`size-3.5 shrink-0 opacity-70 transition-transform ${expanded ? "rotate-90" : ""}`}
        />
      </button>
      {expanded && (
        <div className="border-t border-border/50 px-3 py-2">
          {result.body ? (
            <pre
              dir="ltr"
              className="max-h-80 overflow-auto whitespace-pre-wrap break-words font-mono text-11 leading-relaxed text-foreground/90"
            >
              {safeDisplayText(result.body)}
            </pre>
          ) : (
            <p className="text-xs text-muted">No output recorded.</p>
          )}
          {lines > 0 && (
            <p className="mt-1 text-3xs text-muted">
              {lines} line{lines === 1 ? "" : "s"} of output
            </p>
          )}
        </div>
      )}
    </article>
  );
}

interface TranscriptStores {
  childStore: ChildStore;
  progressStore: ProgressStore;
  syntheticByChild: Map<string, SyntheticInfo>;
}


/** One visible assistant part (narration, file, visible tool card). */
function AssistantPartBlock({
  block,
  stores,
  onOpenImage,
  showReasoning,
}: {
  block: Extract<TurnBlock<MessageInfo>, { kind: "assistant-part" }>;
  stores: TranscriptStores;
  onOpenImage: OpenImage;
  showReasoning: boolean;
}) {
  const { part, message, streaming, lastText } = block;
  if (part.type === "reasoning") {
    if (!showReasoning || !part.text) return null;
    return (
      <details className="group/reasoning text-xs text-muted">
        <summary className="flex min-h-7 cursor-pointer select-none items-center gap-2 py-1 outline-none focus-visible:ring-2 focus-visible:ring-primary [&::-webkit-details-marker]:hidden">
          <Icon name="spark" className="size-3.5 shrink-0 opacity-80" />
          <span className="font-medium text-foreground/75">Thinking</span>
          <Icon
            name="chevronRight"
            className="size-3 shrink-0 opacity-60 transition-transform group-open/reasoning:rotate-90"
          />
        </summary>
        <div className="py-1.5 ps-6">
          <Markdown text={part.text} size="compact" />
        </div>
      </details>
    );
  }
  if (part.type === "tool") {
    // Subagent/image cards stay visible (see planAssistantParts).
    const tool = normalizeToolPart(part);
    if (!tool) return null;
    if (isSubagentTool(tool)) {
      const childID = subagentSpawn(tool)?.childID;
      return (
        <SubagentCard
          tool={tool}
          childStore={stores.childStore}
          synthetic={childID ? stores.syntheticByChild.get(childID) : undefined}
        />
      );
    }
    return <ToolCard tool={tool} progressStore={stores.progressStore} onOpenImage={onOpenImage} />;
  }
  if (part.type === "file") {
    return (
      <div className="flex flex-col items-start gap-2">
        <StoredFileView
          file={storedFileFromPart(part as Record<string, unknown>)}
          onOpenImage={onOpenImage}
        />
      </div>
    );
  }
  if (part.type === "text" && part.text) {
    // Narration is a real main message, live and completed: same size,
    // colour and line-height as the final answer. Only activity/tool
    // summary rows are muted small.
    return (
      <div dir="auto" className="min-w-0 text-sm leading-[1.65] text-foreground">
        <Markdown text={part.text} />
        {streaming && lastText && (
          <span
            aria-hidden="true"
            className="ml-0.5 inline-block h-3.5 w-1.5 translate-y-0.5 animate-pulse rounded-[1px] bg-accent"
          />
        )}
      </div>
    );
  }
  void message;
  return null;
}

/** Vertical rhythm per block kind: turns breathe, steps stay tight. */
function turnBlockSpacing(block: TurnBlock<MessageInfo>): string {
  switch (block.kind) {
    case "message":
      return block.message.type === "user" ? "mt-7" : "mt-4";
    case "synthetic-group":
      return "mt-4";
    case "assistant-part":
      return block.part.type === "text" ? "mt-3.5" : "mt-3";
    case "tool-group":
      return "mt-2.5";
    case "assistant-actions":
      return "mt-1.5";
    case "assistant-working":
    case "assistant-error":
      return "mt-3";
  }
}


type Block = TurnBlock<MessageInfo>;

/** One render segment: a lone non-assistant block, or a whole assistant turn. */
export type TranscriptSegment =
  | { kind: "block"; key: string; block: Block }
  | {
      kind: "turn";
      key: string;
      blocks: Block[];
      /** Key of the final answer text block, which always stays visible. */
      finalKey: string | null;
      /** Blocks folded under the `Worked for …` header (narration + activity). */
      workKeys: ReadonlySet<string>;
      /** Intrinsically running (active tool / streaming / working block). */
      running: boolean;
      /**
       * Structural settle only: final answer + actions rendered, nothing
       * after them, and the step did not end in `tool-calls`. This does
       * NOT override the session busy signal — see resolveTurnRunning.
       */
      settled: boolean;
      /** Earliest / latest timestamps seen in the turn, for the header clock. */
      startedAt?: number;
      completedAt?: number;
    };

/**
 * Group consecutive assistant blocks into turns so each turn can carry
 * one `Worked for Xm Ys ›` header folding its narration + activity,
 * while the final answer text, actions and errors stay visible. User
 * messages and synthetic results break turns. Exported for tests.
 */
export function segmentTurnBlocks(blocks: readonly Block[]): TranscriptSegment[] {
  const segments: TranscriptSegment[] = [];
  let turn: Block[] = [];
  const flush = () => {
    if (turn.length === 0) return;
    const current = turn;
    turn = [];
    let finalKey: string | null = null;
    for (const block of current) {
      if (
        block.kind === "assistant-part" &&
        block.part.type === "text" &&
        (block.part.text ?? "").trim().length > 0
      ) {
        finalKey = block.key;
      }
    }
    const workKeys = new Set<string>();
    let running = false;
    let startedAt: number | undefined;
    let completedAt: number | undefined;
    let key: string | undefined;
    const noteTime = (created?: number, completed?: number) => {
      if (created !== undefined) {
        startedAt = startedAt === undefined ? created : Math.min(startedAt, created);
      }
      if (completed !== undefined) {
        completedAt =
          completedAt === undefined ? completed : Math.max(completedAt, completed);
      }
    };
    for (const block of current) {
      if (block.kind === "tool-group") {
        workKeys.add(block.key);
        for (const entry of block.entries) {
          key ??= entry.messageId || undefined;
          if (entry.kind === "tool") {
            if (isToolActive(entry.tool.status)) running = true;
            noteTime(entry.tool.time.created, entry.tool.time.completed);
          }
        }
        continue;
      }
      if (block.kind === "assistant-working") running = true;
      if (block.kind === "assistant-part" && block.streaming) running = true;
      if (
        block.kind === "assistant-part" ||
        block.kind === "assistant-actions" ||
        block.kind === "assistant-working" ||
        block.kind === "assistant-error"
      ) {
        key ??= block.message.id || undefined;
        noteTime(block.message.time?.created, block.message.time?.completed);
      }
      if (
        block.kind === "assistant-part" &&
        block.key !== finalKey &&
        (block.part.type === "text" || block.part.type === "reasoning")
      ) {
        workKeys.add(block.key);
      }
    }
    // Structurally settled: final answer rendered, its actions row after
    // it, and no tool/working/streaming block after the actions. A step
    // that ended in `tool-calls` is intermediate narration, not a final
    // answer (same rule replySettled uses for the Stop button), so it
    // never settles the turn — the agent is between steps. Even a
    // structural settle does not override the session busy signal:
    // resolveTurnRunning decides, so chat and sidebar agree.
    const finalIndex = current.findIndex((block) => block.key === finalKey);
    const actionsIndex = current.findIndex(
      (block, index) => block.kind === "assistant-actions" && index > finalIndex,
    );
    const actionsBlock = actionsIndex >= 0 ? current[actionsIndex] : undefined;
    const intermediate =
      actionsBlock?.kind === "assistant-actions" &&
      actionsBlock.message.finish === "tool-calls";
    if (intermediate) running = true;
    const settled =
      !intermediate &&
      finalKey !== null &&
      actionsIndex > finalIndex &&
      !current
        .slice(actionsIndex + 1)
        .some(
          (block) =>
            block.kind === "tool-group" ||
            block.kind === "assistant-working" ||
            (block.kind === "assistant-part" && block.streaming),
        );
    segments.push({
      kind: "turn",
      key: key ?? current[0]!.key,
      blocks: current,
      finalKey,
      workKeys,
      running: running && !settled,
      settled,
      startedAt,
      completedAt,
    });
  };
  for (const block of blocks) {
    if (block.kind === "message" || block.kind === "synthetic-group") {
      flush();
      segments.push({ kind: "block", key: block.key, block });
    } else {
      turn.push(block);
    }
  }
  flush();
  return segments;
}

/**
 * Whether the last turn is live right now. The session busy signal —
 * the same isTurnRunning source the sidebar spinner and the composer
 * Stop button use, passed in as `busy` — wins over a structural
 * settle: intermediate narration + actions between steps (or a tool /
 * subagent still running after a text step) must not flip the chat to
 * `Worked for …` while the sidebar still shows the session running.
 * Without busy, only intrinsic activity (active tool, streaming,
 * between-steps `tool-calls`) keeps it live, and a settled turn with
 * an earlier stale active status stays settled. Exported for tests.
 */
export function resolveTurnRunning(
  segment: { running: boolean; settled: boolean } | undefined,
  busy: boolean,
): boolean {
  if (busy) return true;
  return Boolean(segment?.running && !segment.settled);
}

/**
 * `Worked for 1m 39s` / live `Working for 1m 39s`. Exported for tests.
 * The live label counts whole seconds (floor): the header ticks once a
 * second, so a tenths digit would jump 9.5s → 10.5s and read as fake
 * precision. The settled label keeps the exact measured duration.
 */
export function workedForLabel(durationMs: number | undefined, running: boolean): string {
  const verb = running ? "Working" : "Worked";
  if (durationMs === undefined || !Number.isFinite(durationMs) || durationMs < 0) {
    return running ? "Working…" : verb;
  }
  if (running && durationMs < 60_000) {
    return `${verb} for ${Math.floor(durationMs / 1_000)}s`;
  }
  return `${verb} for ${formatTurnDuration(durationMs)}`;
}

/**
 * What the running turn is doing right now, for the live indicator:
 * the latest part's label (active tool, thought, streaming text).
 * Exported for tests.
 */
export function turnActivityLabel(blocks: readonly Block[]): string | undefined {
  // The latest part wins, full stop: an earlier still-active tool or
  // streaming part must not keep claiming the label after a newer part
  // (a finished tool, a thought, narration) has superseded it.
  for (let index = blocks.length - 1; index >= 0; index -= 1) {
    const block = blocks[index]!;
    if (block.kind === "tool-group") {
      const entry = block.entries[block.entries.length - 1];
      if (!entry) return undefined;
      if (entry.kind === "thought") return "Thinking…";
      return isToolActive(entry.tool.status) ? toolRowLabel(entry.tool) : undefined;
    }
    if (block.kind === "assistant-part") {
      if (!block.streaming) return undefined;
      if (block.part.type === "reasoning") return "Thinking…";
      if (block.part.type === "text") return "Writing…";
      return undefined;
    }
    if (block.kind === "assistant-working") return "Thinking…";
    if (block.kind === "assistant-actions" || block.kind === "assistant-error") {
      return undefined;
    }
    // message / synthetic-group blocks are not activity; keep scanning.
  }
  return undefined;
}

/** Pulsing dot shown while a turn runs; gone once it settles. */
function WorkingDot() {
  return (
    <span
      aria-hidden="true"
      className="size-2 shrink-0 animate-pulse rounded-full bg-accent motion-reduce:animate-none"
    />
  );
}

/**
 * THE live working indicator — exactly one per active turn, rendered
 * once at the end of the transcript (see Transcript). Pulsing dot +
 * counting `Working for Xs` + current activity, muted. The aria label
 * omits the seconds so screen readers are not spammed by the
 * once-a-second tick. The turn header never duplicates it: while the
 * turn runs the header is only the neutral `Work so far` fold toggle,
 * and it becomes `Worked for …` once the turn really settles.
 */
function WorkingIndicator({
  label,
  activity,
}: {
  label: string;
  activity?: string;
}) {
  return (
    <p
      role="status"
      aria-label={activity ? `Working: ${activity}` : "Working"}
      className="flex min-h-6 min-w-0 items-center gap-1.5 py-0.5 text-xs text-muted"
    >
      <WorkingDot />
      <span aria-hidden="true" className="shrink-0 tabular-nums">
        {label}
      </span>
      {activity && (
        <span aria-hidden="true" className="min-w-0 truncate">
          · {activity}
        </span>
      )}
    </p>
  );
}

/**
 * One assistant turn: a small muted header folding the whole work
 * section — narration and activity interleaved as produced — while the
 * final answer and its actions stay visible. The header reads
 * `Work so far ›` while the turn runs (the single live `Working for …`
 * indicator sits at the end of the transcript, never duplicated here)
 * and `Worked for Xm Ys ›` once it settles. Running turns start
 * expanded and fold when they complete; a manual toggle wins from then
 * on. A turn with no final answer yet never folds its only content
 * away by default.
 */
function AssistantTurn({
  segment,
  stores,
  onOpenImage,
  showReasoning,
  metrics,
  busy = false,
  live = false,
  directory,
}: {
  segment: Extract<TranscriptSegment, { kind: "turn" }>;
  stores: TranscriptStores;
  onOpenImage: OpenImage;
  showReasoning: boolean;
  metrics?: TurnMetrics;
  directory?: string;
  /** Session-level running signal; only the last turn can be busy. */
  busy?: boolean;
  /** Only the last turn can be live; history never shows Working. */
  live?: boolean;
}) {
  const running = live && resolveTurnRunning(segment, busy);
  const hasWork = segment.workKeys.size > 0;
  const [override, setOverride] = useState<boolean | null>(null);
  const expanded = override ?? (running || segment.finalKey === null);
  // Settled duration only: the live counting label belongs to the one
  // end-of-transcript indicator, so there is no second timer here.
  const durationMs =
    metrics?.elapsedMs ??
    (segment.startedAt !== undefined && segment.completedAt !== undefined
      ? Math.max(0, segment.completedAt - segment.startedAt)
      : undefined);
  const label = running ? "Work so far" : workedForLabel(durationMs, false);
  const visible = segment.blocks.filter(
    (block) => expanded || !hasWork || !segment.workKeys.has(block.key),
  );

  const renderBlock = (block: Block): ReactNode => {
    switch (block.kind) {
      case "tool-group":
        return <ToolGroup entries={block.entries} stores={stores} onOpenImage={onOpenImage} directory={directory} />;
      case "assistant-part":
        return (
          <AssistantPartBlock
            block={block}
            stores={stores}
            onOpenImage={onOpenImage}
            showReasoning={showReasoning}
          />
        );
      case "assistant-actions":
        return (
          <MessageActions
            message={block.message}
            text={assistantText(block.message)}
            metrics={metrics}
            hideElapsed={hasWork}
          />
        );
      case "assistant-error":
        return (
          <div
            role="alert"
            className="min-w-0 max-w-full rounded-lg border border-danger/50 bg-danger/10 px-3 py-2 text-sm text-danger [overflow-wrap:anywhere]"
          >
            <span className="font-medium">Turn failed.</span> {block.errorText}
          </div>
        );
      case "assistant-working":
        // Empty streaming step placeholder. It only marks the turn
        // intrinsically running; the one live indicator at the end of
        // the transcript carries the label, so render nothing here.
        return null;
      default:
        return null;
    }
  };

  return (
    <article className="group flex min-w-0 flex-col">
      {hasWork && (
        <button
          type="button"
          aria-expanded={expanded}
          aria-label={`${label}. ${expanded ? "Collapse" : "Expand"} work section`}
          onClick={() => setOverride(!expanded)}
          className="flex min-h-6 w-fit max-w-full cursor-pointer select-none items-center gap-1.5 py-0.5 text-xs text-muted outline-none transition-colors hover:text-foreground focus-visible:ring-2 focus-visible:ring-primary"
        >
          <span aria-hidden="true" className="shrink-0 tabular-nums">
            {label}
          </span>
          <Icon
            name="chevronRight"
            className={`size-3.5 shrink-0 opacity-70 transition-transform ${expanded ? "rotate-90" : ""}`}
          />
        </button>
      )}
      {visible.map((block, index) => (
        <div
          key={block.key}
          className={`min-w-0 max-w-full ${
            index === 0 ? (hasWork ? "mt-2.5" : "mt-0") : turnBlockSpacing(block)
          }`}
        >
          {renderBlock(block)}
        </div>
      ))}
    </article>
  );
}

const MessageRow = memo(function MessageRow({
  message,
  stores,
  onOpenImage,
  directory,
  sessionID,
}: {
  message: MessageInfo;
  stores: TranscriptStores;
  onOpenImage: OpenImage;
  directory?: string;
  /** Owning session; user-message edit forks from it. Absent = edit off. */
  sessionID?: string;
}) {
  const [expanded, setExpanded] = useState(false);
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">("idle");
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const [editBusy, setEditBusy] = useState(false);
  const [editError, setEditError] = useState<string | null>(null);
  // Fork created for this edit, keyed to session+message so a retry after a
  // send failure reuses it instead of forking again / duplicating the prompt.
  const [forkState, setForkState] = useState<{
    key: string;
    id: string;
    /** Text already sent into this fork; null = created, send not done. */
    sentText: string | null;
  } | null>(null);
  const [shareOpen, setShareOpen] = useState(false);
  const [shareFeedback, setShareFeedback] = useState<
    "copied" | "downloaded" | "shared" | "failed" | null
  >(null);
  const navigate = useNavigate();
  const editRef = useRef<HTMLTextAreaElement>(null);
  const shareWrapRef = useRef<HTMLSpanElement>(null);
  const clusterRef = useRef<HTMLSpanElement>(null);
  const submitGuard = useRef(false);
  const shareTimer = useRef<number | null>(null);
  const copyTimer = useRef<number | null>(null);
  const showReasoning = usePrefs().showReasoning;

  const clearShareTimer = useCallback(() => {
    if (shareTimer.current !== null) window.clearTimeout(shareTimer.current);
    shareTimer.current = null;
  }, []);
  const clearCopyTimer = useCallback(() => {
    if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
    copyTimer.current = null;
  }, []);
  // Feedback timers never outlive the row.
  useEffect(
    () => () => {
      clearShareTimer();
      clearCopyTimer();
    },
    [clearShareTimer, clearCopyTimer],
  );

  const closeShare = useCallback(
    (focusBack = false) => {
      clearShareTimer();
      setShareFeedback(null);
      setShareOpen(false);
      // Return focus only when it is still in the menu (or nowhere), so a
      // delayed close never steals focus the user already moved elsewhere.
      const active = document.activeElement;
      if (
        focusBack &&
        (active === document.body || shareWrapRef.current?.contains(active))
      ) {
        shareWrapRef.current
          ?.querySelector<HTMLButtonElement>('button[aria-haspopup="menu"]')
          ?.focus();
      }
    },
    [clearShareTimer],
  );
  // Escape closes the share menu (and returns focus); outside pointer too.
  useDismiss(shareOpen, () => closeShare(true));
  useEffect(() => {
    if (!shareOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      if (!shareWrapRef.current?.contains(event.target as Node)) closeShare();
    };
    document.addEventListener("pointerdown", onPointerDown);
    return () => document.removeEventListener("pointerdown", onPointerDown);
  }, [shareOpen, closeShare]);
  // Autofocus the inline editor with the caret at the end of the prompt.
  useEffect(() => {
    if (!editing) return;
    const area = editRef.current;
    if (!area) return;
    area.focus();
    area.setSelectionRange(area.value.length, area.value.length);
  }, [editing]);

  if (message.type === "user") {
    const text = message.text ?? "";
    const files = message.files ?? [];
    // Long prompts fold so one pasted document does not push the reply away.
    const long = text.length > 600 || text.split("\n").length > 10;
    const edited = validateEditedPrompt(draft);
    const canNativeShare =
      typeof navigator !== "undefined" && typeof navigator.share === "function";

    const forkKey = `${sessionID ?? ""}:${message.id}`;
    const fork = forkState?.key === forkKey ? forkState : null;
    // A fork that already received *this* draft must never resend it; a
    // fork that received a *different* draft is spent — a changed draft
    // gets a fresh fork instead of being silently discarded.
    const forkSentSame = fork !== null && edited !== null && fork.sentText === edited;
    const forkReusable = fork !== null && fork.sentText === null;

    const startEdit = () => {
      setDraft(text);
      setEditError(null);
      // Keep any fork from an earlier attempt: an unsent fork is reused
      // (no second fork / duplicate prompt); a sent one only short-circuits
      // when the draft is unchanged (see forkSentSame).
      closeShare();
      setEditing(true);
    };
    const cancelEdit = () => {
      if (editBusy) return;
      setEditing(false);
      setEditError(null);
      // Focus back to the edit button once the cluster is visible again.
      window.requestAnimationFrame(() => {
        clusterRef.current
          ?.querySelector<HTMLButtonElement>('button[aria-label="Edit message"]')
          ?.focus();
      });
    };
    // Edit = fork up to before this prompt, send the edited text there,
    // open the fork. This thread is never rewritten or rewound.
    const submitEdit = async () => {
      if (submitGuard.current || !edited) return;
      if (!sessionID) {
        setEditError("Edit is unavailable: this message has no session to fork from.");
        return;
      }
      submitGuard.current = true;
      setEditBusy(true);
      setEditError(null);
      let target = forkReusable || forkSentSame ? fork!.id : null;
      if (!forkSentSame) {
        try {
          if (!target) {
            target = (await forkSession(sessionID, message.id)).id;
            setForkState({ key: forkKey, id: target, sentText: null });
          }
          await sendPromptWithDelivery(target, edited, "queue");
          setForkState({ key: forkKey, id: target, sentText: edited });
        } catch (cause) {
          setEditError(
            target
              ? `The fork was created, but sending the edited prompt failed: ${actionErrorMessage(cause)} Retrying reuses the same fork.`
              : `Could not fork this thread: ${actionErrorMessage(cause)}`,
          );
          submitGuard.current = false;
          setEditBusy(false);
          return;
        }
      }
      // Navigation is outside the fork/send try: its failure must not be
      // mislabelled as a send failure (the prompt is already in the fork,
      // and `sent` stops a retry from sending it again).
      try {
        await navigate({ to: "/thread/$id", params: { id: target! } });
        setEditing(false);
      } catch (cause) {
        setEditError(
          `The edited prompt was sent in the fork, but opening it failed: ${actionErrorMessage(cause)} Use “Open fork” to go there.`,
        );
      }
      submitGuard.current = false;
      setEditBusy(false);
    };

    const finishShare = (feedback: NonNullable<typeof shareFeedback>) => {
      clearShareTimer();
      setShareFeedback(feedback);
      if (feedback !== "failed") {
        shareTimer.current = window.setTimeout(() => {
          shareTimer.current = null;
          setShareFeedback(null);
          closeShare(true);
        }, 900);
      }
    };
    // Attachment-only messages have no text: copy/share-text would
    // clear the clipboard / send an empty payload while claiming
    // success, so those actions are disabled (download + edit stay).
    const hasText = text.trim() !== "";
    const shareCopy = () => {
      if (!hasText) return;
      void copyText(text).then((ok) => finishShare(ok ? "copied" : "failed"));
    };
    const shareDownload = () => {
      try {
        downloadTextFile(
          messageShareFilename(text),
          messageToMarkdown({
            text,
            createdMs: message.time?.created,
            fileNames: files.map((file) => file.name ?? "attachment"),
          }),
        );
        finishShare("downloaded");
      } catch {
        finishShare("failed");
      }
    };
    const shareNative = () => {
      if (!hasText) return;
      void navigator
        .share(messageSharePayload(text))
        .then(() => finishShare("shared"))
        .catch((cause: unknown) => {
          if (isShareAbort(cause)) closeShare(true);
          else finishShare("failed");
        });
    };
    const copyMessage = () => {
      if (!hasText) return;
      clearCopyTimer();
      void copyText(text).then((ok) => {
        clearCopyTimer();
        setCopyState(ok ? "copied" : "failed");
        copyTimer.current = window.setTimeout(() => {
          copyTimer.current = null;
          setCopyState("idle");
        }, 1400);
      });
    };

    // dir=ltr pins the bubble + actions to the physical right of the
    // chat column even in an RTL page; the bubble itself is dir=auto.
    return (
      <div dir="ltr" className="group flex flex-col items-end">
        <div
          dir="auto"
          className={`min-w-0 rounded-bubble border border-border bg-message px-3.5 py-2.5 text-sm text-foreground [overflow-wrap:anywhere] ${
            editing ? "w-full" : "max-w-[80%]"
          }`}
        >
          {files.length > 0 && (
            <div className="mb-2 flex flex-col items-start gap-2">
              <UserFileList files={files} onOpenImage={onOpenImage} />
            </div>
          )}
          {editing ? (
            <div>
              <textarea
                ref={editRef}
                dir="auto"
                rows={Math.min(10, Math.max(3, draft.split("\n").length + 1))}
                value={draft}
                disabled={editBusy}
                aria-label="Edit message"
                onChange={(event) => setDraft(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Escape") {
                    event.preventDefault();
                    cancelEdit();
                  } else if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                    event.preventDefault();
                    void submitEdit();
                  }
                }}
                className="w-full resize-y rounded-lg border border-border bg-canvas px-2.5 py-2 text-sm leading-relaxed text-foreground outline-none focus:border-accent/60 focus-visible:ring-1 focus-visible:ring-accent disabled:opacity-60"
              />
              <p className="mt-1.5 text-2xs text-muted">
                Runs in a fork — this thread stays unchanged.
                {files.length > 0 &&
                  " Attachments are not carried into the fork."}{" "}
                Ctrl/Cmd+Enter to send, Esc to cancel.
                {forkSentSame &&
                  " Already sent in the fork — opening it will not send again."}
                {forkReusable &&
                  " A fork from the previous attempt will be reused."}
                {fork && fork.sentText !== null && !forkSentSame &&
                  " This draft differs from the one already sent — it will run in a new fork."}
              </p>
              {editError && (
                <p role="alert" className="mt-1.5 text-2xs text-danger">
                  {editError}
                </p>
              )}
              <div className="mt-2 flex items-center justify-end gap-1.5">
                {fork && editError && (
                  <button
                    type="button"
                    onClick={() =>
                      void navigate({ to: "/thread/$id", params: { id: fork.id } }).catch(
                        (cause: unknown) =>
                          setEditError(
                            `Opening the fork failed: ${actionErrorMessage(cause)}`,
                          ),
                      )
                    }
                    className="inline-flex h-7 items-center rounded-md border border-border bg-canvas px-2.5 text-11 font-medium text-foreground outline-none hover:bg-raised focus-visible:ring-1 focus-visible:ring-accent"
                  >
                    Open fork
                  </button>
                )}
                <button
                  type="button"
                  disabled={editBusy}
                  onClick={cancelEdit}
                  className="inline-flex h-7 items-center rounded-md px-2.5 text-11 font-medium text-muted outline-none hover:bg-raised hover:text-foreground focus-visible:ring-1 focus-visible:ring-accent disabled:opacity-40"
                >
                  Cancel
                </button>
                <button
                  type="button"
                  disabled={!edited || editBusy}
                  onClick={() => void submitEdit()}
                  className="inline-flex h-7 items-center gap-1.5 rounded-md bg-accent px-2.5 text-11 font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-1 focus-visible:ring-accent disabled:opacity-40"
                >
                  <Icon name="split" className="size-3" />
                  {editBusy
                    ? forkSentSame
                      ? "Opening…"
                      : forkReusable
                        ? "Sending…"
                        : "Forking…"
                    : forkSentSame
                      ? "Open fork"
                      : forkReusable
                        ? "Retry in fork"
                        : "Fork & send"}
                </button>
              </div>
            </div>
          ) : (
            text.length > 0 && (
              <div className="relative">
                <div className={long && !expanded ? "line-clamp-6" : ""}>
                  {splitQuoteBlocks(text).map((segment, index) =>
                    segment.kind === "quote" ? (
                      <blockquote
                        key={index}
                        dir="auto"
                        className="my-1.5 whitespace-pre-wrap rounded-lg border-s-2 border-accent/60 bg-canvas/60 px-3 py-2 text-muted"
                      >
                        <BidiText text={cleanQuoteText(segment.text)} />
                      </blockquote>
                    ) : (
                      <p key={index} className="whitespace-pre-wrap">
                        <BidiText text={segment.text} />
                      </p>
                    ),
                  )}
                </div>
                {long && !expanded && (
                  <span
                    aria-hidden="true"
                    className="pointer-events-none absolute inset-x-0 bottom-0 h-10 bg-gradient-to-t from-message via-message/70 to-transparent"
                  />
                )}
              </div>
            )
          )}
          {/* Timestamp (and expand) stay inside the bubble; the
              edit/share/copy cluster lives OUTSIDE the bubble, BELOW
              it, flush with the right edge of the chat column (owner
              correction 2026-12-24: "right in the chat … at the
              bottom"). Its row height is reserved (except while
              editing) so hover
              reveal never shifts the transcript; keyboard focus and
              touch (no hover) always show it, and the hidden cluster
              is not clickable. */}
          <div className="mt-1 flex h-7 items-center gap-1">
            {long && !editing && (
              <button
                type="button"
                aria-expanded={expanded}
                onClick={() => setExpanded((value) => !value)}
                className="flex h-7 items-center gap-0.5 rounded px-1 text-xs font-medium text-muted outline-none transition-colors hover:text-foreground focus-visible:ring-1 focus-visible:ring-accent"
              >
                {expanded ? "Show less" : "Show more"}
                <Icon
                  name="chevronRight"
                  className={`size-3.5 transition-transform ${expanded ? "-rotate-90" : "rotate-90"}`}
                />
              </button>
            )}
            <span className="shrink-0 whitespace-nowrap">
              <MessageTime ms={message.time?.created} />
            </span>
          </div>
        </div>
        <span
          ref={clusterRef}
          className={`mt-0.5 flex h-7 items-center gap-0.5 transition-opacity ${
            editing
              ? "hidden"
              : shareOpen
                ? "pointer-events-auto opacity-100"
                : "pointer-events-none opacity-0 focus-within:pointer-events-auto focus-within:opacity-100 group-hover:pointer-events-auto group-hover:opacity-100 [@media(hover:none)]:pointer-events-auto [@media(hover:none)]:opacity-100"
          }`}
        >
          <ActionButton
            icon="edit"
            label="Edit message"
            title={
              sessionID
                ? "Edit message (runs in a fork; this thread stays unchanged)"
                : "Edit unavailable: no session to fork from"
            }
            disabled={!sessionID}
            onClick={startEdit}
          />
          <span ref={shareWrapRef} className="relative">
            <ActionButton
              icon={shareFeedback && shareFeedback !== "failed" ? "check" : "share"}
              label="Share message"
              title="Share message (copy or download — no public link)"
              ariaHasPopup="menu"
              ariaExpanded={shareOpen}
              onClick={() => {
                // Reopening/toggling cancels any pending auto-close.
                clearShareTimer();
                setShareFeedback(null);
                setShareOpen((open) => !open);
              }}
            />
            {shareOpen && (
              <span
                role="menu"
                aria-label="Share message"
                className="absolute bottom-full end-0 z-30 mb-1 block w-56 rounded-lg border border-border bg-surface p-1 shadow-lg"
              >
                <button
                  type="button"
                  role="menuitem"
                  disabled={!hasText}
                  title={hasText ? undefined : "No text to copy"}
                  onClick={shareCopy}
                  className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-start text-xs text-foreground outline-none hover:bg-raised focus-visible:ring-1 focus-visible:ring-accent disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:bg-transparent"
                >
                  <Icon
                    name={shareFeedback === "copied" ? "check" : "copy"}
                    className="size-3.5 shrink-0 text-muted"
                  />
                  {shareFeedback === "copied" ? "Copied" : "Copy message text"}
                </button>
                <button
                  type="button"
                  role="menuitem"
                  onClick={shareDownload}
                  className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-start text-xs text-foreground outline-none hover:bg-raised focus-visible:ring-1 focus-visible:ring-accent"
                >
                  <Icon
                    name={shareFeedback === "downloaded" ? "check" : "download"}
                    className="size-3.5 shrink-0 text-muted"
                  />
                  {shareFeedback === "downloaded"
                    ? "Downloaded"
                    : "Download .md (this message)"}
                </button>
                {canNativeShare && (
                  <button
                    type="button"
                    role="menuitem"
                    disabled={!hasText}
                    title={hasText ? undefined : "No text to share"}
                    onClick={shareNative}
                    className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-start text-xs text-foreground outline-none hover:bg-raised focus-visible:ring-1 focus-visible:ring-accent disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:bg-transparent"
                  >
                    <Icon
                      name={shareFeedback === "shared" ? "check" : "share"}
                      className="size-3.5 shrink-0 text-muted"
                    />
                    {shareFeedback === "shared" ? "Shared" : "Share…"}
                  </button>
                )}
                {shareFeedback === "failed" && (
                  <span role="alert" className="block px-2 py-1 text-2xs text-danger">
                    That didn&apos;t work — try another option.
                  </span>
                )}
                <span className="block px-2 py-1 text-2xs text-muted">
                  No public link — rally has no share-link backend yet.
                </span>
              </span>
            )}
          </span>
          <ActionButton
            icon={copyState === "copied" ? "check" : copyState === "failed" ? "x" : "copy"}
            label="Copy message"
            title={
              !hasText
                ? "No text to copy"
                : copyState === "copied"
                  ? "Copied"
                  : copyState === "failed"
                    ? "Copy failed"
                    : "Copy message"
            }
            disabled={!hasText}
            onClick={copyMessage}
          />
          <span role="status" className="sr-only">
            {copyState === "copied"
              ? "Message copied"
              : copyState === "failed"
                ? "Copy failed"
                : ""}
          </span>
        </span>
      </div>
    );
  }
  if (message.type === "synthetic") {
    const failover = parseFailoverNotice(message);
    if (failover) return <FailoverNoticeCard event={failover} />;
    const result = parseSyntheticSubagent(message);
    if (result) {
      return (
        <SyntheticResultCard
          childID={result.childID}
          agent={result.agent}
          state={result.state}
          results={[{ message, body: result.body }]}
        />
      );
    }
    const shell = parseSyntheticShell(message);
    if (shell) return <ShellResultCard result={shell} message={message} />;
    const image = parseSyntheticImage(message);
    if (image)
      return (
        <ImageResultCard
          result={image}
          message={message}
          directory={directory}
          onOpenImage={onOpenImage}
        />
      );
    // A synthetic note that is not a subagent result still carries text the
    // model saw; show it muted rather than dropping it silently.
    const text = message.text ?? "";
    if (!text) return null;
    return (
      <div dir="auto" className="rounded-lg px-3 py-2 text-xs text-muted">
        <Markdown text={text} size="compact" />
      </div>
    );
  }
  if (message.type !== "assistant") {
    const text = message.text ?? "";
    if (!text) return null;
    return (
      <div className="min-w-0 max-w-full overflow-hidden rounded-lg border border-border/60 bg-canvas/60 px-3 py-2 text-xs text-muted [overflow-wrap:anywhere]">
        <p className="mb-1 text-3xs font-medium uppercase tracking-wide">{message.type}</p>
        <div dir="auto">
          <Markdown text={text} size="compact" />
        </div>
      </div>
    );
  }

  // Assistant messages render as turn blocks (see planTurnBlocks): the
  // transcript aggregates tool runs across step messages, and a lone
  // message row uses the same blocks so both paths stay identical.
  const blocks = planTurnBlocks([message], { includeReasoning: showReasoning });
  if (blocks.length === 0) return null;
  const segment = segmentTurnBlocks(blocks)[0];
  if (!segment || segment.kind !== "turn") return null;
  return (
    <AssistantTurn
      segment={segment}
      stores={stores}
      onOpenImage={onOpenImage}
      showReasoning={showReasoning}
      directory={directory}
    />
  );
});


// ---------------------------------------------------------------------------
// Permission prompts (compact, plain-language)
//
// The desktop previously had no way to answer a permission request at all:
// only a toast fired while the turn blocked. These cards render in the
// transcript for the open session (and its subagents), seeded from
// `GET /api/session/{id}/permission` and kept live by `permission.*`
// events. Replies use the same endpoint and decisions as the TUI:
// POST /api/session/{sessionID}/permission/{requestID}/reply with
// {decision: "once" | "always" | "reject"}; "always" is only offered when
// the request carries `save` patterns to remember.
// ---------------------------------------------------------------------------

interface PermissionRequest {
  id: string;
  sessionID: string;
  action: string;
  resources: string[];
  save?: string[];
  message?: string;
}

function parsePermissionRequest(value: unknown): PermissionRequest | null {
  if (value === null || typeof value !== "object") return null;
  const record = value as Record<string, unknown>;
  if (typeof record.id !== "string" || typeof record.sessionID !== "string") return null;
  const strings = (input: unknown): string[] =>
    Array.isArray(input)
      ? input.filter((entry): entry is string => typeof entry === "string")
      : [];
  return {
    id: record.id,
    sessionID: record.sessionID,
    action: typeof record.action === "string" ? record.action : "tool",
    resources: strings(record.resources),
    save: strings(record.save),
    message: typeof record.message === "string" ? record.message : undefined,
  };
}

/** Plain words for what the agent wants to do, before any jargon. */
const PERMISSION_VERBS: Record<string, string> = {
  shell: "Run a command",
  bash: "Run a command",
  edit: "Change a file",
  write: "Write a file",
  read: "Read a file",
  external_directory: "Use a folder outside the project",
  webfetch: "Fetch a web page",
  websearch: "Search the web",
  todowrite: "Update the task list",
  question: "Ask you a question",
  skill: "Load a skill",
  task: "Start a subagent",
  doom_loop: "Repeat a tool call that looks stuck",
};

function permissionSentence(request: PermissionRequest): string {
  const verb =
    PERMISSION_VERBS[request.action] ?? `Use the “${safeDisplayText(request.action)}” tool`;
  const [first, ...rest] = request.resources;
  if (!first || first === "*") return `${verb}.`;
  // Commands read best whole (truncated); paths read best as the file name,
  // with the full path one click away in Details.
  const isCommand = request.action === "shell" || request.action === "bash";
  // Display-only masking + escaping: a command carrying a credential
  // must not leak it into the card (or a screenshot of it), and
  // control/bidi/zero-width characters must show as visible notation
  // instead of silently reordering or hiding text; the reply still
  // approves the original request.
  // safeDisplayText (not mask-then-escape): masking must not be evadable
  // by an unsafe character inside the key name (API<U+202E>_KEY=...).
  const shown = safeDisplayText(first);
  const target = isCommand
    ? shown.length > 80
      ? `${shown.slice(0, 80)}…`
      : shown
    : safeDisplayText(first.split(/[\\/]/).pop() ?? first);
  const more = rest.length > 0 ? ` and ${rest.length} more` : "";
  return `${verb}: ${target}${more}.`;
}

function PermissionCard({
  request,
  fromSubagent,
  busy,
  onReply,
}: {
  request: PermissionRequest;
  fromSubagent: boolean;
  busy: boolean;
  onReply: (request: PermissionRequest, decision: "once" | "always" | "reject") => void;
}) {
  const canAlways = (request.save?.length ?? 0) > 0;
  return (
    <div
      role="alertdialog"
      aria-label={`Permission needed: ${permissionSentence(request)}`}
      data-find-ignore="true"
      className="mx-auto w-full max-w-[var(--chat-content-max-width)] rounded-xl border border-warning/40 bg-surface px-3.5 py-2.5 shadow-lg"
    >
      <div className="flex items-start gap-2.5">
        <Icon name="shield" className="mt-0.5 size-4 shrink-0 text-warning" />
        <div className="min-w-0 flex-1">
          <p className="text-sm text-foreground">
            <span className="font-medium">Permission needed.</span>{" "}
            <span dir="auto">{permissionSentence(request)}</span>
          </p>
          <p className="mt-0.5 text-xs text-muted">
            {fromSubagent ? "A subagent is waiting for your OK." : "The agent is waiting for your OK."}
            {request.message ? ` ${safeDisplayText(request.message)}` : ""}
          </p>
          <details className="mt-1.5 text-xs text-muted">
            <summary className="cursor-pointer select-none outline-none hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary">
              Details
            </summary>
            <dl className="mt-1.5 flex flex-col gap-1">
              <div className="flex gap-2">
                <dt className="shrink-0 font-medium">Action</dt>
                <dd dir="ltr" className="bidi-isolate font-mono text-11">{safeDisplayText(request.action)}</dd>
              </div>
              {request.resources.length > 0 && (
                <div className="flex gap-2">
                  <dt className="shrink-0 font-medium">Target</dt>
                  <dd className="min-w-0">
                    {request.resources.map((resource) => (
                      <span
                        key={resource}
                        dir="ltr"
                        title={safeDisplayText(resource)}
                        className="bidi-isolate block truncate font-mono text-11"
                      >
                        {safeDisplayText(resource)}
                      </span>
                    ))}
                  </dd>
                </div>
              )}
              {canAlways && (
                <div className="flex gap-2">
                  <dt className="shrink-0 font-medium">Always</dt>
                  <dd className="min-w-0">
                    remembers{" "}
                    {request.save?.map((pattern) => (
                      <span key={pattern} dir="ltr" className="bidi-isolate font-mono text-11">
                        {safeDisplayText(pattern)}{" "}
                      </span>
                    ))}
                  </dd>
                </div>
              )}
            </dl>
          </details>
        </div>
      </div>
      <div className="mt-2.5 flex flex-wrap items-center gap-1.5 ps-6">
        <button
          type="button"
          disabled={busy}
          onClick={() => onReply(request, "once")}
          className="h-7 rounded-md bg-accent px-2.5 text-xs font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-2 focus-visible:ring-primary disabled:opacity-40"
        >
          Allow once
        </button>
        {canAlways && (
          <button
            type="button"
            disabled={busy}
            onClick={() => onReply(request, "always")}
            title={`Always allow: ${safeDisplayText(request.save?.join(", ") ?? "")}`}
            className="h-7 rounded-md border border-border bg-canvas px-2.5 text-xs font-medium text-foreground outline-none hover:bg-raised focus-visible:ring-2 focus-visible:ring-primary disabled:opacity-40"
          >
            Always allow
          </button>
        )}
        <button
          type="button"
          disabled={busy}
          onClick={() => onReply(request, "reject")}
          className="h-7 rounded-md border border-border bg-canvas px-2.5 text-xs font-medium text-danger outline-none hover:bg-raised focus-visible:ring-2 focus-visible:ring-primary disabled:opacity-40"
        >
          Deny
        </button>
      </div>
    </div>
  );
}

export function Transcript({
  messages,
  sessionID,
  onChildSettled,
  directory,
  busy = false,
  interactive = true,
}: {
  messages: MessageInfo[];
  /** Owning session, for seeding/patching subagent child state. */
  sessionID?: string;
  /** Session workspace, for generated-image inline previews. */
  directory?: string;
  /** A child reached a terminal state; its synthetic result may have landed. */
  onChildSettled?: () => void;
  /** A turn is running: shows its live elapsed time (no exact tok/s yet). */
  busy?: boolean;
  /**
   * False when mounted but not usable — inert under the Settings modal,
   * or an unfocused tile. The Ctrl/Cmd+F find listener must not claim
   * the key then: `inert` blocks focus and clicks, not window listeners,
   * and Find in Settings has to keep working. (The other window
   * listeners in this file — lightbox/raw-tool Escape, share/file menu
   * dismissal — only exist while their surface is open, which an inert
   * fresh mount never is.)
   */
  interactive?: boolean;
}) {
  const scroller = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const [lightbox, setLightbox] = useState<LightboxImage | null>(null);
  // Find in conversation (Ctrl/Cmd+F while this transcript is on screen).
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [findIndex, setFindIndex] = useState(-1);
  const [findCount, setFindCount] = useState(0);
  const findInputRef = useRef<HTMLInputElement>(null);
  const findRangesRef = useRef<Range[]>([]);
  // Permission requests blocking this session or one of its subagents.
  const [permissions, setPermissions] = useState<PermissionRequest[]>([]);
  const [replyingPermission, setReplyingPermission] = useState<string | null>(null);
  const [permissionError, setPermissionError] = useState<string | null>(null);
  // Live text/reasoning deltas: REST text is empty until a fragment ends,
  // so without this overlay tool cards render before agent narration.
  const [liveFragments, setLiveFragments] = useState<LiveFragmentOverlay>(() => new Map());
  useEffect(() => {
    setLiveFragments(new Map());
  }, [sessionID]);
  useEffect(() => {
    setLiveFragments((overlay) => pruneLiveFragments(messages, overlay));
  }, [messages]);
  const mergedMessages = useMemo(
    () => mergeLiveFragments(messages, liveFragments),
    [messages, liveFragments],
  );
  const openImage = useCallback<OpenImage>((image) => setLightbox(image), []);
  const closeLightbox = useCallback(() => setLightbox(null), []);
  /** Follow new output only while the reader is already at the bottom. */
  const stick = useRef(true);

  const childStoreRef = useRef<ChildStore | null>(null);
  childStoreRef.current ??= createKeyedStore<ChildLive>();
  const progressStoreRef = useRef<ProgressStore | null>(null);
  progressStoreRef.current ??= createKeyedStore<Record<string, unknown>>();
  const childStore = childStoreRef.current;
  const progressStore = progressStoreRef.current;

  const showReasoning = usePrefs().showReasoning;
  const { blocks, syntheticByChild, childIDs, toolIDs } = useMemo(() => {
    const synthetic = new Map<string, SyntheticInfo>();
    const children = new Set<string>();
    const tools = new Set<string>();
    for (const message of mergedMessages) {
      const result = parseSyntheticSubagent(message);
      if (result?.childID) {
        children.add(result.childID);
        synthetic.set(result.childID, {
          state: result.state,
          agent: result.agent,
          time: message.time?.created,
        });
      }
      for (const part of message.content ?? []) {
        if (part.type !== "tool") continue;
        const tool = normalizeToolPart(part);
        if (!tool) continue;
        if (tool.id) tools.add(tool.id);
        const childID = subagentSpawn(tool)?.childID;
        if (childID) children.add(childID);
      }
    }
    return {
      blocks: planTurnBlocks(mergedMessages, { includeReasoning: showReasoning }),
      syntheticByChild: synthetic,
      childIDs: children,
      toolIDs: tools,
    };
  }, [mergedMessages, showReasoning]);

  const stores = useMemo<TranscriptStores>(
    () => ({ childStore, progressStore, syntheticByChild }),
    [childStore, progressStore, syntheticByChild],
  );

  // Per-turn metrics (elapsed · tok/s · tokens · cost) for the actions
  // rows, plus the running turn's live elapsed anchor.
  const turnMetrics = useMemo(
    () => deriveTurnMetrics(mergedMessages, { busy }),
    [mergedMessages, busy],
  );
  const segments = useMemo(() => segmentTurnBlocks(blocks), [blocks]);
  // When the busy flag first rose, as the live clock's fallback anchor
  // before any message timestamp exists (just sent, nothing streamed).
  const [busySince, setBusySince] = useState<number | undefined>(undefined);
  useEffect(() => {
    if (busy) {
      setBusySince((current) => current ?? Date.now());
    } else {
      setBusySince(undefined);
    }
  }, [busy]);
  // THE live working indicator: exactly one, at the end of the
  // transcript where the reader's eyes are during a long turn, near the
  // latest narration/tools and above the composer. The turn header, the
  // assistant-working placeholder and the no-work turn render none.
  // Shown while the session is busy (the sidebar/Stop signal — it wins
  // over a structural settle between steps) or the last turn is
  // intrinsically running; gone once the turn really settles, errors or
  // is interrupted and busy clears.
  const lastSegment = segments[segments.length - 1];
  const lastTurn = lastSegment?.kind === "turn" ? lastSegment : undefined;
  const showLiveWorking = resolveTurnRunning(lastTurn, busy);
  const liveNow = useNow(showLiveWorking);
  // One timer, one anchor: the live turn's start. Before any assistant
  // segment exists (just sent), the trailing user message anchors it.
  const liveStartedAt = lastTurn
    ? (turnMetrics.live?.startedAt ?? lastTurn.startedAt ?? busySince)
    : lastSegment?.kind === "block" && lastSegment.block.kind === "message"
      ? (lastSegment.block.message.time?.created ?? busySince)
      : busySince;
  const liveLabel = workedForLabel(
    liveStartedAt !== undefined ? Math.max(0, liveNow - liveStartedAt) : undefined,
    true,
  );
  const liveActivity =
    (lastTurn ? turnActivityLabel(lastTurn.blocks) : undefined) ?? "Thinking…";

  // Latest id sets for the SSE handler, which must not resubscribe per render.
  const childIDsRef = useRef(childIDs);
  childIDsRef.current = childIDs;
  const toolIDsRef = useRef(toolIDs);
  toolIDsRef.current = toolIDs;
  const sessionIDRef = useRef(sessionID);
  sessionIDRef.current = sessionID;
  const onChildSettledRef = useRef(onChildSettled);
  onChildSettledRef.current = onChildSettled;

  /** Seed/refresh child sessions + the active set. Failures stay "unknown". */
  const seedChildren = useCallback(async () => {
    const parent = sessionIDRef.current;
    if (!parent) return;
    const [children, active] = await Promise.all([
      listChildSessions(parent),
      listActiveSessions(),
    ]);
    if (sessionIDRef.current !== parent) return;
    const seen = new Set<string>();
    for (const child of children ?? []) {
      seen.add(child.id);
      childStore.patch(child.id, {
        session: child,
        ...(active ? { active: child.id in active } : {}),
      });
    }
    if (active) {
      for (const id of childIDsRef.current) {
        if (!seen.has(id)) childStore.patch(id, { active: id in active });
      }
    }
  }, [childStore]);

  const refreshChild = useCallback(
    async (childID: string) => {
      const [session, active] = await Promise.all([getSession(childID), listActiveSessions()]);
      childStore.patch(childID, {
        ...(session ? { session } : {}),
        ...(active ? { active: childID in active } : {}),
      });
    },
    [childStore],
  );

  // Seed on mount / thread switch, and whenever a new child appears.
  const childKey = [...childIDs].sort().join(",");
  useEffect(() => {
    void seedChildren();
  }, [seedChildren, sessionID, childKey]);

  // Events missed while the stream was down: reseed from REST on reconnect.
  useServerReconnect(
    useCallback(() => {
      // Missed deltas make the overlay stale; REST reseed is authoritative.
      setLiveFragments(new Map());
      void seedChildren();
    }, [seedChildren]),
    Boolean(sessionID),
  );

  // Throttled text snippets per child: deltas arrive far faster than a
  // readable activity line needs to update.
  const snippetBuffer = useRef(new Map<string, string>());
  const snippetTimer = useRef<number | undefined>(undefined);
  useEffect(
    () => () => {
      if (snippetTimer.current !== undefined) window.clearTimeout(snippetTimer.current);
      snippetBuffer.current.clear();
    },
    [],
  );
  const flushSnippets = useCallback(() => {
    snippetTimer.current = undefined;
    for (const [id, snippet] of snippetBuffer.current) {
      childStore.patch(id, { snippet });
    }
    snippetBuffer.current.clear();
  }, [childStore]);

  useServerEvents(
    useCallback(
      (event) => {
        const payload = eventPayload(event);
        if (event.type === "session.tool.progress") {
          const id = typeof payload.id === "string" ? payload.id : undefined;
          const metadata = payload.metadata;
          if (
            id &&
            toolIDsRef.current.has(id) &&
            metadata !== null &&
            typeof metadata === "object" &&
            !Array.isArray(metadata)
          ) {
            progressStore.set(id, metadata as Record<string, unknown>);
          }
          return;
        }
        if (event.type === "session.created" && payload.parentID === sessionIDRef.current) {
          void seedChildren();
          return;
        }
        const owner = typeof payload.sessionID === "string" ? payload.sessionID : undefined;
        if (owner && owner === sessionIDRef.current) {
          setLiveFragments((overlay) => applyLiveFragmentEvent(overlay, event.type, payload));
        }
        if (!owner || !childIDsRef.current.has(owner)) return;
        if (event.type.startsWith("permission.") && event.type !== "permission.asked") {
          childStore.patch(owner, { waitingApproval: false });
          return;
        }
        const update = childEventUpdate(event.type, payload);
        if (!update) return;
        const { snippet, refetch, ...patch } = update;
        if (Object.keys(patch).length > 0) {
          // A fresh execution supersedes an earlier terminal signal.
          if (patch.liveWorking) patch.liveTerminal = undefined;
          childStore.patch(owner, patch);
        }
        if (snippet) {
          const previous = snippetBuffer.current.get(owner) ?? childStore.get(owner)?.snippet ?? "";
          snippetBuffer.current.set(owner, (previous + snippet).slice(-160));
          if (snippetTimer.current === undefined) {
            snippetTimer.current = window.setTimeout(flushSnippets, 600);
          }
        }
        if (update.liveTerminal) {
          snippetBuffer.current.delete(owner);
          onChildSettledRef.current?.();
        }
        if (refetch) void refreshChild(owner);
      },
      [childStore, progressStore, seedChildren, refreshChild, flushSnippets],
    ),
    true,
  );


  // --- Find in conversation -------------------------------------------------
  // Ctrl/Cmd+F is only claimed while this transcript is mounted *and*
  // interactive (a thread is open and not inert under Settings);
  // everywhere else the browser/webview find keeps working. The find
  // input takes focus, so composer typing is never fought over.
  useEffect(() => {
    if (!interactive) {
      setFindOpen(false);
      return;
    }
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && !event.altKey && event.key.toLowerCase() === "f") {
        event.preventDefault();
        stick.current = false;
        setFindOpen(true);
        window.requestAnimationFrame(() => {
          findInputRef.current?.focus();
          findInputRef.current?.select();
        });
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [interactive]);

  const closeFind = useCallback(() => {
    setFindOpen(false);
    setFindQuery("");
    setFindIndex(-1);
    setFindCount(0);
    findRangesRef.current = [];
    scroller.current?.focus();
  }, []);

  const stepFind = useCallback(
    (direction: 1 | -1) => {
      setFindIndex((current) => stepMatchIndex(current, findCount, direction));
    },
    [findCount],
  );

  // Recompute match ranges whenever the query or the transcript changes.
  // Highlighting uses the CSS Custom Highlight API, which paints ranges
  // without mutating React-owned DOM; where it is unavailable the current
  // match is shown as a text selection instead (count/navigation/scroll
  // still work). Matches are per text node, so a phrase split across
  // inline elements will not match — same limit as the pure logic.
  useEffect(() => {
    const clearHighlights = () => {
      const highlights = (
        CSS as unknown as { highlights?: Map<string, unknown> }
      ).highlights;
      highlights?.delete("rally-find");
      highlights?.delete("rally-find-current");
    };
    if (!findOpen || findQuery.length === 0 || !contentRef.current) {
      findRangesRef.current = [];
      setFindCount(0);
      clearHighlights();
      return clearHighlights;
    }
    const ranges: Range[] = [];
    const walker = document.createTreeWalker(contentRef.current, NodeFilter.SHOW_TEXT, {
      acceptNode: (node) => {
        const parent = node.parentElement;
        if (!parent || parent.closest("[data-find-ignore]")) {
          return NodeFilter.FILTER_REJECT;
        }
        const tag = parent.tagName;
        if (tag === "SCRIPT" || tag === "STYLE" || tag === "TEXTAREA") {
          return NodeFilter.FILTER_REJECT;
        }
        return node.textContent && node.textContent.trim().length > 0
          ? NodeFilter.FILTER_ACCEPT
          : NodeFilter.FILTER_REJECT;
      },
    });
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const text = node.textContent ?? "";
      for (const match of findRanges(text, findQuery)) {
        const range = document.createRange();
        range.setStart(node, match.start);
        range.setEnd(node, match.end);
        ranges.push(range);
      }
    }
    findRangesRef.current = ranges;
    setFindCount(ranges.length);
    setFindIndex((current) => clampMatchIndex(current, ranges.length));

    const highlights = (
      CSS as unknown as {
        highlights?: {
          set: (name: string, highlight: unknown) => void;
          delete: (name: string) => void;
        };
      }
    ).highlights;
    const HighlightCtor = (
      window as unknown as { Highlight?: new (...ranges: Range[]) => unknown }
    ).Highlight;
    if (highlights && HighlightCtor && ranges.length > 0) {
      highlights.set("rally-find", new HighlightCtor(...ranges));
    } else {
      clearHighlights();
    }
    return clearHighlights;
  }, [findOpen, findQuery, messages]);

  // Paint the current match distinctly and scroll it into view.
  useEffect(() => {
    if (!findOpen || findIndex < 0) return;
    const range = findRangesRef.current[findIndex];
    const container = scroller.current;
    if (!range || !container) return;
    const highlights = (
      CSS as unknown as {
        highlights?: {
          set: (name: string, highlight: unknown) => void;
          delete: (name: string) => void;
        };
      }
    ).highlights;
    const HighlightCtor = (
      window as unknown as { Highlight?: new (...ranges: Range[]) => unknown }
    ).Highlight;
    if (highlights && HighlightCtor) {
      highlights.set("rally-find-current", new HighlightCtor(range));
    } else {
      // Fallback: select the current match so it is visibly marked.
      const selection = window.getSelection();
      selection?.removeAllRanges();
      selection?.addRange(range.cloneRange());
    }
    const rect = range.getBoundingClientRect();
    const box = container.getBoundingClientRect();
    if (rect.top < box.top + 48 || rect.bottom > box.bottom - 48) {
      container.scrollTop += rect.top - box.top - box.height / 2;
    }
  }, [findOpen, findIndex, findCount]);

  // --- Permission prompts ---------------------------------------------------
  // Seed from REST (this session + known subagents), then follow events.
  useEffect(() => {
    if (!sessionID) return;
    let cancelled = false;
    const owners = [sessionID, ...childIDs];
    void Promise.all(
      owners.map((owner) =>
        api<unknown>(`/session/${encodeURIComponent(owner)}/permission`).catch(() => []),
      ),
    ).then((lists) => {
      if (cancelled) return;
      const seeded = lists.flatMap((list) =>
        Array.isArray(list)
          ? list.flatMap((entry) => {
              const parsed = parsePermissionRequest(entry);
              return parsed ? [parsed] : [];
            })
          : [],
      );
      setPermissions((current) => {
        const byId = new Map(current.map((request) => [request.id, request]));
        for (const request of seeded) byId.set(request.id, request);
        // Drop seeded-away rows for owners we just re-read.
        return [...byId.values()].filter(
          (request) =>
            !owners.includes(request.sessionID) ||
            seeded.some((entry) => entry.id === request.id),
        );
      });
    });
    return () => {
      cancelled = true;
    };
    // childIDs is a fresh Set per render; childKey is its stable form.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sessionID, childKey]);

  useServerEvents(
    useCallback((event) => {
      if (!event.type.startsWith("permission.")) return;
      const payload = eventPayload(event);
      const owner = typeof payload.sessionID === "string" ? payload.sessionID : undefined;
      if (!owner || (owner !== sessionIDRef.current && !childIDsRef.current.has(owner))) {
        return;
      }
      if (event.type === "permission.asked") {
        const request = parsePermissionRequest(payload);
        if (!request) return;
        setPermissions((current) =>
          current.some((entry) => entry.id === request.id) ? current : [...current, request],
        );
      } else {
        const requestID =
          typeof payload.requestID === "string"
            ? payload.requestID
            : typeof payload.id === "string"
              ? payload.id
              : undefined;
        if (requestID) {
          setPermissions((current) => current.filter((entry) => entry.id !== requestID));
        }
      }
    }, []),
    Boolean(sessionID),
  );

  const replyPermission = useCallback(
    (request: PermissionRequest, decision: "once" | "always" | "reject") => {
      setReplyingPermission(request.id);
      setPermissionError(null);
      // Optimistic: the card leaves at once; a failed reply restores it.
      setPermissions((current) => current.filter((entry) => entry.id !== request.id));
      void api<unknown>(
        `/session/${encodeURIComponent(request.sessionID)}/permission/${encodeURIComponent(request.id)}/reply`,
        { method: "POST", body: { decision } },
      )
        .catch(() => {
          setPermissions((current) =>
            current.some((entry) => entry.id === request.id) ? current : [...current, request],
          );
          setPermissionError("Could not send your answer — the request is still waiting.");
        })
        .finally(() => setReplyingPermission(null));
    },
    [],
  );

  const [showScrollBottom, setShowScrollBottom] = useState(false);
  const updateScrollBottom = useCallback(() => {
    const element = scroller.current;
    if (!element) return;
    const distance = element.scrollHeight - element.scrollTop - element.clientHeight;
    stick.current = distance < 80;
    setShowScrollBottom(distance > 160);
  }, []);

  // Per-thread scroll memory (lib/threadScroll.ts): record where the
  // reader left this transcript so returning — from another thread,
  // home, or Settings — restores it instead of always landing at the
  // bottom. Saves are throttled; the unmount save below captures the
  // final position.
  const lastScrollSave = useRef(0);
  const saveScrollPosition = useCallback((forSessionID: string | undefined) => {
    const element = scroller.current;
    if (!element || !forSessionID) return;
    // Never record another thread's offset under this id (a cleanup
    // running after a switch), and never the clamped offset of an
    // empty/shrunk transcript (messages not loaded yet).
    if (
      !canSaveThreadScroll(
        forSessionID,
        sessionIDRef.current,
        element.scrollHeight,
        element.clientHeight,
      )
    ) {
      return;
    }
    const distance = element.scrollHeight - element.scrollTop - element.clientHeight;
    writeThreadScroll(forSessionID, {
      top: element.scrollTop,
      atBottom: distance < 80,
    });
  }, []);
  const onScroll = useCallback(() => {
    updateScrollBottom();
    const now = Date.now();
    if (now - lastScrollSave.current >= 150) {
      lastScrollSave.current = now;
      saveScrollPosition(sessionIDRef.current);
    }
  }, [updateScrollBottom, saveScrollPosition]);

  // Final capture on unmount / session switch (leaving for Settings
  // included), after the last throttled save.
  useEffect(() => {
    const forSessionID = sessionID;
    return () => saveScrollPosition(forSessionID);
  }, [sessionID, saveScrollPosition]);

  // Restore once per session, as soon as its messages are on screen
  // and before paint (layout effect), so there is no bottom-then-jump
  // flash. A reader who had scrolled up gets their offset back and
  // stick stays off — new output in a running thread must not yank
  // them down; a reader who was following the bottom keeps following.
  const restoredFor = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (!sessionID) {
      stick.current = true;
      return;
    }
    if (!canRestoreThreadScroll(sessionID, restoredFor.current, messages.length)) return;
    const element = scroller.current;
    if (!element) return;
    restoredFor.current = sessionID;
    const restore = resolveThreadScrollRestore(readThreadScroll(sessionID));
    if (restore.kind === "offset") {
      stick.current = false;
      element.scrollTop = restore.top;
    } else {
      stick.current = true;
      element.scrollTop = element.scrollHeight;
    }
    updateScrollBottom();
  }, [sessionID, messages, updateScrollBottom]);

  useEffect(() => {
    const element = scroller.current;
    if (element && stick.current) element.scrollTop = element.scrollHeight;
    updateScrollBottom();
  }, [messages, updateScrollBottom]);

  const scrollToBottom = () => {
    const element = scroller.current;
    if (!element) return;
    stick.current = true;
    // Record the intent now: the smooth scroll's own events are
    // throttled, and leaving mid-animation should still return to
    // the bottom the reader asked for.
    if (sessionIDRef.current) {
      writeThreadScroll(sessionIDRef.current, {
        top: element.scrollHeight,
        atBottom: true,
      });
    }
    setShowScrollBottom(false);
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    element.scrollTo({
      top: element.scrollHeight,
      behavior: reduced ? "auto" : "smooth",
    });
  };

  return (
    <div
      ref={scroller}
      onScroll={onScroll}
      tabIndex={-1}
      data-transcript-scroller="true"
      className="relative min-h-0 min-w-0 flex-1 overflow-x-hidden overflow-y-auto outline-none"
    >
      {findOpen && (
        <>
          <style>{`::highlight(rally-find){background-color:rgba(250,204,21,0.45)}::highlight(rally-find-current){background-color:rgba(249,115,22,0.8);color:#111}`}</style>
          <div
            data-find-ignore="true"
            role="search"
            aria-label="Find in conversation"
            className="sticky top-3 z-20 mx-auto flex w-fit max-w-[calc(100%-2rem)] items-center gap-1.5 rounded-xl border border-border bg-surface px-2 py-1.5 shadow-lg"
          >
            <Icon name="search" className="size-3.5 shrink-0 text-muted" />
            <input
              ref={findInputRef}
              value={findQuery}
              onChange={(event) => {
                setFindQuery(event.currentTarget.value);
                setFindIndex(0);
              }}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                  stepFind(event.shiftKey ? -1 : 1);
                } else if (event.key === "Escape") {
                  event.preventDefault();
                  closeFind();
                }
              }}
              placeholder="Find in conversation"
              aria-label="Find in conversation"
              dir="auto"
              className="h-7 w-48 min-w-0 rounded-md border border-border bg-canvas px-2 text-xs text-foreground outline-none placeholder:text-muted focus:border-primary/70 focus-visible:ring-1 focus-visible:ring-primary"
            />
            <span
              role="status"
              aria-live="polite"
              className="min-w-14 shrink-0 text-center text-2xs tabular-nums text-muted"
            >
              {findQuery.length === 0
                ? ""
                : findCount === 0
                  ? "No matches"
                  : `${findIndex + 1} of ${findCount}`}
            </span>
            <button
              type="button"
              aria-label="Previous match"
              title="Previous match (Shift+Enter)"
              disabled={findCount === 0}
              onClick={() => stepFind(-1)}
              className="grid size-6 shrink-0 place-items-center rounded text-muted outline-none hover:bg-raised hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary disabled:opacity-40"
            >
              <Icon name="chevronDown" className="size-3.5 rotate-180" />
            </button>
            <button
              type="button"
              aria-label="Next match"
              title="Next match (Enter)"
              disabled={findCount === 0}
              onClick={() => stepFind(1)}
              className="grid size-6 shrink-0 place-items-center rounded text-muted outline-none hover:bg-raised hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary disabled:opacity-40"
            >
              <Icon name="chevronDown" className="size-3.5" />
            </button>
            <button
              type="button"
              aria-label="Close find"
              title="Close find (Esc)"
              onClick={closeFind}
              className="grid size-6 shrink-0 place-items-center rounded text-muted outline-none hover:bg-raised hover:text-foreground focus-visible:ring-1 focus-visible:ring-primary"
            >
              <Icon name="x" className="size-3.5" />
            </button>
          </div>
        </>
      )}
      <div
        ref={contentRef}
        className="mx-auto flex w-full min-w-0 max-w-[var(--chat-content-max-width)] flex-col px-4 py-6 sm:px-6 sm:py-8"
      >
        {segments.map((segment, segmentIndex) => {
          if (segment.kind === "turn") {
            const metrics = segment.blocks
              .flatMap((block) =>
                block.kind === "assistant-actions" ||
                block.kind === "assistant-part" ||
                block.kind === "assistant-working" ||
                block.kind === "assistant-error"
                  ? [turnMetrics.byMessageId.get(block.message.id)]
                  : block.kind === "tool-group"
                    ? block.entries.map((entry) =>
                        turnMetrics.byMessageId.get(entry.messageId),
                      )
                    : [],
              )
              .find((entry) => entry !== undefined);
            return (
              <div
                key={segment.key}
                className="mt-4 min-w-0 max-w-full first:mt-0"
              >
                <AssistantTurn
                  segment={segment}
                  stores={stores}
                  onOpenImage={openImage}
                  showReasoning={showReasoning}
                  metrics={metrics}
                  busy={busy && segmentIndex === segments.length - 1}
                  live={segmentIndex === segments.length - 1}
                  directory={directory}
                />
              </div>
            );
          }
          const block = segment.block;
          return (
            <div
              key={segment.key}
              className={`min-w-0 max-w-full first:mt-0 ${turnBlockSpacing(block)}`}
            >
              {block.kind === "synthetic-group" ? (
                <SyntheticResultCard
                  childID={block.childID}
                  agent={block.agent}
                  state={block.state}
                  results={block.results.map(({ message, result }) => ({
                    message,
                    body: result.body,
                  }))}
                />
              ) : block.kind === "message" ? (
                <MessageRow
                  message={block.message}
                  stores={stores}
                  onOpenImage={openImage}
                  directory={directory}
                  sessionID={sessionID}
                />
              ) : null}
            </div>
          );
        })}
        {showLiveWorking && (
          <div className="mt-3">
            <WorkingIndicator label={liveLabel} activity={liveActivity} />
          </div>
        )}
      </div>
      {showScrollBottom && (
        <div className="pointer-events-none sticky bottom-4 z-10 flex h-0 justify-end pe-4 sm:pe-6">
          <button
            type="button"
            aria-label="Scroll to bottom"
            title="Scroll to bottom"
            onClick={scrollToBottom}
            className="pointer-events-auto grid size-9 -translate-y-full place-items-center rounded-full border border-border bg-surface text-muted shadow-lg outline-none transition-colors hover:text-foreground focus-visible:ring-2 focus-visible:ring-primary"
          >
            <Icon name="chevronDown" className="size-4" />
          </button>
        </div>
      )}
      {(permissions.length > 0 || permissionError) && (
        <div className="sticky bottom-4 z-20 flex flex-col gap-2 px-4 pb-2 sm:px-6">
          {permissionError && (
            <p
              role="alert"
              className="mx-auto w-full max-w-[var(--chat-content-max-width)] rounded-xl border border-danger/40 bg-surface px-3.5 py-2 text-xs text-danger shadow-lg"
            >
              {permissionError}
            </p>
          )}
          {permissions.map((request) => (
            <PermissionCard
              key={request.id}
              request={request}
              fromSubagent={request.sessionID !== sessionID}
              busy={replyingPermission === request.id}
              onReply={replyPermission}
            />
          ))}
        </div>
      )}
      {lightbox && <ImageLightbox image={lightbox} onClose={closeLightbox} />}
      <SelectionToolbar containerRef={scroller} />
    </div>
  );
}
