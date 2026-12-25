/**
 * Bash sandbox client — `GET/POST /api/rally/sandbox` plus network
 * denials under `/api/rally/sandbox/denials`.
 *
 * Contract: `{ enabled, source, bwrapAvailable, detail, allowedDomains,
 * deniedDomains, allowLocalPorts, allowSshAgent, autoAllowBash,
 * landlockAvailable }`; POST accepts any subset and answers with the
 * full state. The sandbox is **always on by default**; there is no GUI activation toggle, only an advanced-config opt-out.
 * What happens without bubblewrap depends on `source`: on by default
 * (`source: "default"`) commands fall back to running unsandboxed with a
 * loud warning; explicitly turned on (`source: "config" | "env"`, e.g.
 * an explicit advanced-config enable) they are refused
 * (fail-closed), never silently run unsandboxed. The server is the
 * source of truth (no localStorage copy that could claim "sandboxed"
 * while the server runs commands unsandboxed), and the UI must say
 * which of the two is happening, plainly. Network is deny-by-default: only allowed
 * domains (exact or `*.domain`) and listed local ports are reachable,
 * and a blocked attempt is recorded as a denial the user can allow
 * (once / always) or deny, with an optional retry of the command.
 *
 * Parsing is tolerant of an older server that only sends the P1 fields
 * (`enabled`, `bwrapAvailable`, `detail`): missing P2+ fields read as
 * empty/off rather than breaking the settings page.
 */
import { api } from "./api";

export interface SandboxState {
  enabled: boolean;
  /**
   * How `enabled` was decided: `"default"` (on by default — loud
   * unsandboxed fallback where bubblewrap is unavailable), `"config"` /
   * `"env"` (explicit — fail-closed when on). Missing on an older server
   * reads as `"default"`, matching the server's own default.
   */
  source: string;
  bwrapAvailable: boolean;
  /** Server explanation (e.g. why bwrap is unavailable, install hint). */
  detail: string;
  /** Exact hosts or `*.domain` patterns sandboxed commands may reach. */
  allowedDomains: string[];
  /** Hosts/patterns blocked even if an allowed pattern would match. */
  deniedDomains: string[];
  /** Localhost ports sandboxed commands may connect to. */
  allowLocalPorts: number[];
  /** Expose the user's SSH agent socket inside the sandbox. */
  allowSshAgent: boolean;
  /** Run bash without asking for permission first (still sandboxed). */
  autoAllowBash: boolean;
  /** Kernel Landlock LSM usable as an extra filesystem layer. */
  landlockAvailable: boolean;
}

/** Any subset of the mutable fields, POSTed to `/rally/sandbox`. */
export type SandboxPatch = Partial<
  Pick<
    SandboxState,
    | "allowedDomains"
    | "deniedDomains"
    | "allowLocalPorts"
    | "allowSshAgent"
    | "autoAllowBash"
  >
>;

/** Fired on `window` after a successful update, with the new state. */
export const SANDBOX_CHANGED_EVENT = "rally:sandbox-changed";

function stringList(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value.filter((item): item is string => typeof item === "string" && item.trim() !== "");
}

function portList(value: unknown): number[] {
  if (!Array.isArray(value)) return [];
  return value.filter(
    (item): item is number =>
      typeof item === "number" && Number.isInteger(item) && item >= 1 && item <= 65535,
  );
}

/**
 * Normalise a server payload, fail-closed: only a literal `true` counts
 * as enabled/available, lists keep only well-typed entries, and a
 * payload that is not an object at all is rejected (`null`) rather
 * than guessed at. Missing P2+ fields (older server) default to
 * empty/off.
 */
export function normalizeSandboxState(payload: unknown): SandboxState | null {
  if (payload === null || typeof payload !== "object" || Array.isArray(payload)) {
    return null;
  }
  const record = payload as Record<string, unknown>;
  return {
    enabled: record.enabled === true,
    source:
      typeof record.source === "string" && record.source.trim() !== ""
        ? record.source.trim()
        : "default",
    bwrapAvailable: record.bwrapAvailable === true,
    detail: typeof record.detail === "string" ? record.detail : "",
    allowedDomains: stringList(record.allowedDomains),
    deniedDomains: stringList(record.deniedDomains),
    allowLocalPorts: portList(record.allowLocalPorts),
    allowSshAgent: record.allowSshAgent === true,
    autoAllowBash: record.autoAllowBash === true,
    landlockAvailable: record.landlockAvailable === true,
  };
}

/** `GET /api/rally/sandbox` — throws on failure so callers stay honest. */
export async function getSandboxState(): Promise<SandboxState> {
  const state = normalizeSandboxState(await api<unknown>("/rally/sandbox"));
  if (!state) throw new Error("The server answered without a sandbox state.");
  return state;
}

/**
 * `POST /api/rally/sandbox` with any subset of the mutable fields.
 * Uses the returned state; if the server answers without one, re-reads
 * with GET instead of assuming the change took effect. Nothing here is
 * optimistic — callers render only what this resolves with.
 */
export async function updateSandbox(patch: SandboxPatch): Promise<SandboxState> {
  const state = normalizeSandboxState(
    await api<unknown>("/rally/sandbox", { method: "POST", body: patch }),
  );
  const next = state ?? (await getSandboxState());
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent<SandboxState>(SANDBOX_CHANGED_EVENT, { detail: next }));
  }
  return next;
}


// ---------------------------------------------------------------------------
// Domain / port validation (client-side mirror of the server rules)
// ---------------------------------------------------------------------------

export type ValidationResult =
  | { ok: true; value: string }
  | { ok: false; error: string };

const LABEL = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;

function isValidHost(host: string): boolean {
  if (host.length === 0 || host.length > 253) return false;
  // Exact IPv4 is a legitimate allowlist entry.
  if (/^\d+\.\d+\.\d+\.\d+$/.test(host)) {
    return host.split(".").every((part) => Number(part) <= 255);
  }
  return host.split(".").every((label) => LABEL.test(label));
}

/**
 * Validate one allowed/denied entry: an exact host (`github.com`,
 * `localhost`, an IPv4 address) or a wildcard (`*.github.com`, which
 * needs at least two labels after the `*.`). Schemes, ports, paths and
 * bare `*` are rejected with a message the settings editor can show.
 * The value is normalised to lowercase without a trailing dot.
 */
export function validateDomainPattern(input: string): ValidationResult {
  const value = input.trim().toLowerCase().replace(/\.$/, "");
  if (!value) return { ok: false, error: "Enter a domain, e.g. github.com or *.github.com." };
  if (value.includes("://") || value.includes("/") || value.includes(":")) {
    return {
      ok: false,
      error: "Enter just the host — no scheme, port or path (e.g. github.com).",
    };
  }
  if (value.startsWith("*.")) {
    const rest = value.slice(2);
    if (!rest.includes(".") || !isValidHost(rest)) {
      return {
        ok: false,
        error: "A wildcard needs a full domain after it, e.g. *.github.com.",
      };
    }
    return { ok: true, value };
  }
  if (value.includes("*")) {
    return { ok: false, error: "Only a leading *. wildcard is supported, e.g. *.github.com." };
  }
  if (!isValidHost(value)) {
    return { ok: false, error: `"${value}" is not a valid host name.` };
  }
  return { ok: true, value };
}

export type PortValidationResult =
  | { ok: true; value: number }
  | { ok: false; error: string };

/** Validate one allow-local-ports entry: an integer in 1–65535. */
export function validateLocalPort(input: string): PortValidationResult {
  const text = input.trim();
  if (!/^\d+$/.test(text)) return { ok: false, error: "Enter a port number, e.g. 5432." };
  const value = Number(text);
  if (value < 1 || value > 65535) {
    return { ok: false, error: "Ports run from 1 to 65535." };
  }
  return { ok: true, value };
}

// ---------------------------------------------------------------------------
// Network denials
// ---------------------------------------------------------------------------

export interface SandboxDenial {
  id: string;
  host: string;
  port: number | null;
  command: string;
  cwd: string;
  workspace: string;
  sessionId: string;
  createdAt: string;
  /** `pending` until the user allows/denies; server-defined afterwards. */
  status: string;
}

export type DenialAction = "allow_once" | "always" | "deny";

export interface DenialResolution {
  denial: SandboxDenial | null;
  /** Shell id of the retried command, when the server re-ran it. */
  retryShellId?: string;
  /** Why the retry did not run, when the server reports one. */
  retryError?: string;
}

function textField(record: Record<string, unknown>, key: string): string {
  const value = record[key];
  if (typeof value === "string") return value;
  if (typeof value === "number") return String(value);
  return "";
}

/**
 * Normalise one denial row; rows without an id or host are dropped
 * (`null`) because there is nothing actionable to show for them.
 * Missing fields read as empty, a missing status as `pending`.
 */
export function normalizeDenial(payload: unknown): SandboxDenial | null {
  if (payload === null || typeof payload !== "object" || Array.isArray(payload)) return null;
  const record = payload as Record<string, unknown>;
  const id = textField(record, "id");
  const host = textField(record, "host");
  if (!id || !host) return null;
  const port =
    typeof record.port === "number" && Number.isInteger(record.port) ? record.port : null;
  return {
    id,
    host,
    port,
    command: textField(record, "command"),
    cwd: textField(record, "cwd"),
    workspace: textField(record, "workspace"),
    sessionId: textField(record, "sessionId"),
    createdAt: textField(record, "createdAt"),
    status: textField(record, "status") || "pending",
  };
}

/** Accept `{ denials: [...] }` (contract) or a bare array; else empty. */
export function normalizeDenials(payload: unknown): SandboxDenial[] {
  const list =
    payload !== null && typeof payload === "object" && !Array.isArray(payload)
      ? (payload as Record<string, unknown>).denials
      : payload;
  if (!Array.isArray(list)) return [];
  return list
    .map(normalizeDenial)
    .filter((denial): denial is SandboxDenial => denial !== null);
}

/** Only unresolved denials are shown as actionable cards. */
export function pendingDenials(denials: SandboxDenial[]): SandboxDenial[] {
  return denials.filter((denial) => denial.status === "pending");
}

/** `GET /api/rally/sandbox/denials`. */
export async function getSandboxDenials(): Promise<SandboxDenial[]> {
  return normalizeDenials(await api<unknown>("/rally/sandbox/denials"));
}

/**
 * `POST /api/rally/sandbox/denials/{id} { action, retry }`. The server
 * answers `{ denial, retryShellId?, retryError? }`; a malformed answer
 * still resolves (with a null denial) so the UI can report what it
 * does and does not know instead of pretending.
 */
export async function resolveSandboxDenial(
  id: string,
  action: DenialAction,
  retry: boolean,
): Promise<DenialResolution> {
  const payload = await api<unknown>(`/rally/sandbox/denials/${encodeURIComponent(id)}`, {
    method: "POST",
    body: { action, retry },
  });
  if (payload === null || typeof payload !== "object" || Array.isArray(payload)) {
    return { denial: null };
  }
  const record = payload as Record<string, unknown>;
  return {
    denial: normalizeDenial(record.denial),
    retryShellId: typeof record.retryShellId === "string" ? record.retryShellId : undefined,
    retryError: typeof record.retryError === "string" ? record.retryError : undefined,
  };
}

/** Card headline, e.g. `Sandbox blocked network: registry.npmjs.org:443`. */
export function denialTitle(denial: SandboxDenial): string {
  return `Sandbox blocked network: ${denial.host}${denial.port ? `:${denial.port}` : ""}`;
}

/** One-line command preview for the card; full text stays in `title`. */
export function truncateCommand(command: string, max = 140): string {
  const flat = command.replace(/\s+/g, " ").trim();
  return flat.length > max ? `${flat.slice(0, max - 1)}…` : flat;
}

// ---------------------------------------------------------------------------
// Badge + settings copy
// ---------------------------------------------------------------------------

export type SandboxBadgeKind = "sandboxed" | "unavailable";

export interface SandboxBadgeInfo {
  kind: SandboxBadgeKind;
  label: string;
  title: string;
}

/** True when the owner explicitly turned the sandbox on (fail-closed). */
export function sandboxExplicit(state: SandboxState): boolean {
  return state.enabled && state.source.trim().toLowerCase() !== "default";
}

/**
 * What the thread header shows. No badge while the sandbox is off (or
 * its state is unknown) — a badge must never imply protection that is
 * not there. Enabled-but-bwrap-missing is a warning, not "Sandboxed":
 * by default commands run unsandboxed with a warning, explicitly on
 * they are refused (fail-closed) until bubblewrap is available.
 */
export function sandboxBadge(state: SandboxState | null): SandboxBadgeInfo | null {
  if (!state?.enabled) return null;
  if (state.bwrapAvailable) {
    const domains = state.allowedDomains.length;
    const network =
      domains === 0
        ? "no network domains allowed"
        : `network limited to ${domains} allowed domain${domains === 1 ? "" : "s"}`;
    return {
      kind: "sandboxed",
      label: "Sandboxed",
      title: `This session's agent shell commands run in its own bubblewrap sandbox, bound to its worktree: workspace-only writes, ${network}. Terminal tabs are not sandboxed.`,
    };
  }
  return {
    kind: "unavailable",
    label: "Sandbox unavailable",
    title: sandboxExplicit(state)
      ? `Sandbox is explicitly on but bubblewrap is unavailable, so agent shell commands are refused (fail-closed) instead of running unsandboxed.${state.detail ? ` ${state.detail}` : ""}`
      : `Sandbox is on by default but bubblewrap is unavailable, so agent shell commands run UNSANDBOXED with a warning. Install bubblewrap for the jail, use the advanced config explicit enable to refuse instead of falling back.${state.detail ? ` ${state.detail}` : ""}`,
  };
}

/** Settings copy, kept here so tests pin the honest wording. */
export const SANDBOX_EXPLANATION =
  "Think of it as a locked room for the agent's shell commands: they can read system tools and write only inside the session workspace, while your home folder, credentials (like ~/.ssh) and the rest of the disk stay outside the room. Network access is deny-by-default — only the domains and local ports you allow below are reachable.";

export const SANDBOX_NOTES: readonly string[] = [
  "Missing bubblewrap: the sandbox is on by default, so if bubblewrap (bwrap) is missing or cannot start, agent shell commands run UNSANDBOXED with a loud warning instead of breaking. Set the explicit advanced-config enable and it becomes fail-closed: commands are refused with an explanation rather than running unsandboxed.",
  "Network is an allowlist: sandboxed commands can only reach the allowed domains (exact host or *.domain) and local ports listed here. Anything else is blocked and shows up as a card you can allow once, always allow, or deny — with a retry of the command.",
  "Denied domains win: a host on the denied list stays blocked even when a broader allowed pattern would match it.",
  "One sandbox per agent: every agent and subagent session gets its own sandbox instance bound to its worktree, and the policy above is inherited by all of them. Approvals are scoped to that session and host — allow-once covers only that session, while always-allow saves the host to the policy above.",
  "Shared workspace means shared files: sessions working in the same worktree see the same files. Separate sandbox instances isolate processes and network, not files inside a shared workspace.",
  "Terminal tabs are excluded: your own terminal stays your own shell, exactly like your desktop terminal. Only agent, automation and subagent shell commands are sandboxed.",
  "This reduces blast radius from mistakes and prompt injection; it is not a security boundary against a malicious repository.",
];

export const SANDBOX_SSH_WARNING =
  "Warning: sandboxed commands can use your SSH keys through the agent (git push, ssh) as you. The keys themselves stay outside, but anything in the sandbox can ask the agent to sign. Leave this off unless a task needs it.";

export const SANDBOX_AUTO_ALLOW_WARNING =
  "Warning: bash commands run without asking you first. They are still sandboxed, but a prompt-injected command no longer waits for your approval — only enable this if you trust the workspace and the allowlist above.";

export function sandboxUnavailableWarning(state: SandboxState): string | null {
  if (state.bwrapAvailable) return null;
  const detail = state.detail.trim();
  if (!state.enabled) {
    return `Bubblewrap is unavailable on this machine. The sandbox is off (opted out), so agent shell commands run unsandboxed; remove the advanced-config opt-out to return to the always-on default; an explicit advanced-config enable is fail-closed and commands would be refused until bubblewrap is fixed.${detail ? ` ${detail}` : ""}`;
  }
  return sandboxExplicit(state)
    ? `Bubblewrap is unavailable on this machine, so the sandbox cannot run. Because you turned it on explicitly, agent shell commands will be refused (fail-closed) until it is fixed — they are not running unsandboxed.${detail ? ` ${detail}` : ""}`
    : `Bubblewrap is unavailable on this machine, so the sandbox cannot run. It is on by default, so agent shell commands run UNSANDBOXED with a warning until bubblewrap is installed — set the explicit advanced-config enable to refuse instead of falling back.${detail ? ` ${detail}` : ""}`;
}
