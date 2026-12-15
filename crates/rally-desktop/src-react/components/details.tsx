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

import type { SessionInfo } from "../lib/api";
import { formatChord, matches } from "../lib/keymap";
import { BrowserPane } from "./BrowserPane";
import { ChangesPane } from "./ChangesPane";
import { FilesPane } from "./FilesPane";
import { Icon, type IconName } from "./icons";
import { TeamBoard } from "./TeamBoard";
import { TerminalDrawer } from "./terminal";

function DetailAction({
  icon,
  label,
  onClick,
  hint,
}: {
  icon: IconName;
  label: string;
  onClick: () => void;
  hint?: string;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm text-foreground outline-none hover:bg-canvas"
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

type PanelTab = "details" | "browser" | "team" | "files" | "changes";

const PANEL_TABS: ReadonlyArray<{ id: PanelTab; label: string; icon: IconName }> = [
  { id: "details", label: "Details", icon: "info" },
  { id: "browser", label: "Browser", icon: "globe" },
  { id: "team", label: "Team", icon: "users" },
  { id: "files", label: "Files", icon: "folder" },
  { id: "changes", label: "Changes", icon: "branch" },
];

/** Dock card width (38px item in 2×6px padding) plus its 10px right offset. */
const DOCK_STRIP = 60;
const PANEL_STORAGE_KEY = "rally.right-panel-width";
const PANEL_MIN_WIDTH = 320;
const PANEL_DEFAULT_WIDTH = 560;
const PANEL_MAX_VW = 0.7;
const CONVERSATION_MIN_WIDTH = 240;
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
}: {
  session?: SessionInfo;
  onOpenFiles: () => void;
}) {
  const [status, setStatus] = useState("");
  const directory = session?.location?.directory ?? "No project";
  const project = directory.split("/").filter(Boolean).pop() ?? "No project";

  return (
    <div className="min-h-0 flex-1 space-y-3 overflow-y-auto p-3">
      <section className="rounded-lg border border-border bg-surface p-3">
        <div className="flex items-center gap-2">
          <span className="grid size-8 shrink-0 place-items-center rounded-lg bg-accent/20 text-accent">
            <Icon name="folder" className="size-4" />
          </span>
          <div className="min-w-0">
            <p className="truncate text-sm font-medium text-foreground">{project}</p>
            <p className="truncate text-3xs text-muted" title={directory}>
              {directory}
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
          <DetailAction
            icon="plus"
            label="Add project script"
            onClick={() => setStatus("New project script ready to edit.")}
          />
          <DetailAction
            icon="branch"
            label="Initialize Git"
            onClick={() => setStatus("Git initialization requested.")}
          />
        </div>
      </section>

      {session?.agent && (
        <section className="rounded-lg border border-border bg-surface p-3">
          <p className="text-11 font-medium text-muted">Agent</p>
          <p className="mt-1 text-sm text-foreground">{session.agent}</p>
          {session.model && <p className="mt-1 truncate text-3xs text-muted">{session.model.id}</p>}
        </section>
      )}

      {status && <p className="px-1 text-11 text-muted">{status}</p>}
    </div>
  );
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
  onSelect,
  onClose,
}: {
  active: PanelTab;
  session?: SessionInfo;
  /** Playing the close animation; the panel takes no input and unmounts after. */
  leaving?: boolean;
  onSelect: (tab: PanelTab) => void;
  onClose: () => void;
}) {
  const [viewport, setViewport] = useState(() => window.innerWidth);
  const [width, setWidth] = useState(() => storedPanelWidth(window.innerWidth));
  const [dragging, setDragging] = useState(false);
  const [addOpen, setAddOpen] = useState(false);
  const widthRef = useRef(width);
  widthRef.current = width;
  const drag = useRef<{ startX: number; startWidth: number } | null>(null);
  const panelRef = useRef<HTMLElement>(null);
  const addRef = useRef<HTMLDivElement>(null);
  const narrow = viewport < PANEL_NARROW_WIDTH;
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
    root.style.setProperty("--rally-panel-reserve", narrow ? "0px" : `${width + 16}px`);
    return () => root.style.setProperty("--rally-panel-reserve", "0px");
  }, [narrow, width]);

  // The `+` view menu closes on an outside click.
  useEffect(() => {
    if (!addOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (target instanceof Node && addRef.current?.contains(target)) return;
      setAddOpen(false);
    };
    window.addEventListener("pointerdown", onPointerDown);
    return () => window.removeEventListener("pointerdown", onPointerDown);
  }, [addOpen]);

  // Escape and an outside pointer-down dismiss the panel. Clicks on the dock's
  // own toggle buttons are exempt so those buttons can close it themselves.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      const target = event.target as HTMLElement | null;
      if (target?.closest("input, textarea, [contenteditable='true']")) return;
      onClose();
    };
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as HTMLElement | null;
      if (!target || panelRef.current?.contains(target)) return;
      if (
        target.closest(
          "[data-details-toggle], [data-team-toggle], [data-browser-toggle], [data-files-toggle], [data-changes-toggle]",
        )
      ) {
        return;
      }
      onClose();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("pointerdown", onPointerDown);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("pointerdown", onPointerDown);
    };
  }, [onClose]);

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
      ref={panelRef}
      aria-label="Right panel"
      aria-hidden={leaving || undefined}
      className={`fixed z-40 flex flex-col overflow-hidden border border-border bg-surface shadow-2xl ${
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
        className="flex h-10 shrink-0 items-center gap-1 border-b border-border px-2"
      >
        {PANEL_TABS.map((tab) => (
          <button
            key={tab.id}
            type="button"
            role="tab"
            aria-selected={active === tab.id}
            onClick={() => onSelect(tab.id)}
            className={`flex items-center gap-1.5 rounded-md border px-2 py-1 text-2xs outline-none transition-colors ${
              active === tab.id
                ? "border-border bg-raised font-medium text-foreground shadow-sm"
                : "border-transparent text-muted hover:text-foreground"
            }`}
          >
            <Icon name={tab.icon} className="size-3.5 shrink-0" />
            {tab.label}
          </button>
        ))}
        <div ref={addRef} className="relative ml-auto flex items-center gap-0.5">
          <button
            type="button"
            aria-label="Open a view"
            aria-haspopup="menu"
            aria-expanded={addOpen}
            onClick={() => setAddOpen((open) => !open)}
            className="grid size-6 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground"
          >
            <Icon name="plus" className="size-3.5" />
          </button>
          <button
            type="button"
            aria-label="Hide panel"
            title="Hide panel"
            onClick={onClose}
            className="grid size-6 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground"
          >
            <Icon name="panelLeft" className="size-3.5" />
          </button>
          {addOpen && (
            <div
              role="menu"
              className="absolute right-0 top-full z-20 mt-1 w-44 rounded-lg border border-border bg-raised p-1 shadow-xl"
            >
              {PANEL_TABS.map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    onSelect(tab.id);
                    setAddOpen(false);
                  }}
                  className={`flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs outline-none hover:bg-surface ${
                    active === tab.id ? "text-accent" : "text-foreground"
                  }`}
                >
                  <Icon name={tab.icon} className="size-3.5 shrink-0 opacity-70" />
                  {tab.label}
                  {active === tab.id && (
                    <Icon name="check" className="ml-auto size-3 shrink-0" />
                  )}
                </button>
              ))}
            </div>
          )}
        </div>
      </div>
      <div role="tabpanel" className="flex min-h-0 flex-1 flex-col">
        {active === "details" ? (
          <DetailsTab session={session} onOpenFiles={() => onSelect("files")} />
        ) : active === "browser" ? (
          <BrowserPane />
        ) : active === "team" ? (
          <TeamBoard />
        ) : active === "files" ? (
          <FilesPane />
        ) : (
          <ChangesPane directory={session?.location?.directory} />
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
    { id: "inspector", icon: "panelLeft", label: "Inspector" },
    { id: "terminal", icon: "terminal", label: "Terminal", hint: formatChord("mod+j") },
    { id: "team", icon: "users", label: "Team" },
    { id: "browser", icon: "globe", label: "Browser" },
    { id: "files", icon: "folder", label: "Files" },
    { id: "changes", icon: "branch", label: "Changes" },
    { id: "agents", icon: "bot", label: "Agents" },
  ],
  [{ id: "update", icon: "refresh", label: "Update" }],
];

const DOCK_IDS = DOCK_GROUPS.flat().map((item) => item.id);

/** Dock items that switch the unified right panel to their tab. */
const DOCK_TABS: Readonly<Record<string, PanelTab>> = {
  inspector: "details",
  team: "team",
  browser: "browser",
  files: "files",
  changes: "changes",
};

/** Dispatched by the composer's `/terminal` slash command (components/chat.tsx). */
const TOGGLE_TERMINAL_EVENT = "rally:toggle-terminal";

export function ActionDock() {
  const [selected, setSelected] = useState("");
  const [terminalOpen, setTerminalOpen] = useState(false);
  const [panel, setPanel] = useState<PanelTab | null>(null);
  // A closing panel keeps its card mounted for the out animation (and for the
  // reserve it holds) before it unmounts.
  const [panelLeaving, setPanelLeaving] = useState(false);
  const panelLeaveTimer = useRef<number | undefined>(undefined);
  const session = useSession();
  const [target, setTarget] = useState<string | null>(null);
  const [tip, setTip] = useState<string | null>(null);
  const [indicatorTop, setIndicatorTop] = useState(0);
  const dockRef = useRef<HTMLDivElement>(null);
  const itemRefs = useRef(new Map<string, HTMLButtonElement>());
  const tipTimer = useRef<number | undefined>(undefined);

  const closePanel = useCallback(() => {
    setPanelLeaving(true);
    window.clearTimeout(panelLeaveTimer.current);
    panelLeaveTimer.current = window.setTimeout(() => {
      setPanel(null);
      setPanelLeaving(false);
    }, 140);
  }, []);
  useEffect(() => () => window.clearTimeout(panelLeaveTimer.current), []);

  // A dock item opens its tab, and clicking the active tab's item closes it.
  const toggleTab = (tab: PanelTab) => {
    window.clearTimeout(panelLeaveTimer.current);
    if (panel === tab) {
      closePanel();
      return;
    }
    setPanelLeaving(false);
    setPanel(tab);
  };

  // The terminal drawer toggles from the global keybinding and from the
  // composer's `/terminal` slash command, which dispatches a window event.
  useEffect(() => {
    const toggle = () => setTerminalOpen((value) => !value);
    const onKey = (event: KeyboardEvent) => {
      if (!matches(event, "mod+j")) return;
      event.preventDefault();
      toggle();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener(TOGGLE_TERMINAL_EVENT, toggle);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener(TOGGLE_TERMINAL_EVENT, toggle);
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
    if (element) setIndicatorTop(element.offsetTop);
  };

  const leave = () => {
    pointAt(null);
    showTip(null);
  };

  const isActive = (id: string) => {
    if (id === "terminal") return terminalOpen;
    const tab = DOCK_TABS[id];
    if (tab) return panel === tab;
    return selected === id;
  };

  const labelOf = (item: DockItem) =>
    item.id === "terminal" && terminalOpen ? `Close ${item.label} (${item.hint})` : item.label;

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
        ref={dockRef}
        role="toolbar"
        aria-label="Workspace actions"
        aria-orientation="vertical"
        onPointerLeave={leave}
        onBlur={(event) => {
          if (!dockRef.current?.contains(event.relatedTarget as Node | null)) leave();
        }}
        onKeyDown={onDockKeyDown}
        style={{ right: panel ? "var(--rally-panel-reserve, 10px)" : 10 }}
        className="fixed top-1/2 z-30 flex -translate-y-1/2 flex-col items-center rounded-2xl border border-border bg-surface/90 p-1.5 shadow-xl backdrop-blur-md backdrop-saturate-150 transition-[right] duration-150 ease-out motion-reduce:transition-none"
      >
        {/* One shared hover pill glides to the current item (muted over an active one). */}
        <span
          aria-hidden="true"
          className={`pointer-events-none absolute left-0 top-0 z-0 size-[38px] rounded-lg bg-raised transition-[translate,opacity,scale] duration-200 ease-out ${
            target && !isActive(target) ? "scale-100 opacity-100" : "scale-90 opacity-0"
          }`}
          style={{ translate: `0px ${indicatorTop}px` }}
        />
        {tipItem && (
          <div
            role="tooltip"
            className="pointer-events-none absolute right-full z-[2] mr-2.5 -translate-y-1/2 whitespace-nowrap rounded-lg border border-border bg-surface/90 px-2.5 py-1 text-xs text-foreground shadow-xl backdrop-blur-md"
            style={{ top: `${indicatorTop + 19}px` }}
          >
            {labelOf(tipItem)}
          </div>
        )}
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
                    item.id === "terminal" || tab ? highlighted : undefined
                  }
                  data-details-toggle={item.id === "inspector" ? "" : undefined}
                  data-team-toggle={item.id === "team" ? "" : undefined}
                  data-browser-toggle={item.id === "browser" ? "" : undefined}
                  data-files-toggle={item.id === "files" ? "" : undefined}
                  data-changes-toggle={item.id === "changes" ? "" : undefined}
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
                    else if (tab) toggleTab(tab);
                    else setSelected(item.id);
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
                    className={`relative z-[1] size-4 ${
                      highlighted
                        ? "text-accent"
                        : target === item.id
                          ? "text-foreground"
                          : "text-muted"
                    }`}
                  />
                </button>
              );
            })}
          </div>
        ))}
      </div>
      {panel && (
        <RightPanel
          active={panel}
          session={session}
          leaving={panelLeaving}
          onSelect={(tab) => {
            window.clearTimeout(panelLeaveTimer.current);
            setPanelLeaving(false);
            setPanel(tab);
          }}
          onClose={closePanel}
        />
      )}
      <TerminalDrawer open={terminalOpen} onClose={() => setTerminalOpen(false)} />
    </>
  );
}

/**
 * Mount this once near the app root, unconditionally, so the dock and its
 * terminal drawer stay alive across every chat/thread view. `ActionDock` is
 * route-agnostic: it takes no location props and reads no route state, and its
 * PTY sessions are module singletons, so rendering it on standalone/setup
 * routes is safe. Replaces the old `{!standalone && <ActionDock />}` gate.
 */
export function PersistentActionDock() {
  return <ActionDock />;
}
