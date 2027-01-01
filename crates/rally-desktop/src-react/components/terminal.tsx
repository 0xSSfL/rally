/**
 * Terminal drawer: T3-style terminal tabs over rally's persistent PTYs.
 *
 * Each tab is an independent terminal (its own PTY, scrollback and size),
 * named by foreground process / cwd / shell, or a user rename. Tabs switch by
 * click, Ctrl+PageUp/Down or Alt+1..9, drag to reorder, double-click to
 * rename, and close only through the centered "Close terminal?" modal
 * (every close path, last terminal included; Cancel is the safe
 * default). Split / Stack adds another pane inside the active tab. Tabs persist across drawer
 * close/reopen and reload: `hooks/useTerminalSession.ts` adopts the session's
 * server terminals and restores the saved layout.
 */
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type PointerEvent as ReactPointerEvent,
} from "react";

import {
  MAX_TERMINAL_TABS,
  useTerminalSession,
  type TerminalGroupState,
  type TerminalPaneState,
} from "../hooks/useTerminalSession";
import { useActiveSession } from "../lib/activeSession";
import { getActiveProjectDirectorySnapshot } from "../lib/api";
import { buildTerminalChip, dispatchContextChip } from "../lib/contextChips";
import {
  describeTerminalClose,
  terminalCloseKeyAction,
  type TerminalCloseKind,
} from "../lib/terminalClose";
import {
  SIDEBAR_DEFAULT_WIDTH,
  SIDEBAR_TRANSITION_VAR,
  SIDEBAR_WIDTH_VAR,
} from "../lib/sidebarWidth";
import { Icon } from "./icons";

export interface TerminalDrawerProps {
  open: boolean;
  onClose: () => void;
  directory?: string;
}

const STATUS_LABEL = {
  idle: "Starting…",
  connecting: "Connecting…",
  connected: "Connected",
  error: "Error",
  closed: "Exited",
} as const;

const STATUS_DOT = {
  idle: "bg-accent",
  connecting: "bg-accent animate-pulse",
  connected: "bg-success",
  error: "bg-danger",
  closed: "bg-muted",
} as const;

const HEIGHT_KEY = "rally.terminal.height";
const MIN_HEIGHT = 140;

function storedHeight(): number {
  try {
    const value = Number(localStorage.getItem(HEIGHT_KEY));
    if (Number.isFinite(value) && value >= MIN_HEIGHT) return value;
  } catch {
    // fall through
  }
  return 300;
}

function groupStatus(
  group: TerminalGroupState,
  panes: TerminalPaneState[],
): keyof typeof STATUS_DOT {
  const own = group.paneIds
    .map((id) => panes.find((pane) => pane.id === id))
    .filter((pane): pane is TerminalPaneState => Boolean(pane));
  if (own.some((pane) => pane.status === "connected")) return "connected";
  if (own.some((pane) => pane.status === "connecting" || pane.status === "idle"))
    return "connecting";
  if (own.some((pane) => pane.status === "error")) return "error";
  return "closed";
}

function TerminalPane({
  pane,
  active,
  focused,
  index,
  paneCount,
  splitDirection,
  registerMount,
  onActivate,
  onRestart,
  onClosePane,
}: {
  pane: TerminalPaneState;
  active: boolean;
  /** Keyboard focus is inside this pane (the copy/typing target). */
  focused: boolean;
  index: number;
  paneCount: number;
  splitDirection: "horizontal" | "vertical";
  registerMount: (id: string, element: HTMLElement | null) => void;
  onActivate: (id: string) => void;
  onRestart: (id: string) => void;
  onClosePane: (id: string) => void;
}) {
  const mount = useCallback(
    (node: HTMLDivElement | null) => registerMount(pane.id, node),
    [pane.id, registerMount],
  );
  return (
    <div
      onPointerDown={() => onActivate(pane.id)}
      data-terminal-pane={pane.id}
      data-terminal-pane-active={active ? "true" : undefined}
      data-terminal-pane-focused={focused ? "true" : undefined}
      className={`relative flex min-h-0 min-w-0 flex-col ${
        splitDirection === "vertical" ? "border-t first:border-t-0" : "border-l first:border-l-0"
      } ${active ? "border-border" : "border-border/70"} ${active ? "" : "opacity-80"}`}
    >
      {/* Pane header strip (split only): identity lives in layout, never
          overlaid on the prompt/output the way a floating chip was. */}
      {paneCount > 1 && (
        <div
          aria-hidden="true"
          data-terminal-pane-chip=""
          className={`flex h-5 shrink-0 items-center gap-1.5 px-2 text-3xs font-medium ${
            focused ? "bg-accent/20 text-foreground" : "bg-white/[0.04] text-muted"
          }`}
        >
          <span className={focused ? "text-accent" : undefined}>{focused ? "●" : "○"}</span>
          pane {index + 1}/{paneCount}
        </div>
      )}
      <div ref={mount} className="min-h-0 w-full flex-1" />
      {/* Focus ring as an overlay: an inset shadow on the pane container
          paints under the xterm canvas and is invisible on three sides. */}
      {(focused || active) && (
        <div
          aria-hidden="true"
          data-terminal-pane-ring=""
          className={`pointer-events-none absolute inset-0 z-20 ${
            focused
              ? "shadow-[inset_0_0_0_2px_var(--color-accent,#346bf1)]"
              : "shadow-[inset_0_0_0_1px_rgba(255,255,255,0.18)]"
          }`}
        />
      )}
      {(pane.status === "idle" || pane.status === "connecting") && (
        <div className="pointer-events-none absolute inset-0 grid place-items-center bg-black/60 text-xs text-foreground">
          Connecting to PTY…
        </div>
      )}
      {pane.status === "closed" && (
        <div className="absolute inset-x-0 bottom-0 flex items-center gap-2 bg-black/70 px-2 py-1.5 text-11 text-muted">
          <span>Shell exited.</span>
          <button
            type="button"
            onClick={() => onRestart(pane.id)}
            className="rounded-md border border-border px-2 py-0.5 text-xs text-foreground hover:bg-raised"
          >
            Restart
          </button>
          <button
            type="button"
            onClick={() => onClosePane(pane.id)}
            className="rounded-md border border-border px-2 py-0.5 text-xs text-foreground hover:bg-raised"
          >
            Close
          </button>
        </div>
      )}
      {pane.status === "error" && (
        <div className="absolute inset-x-0 bottom-0 flex items-center gap-2 bg-danger/15 px-2 py-1.5 text-11 text-danger">
          <span className="min-w-0 truncate">{pane.errorMessage ?? "Terminal unavailable."}</span>
          <button
            type="button"
            onClick={() => onRestart(pane.id)}
            className="shrink-0 rounded-md border border-border px-2 py-0.5 text-xs text-foreground hover:bg-raised"
          >
            Reconnect
          </button>
          <button
            type="button"
            onClick={() => onClosePane(pane.id)}
            className="shrink-0 rounded-md border border-border px-2 py-0.5 text-xs text-foreground hover:bg-raised"
          >
            Close
          </button>
        </div>
      )}
    </div>
  );
}

export function TerminalDrawer({ open, onClose, directory }: TerminalDrawerProps) {
  const activeSession = useActiveSession();
  const terminal = useTerminalSession(
    open,
    activeSession?.id,
    // Selected project's folder when there is no session location yet, so
    // opening the terminal on a new thread lands in that project.
    activeSession?.location?.directory ??
      directory ??
      (activeSession ? undefined : getActiveProjectDirectorySnapshot()),
  );
  const { panes, groups, activeGroup, activePane, splitDirection } = terminal;
  const status = activePane?.status ?? "idle";
  const activePanes = (activeGroup?.paneIds ?? [])
    .map((id) => panes.find((pane) => pane.id === id))
    .filter((pane): pane is TerminalPaneState => Boolean(pane));

  const [attachNotice, setAttachNotice] = useState("");
  const [height, setHeight] = useState(storedHeight);
  const [menuOpen, setMenuOpen] = useState(false);
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  /**
   * Pending "Close terminal?" modal target. Only kind+id are stored: the
   * label and running/exited wording are derived live below, so a shell
   * that exits (or a tab that disappears) while the modal is open can
   * never leave stale text or a dead target behind.
   */
  const [confirmClose, setConfirmClose] = useState<{ kind: TerminalCloseKind; id: string } | null>(
    null,
  );
  const [dragId, setDragId] = useState<string | null>(null);
  /** Keyboard focus inside the drawer: the terminal is the copy/typing target. */
  const [drawerFocused, setDrawerFocused] = useState(false);
  /** Compact focus badge under 900px instead of hiding the focus state. */
  const [narrow, setNarrow] = useState(
    () => typeof window !== "undefined" && window.matchMedia("(max-width: 899px)").matches,
  );
  useEffect(() => {
    const query = window.matchMedia("(max-width: 899px)");
    const onChange = () => setNarrow(query.matches);
    onChange();
    query.addEventListener("change", onChange);
    return () => query.removeEventListener("change", onChange);
  }, []);
  const dragIdRef = useRef<string | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const pendingFocusRef = useRef(false);
  /** Mirror for the keyboard effect: modal open = drawer chords are inert. */
  const confirmCloseRef = useRef(confirmClose);
  confirmCloseRef.current = confirmClose;
  /** Element to refocus when the modal is cancelled (the close control). */
  const returnFocusRef = useRef<HTMLElement | null>(null);
  const cancelCloseButtonRef = useRef<HTMLButtonElement>(null);
  const confirmCloseButtonRef = useRef<HTMLButtonElement>(null);

  const attachOutput = async () => {
    const element = activePane?.session?.element;
    const selection = window.getSelection();
    const selected =
      selection && !selection.isCollapsed && element?.contains(selection.anchorNode)
        ? selection.toString()
        : "";
    let text = selected;
    let source: "selection" | "visible" | "clipboard" = "selection";
    if (!text.trim()) {
      source = "visible";
      const rows = element?.querySelector(".xterm-rows");
      text = rows
        ? Array.from(rows.children)
            .map((row) => row.textContent ?? "")
            .join("\n")
        : (element?.innerText ?? "");
    }
    if (!text.trim()) {
      try {
        text = await navigator.clipboard.readText();
        source = "clipboard";
      } catch {
        text = "";
      }
    }
    const chip = buildTerminalChip(text, source);
    if (!chip) {
      setAttachNotice("No terminal output to attach yet — run something first.");
      return;
    }
    dispatchContextChip(chip);
    setAttachNotice(`Output from “${activeGroup?.label ?? "terminal"}” attached to the composer.`);
  };

  // Publish drawer height so the chat column reserves space above it.
  useEffect(() => {
    document.documentElement.style.setProperty(
      "--rally-terminal-reserve",
      open ? `${height}px` : "0px",
    );
    return () => document.documentElement.style.setProperty("--rally-terminal-reserve", "0px");
  }, [open, height]);

  const clampHeight = useCallback(
    (value: number) => Math.min(Math.max(value, MIN_HEIGHT), Math.round(window.innerHeight * 0.75)),
    [],
  );
  const applyHeight = useCallback(
    (value: number) => {
      const next = clampHeight(value);
      setHeight(next);
      try {
        localStorage.setItem(HEIGHT_KEY, String(next));
      } catch {
        // not persisted
      }
    },
    [clampHeight],
  );
  const onResizePointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    event.preventDefault();
    const startY = event.clientY;
    const startHeight = height;
    const move = (e: PointerEvent) => applyHeight(startHeight + (startY - e.clientY));
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  // Focus the active pane on open / tab switch / connect.
  const activeSessionHandle = activePane?.session;
  useEffect(() => {
    if (!open || !activeSessionHandle || status !== "connected") return;
    const frame = window.requestAnimationFrame(() => {
      activeSessionHandle.fit();
      const active = document.activeElement;
      const drawer = document.querySelector("[data-thread-terminal-drawer]");
      // pendingFocusRef is explicit switch intent only (Ctrl+J /
      // rally:focus-terminal): the user asked for the terminal, so it
      // lands even from the composer once the pane connects.
      // Keyboard-created tabs/panes do not set it — they focus via the
      // mayFocus path, so moving to the composer while a pane connects
      // is never stolen back.
      const mayFocus =
        pendingFocusRef.current ||
        !active ||
        active === document.body ||
        active.classList?.contains("xterm-helper-textarea") ||
        Boolean(drawer?.contains(active));
      pendingFocusRef.current = false;
      if (mayFocus) activeSessionHandle.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [open, activeSessionHandle, status, activeGroup?.id, activePane?.id]);

  // Keyboard multiplexer: xterm intercepts the chords and re-dispatches them
  // (lib/terminal.ts); the window listener covers focus on the tab bar.
  // Every action is focus-scoped: it only fires while the drawer owns the
  // keyboard, so the same chords in the chat keep their chat meaning.
  useEffect(() => {
    if (!open) return;
    const runAction = (action: string | undefined) => {
      // The close-confirmation modal owns the keyboard while it is open:
      // no tab/pane chord (incl. another Ctrl+Shift+W) acts behind it.
      if (confirmCloseRef.current) return;
      if (action === "tab-next") terminal.cycleGroup(1);
      else if (action === "tab-prev") terminal.cycleGroup(-1);
      else if (action?.startsWith("tab-")) terminal.activateGroupIndex(Number(action.slice(4)) - 1);
      else if (action === "pane-next") terminal.cyclePane(1);
      else if (action === "pane-prev") terminal.cyclePane(-1);
      // No pendingFocus here: a created pane takes focus only while the
      // drawer still owns the keyboard (see the connect effect).
      else if (action === "new-tab") terminal.newTerminal();
      else if (action === "split-horizontal") terminal.splitTerminal("horizontal");
      else if (action === "split-vertical") terminal.splitTerminal("vertical");
      else if (action === "close-pane") requestClosePane();
    };
    const onActionEvent = (event: Event) => {
      runAction((event as CustomEvent<string>).detail);
    };
    const onFocusTerminal = () => {
      if (confirmCloseRef.current) return; // modal owns focus until answered
      // Explicit switch intent: focus now, or as soon as the pane connects.
      pendingFocusRef.current = true;
      activePane?.session?.fit();
      if (activePane?.session) {
        pendingFocusRef.current = false;
        activePane.session.focus();
      }
    };
    const onKey = (event: KeyboardEvent) => {
      if (renamingId || confirmCloseRef.current) return;
      const drawer = document.querySelector("[data-thread-terminal-drawer]");
      const inDrawer = Boolean(drawer?.contains(document.activeElement));
      if (!inDrawer) return;
      // Focus on the tab bar / buttons (xterm handles its own surface).
      const mod = event.ctrlKey !== event.metaKey;
      const key = event.key.toLowerCase();
      let action: string | undefined;
      if (event.ctrlKey && !event.altKey && !event.shiftKey && event.key === "PageDown") action = "tab-next";
      else if (event.ctrlKey && !event.altKey && !event.shiftKey && event.key === "PageUp") action = "tab-prev";
      else if (event.altKey && !event.ctrlKey && !event.metaKey && /^[1-9]$/.test(event.key))
        action = `tab-${event.key}`;
      else if (event.altKey && mod && !event.shiftKey && (event.key === "ArrowRight" || event.key === "ArrowDown"))
        action = "pane-next";
      else if (event.altKey && mod && !event.shiftKey && (event.key === "ArrowLeft" || event.key === "ArrowUp"))
        action = "pane-prev";
      else if (mod && event.shiftKey && !event.altKey && key === "t") action = "new-tab";
      else if (mod && event.shiftKey && !event.altKey && key === "d") action = "split-horizontal";
      else if (mod && event.shiftKey && !event.altKey && key === "e") action = "split-vertical";
      else if (mod && event.shiftKey && !event.altKey && key === "w") action = "close-pane";
      if (!action) return;
      event.preventDefault();
      runAction(action);
    };
    window.addEventListener("rally:terminal-action", onActionEvent);
    window.addEventListener("rally:focus-terminal", onFocusTerminal);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("rally:terminal-action", onActionEvent);
      window.removeEventListener("rally:focus-terminal", onFocusTerminal);
      window.removeEventListener("keydown", onKey);
    };
    // terminal controller identity changes per render; actions are stable module fns
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, renamingId, groups.length, activeGroup?.id, activePane?.id, activePane?.status]);

  useEffect(() => {
    if (!menuOpen) return;
    const onDown = (event: PointerEvent) => {
      if (!menuRef.current?.contains(event.target as Node)) setMenuOpen(false);
    };
    window.addEventListener("pointerdown", onDown);
    return () => window.removeEventListener("pointerdown", onDown);
  }, [menuOpen]);

  const focusComposer = useCallback(() => {
    window.requestAnimationFrame(() => {
      document
        .querySelector<HTMLTextAreaElement>("[data-chat-composer-body] textarea")
        ?.focus();
    });
  }, []);
  /** Header Close / last-tab close: drawer goes away, keyboard back to chat. */
  const closeDrawerAndFocus = useCallback(() => {
    onClose();
    focusComposer();
  }, [onClose, focusComposer]);
  // --- "Close terminal?" modal -------------------------------------------
  // Every GUI path that destroys a terminal routes through here: tab x,
  // tab menu "Close tab", "Kill pane", the exited/error pane Close
  // buttons and Ctrl/Cmd+Shift+W. Running, starting, exited, errored and
  // last terminals all ask; only the wording changes (lib/terminalClose).
  // Closing the *panel* (header Close, Ctrl+J) is not a terminal close --
  // terminals keep running -- so it never asks.
  const confirmTarget = (() => {
    if (!confirmClose) return null;
    const totalPanes = groups.reduce((sum, group) => sum + group.paneIds.length, 0);
    if (confirmClose.kind === "group") {
      const group = groups.find((entry) => entry.id === confirmClose.id);
      if (!group) return null;
      return {
        label: group.label,
        panes: group.paneIds
          .map((id) => panes.find((pane) => pane.id === id))
          .filter((pane): pane is TerminalPaneState => Boolean(pane)),
        otherTerminalsRemain: totalPanes > group.paneIds.length,
      };
    }
    const pane = panes.find((entry) => entry.id === confirmClose.id);
    if (!pane) return null;
    const group = groups.find((entry) => entry.paneIds.includes(pane.id));
    return {
      label: group?.label ?? pane.label,
      panes: [pane],
      otherTerminalsRemain: totalPanes > 1,
    };
  })();
  const confirmDescription = confirmClose && confirmTarget
    ? describeTerminalClose({
        kind: confirmClose.kind,
        label: confirmTarget.label,
        panes: confirmTarget.panes,
        otherTerminalsRemain: confirmTarget.otherTerminalsRemain,
      })
    : null;

  const requestClose = (kind: TerminalCloseKind, id: string) => {
    if (confirmCloseRef.current) return; // already asking; never retarget
    const active = document.activeElement;
    returnFocusRef.current =
      active instanceof HTMLElement && active !== document.body ? active : null;
    setMenuOpen(false);
    setConfirmClose({ kind, id });
  };
  const requestCloseGroup = (group: TerminalGroupState) => requestClose("group", group.id);
  const requestClosePaneById = (paneId: string) => requestClose("pane", paneId);
  const requestClosePane = () => {
    if (activePane) requestClosePaneById(activePane.id);
  };
  const cancelConfirmClose = () => {
    setConfirmClose(null);
    // Cancel keeps the terminal running untouched; focus goes back to
    // the control that asked (tab x, Kill pane, ...) when it still
    // exists, else into the active terminal.
    const restore = returnFocusRef.current;
    returnFocusRef.current = null;
    window.requestAnimationFrame(() => {
      if (restore?.isConnected) restore.focus();
      else activePane?.session?.focus();
    });
  };
  const doConfirmClose = () => {
    if (!confirmClose || !confirmTarget) {
      setConfirmClose(null);
      return;
    }
    const wasLast = !confirmTarget.otherTerminalsRemain;
    // Yes closes exactly the named tab/pane; closeGroup/closeTerminal
    // dispose its xterm + socket and delete its PTY (error panes are
    // removed here only, never killing another window's terminal).
    if (confirmClose.kind === "group") terminal.closeGroup(confirmClose.id);
    else terminal.closeTerminal(confirmClose.id);
    setConfirmClose(null);
    returnFocusRef.current = null;
    if (wasLast) {
      // Closing the last terminal closes the drawer cleanly -- never an
      // empty dead panel left behind.
      closeDrawerAndFocus();
      return;
    }
    window.requestAnimationFrame(() => {
      const drawer = document.querySelector("[data-thread-terminal-drawer]");
      const next =
        drawer?.querySelector<HTMLElement>(
          '[data-terminal-pane-active="true"] .xterm-helper-textarea',
        ) ?? drawer?.querySelector<HTMLElement>(".xterm-helper-textarea");
      if (next) next.focus();
      else document.querySelector<HTMLElement>("textarea:not(.xterm-helper-textarea)")?.focus();
    });
  };

  // Drawer closed under the modal (Ctrl+J, dock toggle) or the target
  // vanished (session switch): the question is moot, drop it silently.
  useEffect(() => {
    if (confirmClose && (!open || !confirmTarget)) setConfirmClose(null);
  }, [confirmClose, confirmTarget, open]);

  // Safe default: Cancel takes focus when the modal opens.
  useEffect(() => {
    if (confirmClose) cancelCloseButtonRef.current?.focus();
  }, [confirmClose]);

  // Modal keyboard, capture phase so app/terminal chords cannot steal
  // keys while it is open: Escape/backdrop cancel, Enter confirms only
  // from the focused Yes button, Tab traps between Cancel and Yes.
  // Plain Ctrl+W never reaches the shell from here, and while the modal
  // is closed none of this exists -- the terminal keeps every key
  // except the existing Ctrl/Cmd+Shift+W close chord.
  useEffect(() => {
    if (!confirmClose) return;
    const onKey = (event: KeyboardEvent) => {
      event.stopPropagation();
      const focused =
        document.activeElement === confirmCloseButtonRef.current
          ? "confirm"
          : document.activeElement === cancelCloseButtonRef.current
            ? "cancel"
            : null;
      const action = terminalCloseKeyAction(event, focused);
      if (!action) {
        // Swallow repeats and stray Space so neither scrolls the page
        // behind the modal nor leaks into the next focus target. Space
        // on a focused button stays native button activation.
        if (event.repeat || (event.key === " " && !focused)) event.preventDefault();
        return;
      }
      event.preventDefault();
      if (action === "cancel") cancelConfirmClose();
      else if (action === "confirm") doConfirmClose();
      else if (action === "focus-next")
        (focused === "cancel" ? confirmCloseButtonRef : cancelCloseButtonRef).current?.focus();
      else
        (focused === "confirm" ? cancelCloseButtonRef : confirmCloseButtonRef).current?.focus();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  });

  const startRename = (group: TerminalGroupState) => {
    setRenamingId(group.id);
    setRenameDraft(group.label);
    setMenuOpen(false);
  };
  const commitRename = () => {
    if (renamingId) terminal.renameGroup(renamingId, renameDraft);
    setRenamingId(null);
  };

  const gridStyle: CSSProperties =
    splitDirection === "vertical"
      ? { gridTemplateRows: `repeat(${Math.max(activePanes.length, 1)}, minmax(0, 1fr))` }
      : { gridTemplateColumns: `repeat(${Math.max(activePanes.length, 1)}, minmax(0, 1fr))` };

  const menuItem =
    "flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground outline-none hover:bg-canvas disabled:cursor-not-allowed disabled:opacity-40";

  return (
    <>
    <section
      aria-label="Terminal"
      aria-hidden={!open}
      data-thread-terminal-drawer=""
      data-terminal-owner="drawer"
      data-terminal-focused={drawerFocused ? "true" : undefined}
      onFocus={() => setDrawerFocused(true)}
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null))
          setDrawerFocused(false);
      }}
      // Dock flush against the sidebar's real width (published by
      // shell.tsx): resized, collapsed, or 70vw-capped. Hardcoding
      // 56px/240px from the 900px breakpoint left the drawer floating
      // over the sidebar or gapped from it whenever they differed.
      // The left transition matches the sidebar's collapse animation.
      style={{
        height,
        left: `var(${SIDEBAR_WIDTH_VAR}, ${SIDEBAR_DEFAULT_WIDTH}px)`,
        transitionDuration: `var(${SIDEBAR_TRANSITION_VAR}, var(--panel-animation-ms, 150ms))`,
      }}
      // pr-16 reserves the floating action dock's gutter (52px card + 10px
      // offset, details.tsx) so the right pane, its header and the header
      // buttons are never clipped underneath it.
      className={`fixed bottom-0 right-0 z-[35] flex-col overflow-hidden border-t border-border bg-surface pr-16 shadow-2xl transition-[left] motion-reduce:transition-none ${
        open ? "flex" : "hidden"
      }`}
    >
      <div
        role="separator"
        aria-label="Resize terminal"
        aria-orientation="horizontal"
        aria-valuenow={Math.round(height)}
        tabIndex={0}
        data-terminal-resize-handle=""
        onPointerDown={onResizePointerDown}
        onKeyDown={(event) => {
          if (event.key === "ArrowUp") applyHeight(height + 24);
          else if (event.key === "ArrowDown") applyHeight(height - 24);
          else return;
          event.preventDefault();
        }}
        className="absolute inset-x-0 top-0 z-10 h-1.5 cursor-row-resize outline-none hover:bg-accent/50 focus-visible:bg-accent/70"
      />

      {/* Tab bar */}
      <header className="flex h-9 shrink-0 items-stretch gap-1 border-b border-border px-2">
        <div className="flex min-w-0 items-stretch gap-1 overflow-x-auto" role="tablist" aria-label="Terminals">
          {groups.map((group, index) => {
            const isActive = group.id === activeGroup?.id;
            const dot = groupStatus(group, panes);
            return (
              <div
                key={group.id}
                data-terminal-tab=""
                data-label={group.label}
                data-active={isActive ? "true" : undefined}
                role="tab"
                aria-selected={isActive}
                draggable={renamingId !== group.id}
                onDragStart={(event) => {
                  dragIdRef.current = group.id;
                  setDragId(group.id);
                  event.dataTransfer.effectAllowed = "move";
                  event.dataTransfer.setData("text/plain", group.id);
                }}
                onDragOver={(event) => {
                  const dragged = dragIdRef.current;
                  if (!dragged || dragged === group.id) return;
                  event.preventDefault();
                  terminal.reorderGroup(dragged, index);
                }}
                onDragEnd={() => {
                  dragIdRef.current = null;
                  setDragId(null);
                }}
                onDrop={(event) => {
                  event.preventDefault();
                  dragIdRef.current = null;
                  setDragId(null);
                }}
                className={`group/tab my-1 flex min-w-0 max-w-52 shrink-0 items-center gap-1.5 rounded-md px-2 text-xs ${
                  isActive
                    ? "bg-canvas text-foreground shadow-sm"
                    : "text-muted hover:bg-canvas/60 hover:text-foreground"
                } ${dragId === group.id ? "opacity-50" : ""}`}
              >
                <span className={`size-1.5 shrink-0 rounded-full ${STATUS_DOT[dot]}`} title={STATUS_LABEL[dot]} />
                {renamingId === group.id ? (
                  <input
                    aria-label="Rename terminal tab"
                    autoFocus
                    value={renameDraft}
                    onChange={(event) => setRenameDraft(event.target.value)}
                    onBlur={commitRename}
                    onKeyDown={(event) => {
                      if (event.key === "Enter") commitRename();
                      else if (event.key === "Escape") setRenamingId(null);
                      event.stopPropagation();
                    }}
                    className="w-28 min-w-0 rounded border border-border bg-surface px-1 py-0.5 text-xs text-foreground outline-none"
                  />
                ) : (
                  <button
                    type="button"
                    title={`${group.label} — Alt+${index + 1} · double-click to rename · drag to reorder`}
                    onClick={() => terminal.setActiveGroup(group.id)}
                    onDoubleClick={() => startRename(group)}
                    className="min-w-0 truncate py-1 text-left outline-none"
                  >
                    {group.label}
                  </button>
                )}
                {group.paneIds.length > 1 && (
                  <span className="shrink-0 rounded bg-accent/30 px-1 text-3xs tabular-nums" title="Split panes in this tab">
                    {group.paneIds.length}
                  </span>
                )}
                <button
                  type="button"
                  aria-label={`Close tab ${group.label}`}
                  title={`Close tab ${group.label}`}
                  onClick={() => requestCloseGroup(group)}
                  className="grid size-4 shrink-0 place-items-center rounded outline-none hover:bg-black/20"
                >
                  <Icon name="x" className="size-3" />
                </button>
              </div>
            );
          })}

        </div>

        {/* New terminal (+) with menu — outside the scrolling tab strip so
            the dropdown is not clipped by its overflow. */}
        <div ref={menuRef} className="relative flex shrink-0 items-center">
            <button
              type="button"
              aria-label="New terminal tab"
              aria-haspopup="menu"
              aria-expanded={menuOpen}
              title={`New terminal tab (${groups.length}/${MAX_TERMINAL_TABS})`}
              disabled={terminal.hasReachedTabLimit}
              onClick={() => setMenuOpen((value) => !value)}
              className="grid size-6 place-items-center rounded-md text-muted outline-none hover:bg-canvas hover:text-foreground disabled:cursor-not-allowed disabled:opacity-40"
            >
              <Icon name="plus" className="size-3.5" />
            </button>
            {menuOpen && (
              <div
                role="menu"
                aria-label="Terminal actions"
                className="absolute left-0 top-full z-30 mt-1 w-52 rounded-lg border border-border bg-surface py-1 shadow-2xl"
              >
                <button
                  type="button"
                  role="menuitem"
                  className={menuItem}
                  disabled={terminal.hasReachedTabLimit}
                  onClick={() => {
                    setMenuOpen(false);
                    terminal.newTerminal();
                  }}
                >
New terminal <span className="ml-auto text-muted">Ctrl+Shift+T</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className={menuItem}
                  disabled={terminal.hasReachedSplitLimit}
                  onClick={() => {
                    setMenuOpen(false);
                    terminal.splitTerminal("horizontal");
                  }}
                >
Split side by side <span className="ml-auto text-muted">Ctrl+Shift+D</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className={menuItem}
                  disabled={terminal.hasReachedSplitLimit}
                  onClick={() => {
                    setMenuOpen(false);
                    terminal.splitTerminal("vertical");
                  }}
                >
                  Split stacked <span className="ml-auto text-muted">Ctrl+Shift+E</span>
                </button>
                <div className="my-1 border-t border-border" />
                <button
                  type="button"
                  role="menuitem"
                  className={menuItem}
                  disabled={!activeGroup}
                  onClick={() => activeGroup && startRename(activeGroup)}
                >
                  Rename tab
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className={menuItem}
                  disabled={!activeGroup}
                  onClick={() => {
                    setMenuOpen(false);
                    if (activeGroup) requestCloseGroup(activeGroup);
                  }}
                >
                  Close tab
                </button>
              </div>
            )}
        </div>

        <div className="min-w-2 flex-1" />
        <span
          role="status"
          data-terminal-focus-badge=""
          className={`flex shrink-0 items-center gap-1.5 rounded-full px-2 py-0.5 text-11 font-medium ${
            drawerFocused ? "bg-accent/20 text-foreground" : "bg-canvas text-muted"
          }`}
          title="Keyboard focus decides typing and copy: terminal selection in the terminal, chat selection in the chat. Ctrl+J switches."
        >
          <span className={`size-1.5 shrink-0 rounded-full ${drawerFocused ? "bg-accent" : "bg-muted"}`} />
          {narrow
            ? drawerFocused
              ? "Terminal"
              : "Chat"
            : drawerFocused
              ? "Terminal focused · Ctrl+J → chat"
              : "Chat focused · Ctrl+J → terminal"}
        </span>
        <div className="flex shrink-0 items-center gap-1">
          <span className="hidden items-center gap-1.5 text-11 text-muted min-[1100px]:flex">
            <span className={`size-1.5 shrink-0 rounded-full ${STATUS_DOT[status]}`} />
            {STATUS_LABEL[status]}
            {activePane?.cwd ? <span className="max-w-44 truncate" title={activePane.cwd}>{activePane.cwd}</span> : null}
          </span>
          {(status === "error" || status === "closed") && (
            <button
              type="button"
              onClick={() => terminal.reconnect()}
              className="rounded-md px-2 py-1 text-xs text-muted outline-none hover:bg-canvas hover:text-foreground"
            >
              {status === "closed" ? "Restart" : "Reconnect"}
            </button>
          )}
          <button
            type="button"
            aria-label="Attach terminal output to composer"
            title="Attach the active tab's selected/visible output to the composer"
            onClick={() => void attachOutput()}
            className="rounded-md px-2 py-1 text-xs text-muted outline-none hover:bg-canvas hover:text-foreground"
          >
            Attach output
          </button>
          {activePanes.length > 1 && (
            <button
              type="button"
              aria-label="Close active pane"
              title="Close active pane (kill only this PTY)"
              onClick={requestClosePane}
              className="rounded-md px-2 py-1 text-xs text-muted outline-none hover:bg-canvas hover:text-foreground"
            >
              Kill pane
            </button>
          )}
          <button
            type="button"
            onClick={closeDrawerAndFocus}
            title="Close panel (terminals keep running)"
            className="rounded-md px-2 py-1 text-xs text-muted outline-none hover:bg-canvas hover:text-foreground"
          >
            Close
          </button>
        </div>
      </header>

      {attachNotice && (
        <div role="status" className="shrink-0 truncate border-b border-border px-3 py-1 text-11 text-muted">
          {attachNotice}
        </div>
      )}

      <div className="min-h-0 w-full flex-1 bg-black p-1.5">
        {groups.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-3 text-center text-sm text-muted">
            <p>No terminals for this session yet.</p>
            <button
              type="button"
              onClick={terminal.newTerminal}
              className="rounded-md border border-border px-2.5 py-1 text-xs text-foreground hover:bg-raised"
            >
              New Terminal
            </button>
          </div>
        ) : (
          <div className="grid h-full min-h-0" style={gridStyle}>
            {activePanes.map((pane, index) => (
              <TerminalPane
                key={pane.id}
                pane={pane}
                index={index}
                paneCount={activePanes.length}
                focused={drawerFocused && pane.id === activeGroup?.activePaneId}
                active={pane.id === activeGroup?.activePaneId}
                splitDirection={splitDirection}
                registerMount={terminal.registerMount}
                onActivate={(id) => {
                  terminal.setActiveTerminal(id);
                  panes.find((entry) => entry.id === id)?.session?.focus();
                }}
                onRestart={(id) => terminal.reconnect(id)}
                onClosePane={requestClosePaneById}
              />
            ))}
          </div>
        )}
      </div>
    </section>

    {/* "Close terminal?" -- centered modal over a dim backdrop, floating
        in the middle of the screen (not a strip inside the drawer).
        Cancel is focused on open and is the safe default; Escape and a
        backdrop click cancel, Yes closes exactly the named terminal. */}
    {open && confirmClose && confirmDescription && (
      <div className="fixed inset-0 z-50" data-terminal-close-modal="">
        <div
          aria-hidden="true"
          className="absolute inset-0 bg-black/60 backdrop-blur-sm"
          onMouseDown={(event) => {
            if (event.target === event.currentTarget) cancelConfirmClose();
          }}
        />
        <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-4">
          <div
            role="alertdialog"
            aria-modal="true"
            aria-labelledby="terminal-close-title"
            aria-describedby="terminal-close-body"
            className="pointer-events-auto w-full max-w-sm rounded-2xl border border-border bg-canvas p-5 shadow-2xl"
          >
            <h2 id="terminal-close-title" className="text-base font-semibold text-foreground">
              {confirmDescription.title}
            </h2>
            <p id="terminal-close-body" className="mt-1.5 text-sm leading-relaxed text-muted">
              {confirmDescription.body}
            </p>
            <div className="mt-5 flex justify-end gap-2">
              <button
                type="button"
                ref={cancelCloseButtonRef}
                autoFocus
                onClick={cancelConfirmClose}
                className="rounded-md border border-border px-3.5 py-1.5 text-sm text-foreground outline-none hover:bg-raised focus-visible:ring-1 focus-visible:ring-primary"
              >
                Cancel
              </button>
              <button
                type="button"
                ref={confirmCloseButtonRef}
                onClick={doConfirmClose}
                className="rounded-md bg-danger-fill px-3.5 py-1.5 text-sm font-medium text-onaccent outline-none hover:opacity-90 focus-visible:ring-1 focus-visible:ring-primary"
              >
                Yes
              </button>
            </div>
          </div>
        </div>
      </div>
    )}
    </>
  );
}
