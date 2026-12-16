import { icon } from "./icons";
import type {
  AssistantPart,
  MessageInfo,
  SessionInfo,
} from "./api";

// ---------------------------------------------------------------------------
// View / navigation types
// ---------------------------------------------------------------------------

export type View =
  | "conversation"
  | "board"
  | "settings"
  | "models"
  | "agents"
  | "mcp"
  | "projects"
  | "about"
  | "issues"
  | "pull-requests"
  | "usage"
  | "connect"
  | "pair"
  | "welcome"
  | "connect-agent"
  | "approve-agent"
  | "thread";

export type InspectorTab = "files" | "search" | "changes" | "browser" | "pr" | "design" | "btw";
export type ConnectionState = "offline" | "connecting" | "live" | "reconnecting";

export interface SessionGroup {
  name: string;
  sessions: SessionInfo[];
}

export interface Layout {
  root: HTMLElement;
  grid: HTMLElement;
  sidebar: HTMLElement;
  conversation: HTMLElement;
  inspector: HTMLElement;
  breadcrumb: HTMLElement;
  viewMenu: HTMLElement;
  titlebar: HTMLElement;

  toggleSidebarBtn: HTMLButtonElement;
  toggleInspectorBtn: HTMLButtonElement;
  openSettingsBtn: HTMLButtonElement;
  newTaskBtn: HTMLButtonElement;
  newChatBtn: HTMLButtonElement;
  searchBtn: HTMLButtonElement;
  projectFilterBtn: HTMLButtonElement;
  sidebarFilter: HTMLInputElement;
  sessionTree: HTMLElement;

  transcript: HTMLElement;
  approvalBar: HTMLElement;
  composer: HTMLFormElement;
  prompt: HTMLTextAreaElement;
  sendBtn: HTMLButtonElement;
  attachBtn: HTMLButtonElement;
  modelTrigger: HTMLButtonElement;
  modeTrigger: HTMLButtonElement;
  contextChip: HTMLElement;

  inspectorTabs: HTMLElement;
  inspectorContent: HTMLElement;
  actionDock: HTMLElement;

  boardView: HTMLElement;
  settingsHost: HTMLElement;
  modelsView: HTMLElement;
  agentsView: HTMLElement;
  mcpView: HTMLElement;
  projectsView: HTMLElement;
  aboutView: HTMLElement;
  pageHost: HTMLElement;

  statusServer: HTMLElement;
  statusConnection: HTMLElement;
  statusDetail: HTMLElement;

  commandPalette: HTMLElement;
  paletteInput: HTMLInputElement;
  paletteList: HTMLElement;
  toast: HTMLElement;
  terminalDrawer: HTMLElement;
  overlayHost: HTMLElement;
}

function must<T extends Element>(root: ParentNode, selector: string): T {
  const found = root.querySelector<T>(selector);
  if (!found) throw new Error(`Missing required element: ${selector}`);
  return found;
}

const VIEW_MENU: Array<{ view: View; label: string; glyph: string }> = [
  { view: "conversation", label: "Conversation", glyph: "thread" },
  { view: "board", label: "Board", glyph: "board" },
  { view: "models", label: "Models", glyph: "models" },
  { view: "agents", label: "Agents", glyph: "agents" },
  { view: "mcp", label: "MCP", glyph: "link" },
  { view: "projects", label: "Projects", glyph: "project" },
  { view: "about", label: "About", glyph: "info" },
  { view: "issues", label: "Issues", glyph: "board" },
  { view: "pull-requests", label: "Pull requests", glyph: "github" },
  { view: "usage", label: "Usage", glyph: "chart" },
  { view: "connect", label: "Connect", glyph: "link" },
  { view: "settings", label: "Settings", glyph: "settings" },
];

const INSPECTOR_TABS: Array<{ id: InspectorTab; label: string }> = [
  { id: "files", label: "Files" },
  { id: "search", label: "Search" },
  { id: "changes", label: "Changes" },
  { id: "browser", label: "Browser" },
  { id: "pr", label: "Pull request" },
  { id: "design", label: "Design" },
  { id: "btw", label: "By the way" },
];

const TEMPLATE = `
<div class="workspace">
  <header class="titlebar">
    <div class="titlebar-left">
      <button class="icon-btn" id="toggle-sidebar" title="Toggle thread sidebar (⌘B)">${icon("panelLeft", 18)}</button>
      <div class="brand">
        <button class="brand-name" id="brand-menu">rally<span class="brand-dot">.</span></button>
        <button class="view-menu-btn" id="view-menu" title="Switch view">${icon("chevron", 14)}</button>
        <div class="floating-menu" id="view-menu-list" hidden>
          ${VIEW_MENU.map(
            (item) =>
              `<button class="menu-item" data-view="${item.view}"><span class="menu-glyph">${icon(item.glyph, 16)}</span>${item.label}</button>`,
          ).join("")}
        </div>
      </div>
    </div>
    <div class="titlebar-center" id="breadcrumb">Conversation</div>
    <div class="titlebar-right">
      <button class="icon-btn" id="toggle-inspector" title="Toggle thread details (⌘⇧B)">${icon("panel", 18)}</button>
      <button class="icon-btn" id="open-settings" title="Settings (⌘,)">${icon("settings", 18)}</button>
    </div>
  </header>

  <div class="workspace-grid" id="workspace-grid">
    <aside class="sidebar" id="sidebar">
      <div class="sidebar-brand">
        <span class="sidebar-brand-icon">${icon("panel", 16)}</span>
        <span class="sidebar-brand-name">rally<span class="brand-dot">.</span></span>
      </div>
      <div class="sidebar-search-row">
        <button class="sidebar-search" id="sidebar-search">${icon("search", 15)}<span>Search</span></button>
        <button class="icon-btn" id="sidebar-filter-btn" title="Filter">${icon("sort", 14)}</button>
        <button class="icon-btn" id="sidebar-new-btn" title="New task">${icon("plus", 14)}</button>
        <button class="icon-btn" id="sidebar-compose-btn" title="New chat">${icon("message", 14)}</button>
      </div>
      <div class="sidebar-actions">
        <button class="sidebar-action" id="new-task"><span class="sa-icon">${icon("plus", 16)}</span><span>New task</span><kbd>⌘N</kbd></button>
        <button class="sidebar-action" id="new-chat"><span class="sa-icon">${icon("message", 16)}</span><span>New chat</span></button>
        <button class="sidebar-action" id="search-cmd"><span class="sa-icon">${icon("search", 16)}</span><span>Search</span><kbd>⌘K</kbd></button>
      </div>
      <div class="sidebar-projects">
        <button class="project-filter" id="project-filter">All projects ▾</button>
        <button class="icon-btn" id="sidebar-sort" title="Sort">${icon("sort", 14)}</button>
        <button class="icon-btn" id="import-conversations" title="Import conversations">${icon("import", 14)}</button>
      </div>
      <input class="sidebar-filter" id="sidebar-filter" placeholder="Filter tasks   /" autocomplete="off" />
      <div class="sidebar-tree" id="session-tree"></div>
      <div class="sidebar-spacer"></div>
      <div class="sidebar-bottom" role="toolbar" aria-label="Workspace utilities">
        <button class="icon-btn" id="settings-btn" title="Settings (⌘,)">${icon("settings", 17)}</button>
        <button class="icon-btn" id="pr-btn" title="Pull requests">${icon("sort", 17)}</button>
        <button class="icon-btn" id="usage-btn" title="Usage">${icon("chart", 17)}</button>
        <span class="sidebar-spacer"></span>
        <button class="icon-btn sidebar-launch" id="sidebar-launch" title="New task">${icon("send", 15)}</button>
      </div>
    </aside>

    <main class="conversation" id="conversation-view">
      <div class="transcript" id="transcript"></div>
      <div class="approval-bar" id="approval-bar" hidden></div>
      <form class="composer" id="composer">
        <div class="composer-input-row">
          <textarea id="prompt" rows="2" placeholder="Ask anything. @ files, $ skills, / commands"></textarea>
          <button type="button" class="icon-btn" id="attach-btn" title="Attach file">${icon("attach", 16)}</button>
          <button type="submit" class="send-button" id="send" title="Send (Enter)">${icon("send", 18)}</button>
        </div>
        <div class="composer-tray">
          <button type="button" class="chip" id="model-trigger">◈ Model ▾</button>
          <button type="button" class="chip" id="mode-trigger">◈ Standard ▾</button>
          <span class="chip" id="context-chip">0% context</span>
        </div>
      </form>
      <div class="action-dock" id="action-dock">
        <button class="dock-btn" data-dock="inspector" title="Toggle inspector">${icon("panel", 18)}</button>
        <button class="dock-btn" data-dock="terminal" title="Terminal">${icon("terminal", 18)}</button>
        <button class="dock-btn" data-dock="browser" title="Browser">${icon("globe", 18)}</button>
        <button class="dock-btn" data-dock="files" title="Files">${icon("files", 18)}</button>
        <div class="dock-rule"></div>
        <button class="dock-btn" data-dock="agents" title="Agents">${icon("agents", 18)}</button>
        <button class="dock-btn" data-dock="update" title="Updates">${icon("update", 18)}</button>
      </div>
    </main>

    <aside class="inspector" id="inspector">
      <div class="inspector-tabs" id="inspector-tabs">
        ${INSPECTOR_TABS.map(
          (tab) => `<button class="inspector-tab" data-tab="${tab.id}">${tab.label}</button>`,
        ).join("")}
      </div>
      <div class="inspector-content" id="inspector-content"></div>
    </aside>

    <section class="page" id="board-view" hidden></section>
    <section class="page" id="settings-page-host" hidden></section>
    <section class="page" id="models-view" hidden></section>
    <section class="page" id="agents-view" hidden></section>
    <section class="page" id="mcp-view" hidden></section>
    <section class="page" id="projects-view" hidden></section>
    <section class="page" id="about-view" hidden></section>
    <section class="page" id="page-host" hidden></section>
  </div>

  <footer class="statusbar">
    <span id="status-server">Server: —</span>
    <span id="status-connection" class="chip">● offline</span>
    <span id="status-detail"></span>
  </footer>
</div>

<div class="command-palette" id="command-palette" hidden>
  <div class="palette-card">
    <input id="palette-input" class="palette-input" placeholder="Search commands, projects, and threads…" autocomplete="off" />
    <div id="palette-list" class="palette-list"></div>
  </div>
</div>
<div class="toast" id="toast" hidden></div>
<div class="terminal-drawer" id="terminal-drawer" hidden></div>
<div class="overlay-host" id="overlay-host"></div>
`;

export function buildLayout(root: HTMLElement): Layout {
  root.innerHTML = TEMPLATE;
  return {
    root,
    grid: must<HTMLElement>(root, "#workspace-grid"),
    sidebar: must<HTMLElement>(root, "#sidebar"),
    conversation: must<HTMLElement>(root, "#conversation-view"),
    inspector: must<HTMLElement>(root, "#inspector"),
    breadcrumb: must<HTMLElement>(root, "#breadcrumb"),
    viewMenu: must<HTMLElement>(root, "#view-menu-list"),
    titlebar: must<HTMLElement>(root, ".titlebar"),

    toggleSidebarBtn: must<HTMLButtonElement>(root, "#toggle-sidebar"),
    toggleInspectorBtn: must<HTMLButtonElement>(root, "#toggle-inspector"),
    openSettingsBtn: must<HTMLButtonElement>(root, "#open-settings"),
    newTaskBtn: must<HTMLButtonElement>(root, "#new-task"),
    newChatBtn: must<HTMLButtonElement>(root, "#new-chat"),
    searchBtn: must<HTMLButtonElement>(root, "#search-cmd"),
    projectFilterBtn: must<HTMLButtonElement>(root, "#project-filter"),
    sidebarFilter: must<HTMLInputElement>(root, "#sidebar-filter"),
    sessionTree: must<HTMLElement>(root, "#session-tree"),

    transcript: must<HTMLElement>(root, "#transcript"),
    approvalBar: must<HTMLElement>(root, "#approval-bar"),
    composer: must<HTMLFormElement>(root, "#composer"),
    prompt: must<HTMLTextAreaElement>(root, "#prompt"),
    sendBtn: must<HTMLButtonElement>(root, "#send"),
    attachBtn: must<HTMLButtonElement>(root, "#attach-btn"),
    modelTrigger: must<HTMLButtonElement>(root, "#model-trigger"),
    modeTrigger: must<HTMLButtonElement>(root, "#mode-trigger"),
    contextChip: must<HTMLElement>(root, "#context-chip"),

    inspectorTabs: must<HTMLElement>(root, "#inspector-tabs"),
    inspectorContent: must<HTMLElement>(root, "#inspector-content"),
    actionDock: must<HTMLElement>(root, "#action-dock"),

    boardView: must<HTMLElement>(root, "#board-view"),
    settingsHost: must<HTMLElement>(root, "#settings-page-host"),
    modelsView: must<HTMLElement>(root, "#models-view"),
    agentsView: must<HTMLElement>(root, "#agents-view"),
    mcpView: must<HTMLElement>(root, "#mcp-view"),
    projectsView: must<HTMLElement>(root, "#projects-view"),
    aboutView: must<HTMLElement>(root, "#about-view"),
    pageHost: must<HTMLElement>(root, "#page-host"),

    statusServer: must<HTMLElement>(root, "#status-server"),
    statusConnection: must<HTMLElement>(root, "#status-connection"),
    statusDetail: must<HTMLElement>(root, "#status-detail"),

    commandPalette: must<HTMLElement>(root, "#command-palette"),
    paletteInput: must<HTMLInputElement>(root, "#palette-input"),
    paletteList: must<HTMLElement>(root, "#palette-list"),
    toast: must<HTMLElement>(root, "#toast"),
    terminalDrawer: must<HTMLElement>(root, "#terminal-drawer"),
    overlayHost: must<HTMLElement>(root, "#overlay-host"),
  };
}

// ---------------------------------------------------------------------------
// Navigation
// ---------------------------------------------------------------------------

const VIEW_LABELS: Record<View, string> = {
  conversation: "Conversation",
  board: "Board",
  settings: "Settings",
  models: "Models",
  agents: "Agents",
  mcp: "MCP",
  projects: "Projects",
  about: "About",
  issues: "Issues",
  "pull-requests": "Pull requests",
  usage: "Usage",
  connect: "Connect",
  pair: "Pair",
  welcome: "Welcome",
  "connect-agent": "Connect agent",
  "approve-agent": "Approve agent",
  thread: "Thread",
};

const PAGE_VIEWS: View[] = ["board", "settings", "models", "agents", "mcp", "projects", "about", "issues", "pull-requests", "usage", "connect", "pair", "welcome", "connect-agent", "approve-agent", "thread"];

export function setActiveView(layout: Layout, view: View): void {
  const page = PAGE_VIEWS.includes(view);
  layout.grid.classList.toggle("page-view", page);
  layout.conversation.hidden = page;
  layout.inspector.hidden = page;
  layout.sidebar.hidden = false;
  layout.boardView.hidden = view !== "board";
  layout.settingsHost.hidden = view !== "settings";
  layout.modelsView.hidden = view !== "models";
  layout.agentsView.hidden = view !== "agents";
  layout.mcpView.hidden = view !== "mcp";
  layout.projectsView.hidden = view !== "projects";
  layout.aboutView.hidden = view !== "about";
  layout.pageHost.hidden = !(["issues", "pull-requests", "usage", "connect", "pair", "welcome", "connect-agent", "approve-agent", "thread"] as View[]).includes(view);
  layout.breadcrumb.textContent = VIEW_LABELS[view];
  for (const button of layout.viewMenu.querySelectorAll<HTMLElement>("[data-view]")) {
    button.classList.toggle("active", button.dataset.view === view);
  }
}

export function toggleSidebar(layout: Layout): void {
  layout.grid.classList.toggle("sidebar-collapsed");
}

export function toggleInspector(layout: Layout): void {
  layout.grid.classList.toggle("inspector-closed");
}

export function toggleTheme(): "dark" | "light" {
  const light = document.documentElement.dataset.theme !== "dark";
  document.documentElement.dataset.theme = light ? "light" : "dark";
  return light ? "light" : "dark";
}

// ---------------------------------------------------------------------------
// Left sidebar — pandacode-style task tree
// ---------------------------------------------------------------------------

function sessionLabel(session: SessionInfo): string {
  return session.title?.trim() || session.subpath || session.id;
}

export function renderSidebar(
  layout: Layout,
  groups: SessionGroup[],
  selectedId: string | null,
  onSelect: (id: string) => void,
): void {
  layout.sessionTree.replaceChildren();
  for (const group of groups) {
    if (group.sessions.length === 0) continue;
    const section = document.createElement("div");
    section.className = "sidebar-group";

    const title = document.createElement("div");
    title.className = "sidebar-group-title";
    title.textContent = group.name.toUpperCase();
    section.append(title);

    for (const session of group.sessions) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "session-item";
      if (session.id === selectedId) button.classList.add("selected");

      if (session.time?.busy && session.time.busy > session.time.updated) {
        const dot = document.createElement("span");
        dot.className = "dot running";
        button.append(dot);
      }
      const avatar = document.createElement("span");
      avatar.className = "session-avatar";
      avatar.textContent = (session.projectID || "?").slice(0, 2).toUpperCase();
      button.append(avatar);

      const text = document.createElement("span");
      text.className = "session-text";
      const label = document.createElement("span");
      label.className = "session-label";
      label.textContent = sessionLabel(session);
      const sub = document.createElement("span");
      sub.className = "session-sub";
      sub.textContent = session.subpath || (session.agent ?? "");
      text.append(label, sub);
      button.append(text);

      const time = document.createElement("span");
      time.className = "session-time";
      if (session.time?.busy && session.time.busy > session.time.updated) {
        time.textContent = "running";
      } else if (session.time?.archived) {
        time.textContent = "done";
      } else if (session.time?.updated) {
        const minutes = Math.max(1, Math.round((Date.now() - session.time.updated) / 60000));
        time.textContent = minutes < 60 ? `${minutes}m` : `${Math.floor(minutes / 60)}h`;
      }
      button.append(time);

      button.addEventListener("click", () => onSelect(session.id));
      section.append(button);
    }
    layout.sessionTree.append(section);
  }
  if (!layout.sessionTree.children.length) {
    const empty = document.createElement("div");
    empty.className = "empty-state";
    empty.textContent = "No threads in rally yet";
    layout.sessionTree.append(empty);
  }
}

// ---------------------------------------------------------------------------
// Transcript — turn cards, thinking blocks, tool rows
// ---------------------------------------------------------------------------

function formatTime(ms: number | undefined): string {
  if (ms === undefined || !Number.isFinite(ms) || ms <= 0) return "";
  try {
    return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  } catch {
    return "";
  }
}

function elapsed(ms: number | undefined): string {
  if (ms === undefined || !Number.isFinite(ms) || ms <= 0) return "";
  if (ms < 1000) return `${ms}ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`;
  return `${Math.floor(ms / 60_000)}m ${Math.floor((ms % 60_000) / 1000)}s`;
}

function renderPart(part: AssistantPart): HTMLElement {
  if (part.type === "reasoning") {
    const details = document.createElement("details");
    details.className = "thinking-block";
    const summary = document.createElement("summary");
    summary.textContent = "Thinking";
    const body = document.createElement("div");
    body.className = "thinking-body";
    body.textContent = String((part as { text?: string }).text ?? "");
    details.append(summary, body);
    return details;
  }
  if (part.type === "tool") {
    const row = document.createElement("div");
    row.className = "tool-row";
    const name = document.createElement("span");
    name.className = "tool-name";
    name.textContent = String((part as { name?: string }).name ?? "tool");
    const status = document.createElement("span");
    status.className = "tool-status";
    const state = (part as { state?: { status?: string } }).state;
    status.textContent = state?.status ?? "";
    row.append(name, status);
    return row;
  }
  const body = document.createElement("div");
  body.className = "message-content";
  body.textContent = String((part as { text?: string }).text ?? "");
  return body;
}

export function renderTranscript(layout: Layout, messages: MessageInfo[]): void {
  layout.transcript.replaceChildren();
  if (!messages.length) {
    const hero = document.createElement("div");
    hero.className = "empty-hero";
    const heading = document.createElement("h1");
    heading.textContent = "What should we build in rally?";
    const hint = document.createElement("p");
    hint.className = "muted";
    hint.textContent = "or start a new task from the panel";
    hero.append(heading, hint);
    layout.transcript.append(hero);
    return;
  }

  for (const message of messages) {
    const row = document.createElement("div");
    row.className = "message-row";

    if (message.type === "user") {
      const card = document.createElement("div");
      card.className = "user-card";
      card.textContent = String((message as { text?: string }).text ?? "");
      row.append(card);
    } else if (message.type === "assistant") {
      const card = document.createElement("div");
      card.className = "turn-card";

      const header = document.createElement("div");
      header.className = "turn-card-header";
      const step = document.createElement("span");
      step.className = "turn-step";
      step.textContent = `${(message as { agent?: string }).agent ?? "agent"} · ${String((message as { model?: string | { id?: string } }).model && typeof (message as { model?: unknown }).model === "object" ? ((message as { model: { id?: string } }).model.id ?? "") : (message as { model?: string }).model) ?? "model"}`;
      const time = document.createElement("span");
      time.className = "turn-time";
      const messageTime = (message as { time?: { created?: number; updated?: number } }).time;
      time.textContent = elapsed(
        messageTime?.updated && messageTime?.created ? messageTime.updated - messageTime.created : undefined,
      );
      header.append(step, time);

      const reply = document.createElement("div");
      reply.className = "reply-card";
      const parts = Array.isArray((message as { content?: AssistantPart[] }).content)
        ? (message as { content: AssistantPart[] }).content
        : [];
      if (!parts.length) {
        const skeleton = document.createElement("div");
        skeleton.className = "skeleton-bar";
        reply.append(skeleton);
      }
      for (const part of parts) reply.append(renderPart(part));

      card.append(header, reply);
      row.append(card);
    } else {
      const meta = document.createElement("div");
      meta.className = "message-meta";
      meta.textContent = `${message.type} · ${formatTime(message.time?.created)}`;
      row.append(meta);
    }
    layout.transcript.append(row);
  }
}

export function scrollTranscript(layout: Layout): void {
  layout.transcript.scrollTop = layout.transcript.scrollHeight;
}

// ---------------------------------------------------------------------------
// Composer / status
// ---------------------------------------------------------------------------

export function setComposerState(layout: Layout, sending: boolean, canSend: boolean, error = ""): void {
  layout.sendBtn.textContent = sending ? "■" : "↑";
  layout.sendBtn.classList.toggle("stop-button", sending);
  layout.sendBtn.disabled = !sending && !canSend;
  layout.prompt.disabled = false;
  const errorEl = layout.composer.querySelector<HTMLElement>(".composer-error");
  if (error) {
    if (errorEl) errorEl.textContent = error;
    else {
      const el = document.createElement("div");
      el.className = "composer-error";
      el.textContent = error;
      layout.composer.insertBefore(el, layout.composer.firstChild);
    }
  } else if (errorEl) {
    errorEl.remove();
  }
}

function redactCredentials(url: string): string {
  try {
    const parsed = new URL(url);
    if (parsed.username || parsed.password) {
      parsed.username = "";
      parsed.password = "";
      return `${parsed.toString().replace(/\/+$/, "")} (authenticated)`;
    }
  } catch {
    // not a URL
  }
  return url;
}

export function setStatus(layout: Layout, url: string, state: ConnectionState, detail = ""): void {
  layout.statusServer.textContent = `Server: ${redactCredentials(url)}`;
  layout.statusConnection.className = `chip status-${state}`;
  layout.statusConnection.textContent = `● ${state}`;
  layout.statusDetail.textContent = detail;
}

export function setModelTrigger(layout: Layout, label: string): void {
  layout.modelTrigger.textContent = `◈ ${label} ▾`;
}

export function showApproval(layout: Layout, command: string, onAllow: () => void, onDeny: () => void): void {
  layout.approvalBar.replaceChildren();
  const code = document.createElement("code");
  code.className = "settings-code";
  code.textContent = command;
  const deny = document.createElement("button");
  deny.className = "btn";
  deny.textContent = "Deny";
  deny.addEventListener("click", onDeny);
  const allow = document.createElement("button");
  allow.className = "btn btn-primary";
  allow.textContent = "Allow";
  allow.addEventListener("click", onAllow);
  layout.approvalBar.append(code, deny, allow);
  layout.approvalBar.hidden = false;
}

export function hideApproval(layout: Layout): void {
  layout.approvalBar.hidden = true;
}

// ---------------------------------------------------------------------------
// Inspector
// ---------------------------------------------------------------------------

export function setInspectorTab(layout: Layout, tab: InspectorTab): void {
  for (const button of layout.inspectorTabs.querySelectorAll<HTMLElement>("[data-tab]")) {
    button.classList.toggle("active", button.dataset.tab === tab);
  }
}

export function renderInspector(layout: Layout, tab: InspectorTab, lines: string[]): void {
  layout.inspectorContent.replaceChildren();
  const title = document.createElement("div");
  title.className = "inspector-title";
  title.textContent = INSPECTOR_TABS.find((t) => t.id === tab)?.label ?? tab;
  layout.inspectorContent.append(title);

  if (tab === "files") {
    const card = document.createElement("div");
    card.className = "details-card";
    const rows = [
      ["folder", "rally", "project"],
      ["file", "Open in Files", ""],
      ["plus", "Add project script", ""],
      ["git", "Initialize Git", ""],
    ];
    for (const [glyph, label, meta] of rows) {
      const row = document.createElement("div");
      row.className = "details-row";
      row.innerHTML = `<span class="details-glyph">${icon(glyph === "git" ? "board" : glyph === "plus" ? "plus" : glyph === "file" ? "files" : "project", 15)}</span><span>${label}</span><span class="details-meta">${meta}</span>`;
      card.append(row);
    }
    layout.inspectorContent.append(card);
  }

  if (!lines.length) {
    const empty = document.createElement("div");
    empty.className = "empty-state";
    empty.textContent = tab === "files"
      ? "Open a project to browse its files."
      : tab === "changes"
        ? "No changes in the selected session."
        : `Nothing to show in ${title.textContent} yet.`;
    layout.inspectorContent.append(empty);
    return;
  }
  const list = document.createElement("div");
  list.className = tab === "files" ? "file-tree" : "inspector-list";
  for (const line of lines) {
    const row = document.createElement("div");
    row.className = tab === "files" ? "file-row" : "inspector-row";
    row.textContent = line;
    list.append(row);
  }
  layout.inspectorContent.append(list);
}

// ---------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------

function pageHeader(host: HTMLElement, title: string, subtitle: string): void {
  const header = document.createElement("header");
  header.className = "page-header";
  const h1 = document.createElement("h1");
  h1.textContent = title;
  const p = document.createElement("p");
  p.className = "muted";
  p.textContent = subtitle;
  header.append(h1, p);
  host.append(header);
}

export function renderBoard(
  layout: Layout,
  sessions: SessionInfo[],
  onSelect: (id: string) => void,
): void {
  const host = layout.boardView;
  host.replaceChildren();
  pageHeader(host, "Board", "All your tasks at a glance.");

  const columns: Array<{ name: string; test: (s: SessionInfo) => boolean }> = [
    { name: "Pending", test: (s) => !s.time?.busy && s.time.updated === s.time.created },
    { name: "In progress", test: (s) => Boolean(s.time?.busy && s.time.busy > s.time.updated) },
    { name: "Review", test: (s) => !s.time?.busy && s.time.updated > s.time.created && !s.time?.archived },
    { name: "Settled", test: (s) => Boolean(s.time?.archived) },
  ];

  const board = document.createElement("div");
  board.className = "board";
  for (const column of columns) {
    const col = document.createElement("div");
    col.className = "board-column";
    const heading = document.createElement("h2");
    heading.textContent = column.name;
    col.append(heading);
    const items = sessions.filter(column.test);
    for (const session of items) {
      const card = document.createElement("button");
      card.type = "button";
      card.className = "board-card";
      const title = document.createElement("span");
      title.className = "board-card-title";
      title.textContent = sessionLabel(session);
      const meta = document.createElement("span");
      meta.className = "board-card-meta";
      meta.textContent = session.projectID ? `${session.projectID.slice(0, 8)} · ${session.agent ?? "agent"}` : session.agent ?? "";
      card.append(title, meta);
      card.addEventListener("click", () => onSelect(session.id));
      col.append(card);
    }
    if (!items.length) {
      const empty = document.createElement("div");
      empty.className = "empty-state";
      empty.textContent = "No tasks";
      col.append(empty);
    }
    board.append(col);
  }
  host.append(board);
}

export interface PageItem {
  id: string;
  title: string;
  subtitle?: string;
  badge?: string;
  dot?: "live" | "offline" | "warn";
}

export function renderItemsPage(
  host: HTMLElement,
  title: string,
  subtitle: string,
  items: PageItem[],
  containerClass: string,
  itemClass: string,
  onPick?: (id: string) => void,
): void {
  host.replaceChildren();
  pageHeader(host, title, subtitle);
  const grid = document.createElement("div");
  grid.className = containerClass;
  for (const item of items) {
    const card = document.createElement(onPick ? "button" : "div");
    if (onPick) (card as HTMLButtonElement).type = "button";
    card.className = itemClass;
    if (item.dot) {
      const dot = document.createElement("span");
      dot.className = `dot ${item.dot}`;
      card.append(dot);
    }
    const name = document.createElement("span");
    name.className = "item-title";
    name.textContent = item.title;
    const sub = document.createElement("span");
    sub.className = "item-sub";
    sub.textContent = item.subtitle ?? "";
    card.append(name, sub);
    if (item.badge) {
      const badge = document.createElement("span");
      badge.className = "chip";
      badge.textContent = item.badge;
      card.append(badge);
    }
    if (onPick) card.addEventListener("click", () => onPick(item.id));
    grid.append(card);
  }
  if (!items.length) {
    const empty = document.createElement("div");
    empty.className = "empty-state";
    empty.textContent = `No ${title.toLowerCase()} available.`;
    grid.append(empty);
  }
  host.append(grid);
}

export function renderAbout(layout: Layout, info: Record<string, unknown>): void {
  const host = layout.aboutView;
  host.replaceChildren();
  pageHeader(host, "About", "Rally Desktop — one workspace for all your coding agents.");
  const grid = document.createElement("div");
  grid.className = "about-grid";
  const version = document.createElement("div");
  version.className = "ds-card";
  version.innerHTML = `<h2>Version</h2><p class="muted"></p>`;
  const p = version.querySelector("p")!;
  p.textContent = String(info.version ?? info.build ?? "development");
  grid.append(version);

  const shortcuts = document.createElement("div");
  shortcuts.className = "ds-card";
  shortcuts.innerHTML = `
    <h2>Keyboard shortcuts</h2>
    <div class="setting-row"><span class="settings-label">New task</span><span><kbd>⌘</kbd> + <kbd>N</kbd></span></div>
    <div class="setting-row"><span class="settings-label">Search commands</span><span><kbd>⌘</kbd> + <kbd>K</kbd></span></div>
    <div class="setting-row"><span class="settings-label">Toggle sidebar</span><span><kbd>⌘</kbd> + <kbd>B</kbd></span></div>
    <div class="setting-row"><span class="settings-label">Toggle inspector</span><span><kbd>⌘</kbd> + <kbd>⇧</kbd> + <kbd>B</kbd></span></div>
    <div class="setting-row"><span class="settings-label">Settings</span><span><kbd>⌘</kbd> + <kbd>,</kbd></span></div>
  `;
  grid.append(shortcuts);
  host.append(grid);
}

// ---------------------------------------------------------------------------
// Command palette / toast
// ---------------------------------------------------------------------------

export interface CommandItem {
  id: string;
  label: string;
  section?: string;
  keywords?: string;
}

export function renderPalette(
  layout: Layout,
  commands: CommandItem[],
  query: string,
  onPick: (id: string) => void,
): void {
  layout.paletteList.replaceChildren();
  const needle = query.trim().toLowerCase();
  const visible = commands.filter(
    (command) =>
      !needle ||
      command.label.toLowerCase().includes(needle) ||
      (command.keywords ?? "").toLowerCase().includes(needle),
  );
  let lastSection = "";
  for (const command of visible) {
    if (command.section && command.section !== lastSection) {
      const section = document.createElement("div");
      section.className = "palette-section";
      section.textContent = command.section;
      layout.paletteList.append(section);
      lastSection = command.section;
    }
    const item = document.createElement("button");
    item.type = "button";
    item.className = "palette-item";
    item.dataset.id = command.id;
    const glyph = document.createElement("span");
    glyph.className = "palette-glyph";
    const section = command.section ?? "";
    const iconName = section.includes("hread") ? "thread"
      : section === "Projects" ? "project"
      : section === "Settings" ? "settings"
      : section === "Change theme" ? "sun"
      : section === "In messages" ? "search"
      : section === "Views" ? "panel"
      : "send";
    glyph.innerHTML = icon(iconName, 16);
    const label = document.createElement("span");
    label.className = "palette-label";
    label.textContent = command.label;
    item.append(glyph, label);
    item.addEventListener("click", () => onPick(command.id));
    layout.paletteList.append(item);
  }
  if (!visible.length) {
    const empty = document.createElement("div");
    empty.className = "empty-state";
    empty.textContent = "No matching commands";
    layout.paletteList.append(empty);
  }
}

export function showToast(layout: Layout, message: string): void {
  layout.toast.textContent = message;
  layout.toast.hidden = false;
  window.setTimeout(() => {
    layout.toast.hidden = true;
  }, 4000);
}

export function showPalette(layout: Layout): void {
  layout.commandPalette.hidden = false;
  layout.paletteInput.value = "";
  layout.paletteInput.focus();
}

export function hidePalette(layout: Layout): void {
  layout.commandPalette.hidden = true;
}
