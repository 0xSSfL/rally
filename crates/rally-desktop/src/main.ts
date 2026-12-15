import { mountApprovals, mountModelPicker } from "./overlays";
import { PALETTES, paletteById } from "./palettes";
import "./styles.css";
import { mountTerminalDrawer, type TerminalHandle } from "./terminal";
import { getServerUrl, getWalTheme } from "./bridge";
import { applyWalTheme, clearWalTheme } from "./theme";
import {
  RallyApi,
  type AgentInfo,
  type MessageInfo,
  type ModelInfo,
  type ModelRef,
  type ProviderInfo,
  type SessionInfo,
} from "./api";
import { EventStream, type RallyEvent } from "./events";
import {
  mountSettings,
  mountWorkspacePage,
  SETTINGS_PAGES,
  type PageCallbacks,
  type PageData,
} from "./pages";
import {
  buildLayout,
  hidePalette,
  renderAbout,
  renderBoard,
  renderInspector,
  renderItemsPage,
  renderPalette,
  renderSidebar,
  renderTranscript,
  scrollTranscript,
  setActiveView,
  setComposerState,
  setInspectorTab,
  setModelTrigger,
  setStatus,
  showPalette,
  showToast,
  type CommandItem,
  type ConnectionState,
  type InspectorTab,
  type SessionGroup,
  type View,
} from "./ui";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** Call an optional/newer API method without taking down the UI. */
async function safe<T>(fn: (() => Promise<T>) | undefined, fallback: T): Promise<T> {
  if (!fn) return fallback;
  try {
    return await fn();
  } catch {
    return fallback;
  }
}

async function refreshTheme(): Promise<void> {
  const theme = await getWalTheme();
  if (theme) applyWalTheme(theme);
}

function applyappDefaults(): void {
  const root = document.documentElement;
  root.dataset.theme = "dark";
  root.style.setProperty(
    "--font-ui",
    '"Inter Variable", -apple-system, BlinkMacSystemFont, "Segoe UI", system-ui, sans-serif',
  );
  root.style.setProperty(
    "--font-mono",
    '"SF Mono", "SFMono-Regular", Menlo, Consolas, "Liberation Mono", monospace',
  );
}

function setTheme(mode: "dark" | "light"): void {
  if (mode === "dark") applyappDefaults();
  else { clearWalTheme(); applyappDefaults(); document.documentElement.dataset.theme = "light"; }
}

function toggleCurrentTheme(): void {
  setTheme(document.documentElement.dataset.theme === "light" ? "dark" : "light");
}

/** Keep the left/right panels proportional to the window (pandacode style). */
function applyResponsiveLayout(
  layout: LayoutLike,
  sidebarCollapsed: boolean,
  inspectorOpen: boolean,
  sidebarManual: boolean,
  inspectorManual: boolean,
): void {
  const width = window.innerWidth;
  const collapsed = sidebarManual ? sidebarCollapsed : width < 560;
  const inspectorClosed = inspectorManual ? !inspectorOpen : width < 900;
  layout.grid.classList.toggle("sidebar-collapsed", collapsed);
  layout.grid.classList.toggle("inspector-closed", inspectorClosed);
}

interface LayoutLike { grid: HTMLElement }

async function start(): Promise<void> {
  const root = document.getElementById("app");
  if (!root) throw new Error("#app element is missing");
  const layout = buildLayout(root);
  const serverUrl = await getServerUrl();
  const api = new RallyApi(serverUrl);

  let sessions: SessionInfo[] = [];
  let messages: MessageInfo[] = [];
  let agents: AgentInfo[] = [];
  let models: ModelInfo[] = [];
  let providers: ProviderInfo[] = [];
  let projects: Array<{ id: string; worktree?: string; name?: string }> = [];
  let mcpServers: Array<{ name: string; status?: string }> = [];
  let skills: Array<{ name: string; description?: string }> = [];
  let info: Record<string, unknown> = {};
  let usage: Record<string, unknown> = {};
  let integrations: Array<{ id: string; name?: string; status?: string }> = [];
  let credentials: Array<{ id: string; source?: string; key?: string }> = [];
  let settingsPage = "general";
  let terminalHandle: TerminalHandle | null = null;
  let selectedId: string | null = null;
  let sending = false;
  let connection: ConnectionState = "connecting";
  let statusDetail = "Connecting to server…";
  let sidebarCollapsed = false;
  let inspectorOpen = true;
  let sidebarManual = false;
  let inspectorManual = false;
  let currentInspector: InspectorTab = "files";
  let currentView: View = "conversation";
  let refreshTimer: number | null = null;

  const selectedSession = (): SessionInfo | null =>
    sessions.find((session) => session.id === selectedId) ?? null;

  const selectedAgent = (): string | undefined => {
    const el = document.querySelector<HTMLSelectElement>("#default-agent-select");
    return el?.value || undefined;
  };

  const selectedModelRef = (): ModelRef | undefined => {
    const chosen = models.find((model) => model.id === layout.modelTrigger.dataset.modelId);
    return chosen ? { id: chosen.id, providerID: chosen.providerID } : undefined;
  };

  const updateStatus = (detail: string = statusDetail): void => {
    statusDetail = detail;
    setStatus(layout, serverUrl, connection, detail);
  };

  const sidebarGroups = (): SessionGroup[] => {
    const matches = (session: SessionInfo): boolean => {
      const needle = layout.sidebarFilter.value.trim().toLowerCase();
      if (!needle) return true;
      return `${session.title ?? ""} ${session.subpath ?? ""} ${session.id}`.toLowerCase().includes(needle);
    };
    const filtered = sessions.filter(matches);
    return [
      {
        name: "Active",
        sessions: filtered.filter((s) => s.time?.busy && s.time.busy > s.time.updated),
      },
      {
        name: "Finished",
        sessions: filtered.filter((s) => !s.time?.busy && s.time.updated > s.time.created && !s.time?.archived),
      },
      { name: "Chats", sessions: filtered.filter((s) => !s.projectID) },
      {
        name: "Settled",
        sessions: filtered.filter((s) => s.time?.archived),
      },
    ];
  };

  const syncSidebar = (): void => {
    renderSidebar(layout, sidebarGroups(), selectedId, (id) => void selectSession(id));
  };

  const syncViews = (): void => {
    const chatTitle = document.querySelector<HTMLElement>("#chat-title");
    if (chatTitle) chatTitle.textContent = selectedSession()?.title || "rally  /  New thread";
    layout.conversation.classList.toggle("empty-conversation", selectedId === null && !messages.length);
    syncSidebar();
    setComposerState(layout, sending, selectedId !== null);
  };

  async function refreshSessions(): Promise<void> {
    try {
      const response = await api.listSessions();
      sessions = response.data;
      if (selectedId !== null && !sessions.some((session) => session.id === selectedId)) {
        selectedId = null;
        messages = [];
        renderTranscript(layout, messages);
      }
      syncViews();
      updateStatus(`${sessions.length} session${sessions.length === 1 ? "" : "s"}`);
      connection = "live";
      updateStatus();
    } catch (error) {
      connection = "offline";
      updateStatus(errorText(error));
      messages = [
        {
          id: "offline",
          type: "system",
          text: "Cannot reach the rally server. Start it with `rally serve` (or set RALLY_SERVER_URL), then press Refresh.",
        } as unknown as MessageInfo,
      ];
      renderTranscript(layout, messages);
    }
  }

  async function refreshPickers(): Promise<void> {
    const [agentList, modelList, providerList] = await Promise.all([
      safe(() => api.listAgents(), [] as AgentInfo[]),
      safe(() => api.listModels(), [] as ModelInfo[]),
      safe(() => api.listProviders(), [] as ProviderInfo[]),
    ]);
    agents = agentList;
    models = modelList;
    providers = providerList;
    const chosen = modelList[0];
    if (chosen) {
      layout.modelTrigger.dataset.modelId = chosen.id;
      layout.modelTrigger.dataset.providerId = chosen.providerID;
      setModelTrigger(layout, chosen.name ?? chosen.modelID ?? chosen.id);
    }
  }

  async function refreshCatalog(): Promise<void> {
    const [projectsResult, mcpResult, skillsResult, infoResult, usageResult, integrationsResult, credentialsResult] = await Promise.all([
      safe(() => api.listProjects(), [] as Array<{ id: string; worktree?: string; name?: string }>),
      safe(() => api.listMcp(), [] as Array<{ name: string; status?: string }>),
      safe(() => api.listSkills(), [] as Array<{ name: string; description?: string }>),
      safe(() => api.getInfo(), {} as Record<string, unknown>),
      safe(() => api.listUsageLimits(), {} as Record<string, unknown>),
      safe(() => api.listIntegrations(), [] as Array<{ id: string; name?: string; status?: string }>),
      safe(() => api.listCredentials(), [] as Array<{ id: string; source?: string; key?: string }>),
    ]);
    projects = projectsResult;
    mcpServers = mcpResult;
    skills = skillsResult;
    info = infoResult;
    usage = (usageResult ?? {}) as Record<string, unknown>;
    integrations = integrationsResult;
    credentials = credentialsResult;
  }

  async function loadMessages(): Promise<void> {
    if (!selectedId) {
      messages = [];
      renderTranscript(layout, messages);
      return;
    }
    try {
      const response = await api.listMessages(selectedId);
      messages = response.data;
      renderTranscript(layout, messages);
      scrollTranscript(layout);
    } catch (error) {
      messages = [];
      renderTranscript(layout, messages);
      showToast(layout, `Could not load messages: ${errorText(error)}`);
    }
  }

  async function selectSession(id: string): Promise<void> {
    selectedId = id;
    syncSidebar();
    setComposerState(layout, sending, true);
    await loadMessages();
    if (currentView !== "conversation") navigate("conversation");
  }

  async function newSession(): Promise<void> {
    try {
      const model = selectedModelRef();
      const session = await api.createSession({
        ...(selectedAgent() ? { agent: selectedAgent() } : {}),
        ...(model ? { model } : {}),
      });
      selectedId = session.id;
      await Promise.all([refreshSessions(), refreshCatalog()]);
      await selectSession(session.id);
      showToast(layout, "New task created");
    } catch (error) {
      showToast(layout, `Could not create task: ${errorText(error)}`);
    }
  }

  async function send(): Promise<void> {
    if (!selectedId || sending) return;
    const text = layout.prompt.value.trim();
    if (!text) return;
    sending = true;
    layout.prompt.value = "";
    setComposerState(layout, true, true);
    try {
      const agent = selectedAgent();
      if (agent) await safe(() => api.switchAgent(selectedId!, agent), undefined);
      const model = selectedModelRef();
      if (model) await safe(() => api.switchModel(selectedId!, model), undefined);
      await api.sendPrompt(selectedId, text);
      await loadMessages();
      updateStatus("Message sent");
    } catch (error) {
      setComposerState(layout, false, true, errorText(error));
    } finally {
      sending = false;
      setComposerState(layout, false, true);
    }
  }

  function navigate(view: View): void {
    currentView = view;
    setActiveView(layout, view);
    if (view === "board") renderBoard(layout, sessions, (id) => void selectSession(id));
    if (view === "models") {
      renderItemsPage(
        layout.modelsView,
        "Models",
        "Available models from the connected providers.",
        models.map((model) => ({
          id: model.id,
          title: model.name ?? model.modelID ?? model.id,
          subtitle: model.providerID,
          badge: model.contextLength ? `${Math.round(model.contextLength / 1000)}k ctx` : undefined,
        })),
        "models-grid",
        "model-card",
        (id) => {
          const model = models.find((m) => m.id === id);
          if (model) {
            layout.modelTrigger.dataset.modelId = model.id;
            setModelTrigger(layout, model.name ?? model.modelID ?? model.id);
            showToast(layout, `Model: ${model.name ?? model.id}`);
          }
        },
      );
    }
    if (view === "agents") {
      renderItemsPage(
        layout.agentsView,
        "Agents",
        "Harnesses available on this server.",
        agents
          .filter((agent) => !agent.hidden)
          .map((agent) => ({ id: agent.id, title: agent.name ?? agent.id, subtitle: agent.id, dot: "live" as const })),
        "agents-grid",
        "agent-card",
      );
    }
    if (view === "mcp") {
      renderItemsPage(
        layout.mcpView,
        "MCP",
        "Model Context Protocol servers available to your agents.",
        mcpServers.map((server) => ({
          id: server.name,
          title: server.name,
          subtitle: server.status ?? "",
          dot: server.status === "connected" || server.status === "live" ? ("live" as const) : undefined,
        })),
        "mcp-list",
        "mcp-item",
      );
    }
    if (view === "projects") {
      renderItemsPage(
        layout.projectsView,
        "Projects",
        "Projects known to the rally server.",
        projects.map((project) => ({
          id: project.id,
          title: project.name ?? project.id,
          subtitle: project.worktree ?? "",
        })),
        "project-list",
        "project-item",
      );
    }
    if (view === "about") renderAbout(layout, info);
    if (view === "settings") {
      mountSettings(layout.settingsHost, settingsPage, pageData(), pageCallbacks());
    } else if (["issues", "pull-requests", "usage", "connect", "pair", "welcome", "connect-agent", "approve-agent", "thread"].includes(view)) {
      mountWorkspacePage(layout.pageHost, view, pageData(), pageCallbacks());
    }
  }

  function pageData(): PageData {
    return {
      serverUrl,
      agents: agents.map((agent) => ({ id: agent.id, name: agent.name ?? agent.id })),
      models: models.map((model) => ({
        id: model.id,
        providerID: model.providerID,
        name: model.name,
        modelID: model.modelID,
        contextLength: model.contextLength,
      })),
      providers: providers.map((provider) => ({ id: provider.id, name: provider.name ?? provider.id })),
      mcpServers,
      skills: skills.map((skill) => ({ name: skill.name, description: skill.description })),
      projects,
      sessions,
      info,
      usage,
      integrations,
      credentials,
    };
  }

  function pageCallbacks(): PageCallbacks {
    return {
      navigate: (page) => {
        const target = page.startsWith("settings/") ? page.slice("settings/".length) : page;
        if (SETTINGS_PAGES.some((item) => item.id === target)) {
          settingsPage = target;
          navigate("settings");
        } else if (
          ["issues", "pull-requests", "usage", "connect", "pair", "welcome", "connect-agent", "approve-agent", "thread"].includes(page)
        ) {
          navigate(page as View);
        } else {
          navigate("conversation");
        }
      },
      toast: (message) => showToast(layout, message),
      reconnect: () => {
        void refreshSessions();
        void refreshPickers();
        void refreshCatalog();
      },
      setPalette: (id) => {
        const palette = paletteById(id);
        if (!palette) return;
        const root = document.documentElement;
        root.dataset.palette = id;
        root.dataset.theme = palette.bg.startsWith("oklch(") || palette.bg.toLowerCase().startsWith("#0") ? "dark" : "light";
        for (const [name, value] of Object.entries({
          "--bg": palette.bg,
          "--panel": palette.surface,
          "--surface": palette.surface,
          "--text": palette.text,
          "--muted": palette.muted,
          "--border": palette.border,
          "--input": palette.input,
          "--accent": palette.accent,
          "--on-accent": palette.accentForeground,
          "--message-surface": palette.messageSurface,
          "--sidebar-bg": palette.sidebar,
          "--error": palette.error,
          "--warning": palette.warning,
        })) {
          root.style.setProperty(name, value);
        }
        showToast(layout, `Palette: ${palette.label}`);
      },
      setTheme: (mode) => {
        setTheme(mode);
        showToast(layout, `${mode} theme`);
      },
      setFont: (kind, value) => {
        document.documentElement.style.setProperty(
          kind === "sans" ? "--font-ui" : "--font-mono",
          value,
        );
        showToast(layout, `${kind} font updated`);
      },
      close: () => navigate("conversation"),
    };
  }

  // ---- command palette -----------------------------------------------------

  function buildCommands(): CommandItem[] {
    const sessionItems: CommandItem[] = sessions.slice(0, 20).map((session, index) => ({
      id: `thread:${session.id}`,
      label: session.title || session.subpath || session.id,
      section: index < 6 ? "Recent threads" : "Threads",
      keywords: `${session.id} ${session.agent ?? ""}`,
    }));
    const projectItems: CommandItem[] = projects.map((project) => ({
      id: `project:${project.id}`,
      label: project.name ?? project.id,
      section: "Projects",
      keywords: project.worktree ?? "",
    }));
    const settingItems: CommandItem[] = SETTINGS_PAGES.slice(0, 12).map((page) => ({
      id: `settings:${page.id}`,
      label: page.label,
      section: "Settings",
    }));
    const themeItems: CommandItem[] = PALETTES.map((palette) => ({
      id: `palette:${palette.id}`,
      label: palette.label,
      section: "Change theme",
    }));
    const messageItems: CommandItem[] = messages
      .filter((message) => message.type === "user")
      .slice(-5)
      .map((message) => ({
        id: `thread:${selectedId ?? ""}`,
        label: String((message as { text?: string }).text ?? "").slice(0, 80),
        section: "In messages",
      }));

    return [
      { id: "new-task", label: "New task", section: "Suggestions", keywords: "create session" },
      { id: "new-chat", label: "New chat", section: "Suggestions" },
      { id: "search", label: "Search", section: "Suggestions" },
      ...VIEW_MENU_COMMANDS,
      { id: "new-task", label: "New task", section: "Actions", keywords: "create session" },
      { id: "new-chat", label: "New chat (no project)", section: "Actions" },
      { id: "refresh", label: "Refresh sessions", section: "Actions" },
      { id: "terminal", label: "Toggle terminal drawer", section: "Actions" },
      { id: "model-picker", label: "Choose model", section: "Actions" },
      { id: "theme", label: "Toggle theme", section: "Actions" },
      ...sessionItems,
      ...messageItems,
      ...projectItems,
      ...settingItems,
      ...themeItems,
    ];
  }

  function runCommand(id: string): void {
    hidePalette(layout);
    if (id.startsWith("view:")) navigate(id.slice(5) as View);
    else if (id === "new-task") void newSession();
    else if (id === "refresh") {
      void refreshSessions();
      void refreshCatalog();
    } else if (id === "theme") toggleCurrentTheme();
    else if (id === "pywal") { void refreshTheme(); showToast(layout, "pywal palette applied"); }
    else if (id === "settings") navigate("settings");
  }

  async function refreshApprovals(): Promise<void> {
    const requests = await safe(() => api.listPermissions(), [] as Array<{ id: string; sessionID?: string; action?: string; resources?: string[]; [key: string]: unknown }>);
    mountApprovals(layout.approvalBar, {
      requests: requests.map((request) => ({
        id: request.id,
        ...(request.sessionID ? { sessionId: request.sessionID } : {}),
        title: request.action ?? "Approval requested",
        command: Array.isArray(request.resources) ? request.resources.join(" ") : undefined,
      })),
      onReply: (request, decision) => {
        void api
          .replyPermission(request.sessionId ?? selectedId ?? "", request.id, decision)
          .then(() => {
            showToast(layout, `Approval ${decision}`);
            void refreshApprovals();
          })
          .catch((error: unknown) => showToast(layout, errorText(error)));
      },
    });
  }

  async function toggleTerminal(): Promise<void> {
    if (terminalHandle) {
      terminalHandle.dispose();
      terminalHandle = null;
      layout.terminalDrawer.hidden = true;
      return;
    }
    layout.terminalDrawer.hidden = false;
    const directory = selectedSession()?.location?.directory;
    terminalHandle = await mountTerminalDrawer(layout.terminalDrawer, {
      serverUrl,
      ...(directory ? { directory } : {}),
      onClose: () => void toggleTerminal(),
      onError: (message) => showToast(layout, message),
    });
  }

  // ---- event wiring --------------------------------------------------------

  layout.toggleSidebarBtn.addEventListener("click", () => {
    sidebarCollapsed = !sidebarCollapsed;
    sidebarManual = true;
    applyResponsiveLayout(layout, sidebarCollapsed, inspectorOpen, sidebarManual, inspectorManual);
  });
  layout.toggleInspectorBtn.addEventListener("click", () => {
    inspectorOpen = !inspectorOpen;
    inspectorManual = true;
    applyResponsiveLayout(layout, sidebarCollapsed, inspectorOpen, sidebarManual, inspectorManual);
  });
  layout.openSettingsBtn.addEventListener("click", () => navigate("settings"));
  layout.newTaskBtn.addEventListener("click", () => void newSession());
  layout.newChatBtn.addEventListener("click", () => void newSession());
  layout.searchBtn.addEventListener("click", () => {
    showPalette(layout);
    renderPalette(layout, buildCommands(), "", runCommand);
  });
  layout.sidebarFilter.addEventListener("input", syncSidebar);
  document.querySelector("#sidebar-search")?.addEventListener("click", () => {
    showPalette(layout);
    renderPalette(layout, buildCommands(), "", runCommand);
  });
  document.querySelector("#sidebar-filter-btn")?.addEventListener("click", () => layout.sidebarFilter.focus());
  document.querySelector("#sidebar-new-btn")?.addEventListener("click", () => void newSession());
  document.querySelector("#sidebar-compose-btn")?.addEventListener("click", () => void newSession());
  layout.modelTrigger.addEventListener("click", () => {
    mountModelPicker(layout.overlayHost, {
      models,
      ...(layout.modelTrigger.dataset.modelId ? { currentId: layout.modelTrigger.dataset.modelId } : {}),
      onPick: (id, providerID) => {
        layout.modelTrigger.dataset.modelId = id;
        layout.modelTrigger.dataset.providerId = providerID;
        const model = models.find((item) => item.id === id);
        setModelTrigger(layout, model?.name ?? model?.modelID ?? id);
        showToast(layout, `Model: ${model?.name ?? id}`);
      },
      onClose: () => layout.overlayHost.replaceChildren(),
    });
  });

  layout.viewMenu.hidden = true;
  document.querySelector("#view-menu")?.addEventListener("click", () => {
    layout.viewMenu.hidden = !layout.viewMenu.hidden;
  });
  for (const button of layout.viewMenu.querySelectorAll<HTMLElement>("[data-view]")) {
    button.addEventListener("click", () => {
      layout.viewMenu.hidden = true;
      navigate(button.dataset.view as View);
    });
  }
  document.querySelector("#settings-btn")?.addEventListener("click", () => navigate("settings"));
  document.querySelector("#pr-btn")?.addEventListener("click", () => navigate("pull-requests"));
  document.querySelector("#sidebar-launch")?.addEventListener("click", () => void newSession());
  document.querySelector("#usage-btn")?.addEventListener("click", () => navigate("about"));

  layout.paletteInput.addEventListener("input", () =>
    renderPalette(layout, buildCommands(), layout.paletteInput.value, runCommand),
  );
  layout.paletteInput.addEventListener("keydown", (event: KeyboardEvent) => {
    if (event.key === "Enter") {
      event.preventDefault();
      const first = layout.paletteList.querySelector<HTMLElement>(".palette-item");
      if (first?.dataset.id) runCommand(first.dataset.id);
    }
  });
  layout.commandPalette.addEventListener("click", (event) => {
    if (event.target === layout.commandPalette) hidePalette(layout);
  });
  layout.prompt.addEventListener("keydown", (event: KeyboardEvent) => {
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      void send();
    }
  });
  layout.composer.addEventListener("submit", (event) => {
    event.preventDefault();
    void send();
  });

  for (const button of layout.inspectorTabs.querySelectorAll<HTMLElement>("[data-tab]")) {
    button.addEventListener("click", () => {
      currentInspector = button.dataset.tab as InspectorTab;
      setInspectorTab(layout, currentInspector);
      void refreshInspector();
    });
  }
  for (const button of layout.actionDock.querySelectorAll<HTMLElement>("[data-dock]")) {
    button.addEventListener("click", () => {
      const dock = button.dataset.dock;
      if (dock === "inspector") {
        inspectorOpen = !inspectorOpen;
    inspectorManual = true;
        applyResponsiveLayout(layout, sidebarCollapsed, inspectorOpen, sidebarManual, inspectorManual);
      } else if (dock === "files") {
        currentInspector = "files";
        setInspectorTab(layout, currentInspector);
        void refreshInspector();
      } else if (dock === "agents") navigate("agents");
      else if (dock === "terminal") void toggleTerminal();
      else {
        showToast(layout, `${dock} panel is not available in this version`);
      }
    });
  }

  document.addEventListener("keydown", (event: KeyboardEvent) => {
    const meta = event.metaKey || event.ctrlKey;
    if (meta && event.key.toLowerCase() === "k") {
      event.preventDefault();
      showPalette(layout);
      renderPalette(layout, buildCommands(), "", runCommand);
    } else if (meta && event.key.toLowerCase() === "b") {
      event.preventDefault();
      sidebarCollapsed = !sidebarCollapsed;
    sidebarManual = true;
      applyResponsiveLayout(layout, sidebarCollapsed, inspectorOpen, sidebarManual, inspectorManual);
    } else if (meta && event.shiftKey && event.key.toLowerCase() === "b") {
      event.preventDefault();
      inspectorOpen = !inspectorOpen;
    inspectorManual = true;
      applyResponsiveLayout(layout, sidebarCollapsed, inspectorOpen, sidebarManual, inspectorManual);
    } else if (meta && event.key === ",") {
      event.preventDefault();
      navigate("settings");
    } else if (meta && event.key.toLowerCase() === "n") {
      event.preventDefault();
      void newSession();
    } else if (meta && event.key.toLowerCase() === "j") {
      event.preventDefault();
      void toggleTerminal();
    } else if (event.key === "Escape") {
      if (!layout.viewMenu.hidden) layout.viewMenu.hidden = true;
      else if (!layout.commandPalette.hidden) hidePalette(layout);
    }
  });

  async function refreshInspector(): Promise<void> {
    if (currentInspector === "files") {
      const dir = selectedSession()?.location?.directory;
      const lines = await safe(() => api.listFiles(dir), [] as string[]);
      renderInspector(layout, currentInspector, lines);
    } else if (currentInspector === "changes") {
      const id = selectedId;
      const diff = id ? await safe(() => api.getSessionDiff(id), [] as string[]) : [];
      renderInspector(layout, currentInspector, diff);
    } else {
      renderInspector(layout, currentInspector, []);
    }
  }

  // ---- SSE live updates ----------------------------------------------------

  let eventUrl = `${serverUrl}/api/event`;
  try {
    const parsed = new URL(serverUrl);
    if (parsed.username || parsed.password) {
      const token = btoa(
        `${decodeURIComponent(parsed.username) || "opencode"}:${decodeURIComponent(parsed.password)}`,
      );
      parsed.username = "";
      parsed.password = "";
      parsed.pathname = "/api/event";
      parsed.searchParams.set("auth_token", token);
      eventUrl = parsed.toString();
    }
  } catch {
    // keep the plain URL
  }

  const events = new EventStream(
    eventUrl,
    (event: RallyEvent) => {
      if (event.type.startsWith("session") || event.type.startsWith("message")) {
        if (refreshTimer !== null) window.clearTimeout(refreshTimer);
        refreshTimer = window.setTimeout(() => {
          void refreshSessions();
          if (selectedId) void loadMessages();
        }, 250);
      }
    },
    (connected) => {
      connection = connected ? "live" : "reconnecting";
      updateStatus();
    },
  );

  window.addEventListener("beforeunload", () => events.disconnect());

  // ---- boot ----------------------------------------------------------------

  applyappDefaults();
  applyResponsiveLayout(layout, sidebarCollapsed, inspectorOpen, sidebarManual, inspectorManual);
  window.addEventListener("resize", () =>
    applyResponsiveLayout(layout, sidebarCollapsed, inspectorOpen, sidebarManual, inspectorManual),
  );

  setActiveView(layout, "conversation");
  setInspectorTab(layout, currentInspector);
  updateStatus("Connecting to server…");
  setComposerState(layout, false, false);

  await Promise.all([refreshSessions(), refreshPickers(), refreshCatalog()]);
  await loadMessages();
  await refreshInspector();
  await refreshApprovals();
  events.connect();
}

const VIEW_MENU_COMMANDS: CommandItem[] = [
  { id: "view:conversation", label: "Conversation", section: "Views" },
  { id: "view:board", label: "Board", section: "Views" },
  { id: "view:settings", label: "Settings", section: "Views" },
  { id: "view:models", label: "Models", section: "Views" },
  { id: "view:agents", label: "Agents", section: "Views" },
  { id: "view:mcp", label: "MCP", section: "Views" },
  { id: "view:projects", label: "Projects", section: "Views" },
  { id: "view:about", label: "About", section: "Views" },
];

void start().catch((error: unknown) => {
  const root = document.getElementById("app");
  if (root) root.textContent = `rally failed to start: ${errorText(error)}`;
});
