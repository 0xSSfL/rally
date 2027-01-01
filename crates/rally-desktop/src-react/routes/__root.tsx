import { createRootRoute, Outlet, useLocation, useNavigate } from "@tanstack/react-router";
import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";

import { Notifications, showLocalToast } from "../components/Notifications";
import { ServiceVersionBanner } from "../components/ServiceVersionBanner";
import { UpdateFlowPopup } from "../components/UpdateFlowPopup";
import { UpdatePopup } from "../components/UpdatePopup";
import { WorkspaceTrustGate } from "../components/WorkspaceTrustModal";
import { StartupGate, startupComplete } from "../components/StartupGate";
import { CommandPalette, Sidebar, Topbar } from "../components/shell";
import { RallyLogo } from "../components/icons";
import { SessionBridge } from "../lib/activeSession";
import { isChatRoute } from "../lib/chatRoute";
import {
  isSettingsPath,
  readSettingsReturn,
  rememberSettingsReturn,
  threadIdFromPath,
} from "../lib/settingsReturn";
import {
  isAbsolutePath,
  listProjects,
  projectPathKey,
  listSessions,
  PROJECTS_CHANGED_EVENT,
  retryConnection,
  type ProjectInfo,
  type SessionInfo,
} from "../lib/api";
import { connectionBannerMessage } from "../lib/connection";
import { initFontSize, resetFontSize, stepFontSize } from "../lib/fontSize";
import { useConnection, useLiveRefresh } from "../lib/hooks";
import { matches, matchesCommand } from "../lib/keymap";
import { getPrefs, initPrefs, setPref } from "../lib/prefs";
import { initAppearance } from "../lib/appearance";
import { initTheme } from "../lib/theme";
import { initImportedTheme } from "../lib/themeImport";
import {
  addTile,
  cycleTileFocus,
  loadTileLayout,
  maxTilesForWidth,
  OPEN_THREAD_TILE_EVENT,
  openTileSessionId,
  pruneLayout,
  removeTile,
  saveTileLayout,
  tileGrid,
  visibleTiles,
  widthForTiles,
  type TileLayout,
} from "../lib/threadTiles";

// The details panel + dock pull in the terminal (xterm), browser, files,
// changes and team panes. Lazy-loading them keeps that weight out of the
// main chunk; both still mount on first render (just from their own chunk),
// so the dock, its Ctrl/Cmd+J terminal toggle and the panel open as before.
const DetailsPanel = lazy(() =>
  import("../components/details").then((module) => ({ default: module.DetailsPanel })),
);
const ThreadTile = lazy(() =>
  import("../components/ThreadTile").then((module) => ({ default: module.ThreadTile })),
);
// The thread Settings was opened from, kept mounted inert under the
// Settings modal (see the render below). Same chunk as the thread
// route, so this adds no weight when Settings opens from elsewhere.
const ThreadPageView = lazy(() =>
  import("../pages/ThreadPage").then((module) => ({ default: module.ThreadPageView })),
);
const PersistentActionDock = lazy(() =>
  import("../components/details").then((module) => ({
    default: module.PersistentActionDock,
  })),
);

export const Route = createRootRoute({
  component: RootLayout,
});

/** Routes that own their own header and do not show the thread sidebar. */
const STANDALONE = new Set([
  "/welcome",
  "/connect",
  "/pair",
  "/guest",
  "/connect-agent",
  "/approve-agent",
]);

const CRUMBS: Record<string, string> = {
  "/": "Conversation",
  "/usage": "Usage",
  "/issues": "Working tree",
  "/pull-requests": "Branches & threads",
  "/agents": "Agents",
  "/mcp": "MCP",
  "/projects": "Projects",
  "/about": "About",
};

function breadcrumbFor(pathname: string): string {
  if (CRUMBS[pathname]) return CRUMBS[pathname] ?? "rally";
  if (pathname.startsWith("/thread/")) return `Threads / ${pathname.slice(8, 16)}`;
  if (pathname.startsWith("/settings")) return `Settings / ${pathname.split("/")[2] ?? "general"}`;
  return "rally";
}

/**
 * Persistent "server unreachable" banner (audit W1). Without it, a dead
 * `rally serve` rendered as empty projects/threads. It is not dismissible —
 * it clears itself when a request (or the Retry probe) reaches the server
 * again — and it never shows for a merely empty result or an HTTP error,
 * only for a transport failure.
 */
function ConnectionBanner({ onRecovered }: { onRecovered: () => void }) {
  const connection = useConnection();
  const [retrying, setRetrying] = useState(false);
  const message = connectionBannerMessage(connection);
  if (message === null) return null;

  const retry = () => {
    if (retrying) return;
    setRetrying(true);
    void retryConnection()
      .then((reachable) => {
        if (reachable) onRecovered();
      })
      .finally(() => setRetrying(false));
  };

  return (
    <div
      role="alert"
      className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1 border-b border-danger/40 bg-danger/10 px-4 py-2 text-sm text-foreground"
    >
      <span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-danger" />
      <span className="min-w-0 flex-1">
        {message}
        {connection.lastError && (
          <span className="block truncate text-xs text-muted" title={connection.lastError}>
            {connection.lastError.replace(/^Cannot reach rally server: (TypeError: )?/, "")}
          </span>
        )}
      </span>
      <button
        type="button"
        onClick={retry}
        disabled={retrying}
        className="shrink-0 rounded-md border border-danger/40 bg-surface px-3 py-1 text-sm text-foreground hover:bg-raised disabled:cursor-wait disabled:opacity-60"
      >
        {retrying ? "Retrying…" : "Retry"}
      </button>
    </div>
  );
}

function RootLayout() {
  const navigate = useNavigate();
  const pathname = useLocation({ select: (location) => location.pathname });
  const [sessions, setSessions] = useState<SessionInfo[]>([]);
  const [projects, setProjects] = useState<ProjectInfo[]>([]);
  const [loading, setLoading] = useState(true);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [showGate, setShowGate] = useState(() => !startupComplete());
  const [collapsed, setCollapsed] = useState(
    () => window.innerWidth < 900 || !getPrefs().showSidebar,
  );
  const generation = useRef(0);
  // Tiled threads: extra threads beside the route (primary) thread.
  // Persisted layout; the width cap is applied at render (visibleTiles),
  // so shrinking the window hides tiles instead of destroying the layout.
  const [tileLayout, setTileLayout] = useState<TileLayout>(() => loadTileLayout());
  const [windowWidth, setWindowWidth] = useState(() => window.innerWidth);

  const refresh = useCallback(() => {
    const id = ++generation.current;
    // allSettled: listProjects throws on failure (error ≠ empty), and a
    // failed refresh must keep the projects already on screen instead of
    // wiping the sidebar or leaving it loading forever. The connection
    // store/banner carries the failure.
    void Promise.allSettled([listSessions(), listProjects()]).then(([sessionsResult, projectsResult]) => {
      if (id !== generation.current) return;
      if (sessionsResult.status === "fulfilled") setSessions(sessionsResult.value);
      if (projectsResult.status === "fulfilled") setProjects(projectsResult.value);
      setLoading(false);
    });
  }, []);

  // Adding/opening/removing a project announces this; the sidebar and
  // palette read server projects from here, so refresh them immediately
  // instead of waiting for the next navigation.
  useEffect(() => {
    const handler = () => refresh();
    window.addEventListener(PROJECTS_CHANGED_EVENT, handler);
    return () => window.removeEventListener(PROJECTS_CHANGED_EVENT, handler);
  }, [refresh]);

  useEffect(() => {
    initPrefs();
    initTheme();
    // Appearance (family pairing, accent, sliders, custom CSS) paints
    // both mode blocks; a user-imported VS Code theme then paints over
    // it inline, and clearing the import returns to the family.
    initAppearance();
    initImportedTheme();
    initFontSize();
  }, []);

  useEffect(() => {
    refresh();
  }, [refresh, pathname]);

  // Remember where Settings should return to. Recorded here, on every
  // route change, so every Settings entry point (Ctrl/Cmd+comma,
  // sidebar, command palette, toasts, deep links) is covered without
  // each caller having to pass its origin along. Settings paths are
  // ignored inside, so moving between sections keeps the origin.
  useEffect(() => {
    rememberSettingsReturn(pathname);
  }, [pathname]);

  // Sidebar truth without navigation: a turn starting/finishing, a thread
  // created/renamed/deleted or a project appearing must update Recent's
  // running dot/count and the project list live. Filtered to lifecycle
  // events so text/tool deltas do not refetch the whole sidebar.
  useLiveRefresh(refresh, true, {
    filter: (event) =>
      event.type === "session.created" ||
      event.type === "session.deleted" ||
      event.type === "session.moved" ||
      event.type === "session.renamed" ||
      event.type === "session.idle" ||
      event.type === "project.updated" ||
      event.type.startsWith("session.execution."),
  });

  useEffect(() => {
    const query = window.matchMedia("(max-width: 899px)");
    const onChange = () => setCollapsed(query.matches);
    query.addEventListener("change", onChange);
    return () => query.removeEventListener("change", onChange);
  }, []);

  useEffect(() => {
    const onResize = () => setWindowWidth(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  useEffect(() => {
    saveTileLayout(tileLayout);
  }, [tileLayout]);

  // Keyboard zoom mirrors the Settings → Appearance zoom control. These
  // modifier combos are safe globally (they don't interfere with typing), and
  // preventing the default stops the webview from applying its own page zoom.
  // The chords themselves live in lib/keymap.ts.
  useEffect(() => {
    const onZoomKey = (event: KeyboardEvent) => {
      if (matchesCommand(event, "zoom-in") || matchesCommand(event, "zoom-in-equal")) {
        event.preventDefault();
        stepFontSize(1);
      } else if (matchesCommand(event, "zoom-out")) {
        event.preventDefault();
        stepFontSize(-1);
      } else if (matchesCommand(event, "zoom-reset")) {
        event.preventDefault();
        resetFontSize();
      }
    };
    window.addEventListener("keydown", onZoomKey);
    return () => window.removeEventListener("keydown", onZoomKey);
  }, []);

  const standalone = STANDALONE.has(pathname);
  const chatRoute = isChatRoute(pathname);
  const activeId = pathname.startsWith("/thread/") ? pathname.slice(8) : undefined;
  // Settings opened from a thread: that thread stays mounted inert
  // under the modal (rendered below), so the blurred backdrop shows
  // the thread the user was reading — at its remembered scroll
  // position — and closing Settings returns to it with no home flash.
  // The remembered origin was written when the thread route was
  // active, so it is already stored by the time Settings renders.
  const settingsThreadId = isSettingsPath(pathname)
    ? threadIdFromPath(readSettingsReturn())
    : null;
  const activeSession = sessions.find((session) => session.id === activeId);
  const openPalette = useCallback(() => setPaletteOpen(true), []);
  const closePalette = useCallback(() => setPaletteOpen(false), []);
  const toggleSidebar = useCallback(
    () =>
      setCollapsed((value) => {
        // Persist the choice so Settings > Show sidebar round-trips.
        setPref("showSidebar", value);
        return !value;
      }),
    [],
  );
  const continueToWorkspace = useCallback(() => setShowGate(false), []);

  // Global shortcuts, matched against the same chords Settings › Keybindings
  // lists. Ctrl/Cmd+J (terminal toggle) is owned by the details panel and the
  // dock, so it is deliberately not handled or prevented here.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (matchesCommand(event, "command-palette")) {
        event.preventDefault();
        openPalette();
      } else if (matchesCommand(event, "toggle-sidebar")) {
        event.preventDefault();
        toggleSidebar();
      } else if (matchesCommand(event, "open-settings")) {
        event.preventDefault();
        void navigate({ to: "/settings" });
      } else if (matchesCommand(event, "open-usage")) {
        event.preventDefault();
        void navigate({ to: "/usage" });
      } else if (matches(event, "escape")) {
        closePalette();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [openPalette, closePalette, toggleSidebar, navigate]);

  // --- Tiled threads -------------------------------------------------------
  const tilesVisible = activeId ? visibleTiles(tileLayout, windowWidth) : { visible: [], hidden: 0 };
  const tiling = Boolean(activeId) && tilesVisible.visible.length > 0;

  // The primary thread never duplicates as a tile (e.g. after navigating
  // straight to a tiled thread from the sidebar).
  useEffect(() => {
    setTileLayout((layout) => pruneLayout(layout, activeId));
  }, [activeId]);

  const focusTileDom = useCallback((sessionId: string) => {
    requestAnimationFrame(() => {
      const cell = document.querySelector(`[data-tile-id="${CSS.escape(sessionId)}"]`);
      const field = cell?.querySelector<HTMLElement>("textarea, input");
      (field ?? (cell as HTMLElement | null))?.focus?.();
    });
  }, []);

  // Sidebar / command palette ask for a tile via a window event (minimal
  // hooks there; layout state stays here).
  useEffect(() => {
    const onOpenTile = (event: Event) => {
      const sessionId = openTileSessionId(event);
      if (!sessionId) return;
      if (!activeId) {
        // No main thread to tile beside: open it as the main thread.
        void navigate({ to: "/thread/$id", params: { id: sessionId } });
        return;
      }
      const result = addTile(tileLayout, sessionId, activeId, window.innerWidth);
      if (!result.ok && result.reason === "cap") {
        showLocalToast({ title: "No room for another tile", body: result.message });
      }
      if (result.ok || result.reason === "primary") focusTileDom(sessionId);
      setTileLayout(result.layout);
    };
    window.addEventListener(OPEN_THREAD_TILE_EVENT, onOpenTile);
    return () => window.removeEventListener(OPEN_THREAD_TILE_EVENT, onOpenTile);
  }, [activeId, navigate, focusTileDom, tileLayout]);

  // Tile keyboard focus/close (remappable; `when: tiles`).
  useEffect(() => {
    if (!activeId || tilesVisible.visible.length === 0) return;
    const onTileKey = (event: KeyboardEvent) => {
      // Focus determines the chord: inside the terminal drawer,
      // Ctrl+Shift+W closes a terminal pane, never a tile.
      const drawer = document.querySelector("[data-thread-terminal-drawer]");
      if (drawer?.contains(document.activeElement)) return;
      const direction = matchesCommand(event, "tile-focus-next")
        ? 1
        : matchesCommand(event, "tile-focus-previous")
          ? -1
          : 0;
      if (direction !== 0) {
        event.preventDefault();
        const next = cycleTileFocus(tileLayout, activeId, window.innerWidth, direction as 1 | -1);
        if (next.focused) focusTileDom(next.focused);
        setTileLayout(next);
      } else if (matchesCommand(event, "tile-close-focused")) {
        event.preventDefault();
        const focused = tileLayout.focused;
        if (!focused || focused === activeId) {
          showLocalToast({
            title: "Main thread stays open",
            body: "Focus a tile first, then close it. The main thread is the route.",
          });
          return;
        }
        focusTileDom(activeId);
        setTileLayout({ ...removeTile(tileLayout, focused), focused: activeId });
      }
    };
    window.addEventListener("keydown", onTileKey);
    return () => window.removeEventListener("keydown", onTileKey);
  }, [activeId, tilesVisible.visible.length, focusTileDom, tileLayout]);

  const promoteTile = useCallback(
    (sessionId: string) => {
      if (!activeId || sessionId === activeId) return;
      // Swap: the promoted tile becomes the route thread and the old main
      // thread takes its place as a tile, so nothing is lost.
      setTileLayout((layout) => ({
        tiles: layout.tiles.map((id) => (id === sessionId ? activeId : id)),
        focused: sessionId,
      }));
      void navigate({ to: "/thread/$id", params: { id: sessionId } });
    },
    [activeId, navigate],
  );

  if (loading && !standalone) {
    return (
      <div role="status" aria-label="Loading Rally" className="grid h-dvh w-full place-items-center bg-black text-foreground">
        <RallyLogo className="size-14 animate-pulse motion-reduce:animate-none" />
      </div>
    );
  }

  return (
    <div className="flex h-dvh w-full overflow-hidden bg-canvas text-foreground">
      {!standalone && (
        <Sidebar
          projects={projects}
          sessions={sessions}
          loading={loading}
          collapsed={collapsed}
          onOpenPalette={openPalette}
          onToggleSidebar={toggleSidebar}
        />
      )}
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        <ConnectionBanner onRecovered={refresh} />
        <ServiceVersionBanner />
        <UpdatePopup />
        <UpdateFlowPopup />
        {!showGate && !standalone && (
          <WorkspaceTrustGate
            directories={[
              ...new Map(
                projects
                  .map((project) => project.canonical ?? project.worktree)
                  .filter(
                    (directory): directory is string =>
                      typeof directory === "string" && isAbsolutePath(directory),
                  )
                  .map((directory) => [projectPathKey(directory), directory]),
              ).values(),
            ]}
          />
        )}
        {!standalone && (
          <Topbar
            breadcrumb={breadcrumbFor(pathname)}
            onOpenPalette={openPalette}
            onToggleSidebar={toggleSidebar}
          />
        )}
        {/* The right panel reserves its own column here instead of floating over
            the conversation (the dock card sits in the gutter it leaves). */}
        <div
          className="relative flex min-h-0 min-w-0 flex-1 transition-[padding] duration-150 ease-out motion-reduce:transition-none"
          style={{
            // On chat routes, reserve the floating action dock's gutter
            // (52px card at right:10px, plus breathing room) so the
            // centered composer/transcript never slides under it at any
            // width; the open right panel adds its own reserve on top.
            // Off chat the dock/panel/terminal are hidden (lib/chatRoute.ts),
            // so reserve nothing and the page gets the full width.
            paddingRight: chatRoute ? "calc(var(--rally-panel-reserve, 0px) + 4.5rem)" : "0px",
            // Terminal drawer reserves layout space: chat + composer stay
            // visible above it, never hidden behind the overlay.
            paddingBottom: "var(--rally-terminal-reserve, 0px)",
          }}
        >
          {activeId && tilesVisible.hidden > 0 && (
            <div
              role="status"
              className="absolute inset-x-0 top-0 z-10 flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-border bg-surface px-4 py-1.5 text-xs text-muted"
            >
              <span className="min-w-0 flex-1">
                {tilesVisible.hidden} tiled thread{tilesVisible.hidden === 1 ? "" : "s"} hidden —
                this window fits {maxTilesForWidth(windowWidth)} side by side. Widen to{" "}
                {widthForTiles(1 + tileLayout.tiles.length)}px to show{" "}
                {tilesVisible.hidden === 1 ? "it" : "them"}.
              </span>
              <button
                type="button"
                onClick={() =>
                  setTileLayout((layout) => ({
                    tiles: layout.tiles.slice(0, tilesVisible.visible.length),
                    focused:
                      layout.focused && tilesVisible.visible.includes(layout.focused)
                        ? layout.focused
                        : null,
                  }))
                }
                className="shrink-0 rounded-md border border-border px-2 py-0.5 text-xs text-foreground hover:bg-raised"
              >
                Close hidden tiles
              </button>
            </div>
          )}
          {tiling && activeId ? (
            <div
              data-testid="thread-tiles"
              className="grid min-h-0 min-w-0 flex-1 gap-px bg-border"
              style={{
                // The content wrapper already reserves the dock gutter.
                gridTemplateColumns: `repeat(${tileGrid(1 + tilesVisible.visible.length).columns}, minmax(0, 1fr))`,
                gridTemplateRows: `repeat(${tileGrid(1 + tilesVisible.visible.length).rows}, minmax(0, 1fr))`,
              }}
            >
              <div
                data-tile-id={activeId}
                onMouseDownCapture={() =>
                  setTileLayout((layout) =>
                    layout.focused === activeId ? layout : { ...layout, focused: activeId },
                  )
                }
                onFocusCapture={() =>
                  setTileLayout((layout) =>
                    layout.focused === activeId ? layout : { ...layout, focused: activeId },
                  )
                }
                className={`flex min-h-0 min-w-0 bg-canvas ${
                  tileLayout.focused === activeId || tileLayout.focused === null
                    ? "shadow-[inset_0_0_0_1px_var(--color-accent)]"
                    : ""
                }`}
              >
                <Outlet />
              </div>
              {tilesVisible.visible.map((sessionId) => (
                <Suspense key={sessionId} fallback={null}>
                  <ThreadTile
                    sessionId={sessionId}
                    title={sessions.find((session) => session.id === sessionId)?.title}
                    focused={tileLayout.focused === sessionId}
                    onFocus={() =>
                      setTileLayout((layout) =>
                        layout.focused === sessionId ? layout : { ...layout, focused: sessionId },
                      )
                    }
                    onClose={() => setTileLayout((layout) => removeTile(layout, sessionId))}
                    onPromote={() => promoteTile(sessionId)}
                  />
                </Suspense>
              ))}
            </div>
          ) : settingsThreadId ? (
            <>
              {/* Inert + aria-hidden: visible through the Settings
                  backdrop, never focusable or announced twice. It is
                  a fresh mount of the same thread view (the route
                  instance unmounted when Settings opened); its
                  transcript restores the remembered scroll offset,
                  and closing Settings navigates back to the thread
                  route, which restores the same offset. */}
              <div
                aria-hidden="true"
                inert
                className="pointer-events-none flex min-h-0 min-w-0 flex-1 select-none"
              >
                <Suspense fallback={null}>
                  <ThreadPageView key={settingsThreadId} id={settingsThreadId} interactive={false} />
                </Suspense>
              </div>
              <Outlet />
            </>
          ) : (
            <Outlet />
          )}
          {!standalone && (
            <Suspense fallback={null}>
              <DetailsPanel session={activeSession} />
            </Suspense>
          )}
        </div>
      </div>
      {/* Mounted on every route, standalone included: ActionDock hides
          the dock, right panel and terminal itself on any non-chat page
          and restores their open/tab state on return to a chat, which
          unmounting here would lose. */}
      <Suspense fallback={null}>
        <PersistentActionDock />
      </Suspense>
      <SessionBridge session={activeSession} />
      <Notifications sessions={sessions} />
      <CommandPalette
        open={paletteOpen}
        onClose={closePalette}
        sessions={sessions}
        projects={projects}
        onRefresh={refresh}
      />
      {showGate && <StartupGate onContinue={continueToWorkspace} />}
    </div>
  );
}
