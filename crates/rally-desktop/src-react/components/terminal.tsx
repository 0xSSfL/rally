/**
 * Terminal drawer: xterm.js backed by rally's persistent PTY endpoints.
 *
 * The drawer layout (split panes + right-hand terminal tab strip, "Stacked" /
 * "Side by side" / "Single" group row, pane controls) is adapted from the
 * reference app's `ThreadTerminalDrawer` / `TerminalSplitPanes` /
 * `TerminalSidebarGroup`. The terminals themselves belong to the active session
 * and stay alive across reloads, so the drawer only has to name the session:
 * `hooks/useTerminalSession.ts` adopts its running terminals and
 * `lib/terminal.ts` owns the WebSocket.
 */
import { useEffect, useRef, type CSSProperties } from "react";

import { MAX_TERMINALS_PER_GROUP, useTerminalSession } from "../hooks/useTerminalSession";
import { useActiveSession } from "../lib/activeSession";
import { Icon, type IconName } from "./icons";

export interface TerminalDrawerProps {
  open: boolean;
  onClose: () => void;
  /** Optional starting directory (defaults to the server's working directory). */
  directory?: string;
}

const STATUS_LABEL = {
  idle: "Starting…",
  connecting: "Connecting…",
  connected: "Connected",
  error: "Error",
  closed: "Disconnected",
} as const;

const STATUS_DOT = {
  idle: "bg-warning",
  connecting: "bg-warning",
  connected: "bg-success",
  error: "bg-danger",
  closed: "bg-muted",
} as const;

function SmallButton({
  icon,
  label,
  disabled,
  onClick,
}: {
  icon: IconName;
  label: string;
  disabled?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      title={label}
      aria-label={label}
      aria-disabled={disabled}
      onClick={onClick}
      className="inline-grid h-full min-w-6 place-items-center px-1 text-foreground/90 outline-none hover:bg-accent/70 disabled:opacity-40"
    >
      <Icon name={icon} className="size-3" />
    </button>
  );
}

export function TerminalDrawer({ open, onClose, directory }: TerminalDrawerProps) {
  const activeSession = useActiveSession();
  // The terminals belong to the open session; `directory` stays as the fallback
  // for callers that open the drawer outside a thread.
  const terminal = useTerminalSession(
    open,
    activeSession?.id,
    activeSession?.location?.directory ?? directory,
  );
  const { state, terminalIds, activeTerminalId, splitDirection } = terminal;
  const tabs = state.tabs;
  const activeTab = tabs.find((tab) => tab.id === activeTerminalId);
  const status = activeTab?.status ?? "idle";

  // Typing `exit`/Ctrl+D ends the shell and the hook removes that tab. When it
  // was the last tab, the drawer closes with it instead of showing a dead pane.
  const hadTabs = useRef(false);
  useEffect(() => {
    if (tabs.length > 0) {
      hadTabs.current = true;
    } else if (hadTabs.current) {
      hadTabs.current = false;
      if (open) onClose();
    }
  }, [tabs.length, open, onClose]);

  const gridStyle: CSSProperties =
    splitDirection === "vertical"
      ? { gridTemplateRows: `repeat(${terminalIds.length}, minmax(0, 1fr))` }
      : { gridTemplateColumns: `repeat(${terminalIds.length}, minmax(0, 1fr))` };

  const groupLabel =
    terminalIds.length === 1
      ? "Single"
      : splitDirection === "vertical"
        ? "Stacked"
        : "Side by side";
  const groupIcon: IconName =
    terminalIds.length === 1 ? "terminal" : splitDirection === "vertical" ? "layers" : "panelLeft";

  return (
    <section
      aria-label="Terminal"
      aria-hidden={!open}
      data-thread-terminal-drawer=""
      data-terminal-owner="drawer"
      className={`fixed bottom-0 left-14 right-0 z-[35] h-[240px] max-h-[30vh] flex-col overflow-hidden border-t border-border bg-surface shadow-2xl min-[900px]:left-60 ${
        open ? "flex" : "hidden"
      }`}
    >
      <header className="flex h-9 shrink-0 items-center gap-2 border-b border-border px-3">
        <Icon name="terminal" className="size-3.5 shrink-0 text-muted" />
        <span className="text-sm font-medium text-foreground">Terminal</span>
        <span className="flex items-center gap-1.5 text-11 text-muted">
          <span className={`size-1.5 shrink-0 rounded-full ${STATUS_DOT[status]}`} />
          {STATUS_LABEL[status]}
        </span>
        {(status === "error" || status === "closed") && (
          <button
            type="button"
            onClick={() => terminal.reconnect()}
            className="rounded-md px-2 py-1 text-xs text-muted outline-none hover:bg-canvas hover:text-foreground"
          >
            Reconnect
          </button>
        )}
        {status !== "idle" && (
          <button
            type="button"
            onClick={terminal.dispose}
            title="Dispose the terminal session"
            className="rounded-md px-2 py-1 text-xs text-muted outline-none hover:bg-canvas hover:text-foreground"
          >
            Dispose session
          </button>
        )}
        <button
          type="button"
          onClick={onClose}
          className="ml-auto rounded-md px-2 py-1 text-xs text-muted outline-none hover:bg-canvas hover:text-foreground"
        >
          Close
        </button>
      </header>

      <div className="min-h-0 w-full flex-1 bg-black p-1.5">
        {terminalIds.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-3 text-center text-sm text-muted">
            <p>No terminal sessions for this thread yet.</p>
            <button
              type="button"
              onClick={terminal.newTerminal}
              className="rounded-md border border-border px-2.5 py-1 text-xs text-foreground hover:bg-raised"
            >
              New Terminal
            </button>
          </div>
        ) : (
          <div className={`flex h-full min-h-0 ${terminal.hasTerminalSidebar ? "gap-1.5" : ""}`}>
            {/* TerminalSplitPanes: equal grid rows when stacked, columns side by side. */}
            <div className="grid min-w-0 flex-1" style={gridStyle}>
              {tabs.map((tab) => (
                <div
                  key={tab.id}
                  onPointerDown={() => terminal.setActiveTerminal(tab.id)}
                  className={`relative min-h-0 min-w-0 ${
                    splitDirection === "vertical"
                      ? "border-t first:border-t-0"
                      : "border-l first:border-l-0"
                  } ${tab.id === activeTerminalId ? "border-border" : "border-border/70"}`}
                >
                  <div
                    ref={(node) => terminal.registerMount(tab.id, node)}
                    className="h-full w-full"
                  />
                  {(tab.status === "idle" || tab.status === "connecting") && (
                    <div className="pointer-events-none absolute inset-0 grid place-items-center bg-black/60 text-xs text-foreground">
                      Connecting to PTY…
                    </div>
                  )}
                  {tab.status === "error" && tab.errorMessage && (
                    <div className="pointer-events-none absolute inset-x-0 bottom-0 truncate bg-danger/15 px-2 py-1 text-11 text-danger">
                      {tab.errorMessage}
                    </div>
                  )}
                </div>
              ))}
            </div>

            {/* Right-hand tab strip: pane controls and the group / terminal rows. */}
            {terminal.hasTerminalSidebar && (
              <aside className="flex w-36 min-w-36 flex-col border border-border/70 bg-surface">
                <div className="flex h-[22px] items-stretch justify-end border-b border-border/70">
                  <SmallButton
                    icon="panelLeft"
                    label="Split side by side"
                    disabled={terminal.hasReachedSplitLimit}
                    onClick={() => terminal.splitTerminal("horizontal")}
                  />
                  <SmallButton
                    icon="layers"
                    label="Split stacked"
                    disabled={terminal.hasReachedSplitLimit}
                    onClick={() => terminal.splitTerminal("vertical")}
                  />
                  <SmallButton
                    icon="plus"
                    label="New Terminal"
                    disabled={terminal.hasReachedSplitLimit}
                    onClick={terminal.newTerminal}
                  />
                  <SmallButton
                    icon="x"
                    label={`Close ${activeTab?.label ?? "Terminal"}`}
                    onClick={() => terminal.closeTerminal(activeTerminalId)}
                  />
                </div>

                <div className="min-h-0 flex-1 overflow-y-auto px-1 py-1">
                  <div className="pb-0.5">
                    <button
                      type="button"
                      onClick={() => terminal.setActiveTerminal(activeTerminalId)}
                      className={`flex h-[22px] w-full items-center gap-1 rounded px-1.5 text-2xs outline-none ${
                        activeTab
                          ? "bg-accent/50 text-foreground"
                          : "text-muted hover:bg-accent/40 hover:text-foreground"
                      }`}
                    >
                      <Icon name={groupIcon} className="size-3 shrink-0" />
                      <span className="min-w-0 flex-1 truncate text-left">{groupLabel}</span>
                      <span className="text-3xs text-muted/70 tabular-nums">
                        {terminalIds.length}/{MAX_TERMINALS_PER_GROUP}
                      </span>
                    </button>

                    <div className="flex flex-col gap-0.5">
                      {tabs.map((tab) => {
                        const isActive = tab.id === activeTerminalId;
                        return (
                          <div
                            key={tab.id}
                            className={`group/tab flex h-6 w-full items-center gap-0.5 rounded-md pr-2 pl-1.5 text-xs ${
                              isActive
                                ? "bg-accent text-foreground"
                                : "text-muted hover:bg-accent/60 hover:text-foreground"
                            }`}
                          >
                            <button
                              type="button"
                              title={`Close ${tab.label}`}
                              aria-label={`Close ${tab.label}`}
                              onClick={() => terminal.closeTerminal(tab.id)}
                              className="grid size-4 shrink-0 place-items-center rounded outline-none hover:bg-black/20"
                            >
                              <Icon name="terminal" className="size-3 shrink-0" />
                            </button>
                            <button
                              type="button"
                              onClick={() => terminal.setActiveTerminal(tab.id)}
                              className="flex min-w-0 flex-1 items-center text-left"
                            >
                              <span className="truncate">{tab.label}</span>
                              <span
                                className={`ml-auto size-1.5 shrink-0 rounded-full ${STATUS_DOT[tab.status]}`}
                              />
                            </button>
                          </div>
                        );
                      })}
                    </div>
                  </div>
                </div>
              </aside>
            )}
          </div>
        )}
      </div>
    </section>
  );
}
