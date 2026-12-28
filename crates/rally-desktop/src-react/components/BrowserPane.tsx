/**
 * Browser pane, docked in the right column.
 *
 * In the desktop app the page is a native child webview owned by the Rust
 * shell (`browser_open` / `browser_bounds` / `browser_action` / `browser_close`),
 * exactly like the reference app: the pane only measures a rectangle, and the
 * guest renders over it. That is what lets ordinary sites (which refuse
 * framing) load, and the shell reports the real URL, title and history flags
 * as `browser-state` events.
 *
 * In a plain browser preview there is no native guest, so a same-layout
 * <iframe> stands in for it. A cross-origin frame exposes neither its URL
 * nor its history to the parent, and a framing-refused page is
 * indistinguishable from a loaded one, so preview mode tracks the addresses
 * it opened itself (lib/browser.ts), says when the address bar may be stale,
 * probes reachability to tell "unreachable" apart from "refuses framing",
 * and always offers opening the address in a real browser tab. Local server
 * discovery talks to the desktop shell and degrades inline when it is not
 * available.
 *
 * The guest runs in a profile: Default and named profiles are persistent
 * (shell-owned data directories, so site logins survive and stay
 * separate), Incognito is non-persistent and its visits/downloads are
 * never recorded. History (per persistent profile), bookmarks, downloads
 * and origin-scoped user scripts are the pane's own localStorage records
 * (lib/browserData.ts), managed from the toolbar menu; panels render in
 * flow above the content box because the native guest would cover
 * anything absolutely positioned over it. The start page lists local dev
 * servers (this project's, or all local listeners) for one-click open.
 * Password saving is deliberately absent: no OS-keyring storage exists in
 * the current dependency set, and the menu says so instead of faking it.
 */
import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import { activeProjectDirectory, api } from "../lib/api";
import { useActiveSession } from "../lib/activeSession";
import {
  base64ByteLength,
  BLANK_TAB_BLOCKED_OPS,
  BrowserAgentAttach,
  browserGuestVisibility,
  browserRpcPath,
  isStaleGeneration,
  mimeForDownloadName,
  parseAgentConsent,
  parsePressKey,
  scrubBrowserAgentText,
  UNSUPPORTED_OPS,
  type BrowserTabState,
} from "../lib/browserAgent";
import { useServerEvents } from "../lib/hooks";
import {
  browserClearProfileAction,
  browserFindAction,
  browserFaviconUrl,
  browserHistoryTarget,
  browserHostLabel,
  browserListenerUrl,
  browserZoomAction,
  clampBrowserZoom,
  migrateStoredBrowserZoom,
  EMPTY_BROWSER_HISTORY,
  isLoopbackListenerAddress,
  normalizeBrowserListeners,
  normalizeBrowserUrl,
  pushBrowserHistory,
  pushUnknownBrowserHistory,
  stepBrowserZoom,
  type BrowserHistory,
  type BrowserListener,
} from "../lib/browser";
import {
  addBrowserProfile,
  addBrowserUserScript,
  BROWSER_STORAGE_KEYS,
  browserHistoryStorageKey,
  browserProfileById,
  browserSuggestions,
  enabledBrowserUserScripts,
  isBrowserBookmarked,
  MAX_NAMED_BROWSER_PROFILES,
  parseActiveBrowserProfile,
  parseBrowserBookmarks,
  parseBrowserDownloads,
  parseBrowserHistory,
  parseBrowserProfiles,
  parseBrowserUserScripts,
  parseUserScriptMatches,
  recordBrowserVisit,
  removeBrowserBookmark,
  removeBrowserHistoryEntry,
  removeBrowserProfile,
  searchBrowserBookmarks,
  searchBrowserHistory,
  toggleBrowserBookmark,
  updateBrowserUserScriptMatches,
  upsertBrowserDownload,
  type BrowserBookmark,
  type BrowserDownload,
  type BrowserHistoryEntry,
  type BrowserProfile,
  type BrowserUserScript,
} from "../lib/browserData";
import {
  buildBrowserElementChip,
  dispatchContextChip,
  extractElementText,
  selectorForElement,
} from "../lib/contextChips";
import {
  BrowserLedger,
  type BrowserLedgerEntry,
} from "../lib/browserLedger";
import { log } from "../lib/log";
import { BrowserActivityPanel } from "./BrowserActivityPanel";
import { Icon, type IconName } from "./icons";
import "./browser.css";

export { normalizeBrowserUrl };

/** Download lifecycle emitted by the shell as `browser-download`. */
interface BrowserDownloadEvent {
  state: "started" | "finished" | "failed";
  url: string;
  path: string;
  size?: number;
}

type BrowserPanel =
  | "menu"
  | "siteinfo"
  | "profiles"
  | "history"
  | "bookmarks"
  | "downloads"
  | "find"
  | "scripts"
  | "clear"
  | "activity"
  | null;

/** localStorage read that never throws (privacy mode, quota, bad JSON). */
function stored<T>(parse: (raw: string | null) => T, key: string): T {
  try {
    return parse(window.localStorage.getItem(key));
  } catch {
    return parse(null);
  }
}

function persist(key: string, value: unknown) {
  try {
    window.localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // History/bookmarks are a convenience; a full or blocked store must
    // not break browsing.
  }
}

function storedZoom(): number {
  try {
    const migrated = window.localStorage.getItem(BROWSER_STORAGE_KEYS.zoomMigrated) === "1";
    const zoom = migrateStoredBrowserZoom(
      Number(window.localStorage.getItem(BROWSER_STORAGE_KEYS.zoom)),
      migrated,
    );
    if (!migrated) {
      window.localStorage.setItem(BROWSER_STORAGE_KEYS.zoomMigrated, "1");
      window.localStorage.setItem(BROWSER_STORAGE_KEYS.zoom, String(zoom));
    }
    return zoom;
  } catch {
    return 1;
  }
}

/** Star for the bookmark toggle; the shared icon set has no star. */
function StarIcon({ filled }: { filled: boolean }) {
  return (
    <svg
      viewBox="0 0 24 24"
      aria-hidden="true"
      className="size-3.5"
      fill={filled ? "currentColor" : "none"}
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinejoin="round"
    >
      <path d="m12 3.5 2.6 5.3 5.9.9-4.3 4.1 1 5.8-5.2-2.7-5.2 2.7 1-5.8L3.5 9.7l5.9-.9L12 3.5Z" />
    </svg>
  );
}

function MenuRow({
  icon,
  label,
  hint,
  disabled = false,
  onClick,
}: {
  icon: IconName;
  label: string;
  hint?: string;
  disabled?: boolean;
  onClick?: () => void;
}) {
  return (
    <button
      type="button"
      disabled={disabled}
      onClick={onClick}
      className="flex w-full items-center gap-2.5 px-3 py-2 text-left outline-none hover:bg-raised disabled:cursor-default disabled:opacity-60 disabled:hover:bg-transparent"
    >
      <Icon name={icon} className="size-4 shrink-0 text-muted" />
      <span className="min-w-0 flex-1">
        <span className="block truncate text-13 text-foreground">{label}</span>
        {hint && <span className="block break-words text-11 text-muted">{hint}</span>}
      </span>
    </button>
  );
}

/** Toolbar state emitted by the shell as `browser-state`. */
interface BrowserStatus {
  url: string;
  title: string;
  loading: boolean;
  canGoBack: boolean;
  canGoForward: boolean;
  picking: boolean;
  /** Profile the live guest was created with, as reported by the shell. */
  profile?: string;
}

/** Rectangle of the guest in CSS pixels, relative to the window viewport. */
interface BrowserBounds {
  x: number;
  y: number;
  width: number;
  height: number;
  viewport: { width: number; height: number };
}

/** True inside the Tauri shell; the native browser guest only exists there. */
const NATIVE = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const NO_LISTENERS = "No local servers found.";
const LISTENERS_UNAVAILABLE = "Local servers can only be listed in the rally desktop app.";
const EMBED_HINT =
  "Browser preview: pages that refuse embedding stay blank here. The desktop app loads them normally.";
const LOAD_TIMEOUT_MS = 15_000;

/**
 * Last page shown, kept at module level so closing and reopening the panel
 * (which unmounts this component and destroys the native guest) restores it
 * instead of starting over. Deliberately not persisted to storage: URLs can
 * carry tokens.
 */
let savedPane: { url: string; history: BrowserHistory } | null = null;

function listenerError(error: unknown): string {
  const text = error instanceof Error ? error.message : String(error);
  return /__TAURI|TAURI_INTERNALS|reading 'invoke'|not a function|^no$/i.test(text.trim())
    ? LISTENERS_UNAVAILABLE
    : text;
}

/** Last path segment, so `/home/me/work/rally` reads as `rally`. */
function projectName(path: string | undefined): string {
  if (!path) return "";
  const trimmed = path.replace(/[\\/]+$/, "");
  return trimmed.split(/[\\/]/).pop() ?? "";
}

function ToolButton({
  icon,
  label,
  disabled = false,
  active = false,
  onClick,
  children,
}: {
  icon?: IconName;
  label: string;
  disabled?: boolean;
  active?: boolean;
  onClick: () => void;
  children?: ReactNode;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      aria-pressed={active || undefined}
      disabled={disabled}
      onClick={onClick}
      className={`grid size-7 shrink-0 place-items-center rounded-md outline-none hover:bg-canvas hover:text-foreground disabled:opacity-30 disabled:hover:bg-transparent disabled:hover:text-muted ${
        active ? "text-accent" : "text-muted"
      }`}
    >
      {children ?? (icon && <Icon name={icon} className="size-3.5" />)}
    </button>
  );
}

/**
 * Agent attach (lib/browserAgent.ts): attached by default in a normal
 * profile, with no manual enable/consent control. The agent gets its own
 * isolated native guest/tab; background use never touches the user's
 * page/focus. An explicit user browser request reveals the panel and
 * agent tab without stealing composer focus. Stop closes the agent tab
 * and detaches for the current session only; incognito never attaches.
 */
const AGENT_CONTENT_CAP = 60_000;

interface AgentTab extends BrowserTabState {
  open: boolean;
}

/** A failure the attach layer reports as `{code, message}` to the agent. */
function agentFailure(code: string, message: string): { code: string; message: string } {
  return { code, message };
}

function unsupportedFailure(op: string): { code: string; message: string } {
  return agentFailure(
    "unsupported",
    UNSUPPORTED_OPS[op] ??
      `browser.${op} is not supported by the rally desktop browser (single WebKit guest).`,
  );
}

/** Typed refusal for an option the guest cannot honour; never ignore it. */
function unsupportedOption(op: string, option: string): { code: string; message: string } {
  return agentFailure(
    "unsupported",
    `browser.${op} option ${option} is not supported by the rally desktop browser (single WebKit guest, main frame only).`,
  );
}

/** True when the caller actually specified an option (null = not specified). */
function specified(value: unknown): boolean {
  return value !== undefined && value !== null;
}

/**
 * Download records (lib/browserData.ts) carry no profile field, so the
 * pane tags each download it sees with the profile that was active and
 * only ever lists downloads it can attribute to the current profile.
 * Untagged (legacy) records are not listed: claiming them for whichever
 * profile happens to be open would leak another profile's downloads.
 */
const AGENT_DOWNLOAD_PROFILES_KEY = "rally.browser.downloadProfiles";

function storedDownloadProfiles(): Record<string, string> {
  try {
    const parsed: unknown = JSON.parse(
      window.localStorage.getItem(AGENT_DOWNLOAD_PROFILES_KEY) ?? "{}",
    );
    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    return Object.fromEntries(
      Object.entries(parsed as Record<string, unknown>).filter(
        (entry): entry is [string, string] => typeof entry[1] === "string",
      ),
    );
  } catch {
    return {};
  }
}

/** `tab_<uuid>` for this pane mount; the server validates the shape. */
function newAgentTabId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `tab_${crypto.randomUUID()}`;
  }
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  bytes[6] = ((bytes[6] ?? 0) & 0x0f) | 0x40;
  bytes[8] = ((bytes[8] ?? 0) & 0x3f) | 0x80;
  const hex = [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
  return `tab_${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

/**
 * Stable `file_<uuid>` for a download record, whose own id is `url|path`.
 * Derived, not stored: the same record always lists under the same id.
 */
function agentFileId(recordId: string): string {
  let hash = 0x811c9dc5;
  let hex = "";
  for (let round = 0; round < 4; round += 1) {
    for (let i = 0; i < recordId.length; i += 1) {
      hash ^= recordId.charCodeAt(i) + round;
      hash = Math.imul(hash, 0x01000193) >>> 0;
    }
    hex += hash.toString(16).padStart(8, "0");
  }
  return `file_${hex.slice(0, 8)}-${hex.slice(8, 12)}-4${hex.slice(13, 16)}-8${hex.slice(17, 20)}-${hex.slice(20, 32)}`;
}

function asRecord(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function asArray(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}

function errorText(error: unknown): string {
  if (error instanceof Error) return error.message;
  const message = asRecord(error).message;
  return typeof message === "string" && message ? message : String(error);
}

/** True when the shell refused an action name it does not implement yet. */
function isUnknownAction(error: unknown): boolean {
  return /unknown (browser )?operation|unknown action|not implemented/i.test(errorText(error));
}

/** Snapshot/find text from an agent-control result, whatever shape it took. */
function agentContent(result: unknown): { content: string; truncated: boolean } {
  const record = asRecord(result);
  let content = "";
  if (typeof record.content === "string") {
    content = record.content;
  } else {
    const elements = asArray(record.elements).filter(
      (line): line is string => typeof line === "string",
    );
    const changed = asArray(record.changed).filter(
      (line): line is string => typeof line === "string",
    );
    const text =
      typeof record.text === "string"
        ? record.text
        : asArray(record.text)
            .filter((line): line is string => typeof line === "string")
            .join("\n");
    content = [...elements, ...changed, text].filter(Boolean).join("\n");
  }
  const truncated = record.truncated === true || content.length > AGENT_CONTENT_CAP;
  return { content: content.slice(0, AGENT_CONTENT_CAP), truncated };
}

/**
 * Downscale a PNG (base64) to at most `maxWidth` px wide, honouring the
 * screenshot option instead of ignoring it. Already-narrow images pass
 * through untouched; any decode/encode failure throws so the caller can
 * fail typed rather than return an over-wide image as if it complied.
 */
async function downscalePngBase64(data: string, maxWidth: number): Promise<string> {
  const binary = atob(data);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  const url = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    if (image.naturalWidth <= maxWidth) return data;
    const scale = maxWidth / image.naturalWidth;
    const canvas = document.createElement("canvas");
    canvas.width = maxWidth;
    canvas.height = Math.max(1, Math.round(image.naturalHeight * scale));
    const context = canvas.getContext("2d");
    if (!context) throw new Error("no 2d canvas context");
    context.drawImage(image, 0, 0, canvas.width, canvas.height);
    const blob = await new Promise<Blob | null>((resolve) =>
      canvas.toBlob(resolve, "image/png"),
    );
    if (!blob) throw new Error("png encode failed");
    const buffer = new Uint8Array(await blob.arrayBuffer());
    let text = "";
    for (let i = 0; i < buffer.length; i += 0x8000) {
      text += String.fromCharCode(...buffer.subarray(i, i + 0x8000));
    }
    return btoa(text);
  } finally {
    URL.revokeObjectURL(url);
  }
}

export function BrowserPane({ visible = true }: { visible?: boolean } = {}) {
  const [address, setAddress] = useState(savedPane?.url ?? "");
  const [url, setUrl] = useState(savedPane?.url ?? "");
  // User tabs (favicon/title/close, persisted). One native guest serves
  // the active tab, so switching reloads that tab's page — per-tab
  // guests are a native follow-up, not faked here.
  const [tabs, setTabs] = useState<Array<{ id: string; url: string; title: string }>>([
    { id: "tab-1", url: savedPane?.url ?? "", title: "" },
  ]);
  const [activeTabId, setActiveTabId] = useState(tabs[0]?.id ?? "tab-1");
  const [history, setHistory] = useState<BrowserHistory>(
    savedPane?.history ?? EMPTY_BROWSER_HISTORY,
  );
  const [title, setTitle] = useState(savedPane ? browserHostLabel(savedPane.url) : "");
  const [loading, setLoading] = useState(Boolean(savedPane?.url));
  const [staleAddress, setStaleAddress] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [frameKey, setFrameKey] = useState(0);
  const [notice, setNotice] = useState("");
  /** Isolated agent tab URL (separate guest; user page untouched). */
  const [agentPage, setAgentPage] = useState<string | null>(null);
  const [viewingAgent, setViewingAgent] = useState(false);
  const explicitBrowserRevealRef = useRef(false);
  const [agentNativeStatus, setAgentNativeStatus] = useState<BrowserStatus | null>(null);
  const [listeners, setListeners] = useState<BrowserListener[]>([]);
  const [listenersLoading, setListenersLoading] = useState(false);
  const [listenersError, setListenersError] = useState(NATIVE ? "" : LISTENERS_UNAVAILABLE);
  const [status, setStatus] = useState<BrowserStatus | null>(null);
  const [panel, setPanel] = useState<BrowserPanel>(null);
  const [profiles, setProfiles] = useState<BrowserProfile[]>(() =>
    stored(parseBrowserProfiles, BROWSER_STORAGE_KEYS.profiles),
  );
  const [activeProfileId, setActiveProfileId] = useState<string>(() =>
    stored(
      (raw) => parseActiveBrowserProfile(raw, profiles),
      BROWSER_STORAGE_KEYS.activeProfile,
    ),
  );
  const activeProfile = browserProfileById(profiles, activeProfileId);
  const incognito = activeProfile.kind === "incognito";
  // Event handlers registered once read the current profile through a ref.
  const activeProfileRef = useRef(activeProfileId);
  activeProfileRef.current = activeProfileId;
  const [visited, setVisited] = useState<BrowserHistoryEntry[]>(() => {
    const key = browserHistoryStorageKey(activeProfileId);
    return key ? stored(parseBrowserHistory, key) : [];
  });
  const [bookmarks, setBookmarks] = useState<BrowserBookmark[]>(() =>
    stored(parseBrowserBookmarks, BROWSER_STORAGE_KEYS.bookmarks),
  );
  const [downloads, setDownloads] = useState<BrowserDownload[]>(() =>
    stored(parseBrowserDownloads, BROWSER_STORAGE_KEYS.downloads),
  );
  const [scripts, setScripts] = useState<BrowserUserScript[]>(() =>
    stored(parseBrowserUserScripts, BROWSER_STORAGE_KEYS.scripts),
  );
  const [zoom, setZoom] = useState<number>(storedZoom);
  const [panelQuery, setPanelQuery] = useState("");
  const [findText, setFindText] = useState("");
  const [addressFocused, setAddressFocused] = useState(false);
  const [highlighted, setHighlighted] = useState(-1);
  const [scriptName, setScriptName] = useState("");
  const [scriptCode, setScriptCode] = useState("");
  const [scriptMatches, setScriptMatches] = useState("");
  const [profileName, setProfileName] = useState("");
  const [confirmClearProfileId, setConfirmClearProfileId] = useState("");
  const [confirmDeleteProfileId, setConfirmDeleteProfileId] = useState("");
  const [listenerScope, setListenerScope] = useState<"project" | "all">(() => {
    try {
      return window.localStorage.getItem(BROWSER_STORAGE_KEYS.listenerScope) === "all"
        ? "all"
        : "project";
    } catch {
      return "project";
    }
  });
  const [clearHistory, setClearHistory] = useState(true);
  const [clearBookmarks, setClearBookmarks] = useState(false);
  const [clearSiteData, setClearSiteData] = useState(true);
  const [clearDownloads, setClearDownloads] = useState(false);
  const [picking, setPicking] = useState(false);
  const pickerCleanupRef = useRef<(() => void) | null>(null);
  const frameRef = useRef<HTMLIFrameElement>(null);
  const addressRef = useRef<HTMLInputElement>(null);
  const navigateRef = useRef<(input: string) => void>(() => undefined);
  const contentRef = useRef<HTMLDivElement>(null);
  // Preview only: loads we initiated ourselves (src set / remount). A load
  // beyond those is an in-page navigation whose address we cannot read.
  const expectedLoads = useRef(!NATIVE && savedPane?.url ? 1 : 0);
  const navToken = useRef(0);
  const loadTimer = useRef<number | undefined>(undefined);
  const probeAbort = useRef<AbortController | undefined>(undefined);
  const activeSession = useActiveSession();
  // The list is scoped to the open project: its dev servers, not the machine's
  // system daemons. Resolved once per session change.
  const [projectDirectory, setProjectDirectory] = useState<string | undefined>(
    activeSession?.location?.directory,
  );

  // --- Agent attach -------------------------------------------------------
  const sessionID = activeSession?.id;
  // Attached by default (legacy stored toggle values migrate on).
  const agentEnabled = parseAgentConsent(null);
  const [stoppedSessionIds, setStoppedSessionIds] = useState<ReadonlySet<string>>(() => new Set());
  const stoppedSessionId = sessionID && stoppedSessionIds.has(sessionID) ? sessionID : null;
  const [agentStatus, setAgentStatus] = useState("detached");
  // Activity ledger: in-memory, capped, scrubbed (lib/browserLedger).
  // The ref is the store; state mirrors entries for rendering. Entries
  // belong to one profile+session scope: a profile switch (incognito
  // included) or a session change clears them, and the scoped mirror
  // below hides the previous scope's entries in the very render that
  // switches — incognito must never show another profile's activity.
  const ledgerRef = useRef<BrowserLedger | null>(null);
  if (ledgerRef.current === null) ledgerRef.current = new BrowserLedger();
  const ledgerScope = `${activeProfileId}\0${sessionID ?? ""}`;
  const ledgerScopeRef = useRef(ledgerScope);
  ledgerScopeRef.current = ledgerScope;
  const [ledgerState, setLedgerState] = useState<{
    scope: string;
    entries: readonly BrowserLedgerEntry[];
  }>({ scope: ledgerScope, entries: [] });
  const ledgerEntries =
    ledgerState.scope === ledgerScope ? ledgerState.entries : [];
  useEffect(
    () =>
      ledgerRef.current!.subscribe(() =>
        setLedgerState({
          scope: ledgerScopeRef.current,
          entries: [...ledgerRef.current!.entries()],
        }),
      ),
    [],
  );
  const previousLedgerScopeRef = useRef(ledgerScope);
  useEffect(() => {
    if (previousLedgerScopeRef.current === ledgerScope) return;
    previousLedgerScopeRef.current = ledgerScope;
    ledgerRef.current?.clear();
    setLedgerState({ scope: ledgerScope, entries: [] });
  }, [ledgerScope]);
  const [agentDetail, setAgentDetail] = useState("");
  const [agentTabId, setAgentTabId] = useState(newAgentTabId);
  const agentTabRef = useRef<AgentTab>({
    id: agentTabId,
    url: savedPane?.url ?? "about:blank",
    title: "",
    loading: false,
    canGoBack: false,
    canGoForward: false,
    generation: 0,
    open: false,
  });
  const attachRef = useRef<BrowserAgentAttach | null>(null);
  const agentEventHandlersRef = useRef(new Set<(raw: string) => void>());
  const mountedRef = useRef(true);
  // Latest values for the executor, which is created once and must never
  // act on a stale closure.
  const statusRef = useRef<BrowserStatus | null>(null);
  const downloadsRef = useRef<BrowserDownload[]>([]);
  const directoryRef = useRef<string | undefined>(undefined);
  const sessionRef = useRef<string | undefined>(undefined);
  const agentEnabledRef = useRef(agentEnabled);
  // URL the guest still shows after tabs.open{}/navigate to about:blank:
  // the shell only opens http(s), so the blank tab is agent-side state and
  // stale status events for that URL must not resurrect it as the tab URL.
  const agentBlankedFromRef = useRef<string | null>(null);
  const agentBlankIntentRef = useRef(false);
  // An agent-initiated navigation already bumped the tab generation
  // optimistically; the status mirror must not bump it a second time when
  // the shell reports the new URL, or the generation the agent was just
  // told would immediately look stale to the guard below.
  const agentNavPendingRef = useRef(false);
  const [downloadProfiles, setDownloadProfiles] =
    useState<Record<string, string>>(storedDownloadProfiles);
  const downloadProfilesRef = useRef(downloadProfiles);
  downloadProfilesRef.current = downloadProfiles;
  const agentNativeStatusRef = useRef<BrowserStatus | null>(null);
  statusRef.current = status;
  downloadsRef.current = downloads;
  directoryRef.current = projectDirectory;
  sessionRef.current = sessionID;
  agentEnabledRef.current = agentEnabled;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // Keep the shell's agent gate in step with default attach + Stop. The
  // shell holds two facts: `enabled` (default-on, not stopped, not
  // incognito — this gates the GUI executor and the console hook) and
  // `attachedSessionId` (the session this pane is currently attached to,
  // only while a guest page is open in it — the loopback MCP tools
  // additionally require it, so they work only inside the attached
  // session's window, not whenever the pane happens to be open; the MCP
  // caller itself carries no session identity, which is the documented
  // residual). Unmount clears both, so closing the pane revokes the MCP
  // gate instead of leaving it on. Older shells lack the command; their
  // rejection is ignored (the GUI executor still honours the toggle).
  const agentGateAttachedSessionId =
    agentEnabled &&
    stoppedSessionId !== sessionID &&
    !incognito &&
    agentStatus === "attached" &&
    sessionID &&
    projectDirectory &&
    NATIVE
      ? sessionID
      : null;
  useEffect(() => {
    if (!NATIVE) return;
    void invoke("browser_agent_set_enabled", {
      enabled: agentEnabled && stoppedSessionId !== sessionID && !incognito,
      attachedSessionId: agentGateAttachedSessionId,
    }).catch(() => undefined);
  }, [agentEnabled, stoppedSessionId, sessionID, incognito, agentGateAttachedSessionId]);
  useEffect(() => {
    if (!NATIVE) return;
    return () => {
      void invoke("browser_agent_set_enabled", {
        enabled: false,
        attachedSessionId: null,
      }).catch(() => undefined);
    };
  }, []);

  const stopAgent = useCallback(() => {
    explicitBrowserRevealRef.current = false;
    agentBlankIntentRef.current = false;
    setAgentPage(null);
    setViewingAgent(false);
    agentTabRef.current = { ...agentTabRef.current, open: false, loading: false };
    setStoppedSessionIds((current) => { const id = sessionRef.current; return id ? new Set(current).add(id) : current; });
    void invoke("browser_agent_close").catch(() => undefined);
  }, []);
  useEffect(() => {
    const onBrowserRequested = (event: Event) => {
      const requested = (event as CustomEvent<{ url?: unknown }>).detail?.url;
      if (typeof requested === "string" && requested.trim()) {
        // Launcher URL: open in the user's tab.
        window.setTimeout(() => navigateRef.current(requested), 0);
        return;
      }
      explicitBrowserRevealRef.current = true;
      setStoppedSessionIds((current) => { const id = sessionRef.current; if (!id || !current.has(id)) return current; const next = new Set(current); next.delete(id); return next; });
      setViewingAgent(true);
    };
    try {
      const pending = window.sessionStorage.getItem("rally.browser.pending-url");
      if (pending) {
        window.sessionStorage.removeItem("rally.browser.pending-url");
        window.setTimeout(() => navigateRef.current(pending), 0);
      }
    } catch {
      // pending URL is best effort
    }
    window.addEventListener("rally:browser-requested", onBrowserRequested);
    return () => window.removeEventListener("rally:browser-requested", onBrowserRequested);
  }, []);

  const agentTab = useCallback((): BrowserTabState => {
    const tab = agentTabRef.current;
    return {
      id: tab.id,
      url: scrubBrowserAgentText(tab.url || "about:blank"),
      title: scrubBrowserAgentText(tab.title),
      loading: tab.loading,
      canGoBack: tab.canGoBack,
      canGoForward: tab.canGoForward,
      generation: tab.generation,
    };
  }, []);

  const getAgentState = useCallback(
    (): { tabs: BrowserTabState[]; focusedTabID: string | null } =>
      agentTabRef.current.open
        ? { tabs: [agentTab()], focusedTabID: agentTabRef.current.id }
        : { tabs: [], focusedTabID: null },
    [agentTab],
  );

  /** One page operation in the shell; string results are parsed JSON. */
  const agentControl = useCallback(
    async (action: string, args: Record<string, unknown>): Promise<unknown> => {
      const result = await invoke<unknown>("browser_agent_control", { action, args });
      if (typeof result === "string") {
        try {
          return JSON.parse(result) as unknown;
        } catch {
          return result;
        }
      }
      return result;
    },
    [],
  );

  /**
   * Execute one `browser.*` command against the single guest. Returns
   * `{value}` in the operation's output shape; failures throw
   * `{code, message}` so the attach layer can report them typed.
   */
  const executeAgentCommand = useCallback(
    async (
      command: unknown,
      signal?: AbortSignal,
    ): Promise<{
      value: unknown;
      files?: Array<{ id: string; name: string; mime: string; data: string }>;
    }> => {
      const envelope = asRecord(command);
      const action = asRecord(envelope.action ?? envelope);
      const op = typeof action.type === "string" ? action.type : "";
      const files = asArray(envelope.files);
      const tab = agentTabRef.current;
      // Session switch / Stop / pane close / server cancel aborts
      // this signal: stop between steps instead of finishing the old
      // session's command against the new state. A guest action already
      // dispatched to the shell cannot be recalled (documented residual);
      // the attach layer suppresses its result.
      const throwIfAborted = () => {
        if (signal?.aborted) {
          throw agentFailure("cancelled", "Browser command cancelled.");
        }
      };
      throwIfAborted();

      if (op in UNSUPPORTED_OPS) throw unsupportedFailure(op);
      if (!op) throw agentFailure("invalid_input", "Missing browser operation type.");
      if (
        typeof action.tabID === "string" &&
        action.tabID !== tab.id &&
        op !== "tabs.list" &&
        op !== "tabs.open" &&
        op !== "preview"
      ) {
        throw agentFailure(
          "tab_unavailable",
          "This tab is closed or does not belong to the connected session. Call browser.tabs.list({}) and use an exact returned tabID.",
        );
      }

      if (agentBlankedFromRef.current !== null && BLANK_TAB_BLOCKED_OPS.has(op)) {
        throw agentFailure("invalid_input", "tab is about:blank; navigate first");
      }
      // Stale-generation guard: ref-bearing/mutating ops must target the
      // page generation the agent last saw. If the tab moved on (user
      // navigation, redirect), acting on the old refs could click/fill
      // the wrong element — fail typed and let the agent re-snapshot.
      if (
        isStaleGeneration(
          op,
          typeof envelope.generation === "number" ? envelope.generation : undefined,
          tab.generation,
        )
      ) {
        throw agentFailure(
          "stale_generation",
          "The tab navigated since this command was issued; call browser.snapshot({tabID}) for fresh refs and retry.",
        );
      }

      const sync = () => void attachRef.current?.syncState().catch(() => undefined);
      /**
       * Wait for a navigation the action may have started. A short grace
       * lets it register as loading; then poll tightly so a fast page
       * returns in ~50ms steps, not 200ms+100ms quanta.
       */
      const settle = async (
        budgetMs: number,
        graceMs = 120,
        extra?: Record<string, unknown>,
      ) => {
        if (graceMs > 0) {
          await new Promise((resolve) => window.setTimeout(resolve, graceMs));
        }
        const deadline = Date.now() + budgetMs;
        while (Date.now() < deadline) {
          throwIfAborted();
          if (!agentNativeStatusRef.current?.loading && !agentTabRef.current.loading) break;
          await new Promise((resolve) => window.setTimeout(resolve, 50));
        }
        sync();
        return { value: { ...agentTab(), ...extra } };
      };
      /** Page diff from a guest action result, shaped for the tool output. */
      const actionDiff = (result: unknown): Record<string, unknown> => {
        const record = asRecord(result);
        const lines = (value: unknown): string[] =>
          asArray(value)
            .filter((line): line is string => typeof line === "string")
            // Schema caps each line at 2048; truncate here so a long
            // paragraph can never fail decode after the action ran.
            .map((line) => (line.length > 2000 ? line.slice(0, 2000) + "…" : line));
        const changed = lines(record.changed);
        if (changed.length > 0 || typeof record.removed === "number") {
          return {
            changed: changed.slice(0, 60),
            removed: typeof record.removed === "number" ? record.removed : 0,
          };
        }
        // First action after open: guest returns full elements/text.
        const full = [...lines(record.elements), ...lines(record.text).slice(0, 20)];
        return full.length > 0 ? { changed: full.slice(0, 60), removed: 0 } : {};
      };
      const requireOpen = () => {
        if (!agentTabRef.current.open) {
          throw agentFailure(
            "tab_unavailable",
            "No page is open in the desktop browser. Call browser.tabs.open({url}) first.",
          );
        }
      };
      /**
       * Downloads attributable to the current profile only: a record's own
       * profile field when one exists, else the pane's tag from when the
       * download was seen. Unattributable records are excluded rather
       * than claimed for the open profile.
       */
      const currentProfileDownloads = (): BrowserDownload[] =>
        downloadsRef.current.filter((download) => {
          const field = (download as { profile?: unknown }).profile;
          const owner =
            typeof field === "string" ? field : downloadProfilesRef.current[download.id];
          return owner !== undefined && owner === activeProfileRef.current;
        });
      const openUrl = async (raw: unknown) => {
        const input = typeof raw === "string" ? raw.trim() : "";
        if (!input || input === "about:blank") {
          // Blank tab: destroy the agent guest so its previous page
          // (media/timers/downloads) does not keep running hidden and
          // "Show agent tab" cannot reveal a stale page. The tabID
          // stays usable for a later navigate, which recreates it.
          agentBlankIntentRef.current = true;
          agentBlankedFromRef.current =
            agentTabRef.current.url && agentTabRef.current.url !== "about:blank"
              ? agentTabRef.current.url
              : agentBlankedFromRef.current;
          await invoke("browser_agent_close").catch(() => undefined);
          setAgentPage(null);
          setViewingAgent(false);
          agentTabRef.current = {
            ...agentTabRef.current,
            url: "about:blank",
            title: "",
            loading: false,
            canGoBack: false,
            canGoForward: false,
            generation: agentTabRef.current.generation + 1,
            open: true,
          };
          sync();
          return { value: agentTab() };
        }
        let next: string;
        try {
          next = normalizeBrowserUrl(input);
        } catch (error) {
          throw agentFailure("invalid_input", errorText(error));
        }
        agentBlankedFromRef.current = null;
        agentBlankIntentRef.current = false;
        agentNavPendingRef.current = true;
        agentTabRef.current = {
          ...agentTabRef.current,
          url: next,
          title: browserHostLabel(next),
          loading: true,
          generation: agentTabRef.current.generation + 1,
          open: true,
        };
        try {
          await invoke("browser_agent_open", {
            url: next,
            bounds: null,
            profile: activeProfileRef.current,
          });
        } catch (error) {
          agentTabRef.current = { ...agentTabRef.current, loading: false, open: false };
          setAgentPage(null);
          setViewingAgent(false);
          throw agentFailure("error", errorText(error));
        }
        setAgentPage(next);
        // Fast path: tabs.open/navigate wait for document load (bounded)
        // and return the real title/URL, so "open X and tell me the
        // title" is ONE browser call — no wait+snapshot follow-ups. A
        // slow page returns honestly with loading:true at the budget.
        return settle(10_000, 0);
      };
      /**
       * Page action through the shell, then report settled tab + page
       * diff (changed lines/fresh refs) so no follow-up snapshot is
       * needed. Grace only for actions that can navigate.
       */
      const pageAction = async (
        shellAction: string,
        args: Record<string, unknown>,
        budgetMs = 1_200,
        graceMs = 120,
      ) => {
        requireOpen();
        throwIfAborted();
        let result: unknown;
        try {
          result = await agentControl(shellAction, args);
        } catch (error) {
          if (isUnknownAction(error)) throw unsupportedFailure(op);
          throw agentFailure("error", errorText(error));
        }
        return settle(budgetMs, graceMs, actionDiff(result));
      };

      switch (op) {
        case "tabs.list":
          return { value: getAgentState() };
        case "tabs.open":
          // Isolated agent tab: background by default. focus:true still
          // never steals the user's focus/panel; reveal is user-only.
          return openUrl(action.url);
        case "tabs.focus":
          // Reveal/focus is user-only; never steal the user's panel or
          // keyboard focus for the agent. Report that honestly.
          requireOpen();
          return { value: { ...agentTab(), focused: false } };
        case "tabs.close": {
          requireOpen();
          agentBlankedFromRef.current = null;
          agentBlankIntentRef.current = false;
          agentNavPendingRef.current = false;
          await invoke("browser_agent_close").catch(() => undefined);
          setAgentPage(null);
          setViewingAgent(false);
          agentTabRef.current = {
            ...agentTabRef.current,
            url: "about:blank",
            title: "",
            loading: false,
            canGoBack: false,
            canGoForward: false,
            generation: agentTabRef.current.generation + 1,
            open: false,
          };
          sync();
          return { value: { tabs: [], focusedTabID: null } };
        }
        case "preview": {
          const path = typeof action.path === "string" ? action.path.trim() : "";
          if (!path || path.length > 2048 || /[\u0000-\u001f\u007f]/.test(path)) {
            throw agentFailure("invalid_input", "preview needs a valid file path.");
          }
          // The pane cannot render a server-local file; say so in the
          // pane and fail typed instead of faking a successful preview.
          setNotice(
            `Agent preview: ${path} — file previews are not rendered in this browser pane yet.`,
          );
          throw agentFailure(
            "unsupported",
            `browser.preview cannot render ${path} in the rally desktop browser pane yet; the file was not shown to the user.`,
          );
        }
        case "navigate":
          return openUrl(action.url);
        case "back":
        case "forward":
        case "reload": {
          requireOpen();
          throwIfAborted();
          if (op === "back" && !agentTabRef.current.canGoBack) {
            throw agentFailure("invalid_input", "No earlier page in this tab's history.");
          }
          if (op === "forward" && !agentTabRef.current.canGoForward) {
            throw agentFailure("invalid_input", "No later page in this tab's history.");
          }
          agentNavPendingRef.current = true;
          agentTabRef.current = {
            ...agentTabRef.current,
            loading: true,
            generation: agentTabRef.current.generation + 1,
          };
          try {
            await invoke("browser_agent_action", { action: op });
          } catch (error) {
            throw agentFailure("error", errorText(error));
          }
          return settle(2_500);
        }
        case "stop": {
          requireOpen();
          await invoke("browser_agent_action", { action: "stop" }).catch(() => undefined);
          agentTabRef.current = { ...agentTabRef.current, loading: false };
          sync();
          return { value: agentTab() };
        }
        case "snapshot":
        case "find": {
          if (specified(action.frameID) && action.frameID !== "main") {
            throw unsupportedOption(op, "frameID (main frame only)");
          }
          for (const option of ["ref", "depth"] as const) {
            if (specified(action[option])) throw unsupportedOption(op, option);
          }
          if (action.boxes === true) throw unsupportedOption(op, "boxes");
          requireOpen();
          const shellAction = op === "snapshot" ? "snapshot_content" : "find_content";
          const args: Record<string, unknown> =
            op === "snapshot"
              ? // Compact by default: refs + leading text, not 12k chars.
                // find() is the cheap path for a specific target.
                { maxChars: 6_000 }
              : { text: typeof action.text === "string" ? action.text : "" };
          let result: unknown;
          try {
            result = await agentControl(shellAction, args);
          } catch (error) {
            if (!isUnknownAction(error)) throw agentFailure("error", errorText(error));
            // Older shell: read/find are the same content, less shaped.
            try {
              result = await agentControl(op === "snapshot" ? "read" : "find", args);
            } catch (cause) {
              throw agentFailure("error", errorText(cause));
            }
          }
          const { content, truncated } = agentContent(result);
          return { value: { tab: agentTab(), content, truncated } };
        }
        case "inspect": {
          // Read-only design inspect (computed styles etc.) through the
          // shell's finite `inspect` action; agentControl parses the
          // JSON-string result the guest script returns.
          requireOpen();
          throwIfAborted();
          const selector =
            typeof action.selector === "string" && action.selector
              ? action.selector
              : undefined;
          const ref =
            typeof action.ref === "string" && action.ref ? action.ref : undefined;
          if (!selector && !ref) {
            throw agentFailure(
              "invalid_input",
              "inspect needs a selector or a snapshot ref.",
            );
          }
          let result: unknown;
          try {
            result = await agentControl("inspect", {
              ...(selector ? { selector } : {}),
              ...(ref ? { ref } : {}),
            });
          } catch (error) {
            if (isUnknownAction(error)) throw unsupportedFailure(op);
            throw agentFailure("error", errorText(error));
          }
          if (!result || typeof result !== "object" || Array.isArray(result)) {
            throw agentFailure("error", "inspect returned no element data.");
          }
          return { value: { tab: agentTab(), inspect: result } };
        }
        case "click": {
          if (specified(action.button) && action.button !== "left") {
            throw unsupportedOption(op, "button (only left click)");
          }
          if (specified(action.count) && action.count !== 1) {
            throw unsupportedOption(op, "count (only single click)");
          }
          if (
            (Array.isArray(action.modifiers) && action.modifiers.length > 0) ||
            (specified(action.modifiers) && !Array.isArray(action.modifiers))
          ) {
            throw unsupportedOption(op, "modifiers");
          }
          return pageAction("click", { ref: action.ref });
        }
        case "hover":
          return pageAction("hover", { ref: action.ref }, 400, 0);
        case "drag":
          return pageAction("drag", { from: action.from, to: action.to });
        case "fill":
          return pageAction(
            "type",
            { ref: action.ref, text: typeof action.text === "string" ? action.text : "" },
            400,
            0,
          );
        case "fill_form": {
          // The shell's fill_form types text only; select/check fields
          // go through their own actions, in the order given.
          requireOpen();
          let lastResult: unknown;
          for (const field of asArray(action.fields)) {
            throwIfAborted();
            const record = asRecord(field);
            if (
              record.type !== undefined &&
              record.type !== "text" &&
              record.type !== "select" &&
              record.type !== "check"
            ) {
              throw agentFailure(
                "invalid_input",
                `fill_form field type ${String(record.type)} is not text, select or check.`,
              );
            }
            try {
              if (record.type === "select") {
                lastResult = await agentControl("select", { ref: record.ref, values: record.values });
              } else if (record.type === "check") {
                lastResult = await agentControl("check", {
                  ref: record.ref,
                  checked: record.checked === true,
                });
              } else {
                lastResult = await agentControl("fill_form", {
                  fields: [
                    {
                      ref: record.ref,
                      text:
                        typeof record.text === "string"
                          ? record.text
                          : typeof record.value === "string"
                            ? record.value
                            : "",
                    },
                  ],
                });
              }
            } catch (error) {
              if (isUnknownAction(error)) throw unsupportedFailure(op);
              throw agentFailure("error", errorText(error));
            }
          }
          return settle(400, 0, actionDiff(lastResult));
        }
        case "select":
          return pageAction("select", { ref: action.ref, values: action.values }, 400, 0);
        case "check":
          return pageAction("check", { ref: action.ref, checked: action.checked === true }, 400, 0);
        case "press": {
          const parsed = parsePressKey(action.key);
          if (!parsed) {
            throw unsupportedOption(
              op,
              `key ${JSON.stringify(action.key ?? null)} (named key, single character, or chord like Control+A)`,
            );
          }
          return pageAction("press", {
            key: parsed.key,
            modifiers: parsed.modifiers,
          });
        }
        case "scroll":
          return pageAction(
            "scroll",
            {
              deltaX: typeof action.deltaX === "number" ? action.deltaX : 0,
              deltaY: typeof action.deltaY === "number" ? action.deltaY : 0,
            },
            400,
            0,
          );
        case "wait": {
          if (specified(action.frameID) && action.frameID !== "main") {
            throw unsupportedOption(op, "frameID (main frame only)");
          }
          for (const option of ["ref", "depth"] as const) {
            if (specified(action[option])) throw unsupportedOption(op, option);
          }
          if (action.boxes === true) throw unsupportedOption(op, "boxes");
          requireOpen();
          const condition = typeof action.condition === "string" ? action.condition : "load";
          const timeoutMs =
            typeof action.timeoutMs === "number"
              ? Math.min(30_000, Math.max(100, action.timeoutMs))
              : 10_000;
          const text = typeof action.text === "string" ? action.text : "";
          if (condition === "text" && text) {
            try {
              await agentControl("wait", { text, timeoutMs });
            } catch (error) {
              throw agentFailure("timeout", errorText(error));
            }
            return settle(400);
          }
          // load / textGone: poll the state we actually have.
          const deadline = Date.now() + timeoutMs;
          for (;;) {
            throwIfAborted();
            const done =
              condition === "textGone" && text
                ? await agentControl("find", { text })
                    .then((result) => {
                      const record = asRecord(result);
                      return (
                        asArray(record.elements).length + asArray(record.text).length === 0
                      );
                    })
                    .catch(() => false)
                : !agentNativeStatusRef.current?.loading && !agentTabRef.current.loading;
            if (done) return settle(200);
            if (Date.now() >= deadline) {
              throw agentFailure(
                "timeout",
                condition === "textGone"
                  ? `Timed out waiting for text to disappear: ${text}`
                  : "Timed out waiting for the page to load.",
              );
            }
            await new Promise((resolve) => window.setTimeout(resolve, 200));
          }
        }
        case "frames": {
          requireOpen();
          let frames: unknown[] = [];
          try {
            const result = asRecord(await agentControl("frames", {}));
            frames = asArray(result.frames ?? result);
          } catch (error) {
            if (!isUnknownAction(error)) throw agentFailure("error", errorText(error));
          }
          const shaped = frames
            .map((frame) => asRecord(frame))
            .map((frame) => ({
              id:
                typeof frame.id === "string"
                  ? frame.id
                  : typeof frame.ref === "string"
                    ? frame.ref
                    : "",
              parentID: "main",
              url:
                typeof frame.url === "string"
                  ? frame.url
                  : typeof frame.src === "string"
                    ? frame.src
                    : "",
              name:
                typeof frame.name === "string"
                  ? frame.name
                  : typeof frame.title === "string"
                    ? frame.title
                    : "",
            }))
            .filter((frame) => frame.id);
          return {
            value: {
              tab: agentTab(),
              frames: [{ id: "main", url: agentTab().url, name: "" }, ...shaped],
            },
          };
        }
        case "console": {
          requireOpen();
          if (
            specified(action.level) &&
            !["debug", "info", "warning", "error"].includes(String(action.level))
          ) {
            throw agentFailure("invalid_input", "console level must be debug, info, warning or error.");
          }
          let result: Record<string, unknown>;
          try {
            // Fetch the whole bounded buffer (200 entries in the guest)
            // unfiltered and apply the schema's "this level and more
            // severe" plus limit here, so truncated/dropped are honest.
            result = asRecord(await agentControl("console", { limit: 200 }));
          } catch (error) {
            if (isUnknownAction(error)) throw unsupportedFailure(op);
            throw agentFailure("error", errorText(error));
          }
          const severity: Record<string, number> = {
            debug: 0,
            info: 1,
            warning: 2,
            error: 3,
          };
          const floor =
            typeof action.level === "string" ? (severity[action.level] ?? 0) : 0;
          const limit =
            typeof action.limit === "number"
              ? Math.min(500, Math.max(1, Math.trunc(action.limit)))
              : 50;
          const all = asArray(result.messages)
            .map((message, index) => {
              const record = asRecord(message);
              const rawLevel = typeof record.level === "string" ? record.level : "info";
              const level =
                rawLevel === "warn"
                  ? "warning"
                  : rawLevel === "log"
                    ? "info"
                    : rawLevel in severity
                      ? rawLevel
                      : "info";
              const source = asRecord(record.source);
              return {
                id: typeof record.id === "string" ? record.id : `console_${index}`,
                timestampMs:
                  typeof record.timestampMs === "number"
                    ? record.timestampMs
                    : typeof record.ts === "number"
                      ? record.ts
                      : 0,
                level,
                text:
                  typeof record.text === "string"
                    ? scrubBrowserAgentText(record.text).slice(0, 100_000)
                    : "",
                textTruncated: record.textTruncated === true,
                ...(typeof source.url === "string" && source.url
                  ? {
                      source: {
                        url: scrubBrowserAgentText(source.url),
                        line: typeof source.line === "number" ? source.line : 0,
                        column: typeof source.column === "number" ? source.column : 0,
                      },
                    }
                  : {}),
              };
            })
            .filter((message) => (severity[message.level] ?? 1) >= floor);
          const dropped =
            typeof result.dropped === "number" ? Math.max(0, Math.trunc(result.dropped)) : 0;
          return {
            value: {
              tab: agentTab(),
              messages: all.slice(-limit),
              // Truncated when the limit cut messages or the guest ring
              // buffer already overwrote older ones (dropped > 0).
              truncated: all.length > limit || dropped > 0,
              dropped,
            },
          };
        }
        case "network.list": {
          requireOpen();
          let result: Record<string, unknown>;
          try {
            // Fetch unfiltered: the guest's urlContains is case-insensitive
            // and pre-filtering there could drop literal matches beyond
            // its limit. The schema's filter is literal, applied below.
            result = asRecord(await agentControl("network", { limit: 500 }));
          } catch (error) {
            if (isUnknownAction(error)) throw unsupportedFailure(op);
            throw agentFailure("error", errorText(error));
          }
          // Resource-timing entries only: no method, headers or bodies
          // exist to report (that is why network.get is unsupported), so
          // method is the honest "UNKNOWN", never a fabricated GET.
          // timestampMs/durationMs/statusCode come from the timing entry
          // itself; state is completed because a timing entry exists only
          // once the resource finished (HTTP errors included).
          const resourceTypes: Record<string, string> = {
            script: "script",
            css: "stylesheet",
            img: "image",
            image: "image",
            fetch: "fetch",
            xmlhttprequest: "xhr",
            iframe: "document",
            frame: "document",
            navigation: "document",
            audio: "media",
            video: "media",
            font: "font",
            eventsource: "eventsource",
            websocket: "websocket",
            manifest: "manifest",
            // `link`/`beacon`/`other` initiators do not say which schema
            // type they were; "other" is the accurate answer.
          };
          const contains = typeof action.urlContains === "string" ? action.urlContains : "";
          const wantedType =
            typeof action.resourceType === "string" ? action.resourceType : "";
          const limit =
            typeof action.limit === "number"
              ? Math.min(500, Math.max(1, Math.trunc(action.limit)))
              : 50;
          const entries = asArray(result.requests ?? result.entries)
            .map((entry, index) => {
              const record = asRecord(entry);
              const rawUrl =
                typeof record.url === "string"
                  ? record.url
                  : typeof record.name === "string"
                    ? record.name
                    : "";
              const initiator =
                typeof record.initiatorType === "string" ? record.initiatorType : "";
              const timestampMs =
                typeof record.timestampMs === "number" ? record.timestampMs : 0;
              return {
                id:
                  typeof record.id === "string"
                    ? record.id
                    : `net_${index}_${Math.round(timestampMs)}`,
                url: scrubBrowserAgentText(rawUrl),
                method:
                  typeof record.method === "string" && record.method
                    ? record.method
                    : "UNKNOWN",
                resourceType:
                  typeof record.resourceType === "string"
                    ? record.resourceType
                    : (resourceTypes[initiator] ?? "other"),
                timestampMs,
                ...(typeof record.statusCode === "number" && record.statusCode > 0
                  ? { statusCode: Math.trunc(record.statusCode) }
                  : {}),
                state: "completed" as const,
                durationMs:
                  typeof record.durationMs === "number"
                    ? Math.round(record.durationMs)
                    : typeof record.duration === "number"
                      ? Math.round(record.duration)
                      : 0,
              };
            })
            .filter(
              (entry) =>
                entry.url &&
                (!contains || entry.url.includes(contains)) &&
                (!wantedType || entry.resourceType === wantedType),
            );
          const total =
            typeof result.total === "number" ? Math.max(0, Math.trunc(result.total)) : entries.length;
          return {
            value: {
              tab: agentTab(),
              requests: entries.slice(-limit),
              truncated: entries.length > limit || total > entries.length,
              // Entries the browser evicted from its timing buffer before
              // we read it are unknowable; dropped counts only what this
              // layer dropped, which is nothing beyond the limit above.
              dropped: 0,
            },
          };
        }
        case "screenshot": {
          if (specified(action.ref)) throw unsupportedOption(op, "ref");
          if (action.fullPage === true) throw unsupportedOption(op, "fullPage");
          if (specified(action.format) && action.format !== "png") {
            throw unsupportedOption(op, "format (only png)");
          }
          if (specified(action.quality)) {
            // Quality only applies to jpeg/webp, which are unsupported;
            // accepting and ignoring it for png would be a silent lie.
            throw unsupportedOption(op, "quality (png only, quality does not apply)");
          }
          const maxWidth =
            typeof action.maxWidth === "number" ? Math.trunc(action.maxWidth) : 1280;
          if (specified(action.maxWidth) && (maxWidth === null || maxWidth < 100 || maxWidth > 4000)) {
            throw agentFailure("invalid_input", "screenshot maxWidth must be between 100 and 4000.");
          }
          requireOpen();
          throwIfAborted();
          // Linux guest returns a real PNG (WebKit snapshot); other
          // platforms refuse in the shell, never a fake. Map that refusal
          // to the typed `unsupported` outcome (an unwrapped invoke
          // rejection would reach the agent as a generic desktop_error).
          let shot: Record<string, unknown>;
          try {
            shot = asRecord(await agentControl("screenshot", {}));
          } catch (error) {
            const message = errorText(error);
            throw agentFailure(
              /unavailable|not supported|unknown/i.test(message)
                ? "unsupported"
                : "error",
              message,
            );
          }
          throwIfAborted();
          let data = typeof shot.dataBase64 === "string" ? shot.dataBase64 : "";
          if (!data) {
            throw agentFailure("unsupported", "Screenshot unavailable in native guest.");
          }
          const mime = typeof shot.mime === "string" ? shot.mime : "image/png";
          if (mime !== "image/png") {
            throw agentFailure("unsupported", `Screenshot returned ${mime}; only png is supported.`);
          }
          {
            data = await downscalePngBase64(data, maxWidth).catch((error: unknown) => {
              throw agentFailure("error", `Could not honour screenshot maxWidth: ${errorText(error)}`);
            });
            throwIfAborted();
          }
          const id = `file_${crypto.randomUUID()}`;
          return {
            value: {
              tab: agentTab(),
              files: [{ id, name: "screenshot.png", mime, bytes: base64ByteLength(data), path: "" }],
            },
            files: [{ id, name: "screenshot.png", mime, data }],
          };
        }
        case "files.upload": {
          requireOpen();
          const uploads = files.map((file) => {
            const record = asRecord(file);
            return {
              id: record.id,
              name: typeof record.name === "string" ? record.name : "upload",
              mime: typeof record.mime === "string" ? record.mime : "application/octet-stream",
              dataBase64:
                typeof record.data === "string"
                  ? record.data
                  : typeof record.dataBase64 === "string"
                    ? record.dataBase64
                    : "",
            };
          });
          if (!uploads.length) {
            throw agentFailure("invalid_input", "files.upload arrived without file bytes.");
          }
          if (uploads.some((upload) => !upload.dataBase64)) {
            throw agentFailure("invalid_input", "files.upload arrived with an empty file body.");
          }
          const paths = asArray(action.paths);
          if (paths.length > 0 && paths.length !== uploads.length) {
            throw agentFailure(
              "invalid_input",
              `files.upload paths (${paths.length}) do not match the files received (${uploads.length}).`,
            );
          }
          const totalBytes = uploads.reduce(
            (sum, upload) => sum + base64ByteLength(upload.dataBase64),
            0,
          );
          if (totalBytes > 5 * 1024 * 1024) {
            throw agentFailure("invalid_input", "files.upload exceeds the 5 MiB total limit.");
          }
          return pageAction("upload", { ref: action.ref, files: uploads, paths: action.paths });
        }
        case "files.list": {
          requireOpen();
          const downloads = currentProfileDownloads();
          // Real sizes from the shell (stat, restricted to the downloads
          // directory); a record whose file is gone lists bytes 0 with
          // its recorded state, never an invented size. Older shells
          // without the action fall back to 0 = unknown.
          let sizes = new Map<string, number>();
          try {
            const stat = asRecord(
              await agentControl("download_stat", {
                paths: downloads.map((download) => download.path),
              }),
            );
            for (const entry of asArray(stat.files)) {
              const record = asRecord(entry);
              if (typeof record.path === "string" && typeof record.bytes === "number") {
                sizes.set(record.path, Math.max(0, Math.trunc(record.bytes)));
              }
            }
          } catch {
            sizes = new Map();
          }
          const listed = downloads.map((download) => {
            const name = (download.path.split(/[\\/]/).pop() || "download").slice(0, 200);
            return {
              id: agentFileId(download.id),
              name,
              mime: mimeForDownloadName(name),
              bytes: sizes.get(download.path) ?? 0,
              state:
                download.state === "finished"
                  ? "completed"
                  : download.state === "failed"
                    ? "failed"
                    : "pending",
            };
          });
          return { value: { tab: agentTab(), files: listed } };
        }
        case "files.get": {
          requireOpen();
          throwIfAborted();
          const wanted = typeof action.fileID === "string" ? action.fileID : "";
          const download = currentProfileDownloads().find(
            (entry) => agentFileId(entry.id) === wanted,
          );
          if (!download) {
            throw agentFailure(
              "file_unavailable",
              "That file ID is not a download of this tab. Call browser.files.list({tabID}) for current IDs.",
            );
          }
          if (download.state !== "finished") {
            throw agentFailure(
              "file_unavailable",
              `That download is ${download.state}, not finished; its bytes are not complete yet.`,
            );
          }
          // The shell reads the bytes back, restricted to the downloads
          // directory and the 5 MiB transfer cap; the agent never
          // supplies a path, only the file ID listed for this profile.
          let read: Record<string, unknown>;
          try {
            read = asRecord(
              await agentControl("download_read", { path: download.path }),
            );
          } catch (error) {
            const message = errorText(error);
            throw agentFailure(
              isUnknownAction(error) || /too large|over 5/i.test(message)
                ? "unsupported"
                : "file_unavailable",
              message,
            );
          }
          throwIfAborted();
          const data = typeof read.dataBase64 === "string" ? read.dataBase64 : "";
          if (!data) {
            throw agentFailure("file_unavailable", "The download could not be read back.");
          }
          const name = (download.path.split(/[\\/]/).pop() || "download").slice(0, 200);
          const mime = mimeForDownloadName(name);
          const id = agentFileId(download.id);
          return {
            value: {
              tab: agentTab(),
              files: [{ id, name, mime, bytes: base64ByteLength(data), path: "" }],
            },
            files: [{ id, name, mime, data }],
          };
        }
        default:
          throw unsupportedFailure(op);
      }
    },
    [agentControl, agentTab, getAgentState],
  );

  // A profile switch is a different browser identity: mint a fresh tab
  // id and bump the generation so no agent state from the old profile's
  // guest carries over. The attach effect below also re-runs on the
  // profile change, detaching the old connection before reattaching.
  const previousProfileRef = useRef(activeProfileId);
  useEffect(() => {
    if (previousProfileRef.current === activeProfileId) return;
    previousProfileRef.current = activeProfileId;
    const nextId = newAgentTabId();
    setAgentTabId(nextId);
    agentBlankedFromRef.current = null;
    agentBlankIntentRef.current = false;
    agentNavPendingRef.current = false;
    agentTabRef.current = {
      ...agentTabRef.current,
      id: nextId,
      open: false,
      loading: false,
      generation: agentTabRef.current.generation + 1,
    };
    setAgentPage(null);
    setViewingAgent(false);
    void invoke("browser_agent_close").catch(() => undefined);
    void attachRef.current?.syncState().catch(() => undefined);
  }, [activeProfileId]);

  // Attach by default for the active session; the agent opens
  // its own isolated guest, so no user page needs to be open and the
  // panel never has to pop open. Preview never attaches.
  const agentAttachWanted =
    NATIVE &&
    agentEnabled &&
    stoppedSessionId !== sessionID &&
    !incognito &&
    Boolean(sessionID) &&
    Boolean(projectDirectory);

  // Control events ride the shared server event stream; the attach layer
  // subscribes through this forwarding set.
  useServerEvents(
    useCallback((event) => {
      const raw = JSON.stringify(event.data);
      for (const handler of [...agentEventHandlersRef.current]) handler(raw);
    }, []),
    agentAttachWanted,
  );

  useEffect(() => {
    if (!agentAttachWanted || !sessionID || !projectDirectory) return;
    // Captured for this attach's lifetime: RPCs must not drift to a new
    // project/profile mid-connection; a change tears this attach down and
    // creates a fresh connection instead (both are effect deps below).
    const directory = projectDirectory;
    const profileId = activeProfileId;
    const attach = new BrowserAgentAttach({
      rpc: (method: string, input: unknown, signal?: AbortSignal) =>
        api<unknown>(browserRpcPath(method, directory), {
          method: "POST",
          // RpcCallRequest body is RpcInput: { input } (backend browser.rs).
          body: { input },
          signal,
        }),
      subscribe: (handler: (raw: string) => void) => {
        agentEventHandlersRef.current.add(handler);
        return () => {
          agentEventHandlersRef.current.delete(handler);
        };
      },
      execute: executeAgentCommand,
      getState: getAgentState,
      onLedgerEntry: (observation) => {
        // A command still in flight across a profile/session switch
        // belongs to the old scope (already cleared); recording it now
        // would leak it into the new profile/session — or incognito.
        if (
          activeProfileRef.current !== profileId ||
          sessionRef.current !== sessionID
        ) {
          return;
        }
        ledgerRef.current?.record(observation);
      },
      onStatus: (next: string, detail?: unknown) => {
        setAgentStatus(String(next));
        setAgentDetail(detail === undefined || detail === null ? "" : String(detail));
        if (String(next) === "error") {
          log("error", "browser", detail ? String(detail) : "attach failed");
        }
      },
    });
    attachRef.current = attach;
    attach.start(sessionID);
    return () => {
      if (attachRef.current === attach) attachRef.current = null;
      // Closing the guest (tabs.close / start page) gets a short grace
      // so the command's own result can still be reported before the
      // grant is revoked. Unmount, session change and the toggle revoke
      // immediately.
      const guestOnlyClose =
        mountedRef.current &&
        agentEnabledRef.current &&
        sessionRef.current === sessionID &&
        activeProfileRef.current === profileId &&
        directoryRef.current === directory;
      if (guestOnlyClose) {
        window.setTimeout(() => {
          attach.stop();
          if (!attachRef.current && mountedRef.current) setAgentStatus("detached");
        }, 750);
      } else {
        attach.stop();
        if (mountedRef.current) setAgentStatus("detached");
      }
    };
  }, [
    agentAttachWanted,
    sessionID,
    projectDirectory,
    activeProfileId,
    executeAgentCommand,
    getAgentState,
  ]);

  // The shell's browser-agent-state events are the agent tab's truth:
  // mirror them (generation bumps on navigation) and re-sync. User
  // guest navigations never touch the agent tab, and vice versa.
  useEffect(() => {
    const status = agentNativeStatus;
    agentNativeStatusRef.current = status;
    if (!status) return;
    const previous = agentTabRef.current;
    // Blank agent tab: stale events for the page the guest still shows
    // must not resurrect it; a genuinely different URL ends the blank.
    if (
      previous.open &&
      previous.url === "about:blank" &&
      agentBlankedFromRef.current !== null &&
      status.url === agentBlankedFromRef.current
    ) {
      return;
    }
    if (status.url && status.url !== agentBlankedFromRef.current) {
      agentBlankedFromRef.current = null;
      agentBlankIntentRef.current = false;
    }
    // Agent-initiated navigations already bumped the generation when the
    // command ran; the shell reporting the new URL is that same
    // navigation, not a second one. User navigations bump here.
    const agentNav = agentNavPendingRef.current;
    if (agentNav && status.url && !status.loading) {
      agentNavPendingRef.current = false;
    }
    const navigated =
      Boolean(status.url) && status.url !== previous.url && !agentNav;
    if (!status.url) {
      // Guest closed (revoke, profile/session switch, tabs.close):
      // passive status must not claim a dead tab is still active.
      // Exception: an intentional blank tab destroyed its guest on
      // purpose and its tabID stays usable for a later navigate.
      agentTabRef.current = {
        ...previous,
        url: "about:blank",
        title: "",
        loading: false,
        canGoBack: false,
        canGoForward: false,
        open: agentBlankIntentRef.current,
      };
      setAgentPage(null);
      setViewingAgent(false);
    } else {
      agentTabRef.current = {
        ...previous,
        url: status.url,
        title: status.title || previous.title,
        loading: status.loading,
        canGoBack: status.canGoBack,
        canGoForward: status.canGoForward,
        generation: previous.generation + (navigated ? 1 : 0),
        open: true,
      };
      setAgentPage(status.url);
    }
    void attachRef.current?.syncState().catch(() => undefined);
  }, [agentNativeStatus]);

  const previousSessionRef = useRef(sessionID);
  useEffect(() => {
    if (previousSessionRef.current === sessionID) return;
    previousSessionRef.current = sessionID;
    // A new session does not inherit the previous session's agent tab.
    agentBlankIntentRef.current = false;
    agentTabRef.current = { ...agentTabRef.current, open: false, loading: false };
    setAgentPage(null);
    // Explicit reveal survives only the home->new-session handoff: consume
    // it on the first session switch so it never leaks into later sessions.
    setViewingAgent(explicitBrowserRevealRef.current);
    explicitBrowserRevealRef.current = false;
    // Stop is per-session and sticky: switching away and back must not
    // silently re-attach a session the user stopped.
    void invoke("browser_agent_close").catch(() => undefined);
  }, [sessionID]);

  useEffect(() => {
    window.dispatchEvent(
      new CustomEvent("rally:agent-browser-active", { detail: Boolean(agentPage) }),
    );
    return () => {
      window.dispatchEvent(
        new CustomEvent("rally:agent-browser-active", { detail: false }),
      );
    };
  }, [agentPage]);

  useEffect(() => {
    if (activeSession?.location?.directory) {
      setProjectDirectory(activeSession.location.directory);
      return;
    }
    let cancelled = false;
    void Promise.resolve(activeProjectDirectory()).then((resolved) => {
      if (!cancelled) setProjectDirectory(resolved);
    });
    return () => {
      cancelled = true;
    };
  }, [activeSession?.location?.directory]);

  const report = useCallback((error: unknown) => {
    const message = error instanceof Error ? error.message : String(error);
    log("error", "browser", message);
    setNotice(message);
  }, []);

  // Remember the page for the next mount (panel close/reopen, tab switch).
  useEffect(() => {
    if (url) savedPane = { url, history };
  }, [url, history]);

  useEffect(() => {
    if (incognito) return;
    setTabs((current) =>
      current.map((tab) =>
        tab.id === activeTabId && tab.url !== url
          ? {
              ...tab,
              url,
              // A host-only title never overwrites a real page title.
              title:
                title && title !== browserHostLabel(url) ? title : tab.title || title,
            }
          : tab,
      ),
    );
  }, [url, title, activeTabId, incognito]);

  // Tabs are session-only: persisting tab URLs would record incognito
  // browsing (and leak normal titles into incognito), so nothing is
  // written to storage. The active page still restores via savedPane.

  useEffect(() => {
    // History belongs to the active persistent profile; incognito
    // history exists only in memory for this mount and is never stored.
    const key = browserHistoryStorageKey(activeProfileId);
    if (key) persist(key, visited);
  }, [visited, activeProfileId]);
  useEffect(() => persist(BROWSER_STORAGE_KEYS.profiles, profiles), [profiles]);
  useEffect(
    () => persist(BROWSER_STORAGE_KEYS.activeProfile, activeProfileId),
    [activeProfileId],
  );
  useEffect(() => {
    try {
      window.localStorage.setItem(BROWSER_STORAGE_KEYS.listenerScope, listenerScope);
    } catch {
      // Scope persistence is optional.
    }
  }, [listenerScope]);
  useEffect(() => persist(BROWSER_STORAGE_KEYS.bookmarks, bookmarks), [bookmarks]);
  useEffect(() => persist(BROWSER_STORAGE_KEYS.downloads, downloads), [downloads]);
  // Persist download->profile tags, pruned to records that still exist.
  useEffect(() => {
    setDownloadProfiles((current) => {
      const kept = Object.fromEntries(
        Object.entries(current).filter(([id]) =>
          downloads.some((download) => download.id === id),
        ),
      );
      return Object.keys(kept).length === Object.keys(current).length ? current : kept;
    });
  }, [downloads]);
  useEffect(
    () => persist(AGENT_DOWNLOAD_PROFILES_KEY, downloadProfiles),
    [downloadProfiles],
  );
  useEffect(() => persist(BROWSER_STORAGE_KEYS.scripts, scripts), [scripts]);
  useEffect(() => {
    try {
      window.localStorage.setItem(BROWSER_STORAGE_KEYS.zoom, String(zoom));
    } catch {
      // Zoom persistence is optional.
    }
  }, [zoom]);

  const recordVisit = useCallback((visitUrl: string, visitTitle: string) => {
    // Incognito visits are never recorded, in memory or storage.
    if (activeProfileRef.current === "incognito") return;
    setVisited((current) => recordBrowserVisit(current, visitUrl, visitTitle, Date.now()));
  }, []);

  // Without an open project there is nothing to scope to, so the start
  // page lists all local listeners instead of pretending otherwise.
  const effectiveListenerScope = projectDirectory ? listenerScope : "all";

  // One discovery per mount, scope change and refresh click; no idle
  // polling. Preview mode has no shell to ask, so it says so instead of
  // invoking into void. "All local" passes no directory: the shell then
  // drops system daemons and privileged ports, but every other local
  // listener (any project, any tool) is listed.
  const loadListeners = useCallback(async () => {
    if (!NATIVE) {
      setListeners([]);
      setListenersError(LISTENERS_UNAVAILABLE);
      return;
    }
    setListenersLoading(true);
    setListenersError("");
    try {
      const found = await invoke<unknown>("browser_listeners", {
        directory: effectiveListenerScope === "project" ? (projectDirectory ?? null) : null,
      });
      setListeners(normalizeBrowserListeners(found, projectDirectory));
    } catch (error) {
      setListeners([]);
      setListenersError(listenerError(error));
    } finally {
      setListenersLoading(false);
    }
  }, [projectDirectory, effectiveListenerScope]);

  useEffect(() => {
    void loadListeners();
  }, [loadListeners]);

  // The native guest reports navigation and loading changes as events. The
  // import stays lazy so a browser preview never loads the Tauri event code.
  useEffect(() => {
    if (!NATIVE) return;
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void import("@tauri-apps/api/event")
      .then(async ({ listen }) => {
        const stops = await Promise.all([
          listen<BrowserStatus>("browser-state", (event) => setStatus(event.payload)),
          listen<BrowserStatus>("browser-agent-state", (event) => setAgentNativeStatus(event.payload)),
          listen<BrowserDownloadEvent>("browser-download", (event) => {
            // Incognito downloads still save the file, but no record of
            // them is kept in the pane.
            if (activeProfileRef.current === "incognito") return;
            const profileId = activeProfileRef.current;
            const downloadId = `${event.payload.url}|${event.payload.path}`;
            setDownloadProfiles((current) =>
              current[downloadId] === profileId
                ? current
                : { ...current, [downloadId]: profileId },
            );
            setDownloads((current) =>
              upsertBrowserDownload(current, event.payload, Date.now()),
            );
          }),
        ]);
        return () => stops.forEach((stop) => stop());
      })
      .then((stop) => {
        if (cancelled) stop();
        else unlisten = stop;
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  // The guest is a native overlay, so it only knows the rectangle the pane
  // sends it. Re-send on every layout change of the content box (panel resize,
  // window resize, zoom).
  const measure = useCallback((): BrowserBounds | null => {
    const rect = contentRef.current?.getBoundingClientRect();
    if (!rect || rect.width < 1 || rect.height < 1) return null;
    return {
      x: rect.left,
      y: rect.top,
      width: rect.width,
      height: rect.height,
      viewport: { width: window.innerWidth, height: window.innerHeight },
    };
  }, []);

  const userGuestCreatedRef = useRef(false);
  const syncBounds = useCallback(() => {
    if (!NATIVE) return;
    const bounds = measure() ?? {
      x: 0, y: 0, width: 1, height: 1,
      viewport: { width: window.innerWidth, height: window.innerHeight },
    };
    // Hidden panel/tab: hide (never close) guests so pages/sessions
    // survive toggles exactly as left. Exactly one guest is shown: the
    // user's, or the agent's only after explicit reveal.
    const shown = browserGuestVisibility({
      panelVisible: visible,
      viewingAgent,
      agentOpen: Boolean(agentPage),
    });
    if (url && (visible || userGuestCreatedRef.current)) {
      userGuestCreatedRef.current = true;
      void invoke("browser_bounds", { bounds, visible: shown.userVisible }).catch(() => undefined);
    }
    // Always sync the agent guest, even with no agent page: a guest
    // left visible by a failed open/revoke must be hidden, and Rust
    // no-ops when no guest exists.
    void invoke("browser_agent_bounds", { bounds, visible: shown.agentVisible }).catch(() => undefined);
  }, [url, agentPage, viewingAgent, measure, visible]);

  useEffect(() => {
    if (!NATIVE) return;
    const node = contentRef.current;
    if (!node) return;
    const observer = new ResizeObserver(() => syncBounds());
    observer.observe(node);
    window.addEventListener("resize", syncBounds);
    syncBounds();
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", syncBounds);
    };
  }, [syncBounds, agentNativeStatus]);

  // Unmount (not panel hide/tab switch, which keep this mounted hidden)
  // destroys both guests; the user page restores from `savedPane`.
  useEffect(() => {
    if (!NATIVE) return;
    return () => {
      void invoke("browser_close").catch(() => undefined);
      void invoke("browser_agent_close").catch(() => undefined);
    };
  }, []);

  // The address bar always shows the viewed tab's current URL — the
  // agent tab's page while viewing it, otherwise the user's page —
  // unless the user is typing in it.
  const viewedUrl = viewingAgent && agentPage ? agentPage : url;
  useEffect(() => {
    if (document.activeElement !== addressRef.current) setAddress(viewedUrl);
  }, [viewedUrl]);
  useEffect(() => {
    if (!status?.url) return;
    setUrl(status.url);
    if (status.title) setTitle(status.title);
  }, [status?.url, status?.title]);

  // Persisted history follows real native navigations. Recording waits
  // for loading to settle so redirects land once, with their real title.
  useEffect(() => {
    if (NATIVE && status?.url && !status.loading) {
      recordVisit(status.url, status.title || browserHostLabel(status.url));
    }
  }, [status?.url, status?.title, status?.loading, recordVisit]);

  const openNative = useCallback(
    (next: string, profileId: string = activeProfileRef.current) => {
      const bounds = measure();
      if (!bounds) {
        setLoading(false);
        report("Open the browser panel first.");
        return;
      }
      setLoading(true);
      // Opening the user's page always ends agent-tab viewing, so the
      // banner and bounds sync agree with the guest Rust shows.
      setViewingAgent(false);
      // Enabled, site-scoped user scripts ride along on every open; the
      // shell applies them only when it creates the guest, so changes
      // take effect when the guest is recreated (panel reopen, profile
      // switch, or the scripts panel's reopen action). A profile change
      // also recreates the guest in the shell.
      void invoke<BrowserStatus>("browser_open", {
        url: next,
        bounds,
        profile: profileId,
        scripts: enabledBrowserUserScripts(scripts),
      })
        .then((opened) => {
          setStatus(opened);
          setUrl(next);
          setLoading(false);
          if (zoom !== 1) {
            void invoke("browser_action", { action: browserZoomAction(zoom) }).catch(
              () => undefined,
            );
          }
        })
        .catch((error) => {
          setLoading(false);
          report(error);
        });
    },
    [measure, report, scripts, zoom],
  );

  /**
   * Preview reachability probe. A loaded cross-origin page, a
   * framing-refused page and a network error page all look identical from
   * the parent (load fires, access throws); a no-cors request separates
   * "unreachable" (rejects) from the other two (opaque resolve).
   */
  const probeReachable = useCallback((next: string, token: number) => {
    probeAbort.current?.abort();
    const controller = new AbortController();
    probeAbort.current = controller;
    const timer = window.setTimeout(() => controller.abort(), 10_000);
    const attempt = (method: string) =>
      fetch(next, { method, mode: "no-cors", signal: controller.signal });
    void attempt("HEAD")
      .catch(() => attempt("GET"))
      .catch(() => {
        if (navToken.current !== token) return;
        setLoading(false);
        setLoadError(
          `Couldn't reach ${browserHostLabel(next)} from the browser preview. ` +
            "Check the address and that the server is running, or open it in your browser.",
        );
      })
      .finally(() => window.clearTimeout(timer));
  }, []);

  /** Load a known address in the preview frame (remount guarantees the src). */
  const loadInFrame = useCallback(
    (next: string) => {
      const token = ++navToken.current;
      expectedLoads.current += 1;
      setUrl(next);
      setAddress(next);
      setTitle(browserHostLabel(next));
      setStaleAddress(false);
      setLoadError("");
      setLoading(true);
      setFrameKey((key) => key + 1);
      window.clearTimeout(loadTimer.current);
      loadTimer.current = window.setTimeout(() => {
        if (navToken.current !== token) return;
        setLoading(false);
        setLoadError(
          `${browserHostLabel(next)} didn't finish loading in the browser preview. ` +
            "Retry, or open it in your browser.",
        );
      }, LOAD_TIMEOUT_MS);
      probeReachable(next, token);
      recordVisit(next, browserHostLabel(next));
    },
    [probeReachable, recordVisit],
  );

  // A restored page needs its probe/timeout armed too (preview), and the
  // native guest recreated over the pane (desktop).
  const restoredUrl = useRef(savedPane?.url ?? tabs[0]?.url ?? "");
  useEffect(() => {
    const restored = restoredUrl.current;
    if (!restored) return;
    if (!savedPane?.url) {
      setUrl(restored);
      setAddress(restored);
      setTitle(tabs[0]?.title || browserHostLabel(restored));
    }
    if (NATIVE) {
      openNative(restored);
    } else {
      const token = ++navToken.current;
      probeReachable(restored, token);
      loadTimer.current = window.setTimeout(() => {
        if (navToken.current !== token) return;
        setLoading(false);
        setLoadError(
          `${browserHostLabel(restored)} didn't finish loading in the browser preview. ` +
            "Retry, or open it in your browser.",
        );
      }, LOAD_TIMEOUT_MS);
    }
    // Mount-only: `restoredUrl` is fixed for this mount.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(
    () => () => {
      window.clearTimeout(loadTimer.current);
      probeAbort.current?.abort();
    },
    [],
  );

  const navigate = (input: string) => {
    setViewingAgent(false);
    let next: string;
    try {
      next = normalizeBrowserUrl(input);
    } catch (error) {
      report(error);
      return;
    }
    setNotice("");
    addressRef.current?.blur();
    if (NATIVE) {
      setAddress(next);
      setUrl(next);
      setTitle(browserHostLabel(next));
      openNative(next);
      return;
    }
    setHistory((current) => pushBrowserHistory(current, next));
    loadInFrame(next);
  };

  navigateRef.current = navigate;

  const nativeAction = (action: string) => {
    if (!NATIVE) return false;
    void invoke("browser_action", { action }).catch(report);
    return true;
  };

  const reload = () => {
    if (viewingAgent && agentPage) {
      if (NATIVE) void invoke("browser_agent_action", { action: "reload" }).catch(report);
      return;
    }
    if (!url) return;
    setNotice("");
    if (nativeAction("reload")) return;
    if (staleAddress) {
      setNotice(
        "Reloaded the address-bar page: in the browser preview, a page you " +
          "clicked to inside the frame can't be reloaded directly.",
      );
    }
    loadInFrame(url);
  };

  const act = (action: "back" | "forward") => {
    setNotice("");
    if (viewingAgent && agentPage) {
      if (NATIVE) void invoke("browser_agent_action", { action }).catch(report);
      return;
    }
    if (nativeAction(action)) return;
    const target = browserHistoryTarget(history, action);
    if (!target) return;
    setHistory((current) => ({ ...current, index: target.index }));
    loadInFrame(target.url);
  };

  const stopLoading = () => {
    if (viewingAgent && agentPage) {
      if (NATIVE) void invoke("browser_agent_action", { action: "stop" }).catch(report);
      return;
    }
    if (nativeAction("stop")) return;
    // Preview: window.stop is not reachable cross-origin; settle the
    // pane's own loading state and say the frame itself may continue.
    window.clearTimeout(loadTimer.current);
    probeAbort.current?.abort();
    setLoading(false);
    try {
      frameRef.current?.contentWindow?.stop();
    } catch {
      setNotice("Stopped waiting in the preview; the framed page itself may keep loading.");
    }
  };

  const applyZoom = (next: number) => {
    const clamped = clampBrowserZoom(next);
    setZoom(clamped);
    if (NATIVE && url) {
      void invoke("browser_action", { action: browserZoomAction(clamped) }).catch(report);
    }
  };

  const runFind = (direction: "find" | "next" | "prev") => {
    if (!url) return;
    if (NATIVE) {
      const action =
        direction === "find"
          ? browserFindAction(findText)
          : direction === "next"
            ? "find-next"
            : "find-prev";
      void invoke("browser_action", { action }).catch(report);
      return;
    }
    // Preview find only works same-origin; a cross-origin frame throws.
    try {
      const frameWindow = frameRef.current?.contentWindow as
        | (Window & { find?: (text: string, a?: boolean, b?: boolean, c?: boolean) => boolean })
        | null
        | undefined;
      if (!frameWindow?.find?.(findText, false, direction === "prev", true)) {
        setNotice(`No match for "${findText}" on this page.`);
      }
    } catch {
      setNotice(
        "Find in page needs the desktop app for other sites; the browser preview can only search same-origin pages.",
      );
    }
  };

  const closeFind = () => {
    setPanel(null);
    if (NATIVE && url) {
      void invoke("browser_action", { action: "find-clear" }).catch(() => undefined);
    }
  };

  const copyLink = () => {
    if (!viewedUrl) return;
    void navigator.clipboard
      .writeText(viewedUrl)
      .then(() => setNotice("Link copied."))
      .catch(() => setNotice("Could not copy the link; copy it from the address bar."));
  };

  /** Save a PNG of the viewed tab (native guest snapshot). */
  const takeScreenshot = () => {
    setPanel(null);
    if (!NATIVE || !viewedUrl) {
      setNotice("Screenshots need the desktop app.");
      return;
    }
    if (viewingAgent && incognito) {
      setNotice("Agent screenshots are never taken in Incognito.");
      return;
    }
    void invoke<{ mime: string; dataBase64: string }>("browser_screenshot", {
      agent: Boolean(viewingAgent && agentPage),
    })
      .then((shot) => {
        const link = document.createElement("a");
        link.href = `data:${shot.mime};base64,${shot.dataBase64}`;
        link.download = `rally-${browserHostLabel(viewedUrl)}.png`;
        link.click();
        setNotice("Screenshot download started — check your downloads folder.");
      })
      .catch(report);
  };

  // --- Element picker -> composer chip (lib/contextChips.ts) -------------
  // Preview + same-origin page: hover highlights, click attaches a bounded,
  // untrusted-labelled chip (URL/title/selector/text; script/style and form
  // values excluded) and cancels the click so the page does not navigate.
  // Cross-origin preview pages are unreachable by design, and the native
  // guest exposes no picker/eval action to the frontend yet (browser_action
  // is a fixed whitelist, the guest has no IPC back) — both say so honestly
  // instead of faking a pick. No screenshot region is captured.
  const stopPicker = useCallback(() => {
    pickerCleanupRef.current?.();
    pickerCleanupRef.current = null;
    setPicking(false);
  }, []);

  const togglePicker = () => {
    if (picking) {
      stopPicker();
      setNotice("");
      return;
    }
    if (!url) return;
    if (NATIVE) {
      setNotice(
        "Element picker is not wired in the desktop app yet: the native browser guest exposes no picker action to the GUI. It works in the browser preview on same-origin pages.",
      );
      return;
    }
    let doc: Document | null = null;
    try {
      doc = frameRef.current?.contentDocument ?? null;
      // Touching location throws for a cross-origin frame.
      if (doc) void doc.location.href;
    } catch {
      doc = null;
    }
    if (!doc) {
      setNotice(
        "Element picker needs a same-origin page in the browser preview; this page is cross-origin, so its elements cannot be read here.",
      );
      return;
    }
    const frameDoc = doc;
    let highlighted: HTMLElement | null = null;
    let previousOutline = "";
    const restoreHighlight = () => {
      if (highlighted) highlighted.style.outline = previousOutline;
      highlighted = null;
    };
    const onMove = (event: MouseEvent) => {
      // Framed elements belong to another realm: `instanceof Element`
      // (this window's) is false for them, so check nodeType instead.
      const target =
        (event.target as Node | null)?.nodeType === 1
          ? (event.target as HTMLElement)
          : null;
      if (!target || target === highlighted) return;
      restoreHighlight();
      highlighted = target;
      previousOutline = target.style.outline;
      target.style.outline = "2px solid #e8590c";
      target.style.outlineOffset = "-2px";
    };
    const onClick = (event: MouseEvent) => {
      event.preventDefault();
      event.stopPropagation();
      const target =
        (event.target as Node | null)?.nodeType === 1 ? (event.target as Element) : null;
      stopPicker();
      if (!target) return;
      const chip = buildBrowserElementChip({
        url: frameDoc.location.href,
        title: frameDoc.title,
        selector: selectorForElement(target),
        tag: target.tagName,
        text: extractElementText(target),
      });
      dispatchContextChip(chip);
      setNotice(`Element attached to the composer: ${chip.label}`);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        stopPicker();
        setNotice("");
      }
    };
    const previousCursor = frameDoc.documentElement.style.cursor;
    frameDoc.documentElement.style.cursor = "crosshair";
    frameDoc.addEventListener("mousemove", onMove, true);
    frameDoc.addEventListener("click", onClick, true);
    frameDoc.addEventListener("keydown", onKey, true);
    window.addEventListener("keydown", onKey, true);
    pickerCleanupRef.current = () => {
      restoreHighlight();
      frameDoc.documentElement.style.cursor = previousCursor;
      frameDoc.removeEventListener("mousemove", onMove, true);
      frameDoc.removeEventListener("click", onClick, true);
      frameDoc.removeEventListener("keydown", onKey, true);
      window.removeEventListener("keydown", onKey, true);
    };
    setPicking(true);
    setNotice("Pick an element to attach it to the composer. Esc cancels.");
  };

  useEffect(() => () => pickerCleanupRef.current?.(), []);

  const shellAction = (action: string, done?: string) => {
    if (!NATIVE) return;
    void invoke("browser_action", { action })
      .then(() => {
        if (done) setNotice(done);
      })
      .catch(report);
  };

  const confirmClear = async () => {
    const cleared: string[] = [];
    if (clearHistory) {
      setVisited([]);
      cleared.push("history");
    }
    if (clearBookmarks) {
      setBookmarks([]);
      cleared.push("bookmarks");
    }
    if (clearDownloads) {
      setDownloads([]);
      cleared.push("download list");
    }
    if (clearSiteData) {
      if (NATIVE) {
        try {
          await invoke("browser_action", {
            action: browserClearProfileAction(activeProfileId),
          });
          cleared.push(
            `site data and cookies for the ${activeProfile.name} profile` +
              (url ? " (the open page keeps its in-memory state until it reloads)" : ""),
          );
        } catch (error) {
          report(error);
        }
      }
    }
    setPanel(null);
    setNotice(
      cleared.length
        ? `Cleared ${cleared.join(", ")}.`
        : "Nothing was selected to clear.",
    );
  };

  // Esc closes the browser menu (and any open browser panel).
  useEffect(() => {
    if (!panel || !visible) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      // Consume it: Esc closes the browser menu/popup only, not the
      // whole right panel (its own Esc handler listens on window too).
      event.stopPropagation();
      setPanel(null);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [panel, visible]);

  const openPanel = (next: BrowserPanel) => {
    setPanelQuery("");
    setConfirmClearProfileId("");
    setConfirmDeleteProfileId("");
    // A new script defaults to the site currently open, never to all
    // sites; with no page open it defaults to no sites at all.
    if (next === "scripts" && !scriptMatches && url) {
      setScriptMatches(browserHostLabel(url));
    }
    setPanel(next);
  };

  /**
   * Switch the active profile. The shell recreates the guest with the
   * new profile's data directory (or non-persistent store for
   * incognito) and reopens the current page there; history swaps to the
   * new profile's own list. In the browser preview there is no separate
   * guest storage, so the frame reloads and the notice says profiles
   * only separate site data in the desktop app.
   */
  const switchProfile = (profile: BrowserProfile) => {
    if (profile.id === activeProfileId) {
      setPanel(null);
      return;
    }
    setActiveProfileId(profile.id);
    const key = browserHistoryStorageKey(profile.id);
    setVisited(key ? stored(parseBrowserHistory, key) : []);
    setConfirmClearProfileId("");
    setConfirmDeleteProfileId("");
    setPanel(null);
    if (url && NATIVE) {
      openNative(url, profile.id);
      setNotice(
        profile.kind === "incognito"
          ? "Incognito: this page reopened in a non-persistent profile. Visits and downloads are not recorded."
          : `${profile.name} profile: this page reopened with that profile's cookies and logins.`,
      );
    } else if (url) {
      loadInFrame(url);
      setNotice(
        `${profile.name} profile selected. In the browser preview, site data is shared with your browser; profiles separate cookies and logins in the desktop app.`,
      );
    } else {
      setNotice(
        profile.kind === "incognito"
          ? "Incognito selected: pages you open will not be recorded and their site data is discarded when the guest closes."
          : `${profile.name} profile selected.`,
      );
    }
  };

  const createProfile = () => {
    const next = addBrowserProfile(profiles, profileName);
    if (next === profiles) {
      setNotice(
        profiles.some(
          (profile) => profile.name.toLowerCase() === profileName.trim().toLowerCase(),
        )
          ? "A profile with that name already exists."
          : `Enter a name (at most ${MAX_NAMED_BROWSER_PROFILES} named profiles).`,
      );
      return;
    }
    setProfiles(next);
    setProfileName("");
    const created = next[next.length - 1];
    if (created) switchProfile(created);
  };

  /** Clear one profile's cookies/cache/site data in the shell. */
  const clearProfile = async (profile: BrowserProfile) => {
    setConfirmClearProfileId("");
    if (!NATIVE) {
      setNotice("Clearing profile site data needs the desktop app.");
      return;
    }
    try {
      await invoke("browser_action", { action: browserClearProfileAction(profile.id) });
      setNotice(
        profile.kind === "incognito"
          ? "Incognito site data cleared."
          : `${profile.name} profile site data and cookies cleared.` +
              (profile.id === activeProfileId && url
                ? " The open page keeps its in-memory state until it reloads."
                : ""),
      );
    } catch (error) {
      report(error);
    }
  };

  /** Delete a named profile: clear its site data, then forget it. */
  const deleteProfile = async (profile: BrowserProfile) => {
    setConfirmDeleteProfileId("");
    if (profile.id === activeProfileId) {
      setNotice("Switch to another profile before deleting this one.");
      return;
    }
    if (NATIVE) {
      try {
        await invoke("browser_action", { action: browserClearProfileAction(profile.id) });
      } catch (error) {
        report(error);
        return;
      }
    }
    const key = browserHistoryStorageKey(profile.id);
    if (key) {
      try {
        window.localStorage.removeItem(key);
      } catch {
        // The profile is forgotten either way.
      }
    }
    setProfiles((current) => removeBrowserProfile(current, profile.id));
    setNotice(`${profile.name} profile deleted, including its site data and history.`);
  };

  const openTabPage = (tab: { id: string; url: string; title: string }) => {
    setActiveTabId(tab.id);
    setViewingAgent(false);
    setPanel(null);
    if (!tab.url) {
      setUrl("");
      setAddress("");
      setTitle("");
      setLoadError("");
      if (NATIVE) void invoke("browser_close").catch(() => undefined);
      void loadListeners();
      window.setTimeout(() => addressRef.current?.focus(), 0);
      return;
    }
    setAddress(tab.url);
    setTitle(tab.title || browserHostLabel(tab.url));
    if (NATIVE) {
      setUrl(tab.url);
      openNative(tab.url);
    } else {
      setHistory(pushBrowserHistory(EMPTY_BROWSER_HISTORY, tab.url));
      loadInFrame(tab.url);
    }
  };

  const newTab = () => {
    const tab = { id: `tab-${Date.now()}`, url: "", title: "" };
    setTabs((current) => [...current.slice(-11), tab]);
    openTabPage(tab);
  };

  const closeTab = (id: string) => {
    const index = tabs.findIndex((tab) => tab.id === id);
    const next = tabs.filter((tab) => tab.id !== id);
    if (next.length === 0) {
      const tab = { id: `tab-${Date.now()}`, url: "", title: "" };
      setTabs([tab]);
      openTabPage(tab);
      return;
    }
    setTabs(next);
    if (id === activeTabId) {
      openTabPage(next[Math.min(index, next.length - 1)]!);
    }
  };

  /** Back to the start page: local servers, no page open in this tab. */
  const goStartPage = () => {
    setTabs((current) =>
      current.map((tab) => (tab.id === activeTabId ? { ...tab, url: "", title: "" } : tab)),
    );
    agentBlankedFromRef.current = null;
    setPanel(null);
    setNotice("");
    setUrl("");
    setAddress("");
    setTitle("");
    setLoadError("");
    setStaleAddress(false);
    savedPane = null;
    if (NATIVE) {
      void invoke("browser_close").catch(() => undefined);
    }
    void loadListeners();
  };



  /** Recreate the guest on the current page so script changes apply. */
  const reopenGuest = async () => {
    if (!NATIVE || !url) return;
    try {
      await invoke("browser_close");
    } catch {
      // Reopening below still recreates or reuses the guest.
    }
    openNative(url);
    setNotice("Page reopened; enabled scripts now apply on their sites.");
  };

  const onFrameLoad = () => {
    // A new framed document replaces the one a live picker was bound to.
    stopPicker();
    setLoading(false);
    window.clearTimeout(loadTimer.current);
    // Same-origin pages (the GUI's own origin) are readable: follow their
    // real address and title, including in-page navigation.
    try {
      const frameWindow = frameRef.current?.contentWindow;
      const href = frameWindow?.location.href;
      if (href && href !== "about:blank") {
        const frameTitle = frameWindow?.document.title;
        if (frameTitle) setTitle(frameTitle);
        if (expectedLoads.current > 0) expectedLoads.current -= 1;
        recordVisit(href, frameTitle || browserHostLabel(href));
        if (href !== url) {
          setHistory((current) => pushBrowserHistory(current, href));
          setUrl(href);
          setAddress(href);
          setStaleAddress(false);
        }
        return;
      }
    } catch {
      // Cross-origin: address and title stay as opened; see below.
    }
    if (expectedLoads.current > 0) {
      expectedLoads.current -= 1;
      return;
    }
    // A load we did not initiate is a link click inside the frame. Its
    // address is unreadable cross-origin, so record an unknown entry (back
    // still works) and say the address bar may be stale.
    setHistory((current) => pushUnknownBrowserHistory(current));
    setStaleAddress(true);
  };

  const backTarget = browserHistoryTarget(history, "back");
  const forwardTarget = browserHistoryTarget(history, "forward");
  const canGoBack =
    viewingAgent && agentPage
      ? Boolean(agentNativeStatus?.canGoBack)
      : NATIVE
        ? Boolean(status?.canGoBack)
        : Boolean(backTarget);
  const canGoForward =
    viewingAgent && agentPage
      ? Boolean(agentNativeStatus?.canGoForward)
      : NATIVE
        ? Boolean(status?.canGoForward)
        : Boolean(forwardTarget);
  const busy =
    viewingAgent && agentPage
      ? Boolean(agentNativeStatus?.loading)
      : NATIVE
        ? Boolean(status?.loading) || loading
        : loading;
  const favicon = viewedUrl ? browserFaviconUrl(viewedUrl) : null;
  const bookmarked = url ? isBrowserBookmarked(bookmarks, url) : false;
  const suggestions =
    addressFocused && address.trim() && address !== viewedUrl
      ? browserSuggestions(address, visited, bookmarks)
      : [];
  const shownHistory = searchBrowserHistory(visited, panelQuery);
  const shownBookmarks = searchBrowserBookmarks(bookmarks, panelQuery);

  return (
    <div
      className={`browser-pane flex min-h-0 flex-1 flex-col ${busy ? "browser-loading" : ""}`}
      aria-busy={busy}
    >
      <div className="flex shrink-0 items-center gap-1.5 overflow-x-auto px-2.5 pt-2 [scrollbar-width:none]">
        {incognito && (
          <span className="flex items-center gap-1.5 rounded-full border border-accent/60 px-3 py-1 text-12 text-accent">
            <Icon name="shield" className="size-3.5" /> Incognito
          </span>
        )}
        {!incognito && tabs.map((tab) => {
          const active = !viewingAgent && tab.id === activeTabId;
          const label = tab.title || (tab.url ? browserHostLabel(tab.url) : "New tab");
          const tabFavicon = tab.url ? browserFaviconUrl(tab.url) : null;
          return (
            <span
              key={tab.id}
              className={`flex min-w-0 max-w-52 shrink-0 items-center gap-1.5 rounded-full border px-3 py-1 text-12 ${
                active
                  ? "border-border bg-raised font-medium text-foreground"
                  : "border-transparent text-muted hover:bg-raised/60 hover:text-foreground"
              }`}
            >
              <button
                type="button"
                onClick={() => openTabPage(tab)}
                title={tab.url || "New tab"}
                className="flex min-w-0 items-center gap-1.5 outline-none"
              >
                {tabFavicon ? (
                  <img src={tabFavicon} alt="" className="size-3.5 shrink-0 rounded-sm" />
                ) : (
                  <Icon name="globe" className="size-3.5 shrink-0 text-muted" />
                )}
                <span className="min-w-0 truncate">{label}</span>
              </button>
              <button
                type="button"
                aria-label={`Close tab ${label}`}
                title="Close tab"
                onClick={() => closeTab(tab.id)}
                className="grid size-4 shrink-0 place-items-center rounded-full text-muted outline-none hover:bg-surface hover:text-foreground"
              >
                <Icon name="x" className="size-3" />
              </button>
            </span>
          );
        })}
        {agentPage && (
          <span
            className={`flex min-w-0 max-w-52 shrink-0 items-center gap-1.5 rounded-full border px-3 py-1 text-12 ${
              viewingAgent
                ? "border-border bg-raised font-medium text-foreground"
                : "border-transparent text-muted hover:bg-raised/60 hover:text-foreground"
            }`}
          >
            <button
              type="button"
              onClick={() => setViewingAgent(true)}
              title={agentPage}
              className="flex min-w-0 items-center gap-1.5 outline-none"
            >
              {browserFaviconUrl(agentPage) ? (
                <img src={browserFaviconUrl(agentPage)!} alt="" className="size-3.5 shrink-0 rounded-sm" />
              ) : (
                <Icon name="globe" className="size-3.5 shrink-0 text-muted" />
              )}
              <span className="min-w-0 truncate">{browserHostLabel(agentPage)}</span>
              <span className="shrink-0 rounded-full bg-accent/15 px-1.5 py-px text-3xs font-medium text-accent">agent</span>
            </button>
            <button
              type="button"
              aria-label="Back to my tab"
              title="Back to my tab (agent keeps browsing)"
              onClick={() => setViewingAgent(false)}
              className="grid size-4 shrink-0 place-items-center rounded-full text-muted outline-none hover:bg-surface hover:text-foreground"
            >
              <Icon name="x" className="size-3" />
            </button>
          </span>
        )}
        <button
          type="button"
          aria-label="New tab"
          title="New tab"
          onClick={newTab}
          className="grid size-6 shrink-0 place-items-center rounded-full text-muted outline-none hover:bg-raised hover:text-foreground"
        >
          <Icon name="plus" className="size-4" />
        </button>
      </div>
      <div className="browser-toolbar flex shrink-0 items-center gap-2 px-2.5 py-2">
        <div className="flex shrink-0 items-center gap-0.5 rounded-full border border-border/70 bg-canvas/60 px-1 py-0.5">
          <ToolButton
            icon="arrowLeft"
            label="Go back"
            disabled={!canGoBack}
            onClick={() => act("back")}
          />
          <ToolButton
            icon="arrowRight"
            label="Go forward"
            disabled={!canGoForward}
            onClick={() => act("forward")}
          />
          {busy ? (
            <ToolButton icon="stop" label="Stop loading" onClick={stopLoading} />
          ) : (
            <ToolButton icon="refresh" label="Reload page" disabled={!viewedUrl} onClick={reload} />
          )}
        </div>
        <form
          className="browser-address flex h-9 min-w-0 flex-1 items-center gap-1.5 rounded-full border border-border/70 bg-canvas/60 px-3.5 focus-within:border-accent/60"
          onSubmit={(event) => {
            event.preventDefault();
            const chosen = highlighted >= 0 ? suggestions[highlighted] : undefined;
            setHighlighted(-1);
            navigate(chosen?.url ?? address);
          }}
        >
          <button
            type="button"
            aria-label="Site information"
            title="Site information"
            disabled={!viewedUrl}
            onClick={() => openPanel(panel === "siteinfo" ? null : "siteinfo")}
            className="grid size-6 shrink-0 place-items-center rounded-full text-muted outline-none hover:bg-raised hover:text-foreground disabled:opacity-50"
          >
            <Icon name={viewedUrl.startsWith("https:") ? "shield" : "globe"} className="size-3.5" />
          </button>
          <input
            ref={addressRef}
            aria-label="Browser URL"
            placeholder="Enter URL or localhost port"
            autoComplete="off"
            spellCheck={false}
            inputMode="url"
            value={address}
            role="combobox"
            aria-expanded={suggestions.length > 0}
            aria-controls="browser-suggestions"
            aria-activedescendant={
              highlighted >= 0 ? `browser-suggestion-${highlighted}` : undefined
            }
            onFocus={(event) => {
              setAddressFocused(true);
              event.currentTarget.select();
            }}
            onBlur={() => {
              // Delay so a suggestion click lands before the list closes.
              window.setTimeout(() => setAddressFocused(false), 120);
            }}
            onKeyDown={(event) => {
              if (event.key === "ArrowDown" && suggestions.length) {
                event.preventDefault();
                setHighlighted((current) => Math.min(current + 1, suggestions.length - 1));
              } else if (event.key === "ArrowUp" && suggestions.length) {
                event.preventDefault();
                setHighlighted((current) => Math.max(current - 1, -1));
              } else if (event.key === "Escape") {
                setHighlighted(-1);
                setAddress(viewedUrl);
                setAddressFocused(false);
                event.currentTarget.blur();
              }
            }}
            onChange={(event) => {
              setAddress(event.target.value);
              setHighlighted(-1);
              setNotice("");
            }}
            className="min-w-0 flex-1 bg-transparent text-13 text-foreground outline-none placeholder:text-muted"
          />
          <button
            type="submit"
            aria-label="Open URL"
            title="Open URL"
            className="grid size-5 shrink-0 place-items-center rounded-sm text-muted outline-none hover:text-foreground"
          >
            <Icon name="arrowRight" className="size-3.5" />
          </button>
        </form>
        <span
          role="status"
          title={
            !NATIVE
              ? "Agent browser drives the native guest in the desktop app; this preview is not attached."
              : incognito
                ? "Agent browser never attaches in Incognito."
                : stoppedSessionId === sessionID
                  ? "Agent browser stopped for this session."
                  : agentStatus === "attached"
                    ? `Agent browser attached in its own tab${agentDetail ? `: ${agentDetail}` : ""}.`
                    : `Agent browser: ${agentStatus}.`
          }
          aria-label="Agent browser status"
          className="grid size-7 shrink-0 place-items-center rounded-full outline-none"
        >
          <span
            aria-hidden="true"
            className={`size-2 rounded-full ${
              NATIVE && !incognito && agentStatus === "attached"
                ? "bg-success"
                : NATIVE && !incognito && agentStatus === "error"
                  ? "bg-accent"
                  : "bg-muted/50"
            }`}
          />
        </span>
        {agentPage && (
          <ToolButton icon="stop" label="Stop agent" onClick={stopAgent} />
        )}
        <ToolButton
          label={bookmarked ? "Remove bookmark" : "Bookmark this page"}
          disabled={!url || viewingAgent}
          active={bookmarked}
          onClick={() =>
            setBookmarks((current) =>
              toggleBrowserBookmark(current, url, title || browserHostLabel(url), Date.now()),
            )
          }
        >
          <StarIcon filled={bookmarked} />
        </ToolButton>
        <ToolButton
          label={picking ? "Cancel element picker" : "Pick element to attach to composer"}
          disabled={!url}
          active={picking}
          onClick={togglePicker}
        >
          <svg
            viewBox="0 0 24 24"
            aria-hidden="true"
            className="size-3.5"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.8"
            strokeLinecap="round"
          >
            <circle cx="12" cy="12" r="7" />
            <path d="M12 2v4M12 18v4M2 12h4M18 12h4" />
          </svg>
        </ToolButton>
        <ToolButton
          icon="more"
          label="Browser menu"
          active={panel !== null}
          onClick={() => (panel ? setPanel(null) : openPanel("menu"))}
        />
      </div>
      {suggestions.length > 0 && (
        <ul
          id="browser-suggestions"
          role="listbox"
          aria-label="Address suggestions"
          className="max-h-56 shrink-0 overflow-y-auto border-b border-border bg-surface py-1"
        >
          {suggestions.map((suggestion, index) => (
            <li key={suggestion.url} id={`browser-suggestion-${index}`} role="option" aria-selected={index === highlighted}>
              <button
                type="button"
                onMouseDown={(event) => {
                  event.preventDefault();
                  setHighlighted(-1);
                  navigate(suggestion.url);
                }}
                className={`flex w-full items-center gap-2 px-3 py-1.5 text-left outline-none hover:bg-raised ${
                  index === highlighted ? "bg-raised" : ""
                }`}
              >
                {suggestion.bookmarked ? (
                  <span className="shrink-0 text-accent">
                    <StarIcon filled />
                  </span>
                ) : (
                  <Icon name="clock" className="size-3.5 shrink-0 text-muted" />
                )}
                <span className="min-w-0 flex-1 truncate text-13 text-foreground">
                  {suggestion.title}
                </span>
                <span className="min-w-0 max-w-[45%] truncate text-11 text-muted">
                  {suggestion.url}
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
      {panel === "siteinfo" && viewedUrl && (
        <>
          <div aria-hidden="true" className="fixed inset-0 z-30" onClick={() => setPanel(null)} />
          <section
            aria-label="Site information"
            className="relative z-40 ml-2.5 mt-0.5 w-[min(320px,calc(100%-20px))] shrink-0 self-start rounded-2xl border border-border bg-surface py-2 shadow-2xl"
          >
            <div className="flex items-center gap-2 px-3.5 pb-2">
              {favicon ? (
                <img src={favicon} alt="" className="size-4 shrink-0 rounded-sm" />
              ) : (
                <Icon name="globe" className="size-4 shrink-0 text-muted" />
              )}
              <span className="min-w-0 flex-1 truncate text-sm font-medium text-foreground" title={viewedUrl}>
                {browserHostLabel(viewedUrl)}
              </span>
              <button type="button" aria-label="Close site information" onClick={() => setPanel(null)} className="grid size-6 place-items-center rounded-full text-muted outline-none hover:bg-raised hover:text-foreground">
                <Icon name="x" className="size-3.5" />
              </button>
            </div>
            <div className="mx-3.5 border-t border-border/70" />
            <p className="flex items-center gap-2 px-3.5 py-2.5 text-13 text-foreground">
              <Icon name="shield" className="size-4 shrink-0 text-muted" />
              {viewedUrl.startsWith("https:")
                ? "HTTPS connection (certificate not inspected)"
                : "Connection is not secure (http)"}
            </p>
            <div className="flex items-center gap-2 px-3.5 py-2">
              <Icon name="bell" className="size-4 shrink-0 text-muted" />
              <span className="flex-1 text-13 text-foreground">Notifications</span>
              <span className="text-11 text-muted">Prompt not wired yet</span>
            </div>
            <button type="button" onClick={() => openPanel("clear")} className="flex w-full items-center gap-2 px-3.5 py-2.5 text-left outline-none hover:bg-raised">
              <Icon name="database" className="size-4 shrink-0 text-muted" />
              <span className="flex-1 text-13 text-foreground">Cookies and site data</span>
              <Icon name="chevronRight" className="size-3.5 shrink-0 text-muted" />
            </button>
            <button type="button" onClick={() => openPanel("profiles")} className="flex w-full items-center gap-2 px-3.5 py-2.5 text-left outline-none hover:bg-raised">
              <Icon name="settings" className="size-4 shrink-0 text-muted" />
              <span className="flex-1 text-13 text-foreground">Browser settings & profiles</span>
              <Icon name="external" className="size-3.5 shrink-0 text-muted" />
            </button>
          </section>
        </>
      )}
      {panel === "menu" && (
        <>
        {/* Outside click closes; Esc handled above. In the native app the
            guest intercepts clicks over the page itself, so the compact
            in-flow menu also shrinks the guest below it instead of hiding
            behind the native overlay. */}
        <div aria-hidden="true" className="fixed inset-0 z-30" onClick={() => setPanel(null)} />
        <nav
          aria-label="Browser menu"
          className="relative z-40 mr-2.5 mt-0.5 max-h-[min(520px,72%)] w-[min(320px,calc(100%-20px))] shrink-0 self-end overflow-y-auto rounded-2xl border border-border bg-surface py-1.5 shadow-2xl"
        >
          <MenuRow icon="search" label="Find in page" hint={viewingAgent ? "Your tab only" : undefined} disabled={!url || viewingAgent} onClick={() => openPanel("find")} />
          <div className="flex items-center gap-2 px-3 py-2">
            <Icon name="expand" className="size-4 shrink-0 text-muted" />
            <span className="flex-1 text-13 text-foreground">Zoom{viewingAgent ? <span className="block text-11 text-muted">Your tab only</span> : null}</span>
            <button type="button" aria-label="Zoom out" disabled={viewingAgent} onClick={() => applyZoom(stepBrowserZoom(zoom, "out"))} className="grid size-7 place-items-center rounded-full border border-border text-muted outline-none hover:bg-raised hover:text-foreground">−</button>
            <button type="button" aria-label="Reset zoom" title="Reset zoom to 100%" onClick={() => applyZoom(1)} className="min-w-12 text-center text-12 tabular-nums text-muted outline-none hover:text-foreground">
              {Math.round(zoom * 100)}%
            </button>
            <button type="button" aria-label="Zoom in" disabled={viewingAgent} onClick={() => applyZoom(stepBrowserZoom(zoom, "in"))} className="grid size-7 place-items-center rounded-full border border-border text-muted outline-none hover:bg-raised hover:text-foreground">+</button>
          </div>
          <MenuRow icon="image" label="Take a screenshot" hint={NATIVE ? undefined : "Desktop app only"} disabled={!NATIVE || !viewedUrl} onClick={takeScreenshot} />
          <MenuRow icon="copy" label="Copy link" disabled={!viewedUrl} onClick={copyLink} />
          {viewedUrl && (
            <a href={viewedUrl} target="_blank" rel="noreferrer" className="flex w-full items-center gap-2.5 px-3 py-2 text-left outline-none hover:bg-raised">
              <Icon name="external" className="size-4 shrink-0 text-muted" />
              <span className="flex-1 text-13 text-foreground">Open externally</span>
            </a>
          )}
          <div className="mx-3 my-1.5 border-t border-border/70" />
          <MenuRow icon="key" label="Passwords and autofill" hint="Needs OS keyring — not enabled" disabled />
          <MenuRow icon="bell" label="Site permissions" hint="Allow/Block prompt not wired yet" disabled />
          <MenuRow icon="plug" label="Extensions & user scripts" hint={`${scripts.length} script${scripts.length === 1 ? "" : "s"}`} onClick={() => openPanel("scripts")} />
          <div className="mx-3 my-1.5 border-t border-border/70" />
          <MenuRow icon="download" label="Downloads" hint={downloads.length ? `${downloads.length} recorded` : "None yet"} onClick={() => openPanel("downloads")} />
          <MenuRow icon="clock" label="History" hint={`${visited.length} visited pages`} onClick={() => openPanel("history")} />
          <MenuRow icon="book" label="Bookmarks" hint={`${bookmarks.length} saved`} onClick={() => openPanel("bookmarks")} />
          <MenuRow icon="monitor" label="Start page" hint="Local dev servers" onClick={goStartPage} />
          <div className="mx-3 my-1.5 border-t border-border/70" />
          <MenuRow
            icon={incognito ? "shield" : "users"}
            label="Browser settings"
            hint={incognito ? "Incognito — not recorded" : activeProfile.name}
            onClick={() => openPanel("profiles")}
          />
          <MenuRow
            icon="plug"
            label="Agent browser"
            hint={
              !NATIVE
                ? "Desktop app only"
                : incognito
                  ? "Never attached in Incognito"
                  : `Attached (${agentStatus})`
            }
            disabled
          />
          <MenuRow
            icon="clock"
            label="Agent activity"
            hint={
              ledgerEntries.length
                ? `${ledgerEntries.length} recorded action${ledgerEntries.length === 1 ? "" : "s"}`
                : "No agent actions yet"
            }
            onClick={() => openPanel("activity")}
          />
          <MenuRow
            icon="wrench"
            label="DevTools"
            hint={NATIVE ? "WebKit inspector" : "Desktop app only"}
            disabled={!NATIVE || !url || viewingAgent}
            onClick={() => shellAction("devtools")}
          />
          <MenuRow icon="trash" label="Clear browsing data…" onClick={() => openPanel("clear")} />
        </nav>
        </>
      )}
      {panel === "activity" && (
        <BrowserActivityPanel
          entries={ledgerEntries}
          onBack={() => openPanel("menu")}
          onClear={() => ledgerRef.current?.clear()}
          onExport={() => {
            const blob = new Blob([ledgerRef.current!.exportJson()], {
              type: "application/json",
            });
            const link = document.createElement("a");
            link.href = URL.createObjectURL(blob);
            link.download = "rally-browser-ledger.json";
            link.click();
            URL.revokeObjectURL(link.href);
          }}
        />
      )}
      {panel === "profiles" && (
        <section aria-label="Browser profiles" className="flex max-h-[75%] shrink-0 flex-col overflow-y-auto border-b border-border bg-surface px-3 py-2">
          <div className="flex items-center gap-2 pb-1">
            <button type="button" aria-label="Back to browser menu" onClick={() => openPanel("menu")} className="grid size-6 place-items-center rounded-md text-muted outline-none hover:bg-raised hover:text-foreground">
              <Icon name="arrowLeft" className="size-3.5" />
            </button>
            <h2 className="flex-1 text-13 font-medium text-foreground">Profiles</h2>
          </div>
          <p className="pb-2 text-11 text-muted">
            {NATIVE
              ? "Each persistent profile keeps its own cookies, logins and site data. Incognito keeps nothing: visits and downloads are not recorded and site data is discarded when it closes. Switching reopens the current page in the new profile."
              : "In the browser preview, profiles only scope history; site data is shared with your browser. In the desktop app each persistent profile keeps its own cookies and logins, and Incognito keeps nothing."}
          </p>
          <ul className="flex flex-col gap-1 pb-2">
            {profiles.map((profile) => {
              const active = profile.id === activeProfileId;
              return (
                <li key={profile.id} className={`rounded-md border px-2 py-1.5 ${active ? "border-accent/60 bg-raised" : "border-border/60"}`}>
                  <div className="flex items-center gap-2">
                    <Icon name={profile.kind === "incognito" ? "shield" : "users"} className={`size-3.5 shrink-0 ${active ? "text-accent" : "text-muted"}`} />
                    <button
                      type="button"
                      aria-pressed={active}
                      onClick={() => switchProfile(profile)}
                      className="min-w-0 flex-1 text-left outline-none"
                    >
                      <span className="block truncate text-13 font-medium text-foreground">
                        {profile.name}
                        {active && <span className="ml-1.5 text-11 font-normal text-accent">active</span>}
                      </span>
                      <span className="block text-11 text-muted">
                        {profile.kind === "incognito"
                          ? "Non-persistent · not recorded"
                          : profile.kind === "default"
                            ? "Persistent · original profile"
                            : "Persistent · separate cookies and logins"}
                      </span>
                    </button>
                    {confirmClearProfileId === profile.id ? (
                      <button type="button" onClick={() => void clearProfile(profile)} className="shrink-0 rounded-md border border-border bg-canvas px-2 py-1 text-11 font-medium text-foreground outline-none hover:bg-raised">
                        Confirm clear
                      </button>
                    ) : (
                      <button
                        type="button"
                        aria-label={`Clear ${profile.name} profile site data`}
                        title="Clear cookies, cache and site data for this profile"
                        onClick={() => setConfirmClearProfileId(profile.id)}
                        className="grid size-6 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground"
                      >
                        <Icon name="database" className="size-3.5" />
                      </button>
                    )}
                    {profile.kind === "named" &&
                      (confirmDeleteProfileId === profile.id ? (
                        <button type="button" onClick={() => void deleteProfile(profile)} className="shrink-0 rounded-md border border-border bg-canvas px-2 py-1 text-11 font-medium text-foreground outline-none hover:bg-raised">
                          Confirm delete
                        </button>
                      ) : (
                        <button
                          type="button"
                          aria-label={`Delete ${profile.name} profile`}
                          title={active ? "Switch to another profile before deleting this one" : "Delete this profile and its site data"}
                          disabled={active}
                          onClick={() => setConfirmDeleteProfileId(profile.id)}
                          className="grid size-6 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground disabled:opacity-30"
                        >
                          <Icon name="trash" className="size-3.5" />
                        </button>
                      ))}
                  </div>
                  {(confirmClearProfileId === profile.id || confirmDeleteProfileId === profile.id) && (
                    <p className="pt-1 text-11 text-muted">
                      {confirmDeleteProfileId === profile.id
                        ? `Delete ${profile.name} including its cookies, logins, site data and history?`
                        : `Clear cookies, cache and site data for ${profile.name}? This signs that profile out of sites.`}
                    </p>
                  )}
                </li>
              );
            })}
          </ul>
          <div className="flex items-center gap-1.5 pb-2">
            <input
              aria-label="New profile name"
              placeholder="New profile name, e.g. Work"
              value={profileName}
              maxLength={40}
              onChange={(event) => setProfileName(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") createProfile();
              }}
              className="h-8 min-w-0 flex-1 rounded-md border border-border bg-raised px-2.5 text-13 text-foreground outline-none placeholder:text-muted focus:border-accent/60"
            />
            <button
              type="button"
              disabled={!profileName.trim()}
              onClick={createProfile}
              className="shrink-0 rounded-md border border-border bg-raised px-3 py-1.5 text-12 font-medium text-foreground outline-none hover:bg-canvas disabled:opacity-40"
            >
              Add profile
            </button>
          </div>
          <p className="pb-1 text-11 text-muted">
            Bookmarks are shared across profiles; history is kept per persistent profile.
            On macOS, persistent profiles use separate website data stores on macOS 14 and
            later; on older macOS they share the default store, so isolation is not
            guaranteed there, and clearing a profile that is not open requires opening it
            first.
          </p>
        </section>
      )}
      {(panel === "history" || panel === "bookmarks") && (
        <section aria-label={panel === "history" ? "History" : "Bookmarks"} className="flex max-h-[70%] shrink-0 flex-col border-b border-border bg-surface">
          <div className="flex items-center gap-2 px-3 py-2">
            <button type="button" aria-label="Back to browser menu" onClick={() => openPanel("menu")} className="grid size-6 place-items-center rounded-md text-muted outline-none hover:bg-raised hover:text-foreground">
              <Icon name="arrowLeft" className="size-3.5" />
            </button>
            <h2 className="flex-1 text-13 font-medium text-foreground">
              {panel === "history" ? "History" : "Bookmarks"}
            </h2>
            {panel === "history" && visited.length > 0 && (
              <button type="button" onClick={() => setVisited([])} className="text-11 text-muted outline-none hover:text-foreground">
                Clear history
              </button>
            )}
          </div>
          <div className="px-3 pb-2">
            <input
              aria-label={`Search ${panel}`}
              placeholder={`Search ${panel}`}
              value={panelQuery}
              onChange={(event) => setPanelQuery(event.target.value)}
              className="h-8 w-full rounded-md border border-border bg-raised px-2.5 text-13 text-foreground outline-none placeholder:text-muted focus:border-accent/60"
            />
          </div>
          <ul className="overflow-y-auto pb-1">
            {(panel === "history" ? shownHistory : shownBookmarks).map((entry) => (
              <li key={entry.url} className="flex items-center gap-1 px-1.5">
                <button
                  type="button"
                  onClick={() => {
                    setPanel(null);
                    navigate(entry.url);
                  }}
                  className="min-w-0 flex-1 rounded-md px-1.5 py-1.5 text-left outline-none hover:bg-raised"
                >
                  <span className="block truncate text-13 text-foreground">{entry.title}</span>
                  <span className="block truncate text-11 text-muted">
                    {entry.url}
                    {panel === "history" && "visitedAt" in entry && entry.visitedAt
                      ? ` · ${new Date(entry.visitedAt).toLocaleString()}`
                      : ""}
                  </span>
                </button>
                <button
                  type="button"
                  aria-label={`Remove ${entry.title}`}
                  onClick={() =>
                    panel === "history"
                      ? setVisited((current) => removeBrowserHistoryEntry(current, entry.url))
                      : setBookmarks((current) => removeBrowserBookmark(current, entry.url))
                  }
                  className="grid size-6 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-raised hover:text-foreground"
                >
                  <Icon name="x" className="size-3" />
                </button>
              </li>
            ))}
            {(panel === "history" ? shownHistory : shownBookmarks).length === 0 && (
              <li className="px-3 py-4 text-center text-11 text-muted">
                {panelQuery
                  ? "Nothing matches that search."
                  : panel === "history"
                    ? "Pages you visit will appear here."
                    : "Star a page to bookmark it."}
              </li>
            )}
          </ul>
        </section>
      )}
      {panel === "downloads" && (
        <>
          <div aria-hidden="true" className="fixed inset-0 z-30" onClick={() => setPanel(null)} />
          <section aria-label="Downloads" className="relative z-40 mr-2.5 mt-0.5 flex max-h-[min(480px,72%)] w-[min(340px,calc(100%-20px))] shrink-0 flex-col self-end overflow-hidden rounded-2xl border border-border bg-surface shadow-2xl">
            <div className="flex items-center gap-2 px-3.5 py-2.5">
              <h2 className="flex-1 text-sm font-medium text-foreground">Downloads</h2>
              {downloads.length > 0 && (
                <button type="button" onClick={() => setDownloads([])} className="text-11 text-muted outline-none hover:text-foreground">
                  Clear list
                </button>
              )}
              <button type="button" aria-label="Close downloads" onClick={() => setPanel(null)} className="grid size-6 place-items-center rounded-full text-muted outline-none hover:bg-raised hover:text-foreground">
                <Icon name="x" className="size-3.5" />
              </button>
            </div>
            <ul className="overflow-y-auto pb-1">
              {downloads.map((download) => (
                <li key={download.id} className="flex items-center gap-2.5 px-3.5 py-2 hover:bg-raised/60">
                  <span className="grid size-9 shrink-0 place-items-center rounded-lg bg-canvas text-muted">
                    <Icon name="file" className="size-4" />
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-13 text-foreground" title={download.path || download.url}>
                      {download.path.split(/[\\/]/).pop() || download.url}
                    </span>
                    <span className="block truncate text-11 text-muted">
                      {download.state === "started"
                        ? "Downloading…"
                        : download.state === "finished"
                          ? "Downloaded"
                          : "Stopped — failed or interrupted"}
                      {download.state === "finished" && download.size !== undefined
                        ? ` · ${download.size >= 1024 * 1024 ? `${(download.size / (1024 * 1024)).toFixed(1)} MB` : download.size === 0 ? "0 KB" : `${Math.max(1, Math.round(download.size / 1024))} KB`}`
                        : ""}
                      {` · ${new Date(download.at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`}
                    </span>
                  </span>
                  {NATIVE && download.state === "finished" && (
                    <button
                      type="button"
                      aria-label="Open downloads folder"
                      title="Open downloads folder"
                      onClick={() => shellAction("open-downloads-folder")}
                      className="grid size-7 shrink-0 place-items-center rounded-full text-muted outline-none hover:bg-surface hover:text-foreground"
                    >
                      <Icon name="folder" className="size-4" />
                    </button>
                  )}
                </li>
              ))}
              {downloads.length === 0 && (
                <li className="px-3.5 py-5 text-center text-11 text-muted">
                  {NATIVE
                    ? "Downloads from pages will appear here. Progress is not reported by the webview, only start and finish."
                    : "In the browser preview, downloads are handled by your own browser."}
                </li>
              )}
            </ul>
            {NATIVE && downloads.length > 0 && (
              <div className="border-t border-border/70 px-3.5 py-2">
                <button type="button" onClick={() => shellAction("open-downloads-folder")} className="flex items-center gap-1.5 text-12 text-muted outline-none hover:text-foreground">
                  <Icon name="folder" className="size-3.5" /> Open downloads folder
                </button>
              </div>
            )}
          </section>
        </>
      )}
      {panel === "find" && (
        <div className="flex shrink-0 items-center gap-1.5 border-b border-border bg-surface px-2 py-1.5">
          <input
            aria-label="Find in page"
            placeholder="Find in page"
            autoFocus
            value={findText}
            onChange={(event) => setFindText(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") runFind(event.shiftKey ? "prev" : "find");
              if (event.key === "Escape") closeFind();
            }}
            className="h-8 min-w-0 flex-1 rounded-md border border-border bg-raised px-2.5 text-13 text-foreground outline-none placeholder:text-muted focus:border-accent/60"
          />
          <ToolButton icon="chevronLeft" label="Find previous" onClick={() => runFind("prev")} />
          <ToolButton icon="chevronRight" label="Find next" onClick={() => runFind("next")} />
          <ToolButton icon="x" label="Close find" onClick={closeFind} />
        </div>
      )}
      {panel === "scripts" && (
        <section aria-label="User scripts and extensions" className="flex max-h-[75%] shrink-0 flex-col overflow-y-auto border-b border-border bg-surface px-3 py-2">
          <div className="flex items-center gap-2 pb-1">
            <button type="button" aria-label="Back to browser menu" onClick={() => openPanel("menu")} className="grid size-6 place-items-center rounded-md text-muted outline-none hover:bg-raised hover:text-foreground">
              <Icon name="arrowLeft" className="size-3.5" />
            </button>
            <h2 className="flex-1 text-13 font-medium text-foreground">User scripts & extensions</h2>
          </div>
          <p className="pb-2 text-11 text-muted">
            {NATIVE
              ? "Enabled scripts run only on the sites you name for them — never everywhere by default. Use example.com, *.example.com for subdomains, http://localhost:3000 to pin a port, or * only if a script truly must run on every site. Scripts run inside pages with that page's access, so only enable code you trust; the site check scopes accidents, it is not a security boundary against the page. Changes apply when the guest is recreated. Chrome/Firefox extensions cannot load in WebKit; on Linux, compiled WebKit .so extensions in the extensions folder load when the guest starts (native code — only add ones you trust, restart to change them), and on Windows unpacked Chrome extensions load from the same folder. macOS loads neither."
              : "Scripts and extensions need the desktop app; the browser preview frame cannot run them. You can still store scripts here, scoped to the sites they may run on."}
          </p>
          {NATIVE && (
            <div className="flex flex-wrap items-center gap-3 pb-2">
              <button type="button" onClick={() => shellAction("open-extensions-folder")} className="flex items-center gap-1.5 text-12 text-muted outline-none hover:text-foreground">
                <Icon name="folder" className="size-3.5" /> Open extensions folder
              </button>
              {url && (
                <button type="button" onClick={() => void reopenGuest()} className="flex items-center gap-1.5 text-12 text-muted outline-none hover:text-foreground">
                  <Icon name="refresh" className="size-3.5" /> Reopen page to apply scripts
                </button>
              )}
            </div>
          )}
          <ul className="flex flex-col gap-1 pb-2">
            {scripts.map((script) => (
              <li key={script.id} className="rounded-md border border-border/60 px-2 py-1.5">
                <div className="flex items-center gap-2">
                  <input
                    type="checkbox"
                    aria-label={`Enable ${script.name}`}
                    checked={script.enabled}
                    onChange={(event) => {
                      setScripts((current) =>
                        current.map((item) =>
                          item.id === script.id ? { ...item, enabled: event.target.checked } : item,
                        ),
                      );
                      if (event.target.checked && script.matches.length === 0) {
                        setNotice(
                          `${script.name} has no sites named, so it will not run anywhere until you add sites below.`,
                        );
                      }
                    }}
                    className="size-3.5 shrink-0 accent-current"
                  />
                  <span className="min-w-0 flex-1 truncate text-13 text-foreground">{script.name}</span>
                  <button
                    type="button"
                    aria-label={`Delete ${script.name}`}
                    onClick={() => setScripts((current) => current.filter((item) => item.id !== script.id))}
                    className="grid size-6 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-raised hover:text-foreground"
                  >
                    <Icon name="trash" className="size-3.5" />
                  </button>
                </div>
                <label className="block pt-1">
                  <span className="block text-11 text-muted">
                    Runs on
                    {script.matches.includes("*") && (
                      <span className="text-accent"> — every site (you set *)</span>
                    )}
                    {script.matches.length === 0 && (
                      <span className="text-accent"> — no sites named, will not run</span>
                    )}
                  </span>
                  <input
                    key={script.matches.join(",")}
                    aria-label={`Sites for ${script.name}`}
                    placeholder="example.com, *.example.com"
                    defaultValue={script.matches.join(", ")}
                    spellCheck={false}
                    onBlur={(event) => {
                      const parsed = parseUserScriptMatches(event.target.value);
                      if (parsed.invalid.length) {
                        setNotice(
                          `Not valid site patterns: ${parsed.invalid.join(", ")}. Use example.com, *.example.com, http://localhost:3000, or *.`,
                        );
                        event.target.value = script.matches.join(", ");
                        return;
                      }
                      setScripts((current) =>
                        updateBrowserUserScriptMatches(current, script.id, parsed.matches),
                      );
                    }}
                    onKeyDown={(event) => {
                      if (event.key === "Enter") event.currentTarget.blur();
                    }}
                    className="mt-0.5 h-7 w-full rounded-md border border-border bg-raised px-2 font-mono text-11 text-foreground outline-none placeholder:text-muted focus:border-accent/60"
                  />
                </label>
              </li>
            ))}
            {scripts.length === 0 && <li className="text-11 text-muted">No user scripts yet.</li>}
          </ul>
          <input
            aria-label="Script name"
            placeholder="Script name"
            value={scriptName}
            onChange={(event) => setScriptName(event.target.value)}
            className="mb-1.5 h-8 rounded-md border border-border bg-raised px-2.5 text-13 text-foreground outline-none placeholder:text-muted focus:border-accent/60"
          />
          <input
            aria-label="Script sites"
            placeholder="Sites it may run on, e.g. example.com, *.example.com"
            value={scriptMatches}
            spellCheck={false}
            onChange={(event) => setScriptMatches(event.target.value)}
            className="mb-1.5 h-8 rounded-md border border-border bg-raised px-2.5 font-mono text-11 text-foreground outline-none placeholder:text-muted focus:border-accent/60"
          />
          <textarea
            aria-label="Script code"
            placeholder="JavaScript to run on those sites, e.g. document.title = 'hi'"
            value={scriptCode}
            onChange={(event) => setScriptCode(event.target.value)}
            rows={4}
            spellCheck={false}
            className="mb-1.5 rounded-md border border-border bg-raised px-2.5 py-1.5 font-mono text-11 text-foreground outline-none placeholder:text-muted focus:border-accent/60"
          />
          <button
            type="button"
            disabled={!scriptCode.trim()}
            onClick={() => {
              const parsed = parseUserScriptMatches(scriptMatches);
              if (parsed.invalid.length) {
                setNotice(
                  `Not valid site patterns: ${parsed.invalid.join(", ")}. Use example.com, *.example.com, http://localhost:3000, or *.`,
                );
                return;
              }
              setScripts((current) =>
                addBrowserUserScript(current, scriptName, scriptCode, parsed.matches, Date.now()),
              );
              setScriptName("");
              setScriptCode("");
              setScriptMatches("");
              setNotice(
                parsed.matches.length
                  ? "Script saved disabled. Enable it, then reopen the page to run it on its sites."
                  : "Script saved disabled with no sites named: it will not run anywhere until you add sites.",
              );
            }}
            className="self-start rounded-md border border-border bg-raised px-3 py-1.5 text-12 font-medium text-foreground outline-none hover:bg-canvas disabled:opacity-40"
          >
            Add script
          </button>
        </section>
      )}
      {panel === "clear" && (
        <section aria-label="Clear browsing data" className="shrink-0 border-b border-border bg-surface px-3 py-2">
          <div className="flex items-center gap-2 pb-1">
            <button type="button" aria-label="Back to browser menu" onClick={() => openPanel("menu")} className="grid size-6 place-items-center rounded-md text-muted outline-none hover:bg-raised hover:text-foreground">
              <Icon name="arrowLeft" className="size-3.5" />
            </button>
            <h2 className="flex-1 text-13 font-medium text-foreground">Clear browsing data</h2>
          </div>
          {(
            [
              [
                incognito
                  ? "Browsing history (incognito visits are not recorded)"
                  : `Browsing history (${activeProfile.name} profile)`,
                clearHistory,
                setClearHistory,
                incognito,
              ],
              ["Bookmarks", clearBookmarks, setClearBookmarks, false],
              ["Download list (records only, files stay)", clearDownloads, setClearDownloads, false],
              [
                NATIVE
                  ? `Site data & cookies (${activeProfile.name} profile; signs it out of sites)`
                  : "Site data & cookies (desktop app only; preview data belongs to your browser)",
                clearSiteData,
                setClearSiteData,
                !NATIVE,
              ],
            ] as const
          ).map(([label, checked, setter, disabled]) => (
            <label key={label} className={`flex items-center gap-2 py-1 text-13 ${disabled ? "text-muted" : "text-foreground"}`}>
              <input
                type="checkbox"
                checked={checked && !disabled}
                disabled={disabled}
                onChange={(event) => setter(event.target.checked)}
                className="size-3.5 accent-current"
              />
              {label}
            </label>
          ))}
          <div className="flex gap-2 pt-2">
            <button type="button" onClick={() => void confirmClear()} className="rounded-md border border-border bg-raised px-3 py-1.5 text-12 font-medium text-foreground outline-none hover:bg-canvas">
              Clear selected data
            </button>
            <button type="button" onClick={() => setPanel(null)} className="rounded-md px-3 py-1.5 text-12 text-muted outline-none hover:text-foreground">
              Cancel
            </button>
          </div>
        </section>
      )}
      {url && (
        <div className="shrink-0 border-b border-border/60 px-3 py-1.5">
          <div className="flex min-w-0 items-center gap-2">
            {favicon ? (
              <img
                key={favicon}
                src={favicon}
                alt=""
                className="size-3.5 shrink-0 rounded-[2px]"
                onError={(event) => {
                  event.currentTarget.style.display = "none";
                }}
              />
            ) : (
              <Icon name="globe" className="size-3.5 shrink-0 text-muted" />
            )}
            <span className="min-w-0 flex-1 truncate text-12 font-medium text-foreground" title={title || url}>
              {title || browserHostLabel(url)}
            </span>
            <button
              type="button"
              onClick={() => openPanel("profiles")}
              title={`Profile: ${activeProfile.name}. Switch profile`}
              className={`flex shrink-0 items-center gap-1 rounded-full border px-1.5 py-0.5 text-11 outline-none hover:bg-raised ${
                incognito ? "border-accent/60 text-accent" : "border-border text-muted"
              }`}
            >
              <Icon name={incognito ? "shield" : "users"} className="size-3" />
              {activeProfile.name}
            </button>
            {busy && <span className="shrink-0 text-11 text-muted">Loading…</span>}
            <a
              href={url}
              target="_blank"
              rel="noreferrer"
              className="flex shrink-0 items-center gap-1 text-11 text-muted outline-none hover:text-foreground"
            >
              Open externally
              <Icon name="external" className="size-3" />
            </a>
          </div>
          {!NATIVE && (
            <p className="pt-0.5 text-11 text-muted">
              {staleAddress
                ? "You followed a link inside the page; in the browser preview the address bar still shows the page you opened."
                : EMBED_HINT}
            </p>
          )}
        </div>
      )}
      {notice && (
        <div
          role="status"
          className="flex shrink-0 items-start gap-2 border-b border-border/60 bg-raised px-3 py-2 text-11 text-muted"
        >
          <span className="min-w-0 flex-1">{notice}</span>
          <button
            type="button"
            aria-label="Dismiss browser notice"
            onClick={() => setNotice("")}
            className="grid size-4 shrink-0 place-items-center rounded-sm outline-none hover:text-foreground"
          >
            <Icon name="x" className="size-3" />
          </button>
        </div>
      )}
      <div ref={contentRef} className="relative min-h-0 flex-1 overflow-hidden">
        {url ? (
          NATIVE ? (
            // The page is the native guest, positioned over this box by the
            // shell; the box only measures where it goes. Anything rendered
            // inside it would be covered by the guest, so chrome and notices
            // live in flow above it.
            <div aria-label={viewingAgent && agentPage ? `Agent tab: ${browserHostLabel(agentPage)}` : title || url} className="flex h-full w-full items-center justify-center bg-white text-sm text-neutral-500">
              {viewingAgent && agentPage ? `Agent tab: ${browserHostLabel(agentPage)}` : null}
            </div>
          ) : (
            <>
              <iframe
                key={frameKey}
                ref={frameRef}
                src={url}
                title={title || url}
                sandbox="allow-scripts allow-same-origin allow-forms allow-popups allow-popups-to-escape-sandbox allow-modals allow-downloads"
                allowFullScreen
                onLoad={onFrameLoad}
                style={zoom !== 1 ? { zoom } : undefined}
                className="h-full w-full border-0 bg-white"
              />
              {loadError && (
                <div
                  role="alert"
                  className="absolute inset-0 flex flex-col items-center justify-center gap-3 bg-surface px-6 text-center"
                >
                  <Icon name="alertTriangle" className="size-6 text-muted" />
                  <p className="max-w-sm text-13 text-muted">{loadError}</p>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={reload}
                      className="rounded-md border border-border bg-raised px-3 py-1.5 text-12 font-medium text-foreground outline-none hover:bg-canvas"
                    >
                      Retry
                    </button>
                    <a
                      href={url}
                      target="_blank"
                      rel="noreferrer"
                      className="rounded-md border border-border bg-raised px-3 py-1.5 text-12 font-medium text-foreground outline-none hover:bg-canvas"
                    >
                      Open externally
                    </a>
                  </div>
                </div>
              )}
            </>
          )
        ) : (
          <section aria-label="Browser start page" className="absolute inset-0 flex flex-col overflow-y-auto p-3">
            <div className="flex items-center justify-between gap-2 px-1 pb-2">
              <h2 className="min-w-0 truncate text-12 font-medium text-muted">
                Local servers
                {listeners.length > 0 && (
                  <span className="ml-1.5 text-3xs font-normal text-muted/70">
                    {listeners.length} listening
                  </span>
                )}
              </h2>
              <div className="flex shrink-0 items-center gap-1">
                <div role="group" aria-label="Local server scope" className="flex overflow-hidden rounded-md border border-border">
                  <button
                    type="button"
                    aria-pressed={effectiveListenerScope === "project"}
                    disabled={!projectDirectory}
                    title={
                      projectDirectory
                        ? `Servers started from ${projectName(projectDirectory)}`
                        : "Open a project to scope servers to it"
                    }
                    onClick={() => setListenerScope("project")}
                    className={`px-2 py-1 text-11 outline-none disabled:opacity-40 ${
                      effectiveListenerScope === "project"
                        ? "bg-raised font-medium text-foreground"
                        : "text-muted hover:text-foreground"
                    }`}
                  >
                    This project
                  </button>
                  <button
                    type="button"
                    aria-pressed={effectiveListenerScope === "all"}
                    title="Every local listener except system daemons and privileged ports"
                    onClick={() => setListenerScope("all")}
                    className={`px-2 py-1 text-11 outline-none ${
                      effectiveListenerScope === "all"
                        ? "bg-raised font-medium text-foreground"
                        : "text-muted hover:text-foreground"
                    }`}
                  >
                    All local
                  </button>
                </div>
                <button
                  type="button"
                  aria-label="Refresh local servers"
                  title="Refresh local servers"
                  disabled={listenersLoading}
                  onClick={() => void loadListeners()}
                  className="grid size-6 place-items-center rounded-md text-muted outline-none hover:bg-raised hover:text-foreground disabled:opacity-40"
                >
                  <Icon
                    name="refresh"
                    className={`size-3.5 ${listenersLoading ? "animate-spin" : ""}`}
                  />
                </button>
              </div>
            </div>
            <div className="flex flex-col overflow-hidden rounded-xl border border-border bg-canvas/40">
              {listeners.length ? (
                listeners.map((listener) => (
                  <button
                    key={listener.port}
                    type="button"
                    title={listener.cwd ?? listener.address ?? browserListenerUrl(listener)}
                    onClick={() => navigate(browserListenerUrl(listener))}
                    className="group flex w-full items-center gap-2.5 border-b border-border/50 px-2.5 py-2 text-left outline-none last:border-b-0 hover:bg-raised"
                  >
                    <span className="grid size-6 shrink-0 place-items-center rounded-md bg-raised text-muted group-hover:text-foreground">
                      <Icon name="terminal" className="size-3.5" />
                    </span>
                    <span className="flex min-w-0 flex-1 flex-col">
                      <span className="flex min-w-0 items-center gap-1.5">
                        <span className="truncate text-13 font-medium text-foreground" title={listener.process}>
                          {listener.process}
                        </span>
                        {listener.inProject && effectiveListenerScope === "all" && (
                          <span className="shrink-0 rounded-full border border-border px-1.5 py-px text-3xs text-muted">
                            this project
                          </span>
                        )}
                      </span>
                      <span className="truncate font-mono text-11 tabular-nums text-muted">
                        localhost:{listener.port}
                        {listener.address &&
                        !isLoopbackListenerAddress(listener.address) &&
                        listener.address !== `127.0.0.1:${listener.port}`
                          ? ` · bound to ${listener.address}`
                          : ""}
                        {listener.cwd ? ` · ${projectName(listener.cwd)}` : ""}
                      </span>
                    </span>
                    {isLoopbackListenerAddress(listener.address) && (
                      <span
                        aria-label="Listening"
                        title="Listening"
                        className="size-1.5 shrink-0 rounded-full bg-success"
                      />
                    )}
                    <Icon name="chevronRight" className="size-3.5 shrink-0 text-muted" />
                  </button>
                ))
              ) : (
                <p className="px-2 py-6 text-center text-11 text-muted">
                  {listenersLoading
                    ? "Looking for local servers…"
                    : listenersError ||
                      (effectiveListenerScope === "project"
                        ? `No servers started from ${projectName(projectDirectory) || "this project"} are listening. Start one, refresh, or switch to All local.`
                        : NO_LISTENERS)}
                </p>
              )}
            </div>
            <div className="mt-auto px-1 pt-3">
              <button
                type="button"
                onClick={() => openPanel("profiles")}
                className="flex items-center gap-1.5 text-11 text-muted outline-none hover:text-foreground"
              >
                <Icon name={incognito ? "shield" : "users"} className="size-3.5" />
                {incognito
                  ? "Incognito profile — pages are not recorded"
                  : `${activeProfile.name} profile — cookies and logins persist`}
                <span className="underline underline-offset-2">Switch</span>
              </button>
              <p className="pt-1.5 text-11 text-muted">
                {effectiveListenerScope === "project"
                  ? `Only servers started from ${projectName(projectDirectory) || "this project"} are shown.`
                  : "All local listeners except system daemons and privileged ports."}{" "}
                Open one, or enter any website above.
              </p>
            </div>
          </section>
        )}
      </div>
    </div>
  );
}
