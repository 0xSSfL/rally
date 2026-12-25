/**
 * The selected environment, shared by the startup gate, the project dialog
 * and the thread header badge.
 *
 * Semantics (the control/hands architecture): this PC is the **control** machine —
 * Rally config, providers and credentials live here. An **environment** is
 * where work happens: workspace files, sessions and execution on that
 * machine. Selecting an environment never moves config or secrets to it.
 */
import type { EnvironmentInfo, EnvironmentStatus } from "./api";

export const ENVIRONMENT_KEY = "rally.startup.environment";
export const ENVIRONMENT_NAME_KEY = "rally.startup.environment-name";

/** The environment chosen at startup (id + display name), default Local. */
export function selectedEnvironment(): { id: string; name: string } {
  try {
    const id = localStorage.getItem(ENVIRONMENT_KEY) ?? "local";
    const name =
      localStorage.getItem(ENVIRONMENT_NAME_KEY) ?? (id === "local" ? "Local" : id);
    return { id, name };
  } catch {
    return { id: "local", name: "Local" };
  }
}

export function rememberEnvironment(id: string, name: string): void {
  try {
    localStorage.setItem(ENVIRONMENT_KEY, id);
    localStorage.setItem(ENVIRONMENT_NAME_KEY, name);
  } catch {
    // Storage unavailable: the choice still holds for this session's UI
    // through component state where it was made.
  }
}

export function environmentStatusLabel(status: EnvironmentStatus): string {
  switch (status) {
    case "connected":
      return "Connected";
    case "available":
      return "Available";
    case "offline":
      return "Offline";
    case "unknown":
      return "Not tested";
  }
}

/** Where this environment's workspace lives, in one honest line. */
export function environmentWorkspaceLine(environment: EnvironmentInfo): string {
  if (environment.kind === "local") return "Workspace on this PC (control)";
  if (environment.kind === "url")
    return `Workspace on ${environment.name} · ${environment.url ?? ""}`.trim();
  if (environment.kind === "ssh")
    return `Workspace on ${environment.name} · ssh ${environment.ssh ?? ""}`.trim();
  return `Workspace on ${environment.name} · Connect relay`;
}

/**
 * Whether this client can create a project in the environment today:
 * Local always, a URL environment by asking its server directly.
 * SSH/relay have no address the client can dial yet.
 */
export function canCreateProjectIn(environment: EnvironmentInfo): boolean {
  return environment.kind === "local" || (environment.kind === "url" && Boolean(environment.url));
}

const MEMORY_ACCESS_KEY = "rally.environments.memory-access";

/**
 * Per-environment Obsidian/memory access, persisted on the control machine.
 * Default **off** (safer): an environment's sessions may only query/write
 * long-term memory through the control proxy — with reviewed write-back —
 * when the owner explicitly enables it here. The vault itself never leaves
 * the control machine and is never copied wholesale to a server.
 */
export function environmentMemoryAccess(id: string): boolean {
  try {
    const raw = localStorage.getItem(MEMORY_ACCESS_KEY);
    if (!raw) return false;
    const parsed: unknown = JSON.parse(raw);
    return (
      parsed !== null &&
      typeof parsed === "object" &&
      (parsed as Record<string, unknown>)[id] === true
    );
  } catch {
    return false;
  }
}

export function setEnvironmentMemoryAccess(id: string, enabled: boolean): void {
  try {
    const raw = localStorage.getItem(MEMORY_ACCESS_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : {};
    const record =
      parsed !== null && typeof parsed === "object"
        ? { ...(parsed as Record<string, unknown>) }
        : {};
    if (enabled) record[id] = true;
    else delete record[id];
    localStorage.setItem(MEMORY_ACCESS_KEY, JSON.stringify(record));
  } catch {
    // Storage unavailable: the toggle still reflects this session's choice
    // through component state.
  }
}
