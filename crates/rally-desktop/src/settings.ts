/**
 * Pandacode-style Settings page for rally-desktop.
 *
 * This module owns structure, local UI state and callback wiring only — all
 * visual styling lives in styles.css. Credentials in the server URL are
 * scrubbed before anything is rendered.
 */

export interface SettingsData {
  serverUrl: string;
  connection: string;
  agents: Array<{ id: string; name: string; hidden?: boolean }>;
  models: Array<{ id: string; providerID: string; name?: string; modelID?: string; contextLength?: number }>;
  providers: Array<{ id: string; name: string }>;
  mcpServers: Array<{ name: string; status?: string }>;
  skills: Array<{ name: string; description?: string }>;
  projects: Array<{ id: string; worktree?: string; name?: string }>;
  info: Record<string, unknown>;
}

export interface SettingsCallbacks {
  onTheme(mode: "dark" | "light"): void;
  onReconnect(): void;
  onSetAgent(id: string): void;
  onSetModel(id: string, providerID: string): void;
  onClose(): void;
  onOpenPage?(page: string): void;
}

// ---------------------------------------------------------------------------
// Tiny DOM helpers
// ---------------------------------------------------------------------------

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className?: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className !== undefined) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function value(text: string): HTMLElement {
  return el("span", "settings-value", text);
}

function note(text: string): HTMLElement {
  return el("p", "settings-note", text);
}

function code(text: string): HTMLElement {
  return el("code", "settings-code", text);
}

function badge(text: string, modifier = ""): HTMLElement {
  return el("span", modifier ? `settings-badge ${modifier}` : "settings-badge", text);
}

function button(label: string, className: string, onClick: () => void): HTMLButtonElement {
  const b = el("button", className, label);
  b.type = "button";
  b.addEventListener("click", onClick);
  return b;
}

function group(title: string, ...children: HTMLElement[]): HTMLElement {
  const g = el("div", "settings-group");
  g.append(el("div", "settings-heading", title), ...children);
  return g;
}

function settingRow(label: string, control: HTMLElement, hint?: string): HTMLElement {
  const row = el("div", "setting-row");
  const labelCell = el("div", "setting-row-label");
  labelCell.append(el("span", "setting-label", label));
  if (hint !== undefined) labelCell.append(el("span", "setting-hint", hint));
  row.append(labelCell, control);
  return row;
}

function keycaps(keys: string[]): HTMLElement {
  const wrap = el("span", "settings-keys");
  keys.forEach((key, index) => {
    if (index > 0) wrap.append(document.createTextNode(" + "));
    wrap.append(el("kbd", "", key));
  });
  return wrap;
}

function shortNumber(n: number): string {
  if (!Number.isFinite(n)) return "";
  if (n >= 1_000_000) return `${Number((n / 1_000_000).toFixed(1))}M`;
  if (n >= 1_000) return `${Number((n / 1_000).toFixed(1))}k`;
  return String(n);
}

// ---------------------------------------------------------------------------
// Inline line icons (20px, ~1.7 stroke) — no external icon dependency
// ---------------------------------------------------------------------------

type IconName =
  | "back" | "spark" | "gear" | "sun" | "bot"
  | "clock" | "terminal" | "globe" | "info" | "refresh";

const ICON_PATHS: Record<IconName, string[]> = {
  back: ["M15 18l-6-6 6-6"],
  spark: [
    "M12 3v3 M12 18v3 M3 12h3 M18 12h3",
    "M5.6 5.6l2.1 2.1 M16.3 16.3l2.1 2.1 M18.4 5.6l-2.1 2.1 M7.7 16.3l-2.1 2.1",
  ],
  gear: ["M4 7h16 M4 12h16 M4 17h16 M9 5v4 M15 10v4 M7 15v4"],
  sun: [
    "M12 7a5 5 0 1 0 0 10 5 5 0 0 0 0-10z",
    "M12 2v2 M12 20v2 M4.9 4.9l1.4 1.4 M17.7 17.7l1.4 1.4 M2 12h2 M20 12h2 M4.9 19.1l1.4-1.4 M17.7 6.3l1.4-1.4",
  ],
  bot: [
    "M6 10a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2v-6z",
    "M12 5v3 M12 18v2 M9.5 12h.01 M14.5 12h.01 M9 15h6",
  ],
  clock: ["M12 7v5l3 2", "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z"],
  terminal: ["M5 7l5 5-5 5 M12 17h7"],
  globe: [
    "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z",
    "M3 12h18 M12 3c2.5 2.5 3.8 5.6 3.8 9s-1.3 6.5-3.8 9 M12 3c-2.5 2.5-3.8 5.6-3.8 9s1.3 6.5 3.8 9",
  ],
  info: ["M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z", "M12 11v5 M12 8h.01"],
  refresh: ["M20 12a8 8 0 1 1-2.3-5.7 M20 4v5h-5"],
};

const SVG_NS = "http://www.w3.org/2000/svg";

function icon(name: IconName): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg") as SVGSVGElement;
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "20");
  svg.setAttribute("height", "20");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.7");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  for (const d of ICON_PATHS[name]) {
    const path = document.createElementNS(SVG_NS, "path");
    path.setAttribute("d", d);
    svg.append(path);
  }
  return svg;
}

// ---------------------------------------------------------------------------
// Composed controls
// ---------------------------------------------------------------------------

function select(
  options: Array<{ value: string; label: string }>,
  current: string,
  onChange: (next: string) => void,
  placeholder?: string,
): HTMLSelectElement {
  const s = el("select", "settings-select");
  if (placeholder !== undefined) {
    const first = el("option", "", placeholder);
    first.value = "";
    s.append(first);
  }
  for (const option of options) {
    const o = el("option", "", option.label);
    o.value = option.value;
    s.append(o);
  }
  s.value = current;
  s.addEventListener("change", () => onChange(s.value));
  return s;
}

function toggle(checked: boolean, onChange?: (next: boolean) => void, disabled = false): HTMLElement {
  const label = el("label", "settings-switch");
  const input = el("input");
  input.type = "checkbox";
  input.checked = checked;
  input.disabled = disabled;
  if (onChange) input.addEventListener("change", () => onChange(input.checked));
  label.append(input);
  return label;
}

function segmented(
  options: Array<{ id: string; label: string }>,
  activeId: string,
  onSelect: (id: string) => void,
): HTMLElement {
  const seg = el("div", "ds-seg");
  seg.setAttribute("role", "tablist");
  seg.append(el("span", "segment-thumb"));
  for (const option of options) {
    const active = option.id === activeId;
    const b = el("button", active ? "seg active" : "seg", option.label);
    b.type = "button";
    b.setAttribute("role", "tab");
    b.setAttribute("aria-selected", String(active));
    b.addEventListener("click", () => onSelect(option.id));
    seg.append(b);
  }
  return seg;
}

function statusDot(status?: string): HTMLElement {
  const dot = el("span", "settings-status-dot");
  const s = (status ?? "").toLowerCase();
  let color = "var(--muted, #9a9a9a)";
  if (s.includes("error") || s.includes("fail")) {
    color = "var(--error, #ff7b72)";
  } else if (s.includes("disconnect") || s === "offline" || s === "inactive") {
    color = "var(--muted, #9a9a9a)";
  } else if (s.includes("connect") || s === "live" || s === "ok" || s === "active" || s === "running") {
    color = "var(--success, #3fb950)";
  }
  dot.style.background = color;
  dot.title = status || "unknown";
  return dot;
}

// ---------------------------------------------------------------------------
// Section model
// ---------------------------------------------------------------------------

type SectionId =
  | "recommended" | "general" | "appearance" | "agents"
  | "schedules" | "tools" | "connections" | "about";

interface PageDef { id: string; label: string; }
interface SectionDef { id: SectionId; label: string; icon: IconName; pages?: PageDef[]; }

const SECTIONS: SectionDef[] = [
  { id: "recommended", label: "Recommended", icon: "spark" },
  { id: "general", label: "General", icon: "gear" },
  { id: "appearance", label: "Appearance", icon: "sun" },
  {
    id: "agents",
    label: "Agents",
    icon: "bot",
    pages: [
      { id: "harnesses", label: "Harnesses" },
      { id: "providers", label: "Providers" },
      { id: "teams", label: "Agent teams" },
      { id: "routing", label: "Model routing" },
    ],
  },
  { id: "schedules", label: "Schedules", icon: "clock" },
  {
    id: "tools",
    label: "Tools",
    icon: "terminal",
    pages: [
      { id: "addons", label: "Add-ons" },
      { id: "skills", label: "Skills" },
      { id: "rules", label: "Rules & library" },
    ],
  },
  {
    id: "connections",
    label: "Connections",
    icon: "globe",
    pages: [
      { id: "remote", label: "Remote access" },
      { id: "github", label: "GitHub" },
      { id: "mcp", label: "MCP" },
    ],
  },
  { id: "about", label: "About", icon: "info" },
];

/** Never render the `rally serve` password. */
function maskCredentials(url: string): string {
  if (!url) return "—";
  try {
    const parsed = new URL(url);
    if (parsed.username || parsed.password) {
      parsed.username = "";
      parsed.password = "";
      return `${parsed.toString().replace(/\/+$/, "")} (authenticated)`;
    }
  } catch {
    // Fall through to the non-URL scrub below.
  }
  return url.replace(/\/\/[^/@]+@/, "//(authenticated)@");
}

let activeEscapeHandler: ((event: KeyboardEvent) => void) | null = null;

// ---------------------------------------------------------------------------
// Mount
// ---------------------------------------------------------------------------

export function mountSettings(host: HTMLElement, data: SettingsData, callbacks: SettingsCallbacks): void {
  host.replaceChildren();

  const state = {
    section: "recommended" as SectionId,
    pages: new Map<SectionId, string>(SECTIONS.map((s) => [s.id, s.pages?.[0]?.id ?? s.id])),
    uiSize: "medium",
    compact: false,
    wallpapers: false,
    theme: "dark" as "dark" | "light",
    defaultAgent: "",
    defaultModel: "",
  };

  // ---- data-derived helpers ------------------------------------------------

  const visibleAgents = (): typeof data.agents => data.agents.filter((a) => !a.hidden);
  const isLive = (): boolean => data.connection.toLowerCase() === "live";
  const sessionCount = (): number => {
    const raw = data.info.sessions ?? data.info.sessionCount ?? data.info.session_count;
    const n = typeof raw === "number" ? raw : Number(raw);
    return Number.isFinite(n) && n > 0 ? n : 0;
  };
  const connectionModifier = (): string => {
    const c = data.connection.toLowerCase();
    if (c === "live") return "live";
    if (c === "offline") return "offline";
    return "pending";
  };

  // ---- shell ---------------------------------------------------------------

  const page = el("div", "settings-page");

  const nav = el("nav", "settings-nav");
  const navHead = el("div", "settings-nav-head");
  const back = el("button", "settings-back");
  back.type = "button";
  back.append(icon("back"), document.createTextNode("Back"));
  back.addEventListener("click", () => callbacks.onClose());
  navHead.append(back, el("h1", "settings-title", "Settings"));

  const navList = el("div", "settings-nav-list");
  navList.setAttribute("role", "tablist");
  navList.setAttribute("aria-orientation", "vertical");
  nav.append(navHead, navList);

  const content = el("div", "settings-content");
  page.append(nav, content);
  host.append(page);

  // ---- left rail -----------------------------------------------------------

  const navItems = new Map<SectionId, HTMLButtonElement>();
  for (const section of SECTIONS) {
    const item = el("button", "settings-nav-item");
    item.type = "button";
    item.setAttribute("role", "tab");
    item.append(icon(section.icon), el("span", "settings-nav-label", section.label));
    item.addEventListener("click", () => {
      state.section = section.id;
      renderNav();
      renderContent();
    });
    navItems.set(section.id, item);
    navList.append(item);
  }

  function renderNav(): void {
    for (const [id, item] of navItems) {
      const active = id === state.section;
      item.classList.toggle("active", active);
      item.setAttribute("aria-selected", String(active));
    }
  }

  // ---- section bodies ------------------------------------------------------

  function renderRecommended(): HTMLElement[] {
    const connected = isLive();
    const agents = visibleAgents();
    const sessions = sessionCount();
    const checks: Array<{ label: string; done: boolean; hint: string }> = [
      {
        label: "Backend connected",
        done: connected,
        hint: connected ? maskCredentials(data.serverUrl) : `Status: ${data.connection}`,
      },
      { label: "Agents available", done: agents.length > 0, hint: `${agents.length} installed` },
      { label: "Models available", done: data.models.length > 0, hint: `${data.models.length} available` },
      {
        label: "Sessions created",
        done: sessions > 0,
        hint: sessions > 0 ? `${sessions} created` : "Create a session to begin",
      },
    ];

    const rows = checks.map((check) => {
      const row = el("div", "setting-row check-row");
      const labelCell = el("div", "setting-row-label");
      labelCell.append(
        badge(check.done ? "✓" : "○", check.done ? "done" : "pending"),
        el("span", "setting-label", check.label),
      );
      row.append(labelCell, value(check.hint));
      return row;
    });

    const help = el("p", "settings-note");
    help.append(
      document.createTextNode("Start the backend with "),
      code("rally serve"),
      document.createTextNode(", then reconnect to finish setup."),
    );

    return [group("Setup checklist", note("A few quick checks to get rally ready."), ...rows), help];
  }

  function renderGeneral(): HTMLElement[] {
    const sizeSelect = select(
      [
        { value: "compact", label: "Compact" },
        { value: "medium", label: "Default" },
        { value: "large", label: "Comfortable" },
      ],
      state.uiSize,
      (next) => { state.uiSize = next; },
    );

    const projectRows: HTMLElement[] = data.projects.length
      ? data.projects.map((project) => {
          const row = el("div", "setting-row");
          const remove = button("Remove", "btn ghost small", () => {
            callbacks.onOpenPage?.(`projects.remove:${project.id}`);
          });
          row.append(value(project.name || project.worktree || project.id), remove);
          return row;
        })
      : [note("No projects yet.")];

    return [
      group(
        "Interface",
        settingRow("UI size", sizeSelect),
        settingRow("Compact conversation", toggle(state.compact, (next) => { state.compact = next; })),
      ),
      group(
        "Backend",
        settingRow("Backend server", value(maskCredentials(data.serverUrl))),
        button("Reconnect", "btn ghost", () => callbacks.onReconnect()),
      ),
      group("Projects", ...projectRows),
    ];
  }

  function renderAppearance(): HTMLElement[] {
    const themeControl = segmented(
      [{ id: "dark", label: "Dark" }, { id: "light", label: "Light" }],
      state.theme,
      (id) => {
        const mode: "dark" | "light" = id === "light" ? "light" : "dark";
        state.theme = mode;
        callbacks.onTheme(mode);
        renderContent();
      },
    );

    return [
      group("Theme", settingRow("Color theme", themeControl)),
      group(
        "Wallpapers",
        settingRow(
          "Desktop wallpapers",
          toggle(state.wallpapers, (next) => { state.wallpapers = next; }),
          "Decorative background scenes",
        ),
        note("Wallpapers are decorative in this build."),
      ),
      group(
        "Accent color",
        settingRow("Accent", badge("rally yellow", "accent")),
        note("Rally uses its signature yellow accent for primary actions and selection. Custom accents are coming soon."),
      ),
    ];
  }

  function renderAgents(pageId: string): HTMLElement[] {
    if (pageId === "providers") {
      const cards: HTMLElement[] = data.providers.length
        ? data.providers.map((provider) => {
            const card = el("div", "settings-group provider-card");
            card.append(el("div", "settings-heading", provider.name), value(provider.id));
            return card;
          })
        : [note("No providers configured yet.")];
      return [group("Providers", ...cards)];
    }

    if (pageId === "teams") {
      return [group("Agent teams", note("No agent teams yet."), badge("Coming soon"))];
    }

    if (pageId === "routing") {
      return [
        group(
          "Model routing",
          note("Model routing sends different tasks to different models. Rally currently uses the model selected on each session."),
          badge("Informational"),
        ),
      ];
    }

    const agents = visibleAgents();
    const agentSelect = select(
      agents.map((a) => ({ value: a.id, label: a.name || a.id })),
      state.defaultAgent,
      (next) => {
        state.defaultAgent = next;
        if (next) callbacks.onSetAgent(next);
      },
      "Default agent",
    );
    const modelSelect = select(
      data.models.map((m) => ({
        value: m.id,
        label: `${m.providerID} / ${m.name || m.modelID || m.id}${m.contextLength ? ` · ${shortNumber(m.contextLength)}` : ""}`,
      })),
      state.defaultModel,
      (next) => {
        state.defaultModel = next;
        const model = data.models.find((m) => m.id === next);
        if (model) callbacks.onSetModel(model.id, model.providerID);
      },
      "Default model",
    );
    const installed: HTMLElement[] = agents.length
      ? agents.map((a) => settingRow(a.name || a.id, value(a.id)))
      : [note("No harnesses installed.")];
    const advanced = el("details", "settings-fold");
    advanced.append(
      el("summary", "", "Advanced"),
      note("Privacy and harness-specific model options are available here."),
    );

    return [
      group("Defaults", settingRow("Default agent", agentSelect), settingRow("Default model", modelSelect), advanced),
      group("Installed agents", ...installed),
    ];
  }

  function renderSchedules(): HTMLElement[] {
    const add = button("Add task", "btn ghost", () => undefined);
    add.disabled = true;
    return [group("Schedules", note("No scheduled tasks yet."), add, badge("Coming soon"))];
  }

  function renderTools(pageId: string): HTMLElement[] {
    if (pageId === "skills") {
      const rows: HTMLElement[] = data.skills.length
        ? data.skills.map((skill) => settingRow(skill.name, value(skill.description || "—")))
        : [note("No skills found.")];
      return [group("Skills", ...rows)];
    }

    if (pageId === "rules") {
      return [
        group(
          "Rules & library",
          note("Import and manage shared rules and snippets for your agents."),
          badge("Informational"),
        ),
      ];
    }

    return [
      group(
        "Add-ons",
        note("Integrations extend rally with tools, MCP servers and external services."),
        settingRow("Integrations", value("Use Connections → MCP to manage tool servers.")),
        badge("Coming soon"),
      ),
    ];
  }

  function renderConnections(pageId: string): HTMLElement[] {
    if (pageId === "github") {
      return [
        group(
          "GitHub",
          note("Link the GitHub CLI (gh) to import issues and pull requests into rally."),
          badge("Informational"),
        ),
      ];
    }

    if (pageId === "mcp") {
      const rows: HTMLElement[] = data.mcpServers.length
        ? data.mcpServers.map((server) => {
            const row = el("div", "setting-row");
            const labelCell = el("div", "setting-row-label");
            labelCell.append(statusDot(server.status), el("span", "setting-label", server.name));
            row.append(labelCell, value(server.status || "unknown"));
            return row;
          })
        : [note("No MCP servers configured.")];
      return [group("MCP servers", ...rows)];
    }

    return [
      group(
        "Remote access",
        settingRow("Server", value(maskCredentials(data.serverUrl))),
        settingRow("Connection", badge(data.connection, connectionModifier())),
        button("Reconnect", "btn ghost", () => callbacks.onReconnect()),
        note("Attach to a remote rally server by setting RALLY_SERVER_URL."),
      ),
    ];
  }

  function renderAbout(): HTMLElement[] {
    const infoRows: HTMLElement[] = [];
    const keys: Array<[string, string]> = [
      ["version", "Version"],
      ["build", "Build"],
      ["commit", "Commit"],
      ["git_sha", "Git SHA"],
      ["target", "Target"],
      ["rust_version", "Rust"],
    ];
    for (const [key, label] of keys) {
      const raw = data.info[key];
      if (typeof raw !== "string" && typeof raw !== "number" && typeof raw !== "boolean") continue;
      infoRows.push(settingRow(label, value(String(raw))));
    }
    if (infoRows.length === 0) infoRows.push(settingRow("Version", value("—")));

    const anchor = (href: string, label: string): HTMLAnchorElement => {
      const a = el("a", "settings-link", label);
      a.href = href;
      a.target = "_blank";
      a.rel = "noopener noreferrer";
      return a;
    };

    return [
      group(
        "Rally Desktop",
        note("One fast workspace for all your coding agents. Rally Desktop connects to the rally HTTP API and runs sessions locally or over SSH."),
        ...infoRows,
      ),
      group(
        "Source & support",
        settingRow("Source code", anchor("https://github.com/0xSSfL/rally", "GitHub")),
        settingRow("Issues", anchor("https://github.com/0xSSfL/rally/issues", "Report an issue")),
      ),
      group(
        "Keyboard shortcuts",
        settingRow("New session", keycaps(["Ctrl", "N"])),
        settingRow("Search / commands", keycaps(["Ctrl", "K"])),
        settingRow("Toggle sidebar", keycaps(["Ctrl", "B"])),
        settingRow("Toggle inspector", keycaps(["Ctrl", "Shift", "B"])),
        settingRow("Toggle terminal", keycaps(["Ctrl", "J"])),
        settingRow("Open settings", keycaps(["Ctrl", ","])),
        settingRow("Send message", keycaps(["Enter"])),
        settingRow("New line", keycaps(["Shift", "Enter"])),
      ),
    ];
  }

  function renderSection(sectionId: SectionId, pageId: string): HTMLElement[] {
    switch (sectionId) {
      case "recommended": return renderRecommended();
      case "general": return renderGeneral();
      case "appearance": return renderAppearance();
      case "agents": return renderAgents(pageId);
      case "schedules": return renderSchedules();
      case "tools": return renderTools(pageId);
      case "connections": return renderConnections(pageId);
      case "about": return renderAbout();
    }
  }

  // ---- content -------------------------------------------------------------

  function renderContent(): void {
    content.replaceChildren();
    const section = SECTIONS.find((s) => s.id === state.section) ?? SECTIONS[0];
    const hasPages = section.pages !== undefined && section.pages.length > 0;

    if (hasPages && section.pages) {
      const pageId = state.pages.get(section.id) ?? section.pages[0].id;
      const subnav = el("div", "settings-subnav");
      subnav.append(segmented(
        section.pages.map((p) => ({ id: p.id, label: p.label })),
        pageId,
        (id) => {
          state.pages.set(section.id, id);
          renderContent();
        },
      ));
      content.append(subnav);
      for (const node of renderSection(section.id, pageId)) content.append(node);
      return;
    }

    for (const node of renderSection(section.id, section.id)) content.append(node);
  }

  // Escape behaves like Back. Scope the listener to the currently mounted page.
  if (activeEscapeHandler) document.removeEventListener("keydown", activeEscapeHandler);
  activeEscapeHandler = (event: KeyboardEvent) => {
    if (event.key === "Escape" && page.isConnected) callbacks.onClose();
  };
  document.addEventListener("keydown", activeEscapeHandler);

  renderNav();
  renderContent();
}
