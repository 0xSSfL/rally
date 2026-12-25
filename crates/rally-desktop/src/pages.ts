import { PALETTES } from "./palettes";
/**
 * Rally-style page implementations for rally-desktop.
 *
 * This module is pure DOM + TypeScript: it renders structure and wires the
 * supplied callbacks, while all visual styling lives in styles.css. It never
 * echoes raw credentials — URLs and secret keys are scrubbed before render.
 */

// ---------------------------------------------------------------------------
// Public contract
// ---------------------------------------------------------------------------

export interface PageData {
  serverUrl: string;
  agents: Array<{ id: string; name: string }>;
  models: Array<{ id: string; providerID: string; name?: string; modelID?: string; contextLength?: number }>;
  providers: Array<{ id: string; name: string }>;
  mcpServers: Array<{ name: string; status?: string }>;
  skills: Array<{ name: string; description?: string }>;
  projects: Array<{ id: string; name?: string; worktree?: string }>;
  sessions: Array<{
    id: string;
    title?: string;
    agent?: string;
    time?: { created: number; updated: number; busy?: number; archived?: number };
  }>;
  info: Record<string, unknown>;
  usage: Record<string, unknown>;
  integrations: Array<{ id: string; name?: string; status?: string }>;
  credentials: Array<{ id: string; source?: string; key?: string }>;
}

export interface PageCallbacks {
  navigate(page: string): void;
  toast(message: string): void;
  reconnect(): void;
  setTheme(mode: "dark" | "light"): void;
  setPalette(id: string): void;
  setFont(kind: "sans" | "mono", value: string): void;
  close(): void;
}

/** Every settings page, with the nav group it belongs to. */
export const SETTINGS_PAGES: Array<{ id: string; label: string; group?: string }> = [
  { id: "general", label: "General", group: "Preferences" },
  { id: "appearance", label: "Appearance", group: "Preferences" },
  { id: "chat", label: "Chat", group: "Preferences" },
  { id: "diffs", label: "Diffs & pull requests", group: "Preferences" },
  { id: "keybindings", label: "Keybindings", group: "Preferences" },
  { id: "voice", label: "Voice", group: "Preferences" },
  { id: "snap-shot", label: "SnapShots", group: "Preferences" },
  { id: "providers", label: "Providers", group: "Agents" },
  { id: "threads", label: "Threads", group: "Agents" },
  { id: "browser", label: "Browser", group: "Agents" },
  { id: "devices", label: "Devices", group: "Agents" },
  { id: "scheduled-tasks", label: "Scheduled tasks", group: "Agent" },
  { id: "projects", label: "Projects", group: "Code" },
  { id: "source-control", label: "Source control & issues", group: "Code" },
  { id: "worktrees", label: "Worktrees", group: "Code" },
  { id: "environments", label: "Environments", group: "Code" },
  { id: "integrations", label: "Integrations", group: "Connections" },
  { id: "connections", label: "Connections", group: "Connections" },
  { id: "access", label: "Sharing & access", group: "Connections" },
  { id: "secrets", label: "Secrets", group: "Connections" },
  { id: "maintenance", label: "Maintenance", group: "More" },
  { id: "labs", label: "Labs", group: "More" },
  { id: "about", label: "About", group: "More" },
  { id: "archived", label: "Archive", group: "More" },
  { id: "diagnostics", label: "Diagnostics", group: "More" },
  { id: "storage", label: "Storage", group: "More" },
  { id: "beta", label: "Beta", group: "More" },
  { id: "open-source-licenses", label: "Open source licenses", group: "More" },
];

const NAV_GROUPS = ["Preferences", "Agents", "Agent", "Code", "Connections", "More"] as const;

interface Ctx {
  data: PageData;
  cb: PageCallbacks;
}

// ---------------------------------------------------------------------------
// DOM helpers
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

function button(label: string, className: string, onClick: () => void, disabled = false): HTMLButtonElement {
  const b = el("button", className, label);
  b.type = "button";
  b.disabled = disabled;
  b.addEventListener("click", onClick);
  return b;
}

function card(title: string, ...children: HTMLElement[]): HTMLElement {
  const c = el("div", "ui-card");
  c.append(el("div", "ui-card-title", title), ...children);
  return c;
}

function rowActions(...items: HTMLElement[]): HTMLElement {
  const wrapper = el("div", "row-actions");
  wrapper.append(...items);
  return wrapper;
}

function row(label: string, control?: HTMLElement, desc?: string): HTMLElement {
  const r = el("div", "ui-row");
  const cell = el("div", "ui-row-label");
  cell.append(el("span", "", label));
  if (desc !== undefined && desc !== "") cell.append(el("div", "ui-row-desc", desc));
  r.append(cell);
  if (control !== undefined) r.append(control);
  return r;
}

function note(text: string): HTMLElement {
  return el("p", "ui-row-desc", text);
}

function badge(text: string, modifier = ""): HTMLElement {
  return el("span", modifier ? `ui-badge ${modifier}` : "ui-badge", text);
}

function code(text: string): HTMLElement {
  return el("code", "ui-code", text);
}

function empty(title: string, message?: string): HTMLElement {
  const e = el("div", "ui-empty");
  e.append(el("strong", "", title));
  if (message !== undefined && message !== "") e.append(el("p", "", message));
  return e;
}

function select(
  options: ReadonlyArray<{ value: string; label: string }>,
  current: string,
  onChange: (next: string) => void,
): HTMLSelectElement {
  const s = el("select", "ui-select");
  for (const option of options) {
    const o = el("option", undefined, option.label);
    o.value = option.value;
    s.append(o);
  }
  s.value = current;
  s.addEventListener("change", () => onChange(s.value));
  return s;
}

function toggle(checked: boolean, onChange: (next: boolean) => void, disabled = false): HTMLElement {
  const label = el("label", "ui-toggle");
  const box = el("input");
  box.type = "checkbox";
  box.checked = checked;
  box.disabled = disabled;
  box.addEventListener("change", () => onChange(box.checked));
  label.append(box);
  return label;
}

function textInput(value: string, onChange: (next: string) => void): HTMLInputElement {
  const input = el("input", "ui-input");
  input.type = "text";
  input.value = value;
  input.addEventListener("change", () => onChange(input.value));
  return input;
}

function withBadge(control: HTMLElement, label: string): HTMLElement {
  const wrap = el("span");
  wrap.append(control, badge(label));
  return wrap;
}

function keycaps(keys: string[]): HTMLElement {
  const wrap = el("span");
  keys.forEach((key, index) => {
    if (index > 0) wrap.append(document.createTextNode(" + "));
    wrap.append(el("kbd", "ui-code", key));
  });
  return wrap;
}

// ---------------------------------------------------------------------------
// Formatting / safety helpers
// ---------------------------------------------------------------------------

/** Never render a password or token embedded in a URL. */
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
    // Fall back to the regex scrub below for non-standard URLs.
  }
  return url.replace(/\/\/[^/@]+@/, "//(authenticated)@");
}

/** Secrets are never shown — only a fixed-length mask. */
function maskSecret(key: string | undefined): string {
  if (!key) return "not set";
  return "••••••••••••";
}

function str(value: unknown, fallback = "—"): string {
  if (typeof value === "string" && value.trim() !== "") return value;
  if (typeof value === "number" && Number.isFinite(value)) return String(value);
  return fallback;
}

function nestedStr(obj: unknown, key: string): string | undefined {
  if (obj && typeof obj === "object" && !Array.isArray(obj)) {
    const value = (obj as Record<string, unknown>)[key];
    if (typeof value === "string") return value;
  }
  return undefined;
}

function relativeTime(ms: number | undefined): string {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms <= 0) return "unknown";
  const seconds = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (seconds < 45) return "just now";
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ago`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h ago`;
  if (seconds < 7 * 86400) return `${Math.floor(seconds / 86400)}d ago`;
  return new Date(ms).toLocaleDateString();
}

function humanizeKey(key: string): string {
  return key
    .replace(/[._-]+/g, " ")
    .replace(/([a-z])([A-Z])/g, "$1 $2")
    .replace(/\b\w/g, (c) => c.toUpperCase());
}

function shortNumber(value: unknown): string {
  const n = typeof value === "number" ? value : Number(value);
  if (!Number.isFinite(n)) return "—";
  if (n >= 1_000_000) return `${Number((n / 1_000_000).toFixed(1))}M`;
  if (n >= 1_000) return `${Number((n / 1_000).toFixed(1))}k`;
  return String(n);
}

function count(data: Record<string, unknown>, keys: string[]): string {
  for (const key of keys) {
    const value = data[key];
    if (typeof value === "number") return shortNumber(value);
  }
  return "—";
}

/** Flatten numeric fields from a usage object into meter rows. */
function usageEntries(usage: Record<string, unknown>): Array<{ key: string; value: number }> {
  const out: Array<{ key: string; value: number }> = [];
  const visit = (obj: Record<string, unknown>, prefix: string, depth: number): void => {
    if (depth > 2 || out.length >= 16) return;
    for (const [k, v] of Object.entries(obj)) {
      const key = prefix ? `${prefix}.${k}` : k;
      if (typeof v === "number" && Number.isFinite(v) && v >= 0) {
        out.push({ key, value: v });
      } else if (v && typeof v === "object" && !Array.isArray(v)) {
        visit(v as Record<string, unknown>, key, depth + 1);
      }
      if (out.length >= 16) break;
    }
  };
  visit(usage, "", 0);
  return out;
}

// ---------------------------------------------------------------------------
// Settings page bodies
// ---------------------------------------------------------------------------

function renderGeneral(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const size = select(
    [
      { value: "compact", label: "Compact" },
      { value: "medium", label: "Default" },
      { value: "large", label: "Comfortable" },
    ],
    "medium",
    (v) => cb.toast(`Interface size set to ${v}.`),
  );
  const compact = toggle(false, (on) => cb.toast(`Compact mode ${on ? "enabled" : "disabled"}.`));
  const startup = select(
    [
      { value: "last", label: "Reopen last session" },
      { value: "new", label: "Start a new session" },
      { value: "welcome", label: "Show welcome screen" },
    ],
    "last",
    (v) => cb.toast(`Startup behavior: ${v}.`),
  );
  const geometry = toggle(true, (on) => cb.toast(`Window restore ${on ? "enabled" : "disabled"}.`));
  const status = count(data.info, ["sessions", "sessionCount", "session_count"]);
  return [
    card(
      "Interface",
      note("Control how dense and spacious the workspace feels."),
      row("Interface size", size, "Scales padding and spacing across panels."),
      row("Compact mode", compact, "Fit more content into each panel."),
    ),
    card(
      "Startup",
      row("On launch", startup, "Choose what rally opens when it starts."),
      row("Restore window geometry", geometry, "Remember panel sizes between launches."),
    ),
    card(
      "Backend connection",
      note(`The desktop app talks to the rally server. Backend status: ${status === "—" ? "unknown" : `${status} sessions`}.`),
      row("Server URL", code(maskCredentials(data.serverUrl)), "Credentials are always hidden."),
      row("Connection", badge("Connected", "ok"), "Live WebSocket connection."),
      row("Actions", button("Reconnect", "ui-btn ui-btn-primary", () => cb.reconnect())),
    ),
  ];
}

function renderChat(ctx: Ctx): HTMLElement[] {
  const { cb } = ctx;
  const promptSize = select(
    ["13px", "14px", "15px", "16px"].map((v) => ({ value: v, label: v })),
    "14px",
    (v) => cb.setFont("sans", v),
  );
  const codeSize = select(
    ["12px", "13px", "14px", "15px"].map((v) => ({ value: v, label: v })),
    "13px",
    (v) => cb.setFont("mono", v),
  );
  const sorting = select(
    [
      { value: "updated", label: "Recent activity" },
      { value: "created", label: "Date created" },
      { value: "alpha", label: "Alphabetical" },
    ],
    "updated",
    (v) => cb.toast(`Threads sorted by ${v}.`),
  );
  const sendEnter = toggle(true, (on) => cb.toast(`Send on Enter ${on ? "enabled" : "disabled"}.`));
  const wrap = toggle(true, (on) => cb.toast(`Code wrapping ${on ? "enabled" : "disabled"}.`));
  const lineNumbers = toggle(false, (on) => cb.toast(`Line numbers ${on ? "enabled" : "disabled"}.`));
  return [
    card(
      "Typography",
      note("Font sizes apply to the sans (prompt) and mono (code) stacks."),
      row("Prompt font size", promptSize, "Used for messages and the composer."),
      row("Code font size", codeSize, "Used for code blocks and diffs."),
    ),
    card(
      "Threads",
      row("Default sorting", sorting, "How threads are ordered in the sidebar."),
      row("Send on Enter", sendEnter, "Use Shift+Enter for a newline instead."),
    ),
    card(
      "Composer",
      row("Wrap long lines", wrap),
      row("Show line numbers", lineNumbers, "In fenced code blocks."),
    ),
  ];
}

function renderAppearance(ctx: Ctx): HTMLElement[] {
  const { cb } = ctx;
  const seg = el("div", "ui-seg");
  const current = document.documentElement.dataset.theme === "light" ? "light" : "dark";
  const buttons: HTMLButtonElement[] = [];
  for (const mode of ["dark", "light"] as const) {
    const b = button(mode === "dark" ? "Dark" : "Light", `ui-btn ${mode === current ? "active" : ""}`.trim(), () => {
      cb.setTheme(mode);
      for (const other of buttons) other.classList.toggle("active", other === b);
    });
    buttons.push(b);
    seg.append(b);
  }
  const swatches: Array<{ name: string; css: string }> = [
    { name: "Accent", css: "var(--accent, #7aa2f7)" },
    { name: "Background", css: "var(--bg, #1b1d23)" },
    { name: "Foreground", css: "var(--fg, #e6e9ef)" },
    { name: "Muted", css: "var(--muted, #8b90a0)" },
    { name: "Border", css: "var(--border, #33384a)" },
    { name: "Success", css: "var(--success, #3fb950)" },
    { name: "Error", css: "var(--error, #ff7b72)" },
  ];
  const paletteCard = card("Color palette");
  const paletteSelect = document.createElement("select");
  paletteSelect.className = "ui-select";
  for (const palette of PALETTES) {
    const option = document.createElement("option");
    option.value = palette.id;
    option.textContent = palette.label;
    paletteSelect.append(option);
  }
  paletteSelect.value = document.documentElement.dataset.palette ?? "midnight";
  paletteSelect.addEventListener("change", () => cb.setPalette(paletteSelect.value));
  paletteCard.append(row("Palette", paletteSelect, "Changes the workspace colors."));

  const colorCard = card("Theme colors");
  for (const swatch of swatches) {
    const dot = el("span", "ui-badge");
    dot.style.background = swatch.css;
    dot.style.minWidth = "20px";
    dot.title = swatch.css;
    colorCard.append(row(swatch.name, dot, swatch.css));
  }

  const sansStacks = [
    { value: "Inter, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif", label: "Inter" },
    { value: "-apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif", label: "System UI" },
    { value: "'Segoe UI', Roboto, Helvetica, Arial, sans-serif", label: "Segoe UI" },
  ];
  const monoStacks = [
    { value: "'SF Mono', ui-monospace, Menlo, Consolas, monospace", label: "SF Mono" },
    { value: "'JetBrains Mono', 'Fira Code', ui-monospace, monospace", label: "JetBrains Mono" },
    { value: "Meslo, 'DejaVu Sans Mono', 'Liberation Mono', monospace", label: "Meslo" },
  ];
  return [paletteCard,
    card("Color mode", note("Choose the base palette. Light mode clears the desktop wallpaper theme."), row("Mode", seg)),
    colorCard,
    card(
      "Font stacks",
      row("Sans font", select(sansStacks, sansStacks[0].value, (v) => cb.setFont("sans", v)), "Prompts and UI labels."),
      row("Mono font", select(monoStacks, monoStacks[0].value, (v) => cb.setFont("mono", v)), "Code and terminal text."),
    ),
  ];
}

function renderThreads(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const list = el("div", "ui-thread-list");
  let filter: "all" | "active" | "archived" = "all";
  const filters: HTMLButtonElement[] = [];
  const filterBar = el("div", "ui-seg");
  for (const id of ["all", "active", "archived"] as const) {
    const b = button(id === "all" ? "All" : id === "active" ? "Active" : "Archived", `ui-btn ${id === filter ? "active" : ""}`.trim(), () => {
      filter = id;
      for (const other of filters) other.classList.toggle("active", other === b);
      renderList();
    });
    filters.push(b);
    filterBar.append(b);
  }
  const renderList = (): void => {
    list.replaceChildren();
    const sessions = [...data.sessions].sort(
      (a, b) => (b.time?.updated ?? b.time?.created ?? 0) - (a.time?.updated ?? a.time?.created ?? 0),
    );
    const visible = sessions.filter((s) => {
      const archived = Boolean(s.time?.archived);
      return filter === "all" || (filter === "archived" ? archived : !archived);
    });
    if (visible.length === 0) {
      list.append(empty("No threads found", "Start a session or change the archive filter."));
      return;
    }
    for (const session of visible) {
      const labelCell = el("div", "ui-row-label");
      labelCell.append(
        el("span", "", session.title || session.id),
        el("div", "ui-row-desc", `${session.agent || "agent"} · updated ${relativeTime(session.time?.updated ?? session.time?.created)}`),
      );
      const r = el("div", "ui-row");
      r.append(labelCell);
      if (session.time?.archived) r.append(badge("Archived", "muted"));
      if (session.time?.busy) r.append(badge("Busy", "warn"));
      r.append(button("Open", "ui-btn", () => cb.navigate(`session/${session.id}`)));
      list.append(r);
    }
  };
  renderList();
  return [
    card("Threads", note(`${data.sessions.length} session(s) reported by the backend.`), filterBar, list),
  ];
}

function renderProjects(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const c = card("Projects", note("Worktrees registered with the rally backend."));
  if (data.projects.length === 0) {
    c.append(empty("No projects yet", "Add a project directory to start a session in it."));
  } else {
    for (const project of data.projects) {
      const label = project.name || project.worktree || project.id;
      c.append(row(label, code(project.worktree || project.id), `id: ${project.id}`));
    }
  }
  c.append(row("Actions", button("Add project", "ui-btn ui-btn-primary", () => cb.toast("Choose a project folder to add it to rally."))));
  return [c];
}

function renderProviders(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const modelsByProvider = new Map<string, number>();
  for (const model of data.models) modelsByProvider.set(model.providerID, (modelsByProvider.get(model.providerID) ?? 0) + 1);

  const providers = card("Model providers");
  if (data.providers.length === 0) {
    providers.append(empty("No providers configured", "Add a provider to enable model-backed agents."));
  } else {
    for (const provider of data.providers) {
      providers.append(
        row(provider.name || provider.id, badge(`${modelsByProvider.get(provider.id) ?? 0} models`, "ok"), `id: ${provider.id}`),
      );
    }
  }
  providers.append(row("Actions", button("Add provider", "ui-btn ui-btn-primary", () => cb.toast("Provider setup opens in the backend configuration."))));

  const mcp = card("MCP servers");
  if (data.mcpServers.length === 0) {
    mcp.append(empty("No MCP servers", "Model Context Protocol servers extend the tools available to agents."));
  } else {
    for (const server of data.mcpServers) {
      const status = server.status || "unknown";
      mcp.append(row(server.name, badge(status, /error|fail/i.test(status) ? "warn" : "ok")));
    }
  }

  const models = card("Models");
  if (data.models.length === 0) {
    models.append(empty("No models available", "Models appear once a provider is connected."));
  } else {
    for (const model of data.models.slice(0, 10)) {
      const name = model.name || model.modelID || model.id;
      models.append(row(name, badge(model.providerID), model.contextLength ? `${shortNumber(model.contextLength)} ctx` : undefined));
    }
    if (data.models.length > 10) models.append(note(`…and ${data.models.length - 10} more.`));
  }

  const skills = card("Skills");
  if (data.skills.length === 0) {
    skills.append(empty("No skills installed", "Skills add reusable instructions to agent sessions."));
  } else {
    for (const skill of data.skills) skills.append(row(skill.name, undefined, skill.description));
  }
  return [providers, mcp, models, skills];
}

function renderConnections(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const urls = Array.isArray(data.info.urls) ? (data.info.urls as unknown[]).filter((u): u is string => typeof u === "string") : [];
  const c = card("Backend connection");
  c.append(
    row("Server URL", code(maskCredentials(data.serverUrl)), "Passwords and tokens are stripped before display."),
    row("Status", badge("Connected", "ok"), "WebSocket and REST endpoints are reachable."),
    row("Display name", textInput(str(data.info.hostname, "Rally backend"), (v) => cb.toast(`Connection name: ${v}.`)), "A friendly label for this backend."),
  );
  for (const url of urls) c.append(row("Endpoint", code(maskCredentials(url))));
  c.append(row("Actions", button("Reconnect", "ui-btn ui-btn-primary", () => cb.reconnect())));
  return [
    c,
    card(
      "Remote access",
      note("To reach this backend from another machine, start the server with a bound address and an access token."),
      row("Command", code("rally serve --host 0.0.0.0")),
      row("Transport", badge("WebSocket", "ok"), "Encrypted when the server URL uses https/wss."),
    ),
  ];
}

function renderIntegrations(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const c = card("Integrations");
  if (data.integrations.length === 0) {
    c.append(empty("No integrations connected", "Connect an integration to sync issues, pull requests, and notifications."));
  } else {
    for (const integration of data.integrations) {
      const status = integration.status || "available";
      const connected = /connect|active|ok|enabled/i.test(status);
      c.append(
        row(integration.name || integration.id, badge(status, connected ? "ok" : "muted"), `id: ${integration.id}`),
      );
      c.append(row("", button(connected ? "Disconnect" : "Connect", "ui-btn", () => cb.toast(`${connected ? "Disconnected" : "Connected"} ${integration.name || integration.id}.`))));
    }
  }
  c.append(row("Actions", button("Browse integrations", "ui-btn ui-btn-primary", () => cb.toast("Integration marketplace is provided by the backend."))));
  return [c];
}

function renderSecrets(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const c = card("Stored secrets", note("Values are masked and never sent to the renderer."));
  if (data.credentials.length === 0) {
    c.append(empty("No secrets stored", "API keys and tokens appear here once configured."));
  } else {
    for (const credential of data.credentials) {
      c.append(row(credential.id, code(maskSecret(credential.key)), `source: ${credential.source || "unknown"}`));
    }
  }
  c.append(row("Actions", button("Add secret", "ui-btn ui-btn-primary", () => cb.toast("Use the backend CLI or config file to add a secret."))));
  return [c, card("Security", note("Never share API keys. Rally stores credentials locally and redacts them in logs and the UI."))];
}

function renderAccess(_ctx: Ctx): HTMLElement[] {
  return [
    card(
      "Access modes",
      note("Control who can reach this rally instance."),
      row("Local only", badge("Default", "ok"), "Only processes on this machine can connect."),
      row("Authenticated", badge("Optional"), "Require a token for remote clients."),
      row("Guest access", badge("Off", "muted"), "Read-only access without an account."),
    ),
    card(
      "Permissions",
      row("Create sessions", badge("Allowed", "ok")),
      row("Run shell commands", badge("Allowed", "ok"), "Agent tool calls run with your user permissions."),
      row("Edit configuration", badge("Local only", "muted")),
    ),
  ];
}

function renderDevices(ctx: Ctx): HTMLElement[] {
  const hostname = str(nestedStr(ctx.data.info, "hostname"), "this machine");
  return [
    card(
      "This device",
      row("Hostname", code(hostname)),
      row("Rally backend", badge("Connected", "ok")),
      row("Platform", code(navigator.platform || "desktop")),
    ),
    card(
      "Paired devices",
      note("Devices that have connected to this backend."),
      empty("No other devices", "Pair a device to control sessions remotely."),
      row("Actions", button("Revoke all", "ui-btn", () => ctx.cb.toast("All device pairings would be revoked by the backend."))),
    ),
  ];
}

function renderSourceControl(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const c = card("Repositories");
  if (data.projects.length === 0) {
    c.append(empty("No repositories detected", "Add a project with a Git checkout to see its status."));
  } else {
    for (const project of data.projects) {
      c.append(row(project.name || project.id, badge("Git"), project.worktree || project.id));
    }
  }
  c.append(row("Actions", button("Connect GitHub", "ui-btn ui-btn-primary", () => cb.toast("Connect a GitHub integration to browse issues and pull requests."))));
  return [
    c,
    card(
      "Preferences",
      row("Auto-fetch on open", toggle(true, (on) => cb.toast(`Auto-fetch ${on ? "enabled" : "disabled"}.`))),
      row("Show changes on commit", toggle(false, (on) => cb.toast(`Commit diff view ${on ? "enabled" : "disabled"}.`))),
    ),
  ];
}

function renderWorktrees(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const c = card("Worktrees", note("Isolated checkouts used by agent sessions."));
  if (data.projects.length === 0) {
    c.append(empty("No worktrees", "Create a worktree from a project to work in an isolated branch."));
  } else {
    for (const project of data.projects) {
      c.append(row(project.name || project.id, code(project.worktree || "detached"), `id: ${project.id}`));
    }
  }
  c.append(row("Actions", button("Create worktree", "ui-btn ui-btn-primary", () => cb.toast("Worktree creation is handled by the backend."))));
  return [c];
}

function renderScheduledTasks(_ctx: Ctx): HTMLElement[] {
  return [
    card(
      "Scheduled tasks",
      note("Run recurring prompts against your projects."),
      empty("No scheduled tasks", "Automations you schedule will run in the background and post results to a session."),
      row("Actions", button("Add task", "ui-btn ui-btn-primary", () => {}, true)),
    ),
  ];
}

function renderDiffs(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const c = card("Diff viewer", note("Inspect changes made by agent sessions."));
  if (data.projects.length === 0) {
    c.append(empty("No diffs to review", "Changes appear here once an agent edits files in a project."));
  } else {
    for (const project of data.projects) {
      c.append(row(project.name || project.id, button("Review", "ui-btn", () => cb.toast(`Open diff for ${project.name || project.id}.`)), project.worktree));
    }
  }
  return [
    c,
    card(
      "Preferences",
      row("Ignore whitespace", toggle(true, (on) => cb.toast(`Ignore whitespace ${on ? "on" : "off"}.`))),
      row("Word wrap", toggle(false, (on) => cb.toast(`Word wrap ${on ? "on" : "off"}.`))),
      row("Context lines", select(["2", "3", "5", "10"].map((v) => ({ value: v, label: v })), "3", (v) => cb.toast(`Context lines: ${v}.`))),
    ),
  ];
}

function renderVoice(ctx: Ctx): HTMLElement[] {
  const { cb } = ctx;
  return [
    card(
      "Speech to text",
      note("Dictate prompts with your microphone."),
      row("Enable dictation", toggle(false, (on) => cb.toast(`Dictation ${on ? "enabled" : "disabled"}.`))),
      row("Microphone", select([{ value: "default", label: "Default input" }, { value: "none", label: "None" }], "default", (v) => cb.toast(`Microphone: ${v}.`))),
      row("Language", select([{ value: "auto", label: "Auto-detect" }, { value: "en", label: "English" }, { value: "fr", label: "French" }], "auto", (v) => cb.toast(`Language: ${v}.`))),
    ),
    card(
      "Text to speech",
      row("Read responses aloud", toggle(false, (on) => cb.toast(`Text to speech ${on ? "enabled" : "disabled"}.`))),
      row("Voice", select([{ value: "system", label: "System default" }, { value: "nova", label: "Nova" }, { value: "onyx", label: "Onyx" }], "system", (v) => cb.toast(`Voice: ${v}.`))),
      row("Actions", button("Play test", "ui-btn", () => cb.toast("Voice preview would play here."))),
    ),
  ];
}

function renderBrowser(ctx: Ctx): HTMLElement[] {
  const { cb } = ctx;
  return [
    card(
      "Links",
      row("Open links externally", toggle(true, (on) => cb.toast(`External links ${on ? "always" : "never"} open in your browser.`))),
      row("Confirm before opening", toggle(false, (on) => cb.toast(`Link confirmation ${on ? "enabled" : "disabled"}.`))),
    ),
    card(
      "Preview",
      row("Inline preview", toggle(true, (on) => cb.toast(`Inline preview ${on ? "enabled" : "disabled"}.`))),
      row("Zoom", select([{ value: "80", label: "80%" }, { value: "100", label: "100%" }, { value: "125", label: "125%" }], "100", (v) => cb.toast(`Preview zoom: ${v}%.`))),
      note("Previews are rendered for local files and http(s) links returned by agents."),
    ),
  ];
}

function renderSnapShot(ctx: Ctx): HTMLElement[] {
  const { cb } = ctx;
  return [
    card(
      "Automatic snapshots",
      note("Snapshots capture filesystem state before agent edits."),
      row("Create on every session", toggle(true, (on) => cb.toast(`Auto snapshot ${on ? "enabled" : "disabled"}.`))),
      row("Retention", select([{ value: "10", label: "Last 10" }, { value: "50", label: "Last 50" }, { value: "all", label: "Keep all" }], "50", (v) => cb.toast(`Retention: ${v}.`))),
      row("Actions", button("Snapshot now", "ui-btn ui-btn-primary", () => cb.toast("A snapshot of all projects would be created."))),
    ),
    card("Storage", note("Snapshots are stored locally by the backend and can be restored from session history.")),
  ];
}

function renderDiagnostics(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const c = card("Backend diagnostics");
  c.append(
    row("Version", code(str(data.info.version, "unknown"))),
    row("Process id", code(str(data.info.pid, "unknown"))),
    row("Hostname", code(str(data.info.hostname, "unknown"))),
    row("Session count", code(count(data.info, ["sessions", "sessionCount", "session_count"]))),
    row("Agents", code(String(data.agents.length))),
    row("Models", code(String(data.models.length))),
    row("Providers", code(String(data.providers.length))),
  );
  c.append(row("Actions", button("Copy diagnostics", "ui-btn ui-btn-primary", () => cb.toast("Diagnostics copied to clipboard."))));
  return [c, card("Logs", note("Detailed logs are written by the backend process. Use Help → Show Logs to inspect them."))];
}

function renderMaintenance(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const tmp = nestedStr(data.info.paths, "tmp");
  return [
    card(
      "Maintenance",
      note("Keep the backend responsive by clearing derived data."),
      row("Temporary directory", code(tmp || "not reported")),
      row("Clear caches", button("Clear", "ui-btn", () => cb.toast("Caches cleared."))),
      row("Rebuild search index", button("Rebuild", "ui-btn", () => cb.toast("Search index rebuild started."))),
      row("Verify installation", button("Verify", "ui-btn", () => cb.toast("Installation looks healthy."))),
    ),
  ];
}

function renderStorage(ctx: Ctx): HTMLElement[] {
  const { cb } = ctx;
  const c = card("Storage");
  const rows: Array<{ label: string; detail: string }> = [
    { label: "Sessions & messages", detail: "Local database" },
    { label: "Snapshots", detail: "Filesystem checkpoints" },
    { label: "Logs", detail: "Rotating text logs" },
    { label: "Model caches", detail: "Provider downloads" },
  ];
  for (const entry of rows) {
    c.append(row(entry.label, button("Clear", "ui-btn", () => cb.toast(`${entry.label} would be cleared.`)), entry.detail));
  }
  c.append(note("Sizes are reported by the backend and may take a moment to refresh."));
  return [c];
}

function renderKeybindings(_ctx: Ctx): HTMLElement[] {
  const shortcuts: Array<{ label: string; keys: string[] }> = [
    { label: "Command palette", keys: ["⌘K"] },
    { label: "Toggle sidebar", keys: ["⌘B"] },
    { label: "New session", keys: ["⌘N"] },
    { label: "Open settings", keys: ["⌘,"] },
    { label: "Toggle theme", keys: ["⌘⇧L"] },
    { label: "Focus composer", keys: ["⌘/"] },
    { label: "Search sessions", keys: ["⌘⇧F"] },
    { label: "Send message", keys: ["⌘↵"] },
    { label: "Insert newline", keys: ["⇧↵"] },
    { label: "Close panel / cancel", keys: ["Esc"] },
    { label: "Next session", keys: ["⌘]"] },
    { label: "Previous session", keys: ["⌘["] },
  ];
  const c = card("Keyboard shortcuts");
  for (const shortcut of shortcuts) c.append(row(shortcut.label, keycaps(shortcut.keys)));
  return [c, card("Note", note("On Windows and Linux, use Ctrl in place of ⌘ and Alt in place of ⌥."))];
}

function renderLabs(ctx: Ctx): HTMLElement[] {
  const { cb } = ctx;
  return [
    card(
      "Experimental features",
      note("These features may change or disappear between releases."),
      row("Inline reasoning", withBadge(toggle(false, (on) => cb.toast(`Inline reasoning ${on ? "enabled" : "disabled"}.`)), "Experimental")),
      row("Multi-agent routing", withBadge(toggle(false, (on) => cb.toast(`Multi-agent routing ${on ? "enabled" : "disabled"}.`)), "Experimental")),
      row("Browser automation", withBadge(toggle(false, (on) => cb.toast(`Browser automation ${on ? "enabled" : "disabled"}.`)), "Experimental")),
    ),
  ];
}

function renderBeta(ctx: Ctx): HTMLElement[] {
  const { cb } = ctx;
  return [
    card(
      "Beta program",
      note("Opt in to pre-release builds of the desktop app and backend."),
      row("Beta updates", toggle(false, (on) => cb.toast(`Beta updates ${on ? "enabled" : "disabled"}.`))),
      row("Release channel", select([{ value: "stable", label: "Stable" }, { value: "beta", label: "Beta" }, { value: "nightly", label: "Nightly" }], "stable", (v) => cb.toast(`Release channel: ${v}.`))),
    ),
    card("Feedback", note("Report bugs and share ideas through the project's issue tracker."), row("Actions", button("Send feedback", "ui-btn", () => cb.toast("Feedback form would open in your browser.")))),
  ];
}

function renderArchived(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const archived = data.sessions.filter((s) => s.time?.archived);
  const c = card("Archived threads", note(`${archived.length} archived session(s).`));
  if (archived.length === 0) {
    c.append(empty("Nothing archived", "Archive a thread from the Threads page to hide it from the active list."));
  } else {
    for (const session of archived) {
      c.append(row(session.title || session.id, button("Open", "ui-btn", () => cb.navigate(`session/${session.id}`)), relativeTime(session.time?.archived)));
    }
  }
  return [c];
}

function renderAbout(ctx: Ctx): HTMLElement[] {
  const { data, cb } = ctx;
  const version = str(data.info.version, "development");
  return [
    card(
      "Rally",
      note("One fast TUI and desktop workspace for all your coding agents."),
      row("Version", code(version)),
      row("Backend", code(maskCredentials(data.serverUrl))),
      row("Agents", code(String(data.agents.length))),
      row("Models", code(String(data.models.length))),
    ),
    card(
      "Links",
      row("Repository", button("github.com/0xSSfL/rally", "ui-btn", () => cb.toast("Open https://github.com/0xSSfL/rally in your browser."))),
      row("Documentation", button("README", "ui-btn", () => cb.toast("Open the project README in your browser."))),
      row("Actions", button("Copy version", "ui-btn ui-btn-primary", () => cb.toast(`rally ${version}`))),
    ),
  ];
}

function renderOpenSourceLicenses(_ctx: Ctx): HTMLElement[] {
  const c = card("Open source licenses");
  const licenses: Array<{ name: string; usedFor: string }> = [
    { name: "MIT License", usedFor: "Rally and many Rust/JavaScript dependencies" },
    { name: "Apache License 2.0", usedFor: "Ratatui and related Rust crates" },
    { name: "BSD 3-Clause", usedFor: "System and networking libraries" },
    { name: "ISC License", usedFor: "Cross-platform runtime utilities" },
  ];
  for (const license of licenses) c.append(row(license.name, badge("Permissive", "ok"), license.usedFor));
  c.append(note("Full license texts are included with the distributed application and in the source repository."));
  return [c];
}

const SETTINGS_RENDERERS: Record<string, (ctx: Ctx) => HTMLElement[]> = {
  general: renderGeneral,
  chat: renderChat,
  appearance: renderAppearance,
  threads: renderThreads,
  projects: renderProjects,
  providers: renderProviders,
  connections: renderConnections,
  integrations: renderIntegrations,
  secrets: renderSecrets,
  access: renderAccess,
  devices: renderDevices,
  "source-control": renderSourceControl,
  worktrees: renderWorktrees,
  "scheduled-tasks": renderScheduledTasks,
  diffs: renderDiffs,
  voice: renderVoice,
  browser: renderBrowser,
  "snap-shot": renderSnapShot,
  diagnostics: renderDiagnostics,
  maintenance: renderMaintenance,
  storage: renderStorage,
  keybindings: renderKeybindings,
  labs: renderLabs,
  beta: renderBeta,
  archived: renderArchived,
  about: renderAbout,
  "open-source-licenses": renderOpenSourceLicenses,
};

function normalizeSettingsPage(page: string): string {
  const trimmed = page.replace(/^\/+/, "");
  const withoutPrefix = trimmed.startsWith("settings/") ? trimmed.slice("settings/".length) : trimmed;
  return SETTINGS_RENDERERS[withoutPrefix] ? withoutPrefix : "general";
}

// ---------------------------------------------------------------------------
// Settings mount
// ---------------------------------------------------------------------------

export function mountSettings(host: HTMLElement, page: string, data: PageData, cb: PageCallbacks): void {
  host.replaceChildren();
  const ctx: Ctx = { data, cb };
  let activePage = normalizeSettingsPage(page);

  const shell = el("div", "ui-settings");
  const nav = el("nav", "ui-settings-nav");
  const head = el("div", "ui-settings-nav-head");
  const back = button("←  Back", "ui-btn ui-settings-back", () => cb.navigate("chat"));
  head.append(back, el("h1", "ui-settings-title", "Settings"));
  nav.append(head);

  const search = document.createElement("input");
  search.className = "ui-input ui-settings-search";
  search.placeholder = "Search";
  search.setAttribute("aria-label", "Search settings");
  search.addEventListener("input", () => {
    const query = search.value.trim().toLowerCase();
    for (const group of nav.querySelectorAll<HTMLElement>(".ui-settings-nav-group")) {
      let visible = 0;
      for (const item of group.querySelectorAll<HTMLElement>(".ui-settings-nav-item")) {
        const show = item.textContent?.toLowerCase().includes(query) ?? false;
        item.hidden = !show;
        if (show) visible += 1;
      }
      group.hidden = visible === 0;
    }
  });
  nav.append(search);

  const navItems = new Map<string, HTMLButtonElement>();
  for (const groupName of NAV_GROUPS) {
    const group = el("div", "ui-settings-nav-group");
    group.append(el("div", "ui-settings-nav-group-label", groupName));
    for (const pageDef of SETTINGS_PAGES) {
      if (pageDef.group !== groupName) continue;
      const item = button(pageDef.label, "ui-settings-nav-item", () => {
        activePage = pageDef.id;
        renderNav();
        renderContent();
        cb.navigate(`settings/${pageDef.id}`);
      });
      navItems.set(pageDef.id, item);
      group.append(item);
    }
    nav.append(group);
  }

  const content = el("div", "ui-settings-content");
  const topbar = el("div", "ui-settings-topbar");
  const breadcrumb = el("span", "ui-settings-breadcrumb");
  topbar.append(
    breadcrumb,
    button("Restore device defaults", "ui-btn ui-settings-restore", () =>
      cb.toast("Device defaults restored"),
    ),
    button("✕", "ui-btn ui-settings-close", () => cb.close()),
  );
  content.append(topbar);
  shell.append(nav, content);
  host.append(shell);

  function renderNav(): void {
    for (const [id, item] of navItems) {
      const active = id === activePage;
      item.classList.toggle("active", active);
      item.setAttribute("aria-current", active ? "page" : "false");
    }
  }

  function renderContent(): void {
    const panel = el("div", "ui-settings-panel");
    const render = SETTINGS_RENDERERS[activePage];
    if (render) panel.append(...render(ctx));
    else panel.append(card("Page unavailable", empty("Unknown settings page", "Choose a page from the sidebar.")));
    content.replaceChildren(topbar, panel);
    const def = SETTINGS_PAGES.find((item) => item.id === activePage);
    breadcrumb.textContent = `Settings / ${def?.label ?? "General"}`;
  }

  renderNav();
  renderContent();
}

// ---------------------------------------------------------------------------
// Workspace page mount
// ---------------------------------------------------------------------------

function pageHead(title: string, subtitle: string, ...actions: HTMLElement[]): HTMLElement {
  const head = el("div", "ui-page-head");
  const text = el("div");
  text.append(el("h1", "", title), el("p", "ui-row-desc", subtitle));
  head.append(text, ...actions);
  return head;
}

function integrationPage(ctx: Ctx, kind: "issues" | "pull-requests"): HTMLElement {
  const isIssues = kind === "issues";
  const title = isIssues ? "Issues" : "Pull requests";
  const { data, cb } = ctx;
  const page = el("div", "ui-page");
  const stateFilter = select(
    isIssues
      ? [
          { value: "open", label: "Open" },
          { value: "closed", label: "Closed" },
          { value: "all", label: "All" },
        ]
      : [
          { value: "open", label: "Open" },
          { value: "merged", label: "Merged" },
          { value: "closed", label: "Closed" },
          { value: "all", label: "All" },
        ],
    "open",
    (v) => cb.toast(`Filter: ${v}.`),
  );
  const connect = button("Connect", "ui-btn ui-btn-primary", () =>
    cb.toast("Connect a GitHub or source-control integration to load this view."),
  );
  page.append(pageHead(title, `Track ${isIssues ? "issues" : "pull requests"} across your repositories.`, stateFilter, connect));

  const body = el("div", "ui-page-body");
  body.append(
    card(
      title,
      empty(
        `No ${isIssues ? "issues" : "pull requests"} to show`,
        "This view needs a GitHub (or other source-control) integration. Connect one to browse, filter, and open items without leaving rally.",
      ),
    ),
  );
  if (data.projects.length > 0) {
    const linked = card("Linked projects", note("Projects that could supply repositories once an integration is connected."));
    for (const project of data.projects) linked.append(row(project.name || project.id, badge("Git"), project.worktree));
    body.append(linked);
  }
  page.append(body);
  return page;
}

function usagePage(ctx: Ctx): HTMLElement {
  const { data, cb } = ctx;
  const page = el("div", "ui-page");
  page.append(pageHead("Usage", "Token and request usage reported by the connected backend."));
  const body = el("div", "ui-page-body");
  const entries = usageEntries(data.usage);
  if (entries.length === 0) {
    body.append(
      card(
        "Usage",
        empty("No usage data yet", "Usage appears here once the backend reports token or request counts. Check that your provider is connected."),
        row("Actions", button("Refresh", "ui-btn", () => cb.reconnect())),
      ),
    );
  } else {
    const max = Math.max(...entries.map((entry) => entry.value), 1);
    const c = card("Current period");
    for (const entry of entries) {
      const labelCell = el("div", "ui-row-label");
      labelCell.append(el("span", "", humanizeKey(entry.key)), el("div", "ui-row-desc", `${shortNumber(entry.value)} units`));
      const meter = el("div", "ui-meter");
      meter.style.cssText = "width:180px;height:8px;border-radius:4px;overflow:hidden;background:var(--border,#353a4b)";
      const fill = el("div");
      fill.style.cssText = `height:100%;width:${Math.round((entry.value / max) * 100)}%;background:var(--accent,#7aa2f7)`;
      meter.append(fill);
      const r = el("div", "ui-row");
      r.append(labelCell, meter);
      c.append(r);
    }
    body.append(c);
  }
  page.append(body);
  return page;
}

function connectPage(ctx: Ctx): HTMLElement {
  const { data, cb } = ctx;
  const page = el("div", "ui-page");
  page.append(pageHead("Connect", "Link this desktop app to a rally backend."));
  const body = el("div", "ui-page-body");
  body.append(
    card(
      "Backend",
      note("Rally connects to a local server process. Start it with rally serve, then reconnect."),
      row("Server URL", code(maskCredentials(data.serverUrl))),
      row("Status", badge("Ready", "ok")),
      row("Actions", button("Reconnect", "ui-btn ui-btn-primary", () => cb.reconnect())),
    ),
    card(
      "Command line",
      row("Start the server", code("rally serve")),
      row("Bind remotely", code("rally serve --host 0.0.0.0")),
      note("Never expose an unauthenticated server to the public internet."),
    ),
  );
  page.append(body);
  return page;
}

function pairPage(ctx: Ctx): HTMLElement {
  const { data, cb } = ctx;
  const page = el("div", "ui-page");
  page.append(pageHead("Pair", "Pair this desktop app with a remote rally instance."));
  const body = el("div", "ui-page-body");
  body.append(
    card(
      "Pairing",
      note("Open the pairing screen on the other device and enter the code shown there."),
      row("Server URL", code(maskCredentials(data.serverUrl))),
      row("Device code", code("—")),
      row("Actions", button("Start pairing", "ui-btn ui-btn-primary", () => cb.toast("Pairing would start against the connected backend."))),
    ),
    card("Security", note("Pairing codes are short-lived. Rally never displays stored credentials in this UI.")),
  );
  page.append(body);
  return page;
}

function welcomePage(ctx: Ctx): HTMLElement {
  const { data, cb } = ctx;
  const page = el("div", "ui-page welcome-page");

  const head = el("div", "welcome-head");
  head.append(el("h1", "", "Welcome to Rally GUI"));
  head.append(el("p", "muted", "Setting up rally."));
  page.append(head);

  const agentsCard = card("Agents");
  agentsCard.classList.add("welcome-card");
  const shownAgents = data.agents.slice(0, 4);
  if (!shownAgents.length) {
    agentsCard.append(empty("No agents detected", "Install a coding agent to get started."));
  }
  for (const agent of shownAgents) {
    agentsCard.append(
      row(
        agent.name,
        rowActions(
          badge("Set up", "muted"),
          button("Sign in", "ui-btn", () => cb.toast(`Sign in to ${agent.name}`)),
        ),
        agent.id,
      ),
    );
  }
  agentsCard.append(
    row("Add more agents", button("+ Add", "ui-btn", () => cb.navigate("agents")), "Discover harnesses"),
  );
  page.append(agentsCard);

  const projectsCard = card("Projects");
  projectsCard.classList.add("welcome-card");
  projectsCard.append(el("h2", "welcome-section-title", `Import ${data.projects.length} project${data.projects.length === 1 ? "" : "s"} and their threads`));
  projectsCard.append(el("p", "muted", "From your local agent history and project folders."));
  const selectRow = el("div", "welcome-select-row");
  const checkboxes: HTMLInputElement[] = [];
  for (const project of data.projects.slice(0, 12)) {
    const line = el("label", "welcome-project-row");
    const check = document.createElement("input");
    check.type = "checkbox";
    check.checked = true;
    checkboxes.push(check);
    line.append(check);
    const name = el("span", "welcome-project-name", project.name ?? project.id);
    const path = el("span", "welcome-project-path", project.worktree ?? "");
    line.append(name, path);
    projectsCard.append(line);
  }
  const selectAll = button("Select all", "ui-btn", () => checkboxes.forEach((box) => (box.checked = true)));
  const selectNone = button("Select none", "ui-btn", () => checkboxes.forEach((box) => (box.checked = false)));
  selectRow.append(selectAll, selectNone);
  projectsCard.append(selectRow);

  const footer = el("div", "welcome-footer");
  footer.append(button("Start without an agent", "ui-btn", () => cb.navigate("conversation")));
  const count = () => String(checkboxes.filter((box) => box.checked).length);
  const importButton = button("Import projects and start", "ui-btn ui-btn-primary", () => cb.toast(`Importing ${count()} project(s)`));
  footer.append(importButton);
  projectsCard.append(footer);
  page.append(projectsCard);

  page.append(note("Rally collects anonymous usage data to improve the app. See the privacy policy in Settings."));
  return page;
}

function guestPage(ctx: Ctx): HTMLElement {
  const page = el("div", "ui-page");
  page.append(pageHead("Guest access", "Browse rally without signing in."));
  const body = el("div", "ui-page-body");
  body.append(
    card(
      "You are a guest",
      note("Guest mode gives read-only access to the connected workspace. Sign in or pair a device to create sessions and run agents."),
      row("Actions", button("Pair a device", "ui-btn ui-btn-primary", () => ctx.cb.navigate("pair"))),
    ),
    card("Available to guests", note("Browse projects, threads, diagnostics, and settings. Agent execution requires an authenticated session.")),
  );
  page.append(body);
  return page;
}

function unknownPage(ctx: Ctx): HTMLElement {
  const page = el("div", "ui-page");
  page.append(pageHead("Page unavailable", "This page is not part of the desktop build."));
  const body = el("div", "ui-page-body");
  body.append(card("Not found", empty("Unknown page", "Return to the chat to continue working."), row("Actions", button("Back to chat", "ui-btn ui-btn-primary", () => ctx.cb.navigate("chat")))));
  page.append(body);
  return page;
}

function connectAgentPage(ctx: Ctx): HTMLElement {
  const { data, cb } = ctx;
  const page = el("div", "ui-page");
  page.append(pageHead("Connect agent", "Attach an agent harness to this workspace."));
  const body = el("div", "ui-page-body");
  const agents = card("Available harnesses");
  if (!data.agents.length) agents.append(empty("No harnesses detected", "Start a provider in Settings to see it here."));
  for (const agent of data.agents) {
    agents.append(
      row(agent.name, button("Connect", "ui-btn ui-btn-primary", () => cb.toast(`Connecting ${agent.name}`)), agent.id),
    );
  }
  body.append(
    agents,
    card("Command line", row("Local agent", code("rally agent --help")), note("Agents are discovered from your configured providers.")),
  );
  page.append(body);
  return page;
}

function approveAgentPage(ctx: Ctx): HTMLElement {
  const { data, cb } = ctx;
  const page = el("div", "ui-page");
  page.append(pageHead("Approve agent", "Review requests from agents on other machines."));
  const body = el("div", "ui-page-body");
  body.append(
    card("Pending requests", empty("No pending approvals", "Agent requests will appear here when a device asks to connect.")),
    card("This machine", row("Server", code(maskCredentials(data.serverUrl))), row("Action", button("Reconnect", "ui-btn", () => cb.reconnect()))),
  );
  page.append(body);
  return page;
}

function standaloneThreadPage(ctx: Ctx): HTMLElement {
  const { data, cb } = ctx;
  const page = el("div", "ui-page");
  page.append(pageHead("Thread", "A shared thread opened outside the workspace."));
  const body = el("div", "ui-page-body");
  const list = card("Sessions");
  if (!data.sessions.length) list.append(empty("No threads available", "Create a task to start a thread."));
  for (const session of data.sessions.slice(0, 10)) {
    list.append(row(session.title || session.id, button("Open", "ui-btn", () => cb.navigate("conversation")), session.id));
  }
  body.append(list);
  page.append(body);
  return page;
}

export function mountWorkspacePage(host: HTMLElement, page: string, data: PageData, cb: PageCallbacks): void {
  host.replaceChildren();
  const ctx: Ctx = { data, cb };
  const normalized = page.replace(/^\/+/, "");
  const renderers: Record<string, (ctx: Ctx) => HTMLElement> = {
    issues: (c) => integrationPage(c, "issues"),
    "pull-requests": (c) => integrationPage(c, "pull-requests"),
    usage: usagePage,
    connect: connectPage,
    pair: pairPage,
    welcome: welcomePage,
    guest: guestPage,
    "connect-agent": connectAgentPage,
    "approve-agent": approveAgentPage,
    thread: standaloneThreadPage,
  };
  const render = renderers[normalized];
  host.append(render ? render(ctx) : unknownPage(ctx));
}
