import { createRootRoute, Outlet, useLocation, useNavigate } from "@tanstack/react-router";
import { useCallback, useEffect, useRef, useState } from "react";

import { DetailsPanel, PersistentActionDock } from "../components/details";
import { Notifications } from "../components/Notifications";
import { StartupGate, startupComplete } from "../components/StartupGate";
import { CommandPalette, Sidebar, Topbar } from "../components/shell";
import { SessionBridge } from "../lib/activeSession";
import { listProjects, listSessions, type ProjectInfo, type SessionInfo } from "../lib/api";
import { initFontSize, resetFontSize, stepFontSize } from "../lib/fontSize";
import { matches } from "../lib/keymap";
import { initTheme } from "../lib/theme";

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
  "/issues": "Issues",
  "/pull-requests": "Pull requests",
  "/models": "Models",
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

function RootLayout() {
  const navigate = useNavigate();
  const pathname = useLocation({ select: (location) => location.pathname });
  const [sessions, setSessions] = useState<SessionInfo[]>([]);
  const [projects, setProjects] = useState<ProjectInfo[]>([]);
  const [loading, setLoading] = useState(true);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [showGate, setShowGate] = useState(() => !startupComplete());
  const [collapsed, setCollapsed] = useState(() => window.innerWidth < 900);
  const generation = useRef(0);

  const refresh = useCallback(() => {
    const id = ++generation.current;
    void Promise.all([listSessions(), listProjects()]).then(([nextSessions, nextProjects]) => {
      if (id !== generation.current) return;
      setSessions(nextSessions);
      setProjects(nextProjects);
      setLoading(false);
    });
  }, []);

  useEffect(() => {
    initTheme();
    initFontSize();
  }, []);

  useEffect(() => {
    refresh();
  }, [refresh, pathname]);

  useEffect(() => {
    const query = window.matchMedia("(max-width: 899px)");
    const onChange = () => setCollapsed(query.matches);
    query.addEventListener("change", onChange);
    return () => query.removeEventListener("change", onChange);
  }, []);

  // Keyboard zoom mirrors the Settings → Appearance zoom control. These
  // modifier combos are safe globally (they don't interfere with typing), and
  // preventing the default stops the webview from applying its own page zoom.
  // The chords themselves live in lib/keymap.ts.
  useEffect(() => {
    const onZoomKey = (event: KeyboardEvent) => {
      if (matches(event, "mod+plus") || matches(event, "mod+equal")) {
        event.preventDefault();
        stepFontSize(1);
      } else if (matches(event, "mod+minus")) {
        event.preventDefault();
        stepFontSize(-1);
      } else if (matches(event, "mod+0")) {
        event.preventDefault();
        resetFontSize();
      }
    };
    window.addEventListener("keydown", onZoomKey);
    return () => window.removeEventListener("keydown", onZoomKey);
  }, []);

  const standalone = STANDALONE.has(pathname);
  const activeId = pathname.startsWith("/thread/") ? pathname.slice(8) : undefined;
  const activeSession = sessions.find((session) => session.id === activeId);
  const openPalette = useCallback(() => setPaletteOpen(true), []);
  const closePalette = useCallback(() => setPaletteOpen(false), []);
  const toggleSidebar = useCallback(() => setCollapsed((value) => !value), []);
  const continueToWorkspace = useCallback(() => setShowGate(false), []);

  // Global shortcuts, matched against the same chords Settings › Keybindings
  // lists. Ctrl/Cmd+J (terminal toggle) is owned by the details panel and the
  // dock, so it is deliberately not handled or prevented here.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (matches(event, "mod+k")) {
        event.preventDefault();
        openPalette();
      } else if (matches(event, "mod+b")) {
        event.preventDefault();
        toggleSidebar();
      } else if (matches(event, "mod+comma")) {
        event.preventDefault();
        void navigate({ to: "/settings" });
      } else if (matches(event, "mod+u")) {
        event.preventDefault();
        void navigate({ to: "/usage" });
      } else if (matches(event, "escape")) {
        closePalette();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [openPalette, closePalette, toggleSidebar, navigate]);

  return (
    <div className="flex h-dvh w-full overflow-hidden bg-canvas text-foreground">
      {!standalone && (
        <Sidebar
          projects={projects}
          sessions={sessions}
          loading={loading}
          collapsed={collapsed}
        />
      )}
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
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
          className="flex min-h-0 min-w-0 flex-1 transition-[padding] duration-150 ease-out motion-reduce:transition-none"
          style={{ paddingRight: "var(--rally-panel-reserve, 0px)" }}
        >
          <Outlet />
          {!standalone && <DetailsPanel session={activeSession} />}
        </div>
      </div>
      <PersistentActionDock />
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
