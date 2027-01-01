/**
 * The dynamic right-hand panel (Details, Browser, Team, Files, Changes) and the
 * floating action dock that drives it.
 */
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";

import { useLocation, useNavigate } from "@tanstack/react-router";

import { api, listPermissionsStrict, type SessionInfo } from "../lib/api";
import { isChatRoute } from "../lib/chatRoute";
import { pendingQuestionCount } from "../lib/questions";
import {
  DORMANT_SWEEP_NOW_EVENT,
  currentMemoryPressure,
  getDormantPrefs,
  hostAudioPlaying,
  jsHeapBytes,
  planDormantSweep,
  recordDormantSweep,
  type DormantCandidate,
} from "../lib/dormant";
import { isTurnRunning } from "../lib/format";
import { chordFor, formatChord, matchesCommand } from "../lib/keymap";
import {
  persistRightPanelTab,
  storedRightPanelTab,
  storedRightPanelTabForSession,
  type RightPanelTab,
} from "../lib/rightPanel";
import {
  hibernateTerminalPanes,
  stampActiveTerminalGroup,
  terminalWarmPanes,
} from "../hooks/useTerminalSession";
import { recentMentions } from "../lib/mentions";
import { BrowserPane } from "./BrowserPane";
import { ChangesPane } from "./ChangesPane";
import { FilesPane } from "./FilesPane";
import { GitHubPane } from "./GitHubPane";
import { Icon, type IconName } from "./icons";
import { TeamBoard } from "./TeamBoard";
import { TerminalDrawer } from "./terminal";

function DetailAction({
  icon,
  label,
  onClick,
  hint,
  disabled = false,
}: {
  icon: IconName;
  label: string;
  onClick: () => void;
  hint?: string;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      title={disabled ? hint : undefined}
      className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm text-foreground outline-none hover:bg-canvas disabled:cursor-not-allowed disabled:opacity-50"
    >
      <Icon name={icon} className="size-3.5 shrink-0 text-muted" />
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {hint && <span className="truncate text-3xs text-muted">{hint}</span>}
      <Icon name="chevronRight" className="size-3 shrink-0 text-muted" />
    </button>
  );
}

// ---------------------------------------------------------------------------
// Active session bridge
// ---------------------------------------------------------------------------

/**
 * The unified right panel lives in `ActionDock`, which is mounted once at the
 * app root, while `__root.tsx` renders `<DetailsPanel session={activeSession} />`
 * inside the route outlet. This tiny module store carries the active session
 * across so the Details tab can show the open project without the dock having
 * to read route state.
 */
let currentSession: SessionInfo | undefined;
const sessionSubscribers = new Set<() => void>();
const subscribeSession = (listener: () => void) => {
  sessionSubscribers.add(listener);
  return () => {
    sessionSubscribers.delete(listener);
  };
};
const getSession = () => currentSession;
function setSession(session: SessionInfo | undefined) {
  if (session === currentSession) return;
  currentSession = session;
  for (const listener of sessionSubscribers) listener();
}
function useSession(): SessionInfo | undefined {
  return useSyncExternalStore(subscribeSession, getSession, () => undefined);
}

/**
 * Keeps the unified panel's Details tab in sync with the route's active
 * session. The panel itself is rendered by `ActionDock`.
 */
export function DetailsPanel({ session }: { session?: SessionInfo }) {
  useEffect(() => {
    setSession(session);
    return () => setSession(undefined);
  }, [session]);
  return null;
}

// ---------------------------------------------------------------------------
// Right panel
// ---------------------------------------------------------------------------

/** Persisted per session with a global fallback; see lib/rightPanel.ts. */
type PanelTab = RightPanelTab;

const PANEL_TABS: ReadonlyArray<{ id: PanelTab; label: string; icon: IconName }> = [
  { id: "details", label: "Summary", icon: "info" },
  { id: "browser", label: "Browser", icon: "globe" },
  { id: "team", label: "Team", icon: "users" },
  { id: "files", label: "Files", icon: "folder" },
  { id: "changes", label: "Changes", icon: "branch" },
  { id: "github", label: "GitHub", icon: "pull" },
];

/** Dock card width (38px item in 2×6px padding) plus its 10px right offset. */
const DOCK_STRIP = 60;
const PANEL_STORAGE_KEY = "rally.right-panel-width";
const PANEL_MIN_WIDTH = 320;
const PANEL_DEFAULT_WIDTH = 480;
const PANEL_MAX_VW = 0.7;
const CONVERSATION_MIN_WIDTH = 240;
/** Agent browser is attached by default; mount its host from launch. */
function agentConsentPersisted(): boolean {
  return true;
}

const PANEL_NARROW_WIDTH = 900;

function maxPanelWidth(viewport: number): number {
  return Math.max(
    PANEL_MIN_WIDTH,
    Math.min(viewport * PANEL_MAX_VW, viewport - DOCK_STRIP - CONVERSATION_MIN_WIDTH),
  );
}

function clampPanelWidth(value: number, viewport: number): number {
  return Math.min(maxPanelWidth(viewport), Math.max(PANEL_MIN_WIDTH, value));
}

function defaultPanelWidth(viewport: number): number {
  return clampPanelWidth(Math.min(PANEL_DEFAULT_WIDTH, viewport * 0.46), viewport);
}

function storedPanelWidth(viewport: number): number {
  try {
    const stored = Number(window.localStorage.getItem(PANEL_STORAGE_KEY));
    if (Number.isFinite(stored) && stored > 0) return clampPanelWidth(stored, viewport);
  } catch {
    // localStorage can be unavailable; fall back to the default.
  }
  return defaultPanelWidth(viewport);
}

function persistPanelWidth(width: number): void {
  try {
    window.localStorage.setItem(PANEL_STORAGE_KEY, String(Math.round(width)));
  } catch {
    // Persisting is best effort.
  }
}

function DetailsTab({
  session,
  onOpenFiles,
  onSelect,
}: {
  session?: SessionInfo;
  onOpenFiles: () => void;
  onSelect: (tab: PanelTab) => void;
}) {
  const [launcherQuery, setLauncherQuery] = useState("");
  const [status, setStatus] = useState("");
  const [confirmingGit, setConfirmingGit] = useState(false);
  const [initializingGit, setInitializingGit] = useState(false);
  const directory = session?.location?.directory;
  const project = directory?.split("/").filter(Boolean).pop() ?? "No project";

  // Real endpoint (POST /api/vcs/init, location-scoped); two-step confirm
  // because it writes a .git directory into the project folder.
  const initializeGit = async () => {
    if (!directory || initializingGit) return;
    setInitializingGit(true);
    setStatus("");
    try {
      await api(`/vcs/init?location[directory]=${encodeURIComponent(directory)}`, {
        method: "POST",
      });
      setStatus(`Git initialized in ${project}.`);
      setConfirmingGit(false);
    } catch (cause) {
      setStatus(
        `Could not initialize Git: ${cause instanceof Error ? cause.message : String(cause)}`,
      );
    } finally {
      setInitializingGit(false);
    }
  };

  return (
    <div className="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
      <section aria-label="New tab" className="space-y-5 pt-2">
        <form
          className="mx-auto flex h-12 w-full max-w-md items-center gap-2 rounded-full border border-border bg-canvas px-4 shadow-sm focus-within:border-accent/60"
          onSubmit={(event) => {
            event.preventDefault();
            const query = launcherQuery.trim();
            if (!query) return;
            // URL-looking input opens in the browser tab; anything else
            // filters the Open cards below.
            if (/^(https?:\/\/|localhost(:\d+)?(\/|$)|[\w-]+(\.[\w-]+)+(\/\S*)?$)/.test(query)) {
              onSelect("browser");
              // BrowserPane may not be mounted yet on first visit: stash
              // the URL for it to consume on mount, and also dispatch.
              try {
                window.sessionStorage.setItem("rally.browser.pending-url", query);
              } catch {
                // dispatch below still covers the mounted case
              }
              window.setTimeout(
                () =>
                  window.dispatchEvent(
                    new CustomEvent("rally:browser-requested", { detail: { url: query } }),
                  ),
                50,
              );
              setLauncherQuery("");
            }
          }}
        >
          <Icon name="search" className="size-4 shrink-0 text-muted" />
          <input
            value={launcherQuery}
            onChange={(event) => setLauncherQuery(event.currentTarget.value)}
            data-panel-launcher-search=""
            placeholder="Search panels or enter a URL"
            aria-label="Search panels or enter a URL"
            className="min-w-0 flex-1 bg-transparent text-sm text-foreground outline-none placeholder:text-muted"
          />
        </form>
        <div>
          <h2 className="mb-2 text-13 font-medium text-muted">Open</h2>
          <div className="grid grid-cols-2 gap-2.5">
            {([
              { label: "Browser", hint: "Open a page", icon: "globe", action: () => onSelect("browser") },
              { label: "Files", hint: "Browse project", icon: "folder", action: onOpenFiles },
              { label: "Terminal", hint: "Run commands", icon: "terminal", action: () => window.dispatchEvent(new CustomEvent("rally:toggle-terminal")) },
              { label: "Changes", hint: "Review diff", icon: "branch", action: () => onSelect("changes") },
              { label: "Team", hint: "Agents & work", icon: "users", action: () => onSelect("team") },
              { label: "GitHub", hint: "PRs & issues", icon: "pull", action: () => onSelect("github") },
            ] as const)
              .filter((card) => `${card.label} ${card.hint}`.toLowerCase().includes(launcherQuery.trim().toLowerCase()))
              .map((card) => (
                <button key={card.label} type="button" onClick={card.action} className="flex min-h-24 flex-col items-start justify-between rounded-2xl border border-border/70 bg-canvas/60 p-3.5 text-left outline-none transition-colors hover:bg-raised focus-visible:ring-2 focus-visible:ring-accent">
                  <Icon name={card.icon} className="size-5 text-muted" />
                  <span><span className="block text-sm font-medium text-foreground">{card.label}</span><span className="block text-xs text-muted">{card.hint}</span></span>
                </button>
              ))}
          </div>
        </div>
        {recentMentions().length > 0 && (
          <div>
            <h2 className="mb-1 text-13 font-medium text-muted">Suggested</h2>
            <ul className="divide-y divide-border/50">
              {recentMentions().slice(0, 6).map((path) => (
                <li key={path}>
                  <button
                    type="button"
                    onClick={() => {
                      try {
                        window.sessionStorage.setItem("rally.files.pending-path", path);
                      } catch {
                        // Files pane still opens
                      }
                      onOpenFiles();
                      window.setTimeout(
                        () =>
                          window.dispatchEvent(
                            new CustomEvent("rally:files-open-path", { detail: { path } }),
                          ),
                        50,
                      );
                    }}
                    title={path}
                    className="flex w-full items-center gap-2.5 py-2 text-left outline-none hover:bg-canvas focus-visible:ring-2 focus-visible:ring-accent"
                  >
                    <Icon name={path.endsWith("/") ? "folder" : "file"} className="size-4 shrink-0 text-muted" />
                    <span className="min-w-0 flex-1 truncate text-13 text-foreground">
                      {path.split("/").filter(Boolean).pop() ?? path}
                    </span>
                    <span dir="ltr" className="bidi-isolate min-w-0 max-w-[45%] truncate font-mono text-11 text-muted">{path}</span>
                  </button>
                </li>
              ))}
            </ul>
          </div>
        )}
      </section>

      <section aria-label="Summary" className="rounded-lg border border-border bg-surface p-3">
        <h2 className="mb-2 text-sm font-semibold text-foreground">Summary</h2>
        <div className="flex items-center gap-2">
          <span className="grid size-8 shrink-0 place-items-center rounded-lg bg-accent/20 text-accent">
            <Icon name="folder" className="size-4" />
          </span>
          <div className="min-w-0">
            <p className="truncate text-sm font-medium text-foreground" title={project}>{project}</p>
            <p className="truncate font-mono text-3xs text-muted" title={directory}>
              {directory ?? "No project folder for this thread"}
            </p>
          </div>
        </div>
        <div className="mt-3 space-y-0.5 border-t border-border pt-2">
          <DetailAction
            icon="external"
            label="Open in Files"
            onClick={() => {
              setStatus(`Opening ${project} in Files…`);
              onOpenFiles();
            }}
          />
          {confirmingGit ? (
            <div className="rounded-md border border-border bg-canvas p-2.5">
              <p className="text-xs text-foreground">
                Initialize a Git repository in {project}? This creates a .git folder there.
              </p>
              <div className="mt-2 flex gap-2">
                <button
                  type="button"
                  disabled={initializingGit}
                  onClick={() => void initializeGit()}
                  className="rounded-md bg-accent px-2.5 py-1 text-xs font-medium text-onaccent outline-none hover:opacity-90 disabled:opacity-50"
                >
                  {initializingGit ? "Initializing…" : "Initialize Git"}
                </button>
                <button
                  type="button"
                  disabled={initializingGit}
                  onClick={() => setConfirmingGit(false)}
                  className="rounded-md px-2.5 py-1 text-xs text-muted outline-none hover:bg-surface hover:text-foreground disabled:opacity-50"
                >
                  Cancel
                </button>
              </div>
            </div>
          ) : (
            <DetailAction
              icon="branch"
              label="Initialize Git"
              hint={directory ? undefined : "no project folder"}
              disabled={!directory}
              onClick={() => setConfirmingGit(true)}
            />
          )}
        </div>
      </section>

      {session?.agent && (
        <section className="rounded-lg border border-border bg-surface p-3">
          <p className="text-11 font-medium text-muted">Agent</p>
          <p className="mt-1 truncate text-sm text-foreground" title={session.agent}>{session.agent}</p>
          {session.model && (
            <p className="mt-1 truncate font-mono text-3xs text-muted" title={session.model.id}>
              {session.model.id}
            </p>
          )}
        </section>
      )}

      {status && <p className="px-1 text-11 text-muted">{status}</p>}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Dormant sweep (lib/dormant.ts): hibernate sleeping panes / terminal xterms
// ---------------------------------------------------------------------------

/** How often the background sweep checks for sleeping surfaces. */
const DORMANT_SWEEP_TICK_MS = 60_000;

/**
 * Decide which candidates may be swept now. `buildCandidates` must read
 * live state on every call: it is invoked once to see whether anything
 * could be swept, and again after the approval fetch so visible /
 * focused / busy / audio / idle state is revalidated immediately before
 * the caller applies the result (no await between revalidation and
 * applying). The approval check — pending permissions and pending
 * question forms (`GET /api/form`, the global pending-form list; both
 * endpoints are location-scoped like the rest of the GUI) — is
 * fail-closed: if either fetch fails, nothing is swept, since "could
 * not check" must never read as "nothing is waiting on the user".
 */
async function planSweep(
  buildCandidates: () => DormantCandidate[],
  force: boolean,
): Promise<string[]> {
  const prefs = getDormantPrefs();
  if (!force && !prefs.enabled) return [];
  // Memory-pressure tier: measured heap/device signals where the runtime
  // exposes them (inert where it does not), hysteresis inside
  // lib/dormant.ts. Manual sweep ignores it — it already sweeps all.
  const memoryPressure =
    !force &&
    prefs.memoryPressureEnabled &&
    currentMemoryPressure() === "high";
  const context = (now: number) => ({
    enabled: prefs.enabled,
    idleMinutes: prefs.idleMinutes,
    now,
    force,
    maxWarmPanes: prefs.maxWarmPanes,
    maxWarmTerminals: prefs.maxWarmTerminals,
    memoryPressure,
  });
  if (planDormantSweep(buildCandidates(), context(Date.now())).length === 0) {
    return [];
  }
  let pendingApproval: boolean;
  try {
    const [permissions, questions] = await Promise.all([
      listPermissionsStrict(),
      pendingQuestionCount(),
    ]);
    pendingApproval = permissions.length > 0 || questions > 0;
  } catch {
    return [];
  }
  return planDormantSweep(
    buildCandidates().map((candidate) => ({ ...candidate, pendingApproval })),
    context(Date.now()),
  );
}

/** Record a finished sweep, with host JS heap around it when measurable. */
function recordSweep(freed: string[], heapBeforeBytes: number | undefined) {
  recordDormantSweep({ at: Date.now(), freed, heapBeforeBytes });
  // Let React unmount and the GC settle before the "after" reading; the
  // merge window in lib/dormant.ts folds this into the same record.
  window.setTimeout(() => {
    recordDormantSweep({
      at: Date.now(),
      freed: [],
      heapAfterBytes: jsHeapBytes(),
    });
  }, 600);
}

/**
 * The single right-hand column: one tab strip, one active content, a resize
 * handle on its left edge. It sits left of the dock strip so the dock stays
 * visible, and below the 48px topbar.
 */
function RightPanel({
  active,
  session,
  leaving = false,
  hidden = false,
  agentBrowserActive = false,
  onSelect,
  onClose,
}: {
  active: PanelTab;
  session?: SessionInfo;
  /** An agent page is open in the browser pane's isolated guest. */
  agentBrowserActive?: boolean;
  /**
   * Panel closed but kept mounted (display:none) so every visited tab's
   * state survives reopening: the browser guest/page, Changes selection/
   * expanded/comments, Files selection, scroll positions.
   */
  hidden?: boolean;
  /** Playing the close animation; the panel takes no input, then hides. */
  leaving?: boolean;
  onSelect: (tab: PanelTab) => void;
  onClose: () => void;
}) {
  const [viewport, setViewport] = useState(() => window.innerWidth);
  const [width, setWidth] = useState(() => storedPanelWidth(window.innerWidth));
  const [dragging, setDragging] = useState(false);
  const widthRef = useRef(width);
  widthRef.current = width;
  const drag = useRef<{ startX: number; startWidth: number } | null>(null);
  const narrow = viewport < PANEL_NARROW_WIDTH;
  /**
   * Every tab mounts on first activation, then stays mounted (hidden) across
   * tab switches and panel close/reopen, so no pane's state is destroyed by
   * looking at another tab or closing the panel. Panes never visited cost
   * nothing.
   */
  const [visited, setVisited] = useState<ReadonlySet<PanelTab>>(
    () => new Set(agentConsentPersisted() ? [active, "browser" as PanelTab] : [active]),
  );
  useEffect(() => {
    // Only tabs actually shown count as visited: adopting a thread's
    // remembered tab while the panel is closed must not mount (and start
    // polling) its pane until the user opens the panel.
    if (hidden) return;
    setVisited((current) => (current.has(active) ? current : new Set(current).add(active)));
  }, [active, hidden]);
  const paneMounted = (tab: PanelTab) => visited.has(tab) || (!hidden && active === tab);
  /**
   * Dormant sweep: tabs unmounted after sleeping past the idle threshold
   * (lib/dormant.ts). The browser pane is manual-only (guest audio/state
   * is unobservable from the host, so the automatic sweep never closes
   * it); a manual sweep unmounting it destroys the browser guests (the
   * active page restores from BrowserPane's module-level savedPane on
   * wake; inactive user tabs and unsaved form state do not survive).
   * Sweeping other panes stops hidden Changes/Team polling. Clicking a
   * swept tab wakes it via the visited effect above; a busy session wakes
   * the browser pane hidden so the agent attach gate is restored before
   * the agent needs it.
   */
  const [swept, setSwept] = useState<ReadonlySet<PanelTab>>(() => new Set());
  const mountedAtRef = useRef(Date.now());
  const lastActiveRef = useRef(new Map<PanelTab, number>());
  const sessionBusy = isTurnRunning(session?.time);
  // A tab's idle clock starts when it stops being shown: selecting it,
  // switching away, or closing the panel all stamp it.
  useEffect(() => {
    if (!hidden) lastActiveRef.current.set(active, Date.now());
  }, [active, hidden]);
  useEffect(() => {
    if (hidden) lastActiveRef.current.set(active, Date.now());
    // Only the open/close transition stamps; tab adoption while closed
    // must not refresh a sleeping tab's clock.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hidden]);
  // Wake a swept tab the user selects, and the browser pane when a turn
  // starts (agent attach must exist before the agent reaches for it).
  useEffect(() => {
    const wake = !hidden && swept.has(active) ? active : null;
    const wakeBrowser = sessionBusy && swept.has("browser") ? "browser" : null;
    const tab = wake ?? wakeBrowser;
    if (!tab) return;
    // Waking restarts the idle clock — including the hidden agent wake,
    // so the browser pane is not re-swept the moment the turn ends.
    lastActiveRef.current.set(tab, Date.now());
    setVisited((current) =>
      current.has(tab) ? current : new Set(current).add(tab),
    );
    setSwept((current) => {
      const next = new Set(current);
      next.delete(tab);
      return next;
    });
  }, [active, hidden, sessionBusy, swept]);
  const sweepStateRef = useRef({ visited, active, hidden, sessionBusy, agentBrowserActive });
  sweepStateRef.current = { visited, active, hidden, sessionBusy, agentBrowserActive };
  const runPaneSweep = useCallback(async (force: boolean) => {
    // Reads live state on every call; planSweep re-invokes it after the
    // approval fetch so the applied set is revalidated, not a snapshot.
    let firstBuild = true;
    const buildCandidates = (): DormantCandidate[] => {
      const state = sweepStateRef.current;
      // Stamp the shown tab's idle clock once, up front; revalidation
      // must not refresh it (a panel closed mid-fetch would otherwise
      // look freshly used, and a shown tab is excluded as visible).
      if (firstBuild && !state.hidden) {
        lastActiveRef.current.set(state.active, Date.now());
      }
      firstBuild = false;
      const focusedTab = document.activeElement
        ?.closest("[data-dormant-pane]")
        ?.getAttribute("data-dormant-pane");
      const audioPlaying = hostAudioPlaying();
      return [...state.visited].map((tab) => ({
        id: tab,
        kind: "pane" as const,
        lastActiveAt: lastActiveRef.current.get(tab) ?? mountedAtRef.current,
        visible: !state.hidden && state.active === tab && !document.hidden,
        focused: focusedTab === tab,
        busy:
          state.sessionBusy || (tab === "browser" && state.agentBrowserActive),
        pendingApproval: false,
        audioPlaying,
        // Guest audio/state is unobservable: automatic sweep never
        // closes the browser pane; manual Sweep now may.
        manualOnly: tab === "browser",
      }));
    };
    const freed = (await planSweep(buildCandidates, force)) as PanelTab[];
    if (freed.length === 0) {
      // Manual sweep feedback: record that nothing was freed (merges
      // with the terminal owner's record from the same click).
      if (force) recordDormantSweep({ at: Date.now(), freed: [] });
      return;
    }
    const heapBeforeBytes = jsHeapBytes();
    setVisited((current) => {
      const next = new Set(current);
      for (const tab of freed) next.delete(tab);
      return next;
    });
    setSwept((current) => new Set([...current, ...freed]));
    recordSweep(freed, heapBeforeBytes);
  }, []);
  useEffect(() => {
    const timer = window.setInterval(
      () => void runPaneSweep(false),
      DORMANT_SWEEP_TICK_MS,
    );
    const onSweepNow = () => void runPaneSweep(true);
    window.addEventListener(DORMANT_SWEEP_NOW_EVENT, onSweepNow);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener(DORMANT_SWEEP_NOW_EVENT, onSweepNow);
    };
  }, [runPaneSweep]);
  // Below 650 px there is no room beside the panel: it becomes a sheet. Above
  // that it overlays the conversation at its own width, like the reference.
  const sheet = viewport < 650;

  // Keep the width inside the window's bounds when it shrinks.
  useEffect(() => {
    const onResize = () => {
      setViewport(window.innerWidth);
      setWidth((value) => clampPanelWidth(value, window.innerWidth));
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  // The panel reserves its own column in the content wrapper
  // (routes/__root.tsx pads by this variable), so the conversation and the
  // composer sit beside the card instead of sliding under it. A narrow window
  // overlays the panel, which reserves nothing.
  useEffect(() => {
    const root = document.documentElement;
    root.style.setProperty("--rally-panel-reserve", narrow || hidden ? "0px" : `${width + 16}px`);
    return () => root.style.setProperty("--rally-panel-reserve", "0px");
  }, [narrow, width, hidden]);

  // Escape dismisses the panel (outside text fields). Clicking the chat or
  // composer never closes it or changes its tab, on any tab: the panel
  // closes only via Escape, Hide, or a dock toggle, and reopening returns
  // to the same tab with its state intact.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || hidden) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest("input, textarea, [contenteditable='true']")) return;
      onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, hidden]);

  const startResize = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (narrow) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { startX: event.clientX, startWidth: widthRef.current };
    setDragging(true);
  };

  const moveResize = (event: ReactPointerEvent<HTMLDivElement>) => {
    const state = drag.current;
    if (!state) return;
    const next = clampPanelWidth(state.startWidth + state.startX - event.clientX, viewport);
    widthRef.current = next;
    setWidth(next);
  };

  const endResize = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!drag.current) return;
    drag.current = null;
    setDragging(false);
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    persistPanelWidth(widthRef.current);
  };

  const resetWidth = () => {
    if (narrow) return;
    const next = defaultPanelWidth(viewport);
    widthRef.current = next;
    setWidth(next);
    persistPanelWidth(next);
  };

  // Narrow windows overlay the panel at its own width, clamped to the window;
  // a phone-sized window gets the full sheet instead.
  const panelWidth = narrow
    ? Math.min(width, viewport - 16, maxPanelWidth(viewport))
    : width;

  return (
    <aside
      aria-label="Right panel"
      aria-hidden={hidden || leaving || undefined}
      onPointerDown={() => lastActiveRef.current.set(active, Date.now())}
      onKeyDownCapture={() => lastActiveRef.current.set(active, Date.now())}
      className={`fixed z-40 ${hidden ? "hidden" : "flex"} flex-col overflow-hidden border border-border bg-surface shadow-2xl ${
        sheet ? "inset-2 rounded-2xl" : "right-2 top-2 bottom-2 rounded-2xl"
      } ${
        leaving
          ? "rally-panel-out pointer-events-none"
          : "rally-panel-in"
      }`}
      style={sheet ? undefined : { width: panelWidth }}
    >
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize panel"
        aria-valuenow={Math.round(panelWidth)}
        aria-valuemin={PANEL_MIN_WIDTH}
        aria-valuemax={Math.round(maxPanelWidth(viewport))}
        onPointerDown={startResize}
        onPointerMove={moveResize}
        onPointerUp={endResize}
        onPointerCancel={endResize}
        onDoubleClick={resetWidth}
        className={`absolute inset-y-0 left-0 z-10 w-1.5 touch-none transition-colors ${
          narrow
            ? "hidden"
            : dragging
              ? "cursor-col-resize bg-accent/60"
              : "cursor-col-resize hover:bg-accent/40"
        }`}
      />
      <div
        role="tablist"
        aria-label="Right panel tabs"
        className="flex h-11 shrink-0 items-center gap-1 px-2.5"
      >
        {PANEL_TABS.map((tab) => (
          <button
            key={tab.id}
            type="button"
            role="tab"
            aria-selected={active === tab.id}
            onClick={() => onSelect(tab.id)}
            className={`flex items-center gap-1.5 rounded-full border px-2.5 py-1 text-2xs outline-none transition-colors ${
              active === tab.id
                ? "border-border bg-raised font-medium text-foreground shadow-sm"
                : "border-transparent text-muted hover:text-foreground"
            }`}
          >
            <Icon name={tab.icon} className="size-3.5 shrink-0" />
            {tab.label}
          </button>
        ))}
        <div className="ml-auto flex items-center gap-0.5">
          <button
            type="button"
            aria-label="New tab"
            title="New tab — open a panel"
            onClick={() => {
              onSelect("details");
              window.requestAnimationFrame(() =>
                document.querySelector<HTMLInputElement>("[data-panel-launcher-search]")?.focus(),
              );
            }}
            className="grid size-7 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
          >
            <Icon name="plus" className="size-[18px]" />
          </button>
          <button
            type="button"
            aria-label="Hide panel"
            title={`Hide panel (${formatChord(chordFor("toggle-right-panel") ?? "unbound")})`}
            onClick={onClose}
            className="grid size-6 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground"
          >
            <Icon name="panelRight" className="size-[18px]" />
          </button>
        </div>
      </div>
      <div role="tabpanel" className="flex min-h-0 flex-1 flex-col">
        {/* Visited panes stay mounted (hidden) across tab switches and
            panel close/reopen: the browser guest/agent attach, Changes
            selection/expanded/comments, Files selection and scroll
            positions all survive. Only the active pane is displayed. */}
        {paneMounted("details") && (
          <div data-dormant-pane="details" className={active === "details" ? "flex min-h-0 flex-1 flex-col" : "hidden"}>
            <DetailsTab session={session} onOpenFiles={() => onSelect("files")} onSelect={onSelect} />
          </div>
        )}
        {paneMounted("browser") && (
          <div data-dormant-pane="browser" className={active === "browser" ? "flex min-h-0 flex-1 flex-col" : "hidden"}>
            <BrowserPane visible={!hidden && active === "browser"} />
          </div>
        )}
        {paneMounted("team") && (
          <div data-dormant-pane="team" className={active === "team" ? "flex min-h-0 flex-1 flex-col" : "hidden"}>
            <TeamBoard session={session} />
          </div>
        )}
        {paneMounted("files") && (
          <div data-dormant-pane="files" className={active === "files" ? "flex min-h-0 flex-1 flex-col" : "hidden"}>
            <FilesPane directory={session?.location?.directory} />
          </div>
        )}
        {paneMounted("changes") && (
          <div data-dormant-pane="changes" className={active === "changes" ? "flex min-h-0 flex-1 flex-col" : "hidden"}>
            <ChangesPane directory={session?.location?.directory} />
          </div>
        )}
        {paneMounted("github") && (
          <div data-dormant-pane="github" className={active === "github" ? "flex min-h-0 flex-1 flex-col" : "hidden"}>
            <GitHubPane directory={session?.location?.directory} />
          </div>
        )}
      </div>
    </aside>
  );
}

// ---------------------------------------------------------------------------
// Floating action dock
// ---------------------------------------------------------------------------

/**
 * A vertical glass card at the conversation's right edge, mirroring the
 * reference app's `#action-dock`: 38px items in 6px padding, 2px within a
 * group, and a 22px hairline between groups. One shared neutral pill travels
 * to the hovered/focused item; an active item keeps its own inner card and
 * tinted icon instead. The dock is a single Tab stop with arrow-key roving.
 */
interface DockItem {
  id: string;
  icon: IconName;
  label: string;
  hint?: string;
}

const DOCK_GROUPS: ReadonlyArray<ReadonlyArray<DockItem>> = [
  [
    { id: "inspector", icon: "panelRight", label: "Inspector" },
    { id: "terminal", icon: "terminal", label: "Terminal", hint: formatChord(chordFor("toggle-terminal") ?? "unbound") },
    { id: "team", icon: "users", label: "Team" },
    { id: "browser", icon: "globe", label: "Browser" },
    { id: "files", icon: "folder", label: "Files" },
    { id: "changes", icon: "branch", label: "Changes" },
    { id: "github", icon: "pull", label: "GitHub" },
    { id: "agents", icon: "bot", label: "Agents" },
  ],
];

const DOCK_IDS = DOCK_GROUPS.flat().map((item) => item.id);

/**
 * Dock items that switch the unified right panel to their tab. The
 * inspector item is deliberately absent: it toggles the panel itself and
 * reopens whichever tab was last selected, never a forced Details.
 */
const DOCK_TABS: Readonly<Record<string, PanelTab>> = {
  team: "team",
  browser: "browser",
  files: "files",
  changes: "changes",
  github: "github",
};

/** Dispatched by the composer's `/terminal` slash command (components/chat.tsx). */
const TOGGLE_TERMINAL_EVENT = "rally:toggle-terminal";

export function ActionDock() {
  const navigate = useNavigate();
  // The dock, right panel and terminal belong to the chat routes only
  // (`/` and `/thread/$id`; see lib/chatRoute.ts). On every other page —
  // Settings, Usage, Agents, Issues, … — all three hide so nothing
  // covers, clips, or reserves space beside it. Their open/tab state is
  // untouched while hidden, so returning to a chat restores them
  // exactly as they were.
  const pathname = useLocation({ select: (location) => location.pathname });
  const chromeHidden = !isChatRoute(pathname);
  const [terminalOpen, setTerminalOpen] = useState(false);
  /**
   * Selected tab and open/closed are separate state: closing never clears
   * the tab, so reopening returns to it. The initial tab is the global
   * fallback; the session effect below swaps in the thread's own tab once
   * the route reports which session is active.
   */
  const [panelTab, setPanelTab] = useState<PanelTab>(() => storedRightPanelTab());
  const [panelOpen, setPanelOpen] = useState(false);
  /**
   * Once opened, the panel stays mounted (hidden) so reopening restores
   * every visited tab's exact state instead of remounting its pane.
   */
  // Mount hidden from launch so the default-on attach host exists and
  // "open <site>" works as the first action; the user guest page itself
  // is not created until the pane is first shown.
  const [panelMounted, setPanelMounted] = useState(agentConsentPersisted);
  // A closing panel plays the out animation (holding its reserve) before it
  // hides; it never unmounts after the first open.
  const [panelLeaving, setPanelLeaving] = useState(false);
  const panelLeaveTimer = useRef<number | undefined>(undefined);
  const session = useSession();
  const sessionId = session?.id;
  const sessionIdRef = useRef(sessionId);
  sessionIdRef.current = sessionId;
  const panelTabRef = useRef(panelTab);
  panelTabRef.current = panelTab;
  const [target, setTarget] = useState<string | null>(null);
  const [tip, setTip] = useState<string | null>(null);
  const [indicatorTop, setIndicatorTop] = useState(0);
  const [tipTop, setTipTop] = useState(0);
  const [agentBrowserActive, setAgentBrowserActive] = useState(false);
  const dockRef = useRef<HTMLDivElement>(null);
  const itemRefs = useRef(new Map<string, HTMLButtonElement>());
  const tipTimer = useRef<number | undefined>(undefined);

  const closePanel = useCallback(() => {
    setPanelLeaving(true);
    window.clearTimeout(panelLeaveTimer.current);
    panelLeaveTimer.current = window.setTimeout(() => {
      setPanelOpen(false);
      setPanelLeaving(false);
    }, 140);
  }, []);
  useEffect(() => () => window.clearTimeout(panelLeaveTimer.current), []);

  /**
   * Explicitly select a tab and open the panel on it. This is the only
   * path that persists: the tab becomes this thread's tab and the global
   * fallback for new threads.
   */
  const selectTab = useCallback((tab: PanelTab) => {
    window.clearTimeout(panelLeaveTimer.current);
    setPanelLeaving(false);
    setPanelTab(tab);
    setPanelMounted(true);
    setPanelOpen(true);
    persistRightPanelTab(tab, sessionIdRef.current);
  }, []);

  // Reopen on the tab that was selected when the panel closed (or the
  // thread's remembered tab); never reset to Details/default.
  const openPanel = useCallback(() => {
    selectTab(panelTabRef.current);
  }, [selectTab]);

  /**
   * Per-thread tab: when the active session changes, adopt that thread's
   * remembered tab, or the global fallback for a thread with none yet.
   * The fallback is not frozen as the thread's choice until the user
   * actually opens/selects in it. A transient undefined session (route
   * handoff between threads) changes nothing. This runs on user
   * navigation only — agent activity never switches the selected tab.
   */
  const previousSessionId = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!sessionId) {
      previousSessionId.current = undefined;
      return;
    }
    if (sessionId === previousSessionId.current) return;
    previousSessionId.current = sessionId;
    setPanelTab(
      storedRightPanelTabForSession(sessionId) ?? storedRightPanelTab(),
    );
  }, [sessionId]);

  // A dock tab item opens its tab, and clicking the active tab's item
  // closes the panel (the tab stays selected for reopening).
  const toggleTab = (tab: PanelTab) => {
    if (panelOpen && !panelLeaving && panelTab === tab) {
      closePanel();
      return;
    }
    selectTab(tab);
  };

  // The inspector item toggles the panel itself, preserving its tab.
  const togglePanel = () => {
    if (panelOpen && !panelLeaving) {
      closePanel();
      return;
    }
    openPanel();
  };

  // Ctrl/Cmd+Shift+B shows/hides the right panel (Summary/New tab),
  // preserving the selected tab for reopening.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (chromeHidden) return;
      if (!matchesCommand(event, "toggle-right-panel")) return;
      event.preventDefault();
      if (panelOpen && !panelLeaving) closePanel();
      else openPanel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [panelOpen, panelLeaving, closePanel, openPanel, chromeHidden]);

  // Ctrl/Cmd+J is the chat <-> terminal focus switch (multiplexer style):
  // closed drawer opens and focuses the terminal; focus in the chat moves
  // into the terminal; focus in the terminal returns to the composer with
  // the drawer left open. Ctrl/Cmd+Shift+J closes the drawer. The
  // composer's `/terminal` slash command dispatches the same event.
  const terminalOpenRef = useRef(false);
  terminalOpenRef.current = terminalOpen;
  const chromeHiddenRef = useRef(false);
  chromeHiddenRef.current = chromeHidden;
  useEffect(() => {
    const focusComposer = () => {
      const textarea = document.querySelector<HTMLTextAreaElement>(
        "[data-chat-composer-body] textarea",
      );
      textarea?.focus();
    };
    const focusTerminal = () => {
      window.dispatchEvent(new Event("rally:focus-terminal"));
      // Fallback if the drawer has no live session handle yet.
      window.requestAnimationFrame(() => {
        const drawer = document.querySelector("[data-thread-terminal-drawer]");
        if (drawer && !drawer.contains(document.activeElement)) {
          drawer.querySelector<HTMLTextAreaElement>(".xterm-helper-textarea")?.focus();
        }
      });
    };
    const switchFocus = () => {
      if (!terminalOpenRef.current) {
        setTerminalOpen(true);
        window.requestAnimationFrame(focusTerminal);
        return;
      }
      const drawer = document.querySelector("[data-thread-terminal-drawer]");
      if (drawer?.contains(document.activeElement)) focusComposer();
      else focusTerminal();
    };
    const closeDrawer = () => {
      setTerminalOpen(false);
      focusComposer();
    };
    const onToggleEvent = (event: Event) => {
      // Off a chat route the drawer is hidden and its open state is
      // frozen for restore; a stray toggle must not flip it unseen.
      if (chromeHiddenRef.current) return;
      if ((event as CustomEvent<string>).detail === "close-drawer") closeDrawer();
      else switchFocus();
    };
    const onKey = (event: KeyboardEvent) => {
      if (chromeHiddenRef.current) return;
      const mod = event.ctrlKey !== event.metaKey;
      if (mod && event.shiftKey && !event.altKey && terminalOpenRef.current && event.key.toLowerCase() === "j") {
        event.preventDefault();
        closeDrawer();
        return;
      }
      if (!matchesCommand(event, "toggle-terminal")) return;
      event.preventDefault();
      switchFocus();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener(TOGGLE_TERMINAL_EVENT, onToggleEvent);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener(TOGGLE_TERMINAL_EVENT, onToggleEvent);
    };
  }, []);

  useEffect(() => () => window.clearTimeout(tipTimer.current), []);

  const showTip = (id: string | null, immediate = false) => {
    window.clearTimeout(tipTimer.current);
    if (!id) {
      setTip(null);
      return;
    }
    if (immediate) setTip(id);
    else tipTimer.current = window.setTimeout(() => setTip(id), 300);
  };

  const pointAt = (id: string | null) => {
    setTarget(id);
    const element = id ? itemRefs.current.get(id) : undefined;
    const dock = dockRef.current;
    if (element && dock) {
      const top = element.getBoundingClientRect().top - dock.getBoundingClientRect().top;
      setTipTop(top);
      setIndicatorTop(top + dock.scrollTop);
    }
  };
  // An explicit user browser request reveals the panel/agent tab without
  // moving focus; unrequested agent activity below only lights the dot.
  useEffect(() => {
    const onBrowserRequested = () => selectTab("browser");
    window.addEventListener("rally:browser-requested", onBrowserRequested);
    return () => window.removeEventListener("rally:browser-requested", onBrowserRequested);
  }, [selectTab]);
  // Agent browser activity only lights the dock dot; it never opens the
  // panel or switches the selected tab.
  useEffect(() => {
    const onAgent = (event: Event) => setAgentBrowserActive(Boolean((event as CustomEvent<boolean>).detail));
    window.addEventListener("rally:agent-browser-active", onAgent);
    return () => window.removeEventListener("rally:agent-browser-active", onAgent);
  }, []);

  // Dormant sweep for the terminal drawer: per terminal pane, so the
  // LRU cap (lib/dormant.ts) can hibernate the least recently used
  // xterms beyond the cap — including hidden tabs while the drawer is
  // open — and the idle threshold drops the rest once the drawer has
  // been closed long enough. The PTYs are server-owned and replay on
  // reattach (hooks/useTerminalSession.ts); ephemeral/exited/error
  // panes are warm but exempt there. The right panel sweeps its own
  // panes on the same tick/event.
  const terminalSweepStateRef = useRef({ terminalOpen, chromeHidden, session });
  terminalSweepStateRef.current = { terminalOpen, chromeHidden, session };
  const runTerminalSweep = useCallback(async (force: boolean) => {
    // Each tick, the shown tab is in use now: stamp its recency before
    // planning (once, up front — the revalidation rebuild below must
    // not refresh it, mirroring the pane sweep), so a long session in
    // one terminal tab ranks most-recently-used for the LRU cap. A
    // closed drawer (or hidden window, or a non-chat page hiding the
    // drawer) does not stamp: that tab's idle clock keeps running.
    const sweepState = terminalSweepStateRef.current;
    if (sweepState.terminalOpen && !sweepState.chromeHidden && !document.hidden) {
      stampActiveTerminalGroup();
    }
    // Live-state builder, re-invoked by planSweep after the approval
    // fetch so the hibernation below acts on revalidated state.
    const buildCandidates = (): DormantCandidate[] => {
      const state = terminalSweepStateRef.current;
      const drawerOpen = state.terminalOpen && !state.chromeHidden && !document.hidden;
      const drawer = document.querySelector("[data-thread-terminal-drawer]");
      const drawerFocused = Boolean(
        drawer?.contains(document.activeElement),
      );
      const audioPlaying = hostAudioPlaying();
      const busy = isTurnRunning(state.session?.time);
      return terminalWarmPanes().map((pane) => {
        const visible = drawerOpen && pane.activeGroup;
        return {
          id: pane.id,
          kind: "terminal" as const,
          lastActiveAt: pane.lastActiveAt,
          visible,
          // Focus can only be inside a shown pane; treat the whole
          // active tab as focused while the drawer owns the keyboard.
          focused: visible && drawerFocused,
          busy,
          pendingApproval: false,
          audioPlaying,
          exempt: !pane.hibernatable,
        };
      });
    };
    const freed = await planSweep(buildCandidates, force);
    if (freed.length === 0) {
      if (force) recordDormantSweep({ at: Date.now(), freed: [] });
      return;
    }
    const heapBeforeBytes = jsHeapBytes();
    const hibernated = hibernateTerminalPanes(freed);
    if (hibernated.length === 0) {
      if (force) recordDormantSweep({ at: Date.now(), freed: [] });
      return;
    }
    recordSweep(
      [
        hibernated.length === 1
          ? "terminal"
          : `terminal ×${hibernated.length}`,
      ],
      heapBeforeBytes,
    );
  }, []);
  useEffect(() => {
    const timer = window.setInterval(
      () => void runTerminalSweep(false),
      DORMANT_SWEEP_TICK_MS,
    );
    const onSweepNow = () => void runTerminalSweep(true);
    window.addEventListener(DORMANT_SWEEP_NOW_EVENT, onSweepNow);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener(DORMANT_SWEEP_NOW_EVENT, onSweepNow);
    };
  }, [runTerminalSweep]);

  const leave = () => {
    pointAt(null);
    showTip(null);
  };

  // Navigating off a chat route hides the dock without a pointer-leave;
  // drop the hover pill/tooltip so neither reappears stale on return.
  useEffect(() => {
    if (!chromeHidden) return;
    window.clearTimeout(tipTimer.current);
    setTip(null);
    setTarget(null);
  }, [chromeHidden]);

  const isActive = (id: string) => {
    if (id === "terminal") return terminalOpen;
    // Inspector reflects the panel being open, whichever tab it shows.
    if (id === "inspector") return panelOpen && !panelLeaving;
    const tab = DOCK_TABS[id];
    if (tab) return panelOpen && !panelLeaving && panelTab === tab;
    return false;
  };

  const labelOf = (item: DockItem) =>
    item.id === "terminal" && terminalOpen ? `Close ${item.label}` : item.label;

  const onDockKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    const at = target ? DOCK_IDS.indexOf(target) : 0;
    const step = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    const next =
      event.key === "Home"
        ? 0
        : event.key === "End"
          ? DOCK_IDS.length - 1
          : (at + step + DOCK_IDS.length) % DOCK_IDS.length;
    itemRefs.current.get(DOCK_IDS[next]!)?.focus();
  };

  const tipItem = tip ? DOCK_GROUPS.flat().find((item) => item.id === tip) : undefined;

  return (
    <>
      <div
        className={`fixed top-1/2 z-30 -translate-y-1/2 transition-[right] duration-150 ease-out motion-reduce:transition-none ${chromeHidden ? "hidden" : ""}`}
        style={{ right: panelOpen ? "var(--rally-panel-reserve, 10px)" : 10 }}
        onPointerLeave={leave}
        onBlur={(event) => {
          if (!dockRef.current?.contains(event.relatedTarget as Node | null)) leave();
        }}
      >
        {tipItem && (
          <div
            role="tooltip"
            className="pointer-events-none absolute right-full z-[2] mr-2.5 -translate-y-1/2 whitespace-nowrap rounded-lg border border-border bg-surface/90 px-2.5 py-1 text-xs text-foreground shadow-xl backdrop-blur-md"
            style={{ top: `${tipTop + 19}px` }}
          >
            {labelOf(tipItem)}
          </div>
        )}
      <div
        ref={dockRef}
        role="toolbar"
        aria-label="Workspace actions"
        aria-orientation="vertical"
        onKeyDown={onDockKeyDown}
        className="relative flex max-h-[calc(100dvh-1rem)] flex-col items-center overflow-y-auto rounded-xl border border-border/70 bg-surface/80 p-1 shadow-none backdrop-blur-md"
      >
        {/* One shared hover pill glides to the current item (muted over an active one). */}
        <span
          aria-hidden="true"
          className={`pointer-events-none absolute left-0 top-0 z-0 size-[38px] rounded-lg bg-raised transition-[translate,opacity,scale] duration-200 ease-out ${
            target && !isActive(target) ? "scale-100 opacity-100" : "scale-90 opacity-0"
          }`}
          style={{ translate: `0px ${indicatorTop}px` }}
        />
        {DOCK_GROUPS.map((group, groupIndex) => (
          <div key={groupIndex} className="flex flex-col items-center gap-0.5">
            {groupIndex > 0 && <div className="my-[5px] h-px w-[22px] bg-foreground/15" />}
            {group.map((item) => {
              const highlighted = isActive(item.id);
              const tab = DOCK_TABS[item.id];
              return (
                <button
                  key={item.id}
                  ref={(node) => {
                    if (node) itemRefs.current.set(item.id, node);
                    else itemRefs.current.delete(item.id);
                  }}
                  type="button"
                  aria-label={labelOf(item)}
                  aria-pressed={
                    item.id === "terminal" || item.id === "inspector" || tab
                      ? highlighted
                      : undefined
                  }
                  data-details-toggle={item.id === "inspector" ? "" : undefined}
                  data-team-toggle={item.id === "team" ? "" : undefined}
                  data-browser-toggle={item.id === "browser" ? "" : undefined}
                  data-files-toggle={item.id === "files" ? "" : undefined}
                  data-changes-toggle={item.id === "changes" ? "" : undefined}
                  data-github-toggle={item.id === "github" ? "" : undefined}
                  tabIndex={target === item.id || (target === null && item.id === "inspector") ? 0 : -1}
                  onPointerEnter={() => {
                    pointAt(item.id);
                    showTip(item.id);
                  }}
                  onFocus={() => {
                    pointAt(item.id);
                    showTip(item.id, true);
                  }}
                  onClick={() => {
                    if (item.id === "terminal") setTerminalOpen((value) => !value);
                    else if (item.id === "inspector") togglePanel();
                    else if (tab) toggleTab(tab);
                    else if (item.id === "agents") void navigate({ to: "/agents" });
                  }}
                  className="relative z-[1] grid size-[38px] shrink-0 place-items-center rounded-lg outline-none"
                >
                  <span
                    aria-hidden="true"
                    className={`absolute inset-0 rounded-lg border border-border bg-raised shadow-sm ${
                      highlighted ? "opacity-100" : "opacity-0"
                    }`}
                  />
                  <Icon
                    name={item.icon}
                    className={`relative z-[1] size-5 ${
                      highlighted
                        ? "text-accent"
                        : target === item.id
                          ? "text-foreground"
                          : "text-muted"
                    }`}
                  />
                  {item.id === "browser" && agentBrowserActive && (
                    <span aria-label="Agent browser active" title="Agent browser active in its own tab" className="absolute right-1 top-1 z-[2] size-2 rounded-full bg-accent" />
                  )}
                </button>
              );
            })}
          </div>
        ))}
      </div>
      </div>
      {panelMounted && (
        <RightPanel
          active={panelTab}
          hidden={!panelOpen || chromeHidden}
          agentBrowserActive={agentBrowserActive}
          session={session}
          leaving={panelLeaving}
          onSelect={selectTab}
          onClose={closePanel}
        />
      )}
      <TerminalDrawer open={terminalOpen && !chromeHidden} onClose={() => setTerminalOpen(false)} />
    </>
  );
}

/**
 * Mount this once near the app root, on every route, so the dock, right
 * panel and terminal drawer stay alive across navigation. `ActionDock`
 * hides all three itself on any non-chat route (lib/chatRoute.ts) —
 * including the standalone setup pages — without touching their
 * open/tab state, so returning to a chat restores them as left instead
 * of remounting them closed. Its PTY sessions are module singletons.
 */
export function PersistentActionDock() {
  return <ActionDock />;
}
