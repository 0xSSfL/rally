/**
 * Workspace-trust client — `GET /api/rally/workspace-trust?directory=`,
 * `POST …/grant`, `POST …/revoke`, `GET …/list`.
 *
 * A cloned project's own config (`rally.json`, `.opencode/…`) is
 * untrusted until the owner approves the exact executable definitions
 * in it. The server holds those definitions back and answers with a
 * prompt: the held list (already secret-masked server-side) plus a
 * fingerprint. Granting sends that fingerprint back; if the
 * definitions changed while the modal was open the server refuses
 * (`409`) and the caller re-prompts with the fresh list, so an
 * approval can never silently cover commands the owner did not see.
 *
 * "Continue restricted" is remembered per workspace+fingerprint for
 * this session only: reopening the same unchanged workspace does not
 * nag, but an edited definition (new fingerprint) prompts again.
 * Nothing here is persisted across launches — a fresh launch asks
 * again, like VS Code's restricted mode banner returning.
 */
import { api } from "./api";

export interface WorkspaceTrustHeld {
  kind: string;
  detail: string;
}

export interface WorkspaceTrustPrompt {
  workspace: string;
  fingerprint: string;
  held: WorkspaceTrustHeld[];
  /** Too large to fingerprint completely: cannot be approved. */
  truncated: boolean;
}

export interface WorkspaceTrustState {
  directory: string;
  trusted: boolean;
  prompt: WorkspaceTrustPrompt | null;
}

export interface WorkspaceTrustListEntry {
  workspace: string;
  directory: string;
  fingerprintPrefix: string;
}

/** Fired on `window` after a grant/revoke, with the new state. */
export const WORKSPACE_TRUST_CHANGED_EVENT = "rally:workspace-trust-changed";

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/**
 * Normalise a server payload, fail-closed: a malformed prompt reads as
 * "no prompt" only when the server explicitly said `trusted: true`;
 * anything else unparseable is rejected (`null`) so callers show an
 * error instead of guessing the workspace is safe.
 */
export function normalizeWorkspaceTrustState(
  payload: unknown,
): WorkspaceTrustState | null {
  if (!isRecord(payload)) return null;
  if (typeof payload.directory !== "string" || payload.directory === "") {
    return null;
  }
  if (payload.trusted === true) {
    return { directory: payload.directory, trusted: true, prompt: null };
  }
  if (payload.trusted !== false || !isRecord(payload.prompt)) return null;
  const prompt = payload.prompt;
  if (
    typeof prompt.workspace !== "string" ||
    typeof prompt.fingerprint !== "string" ||
    prompt.fingerprint === "" ||
    !Array.isArray(prompt.held)
  ) {
    return null;
  }
  const held: WorkspaceTrustHeld[] = [];
  for (const item of prompt.held) {
    if (!isRecord(item)) return null;
    if (typeof item.kind !== "string" || typeof item.detail !== "string") {
      return null;
    }
    held.push({ kind: item.kind, detail: item.detail });
  }
  if (held.length === 0) return null;
  return {
    directory: payload.directory,
    trusted: false,
    prompt: {
      workspace: prompt.workspace,
      fingerprint: prompt.fingerprint,
      held,
      truncated: prompt.truncated === true,
    },
  };
}

export function normalizeWorkspaceTrustList(
  payload: unknown,
): WorkspaceTrustListEntry[] | null {
  if (!isRecord(payload) || !Array.isArray(payload.trusted)) return null;
  const out: WorkspaceTrustListEntry[] = [];
  for (const item of payload.trusted) {
    if (!isRecord(item)) return null;
    if (
      typeof item.workspace !== "string" ||
      typeof item.directory !== "string" ||
      typeof item.fingerprintPrefix !== "string"
    ) {
      return null;
    }
    out.push({
      workspace: item.workspace,
      directory: item.directory,
      fingerprintPrefix: item.fingerprintPrefix,
    });
  }
  return out;
}

export interface WorkspaceTrustChangedDetail {
  state: WorkspaceTrustState;
  action: "grant" | "revoke";
}

function announce(
  state: WorkspaceTrustState,
  action: "grant" | "revoke",
): WorkspaceTrustState {
  if (typeof window !== "undefined") {
    window.dispatchEvent(
      new CustomEvent<WorkspaceTrustChangedDetail>(
        WORKSPACE_TRUST_CHANGED_EVENT,
        { detail: { state, action } },
      ),
    );
  }
  return state;
}

/** `GET /api/rally/workspace-trust?directory=` — throws on failure. */
export async function getWorkspaceTrust(
  directory: string,
): Promise<WorkspaceTrustState> {
  const state = normalizeWorkspaceTrustState(
    await api<unknown>(
      `/rally/workspace-trust?directory=${encodeURIComponent(directory)}`,
    ),
  );
  if (!state) throw new Error("The server answered without a trust state.");
  return state;
}

/**
 * `POST /api/rally/workspace-trust/grant` with the reviewed
 * fingerprint. A `409` (definitions changed) propagates so the caller
 * can re-fetch and re-prompt; nothing is granted optimistically.
 */
export async function grantWorkspaceTrust(
  directory: string,
  fingerprint: string,
): Promise<WorkspaceTrustState> {
  const state = normalizeWorkspaceTrustState(
    await api<unknown>("/rally/workspace-trust/grant", {
      method: "POST",
      body: { directory, fingerprint },
    }),
  );
  if (!state) throw new Error("The server answered without a trust state.");
  return announce(state, "grant");
}

/** `POST /api/rally/workspace-trust/revoke`. */
export async function revokeWorkspaceTrust(
  directory: string,
): Promise<WorkspaceTrustState> {
  const state = normalizeWorkspaceTrustState(
    await api<unknown>("/rally/workspace-trust/revoke", {
      method: "POST",
      body: { directory },
    }),
  );
  if (!state) throw new Error("The server answered without a trust state.");
  return announce(state, "revoke");
}

/** `GET /api/rally/workspace-trust/list` — Settings revoke list. */
export async function listTrustedWorkspaces(): Promise<
  WorkspaceTrustListEntry[]
> {
  const list = normalizeWorkspaceTrustList(
    await api<unknown>("/rally/workspace-trust/list"),
  );
  if (!list) throw new Error("The server answered without a trust list.");
  return list;
}

// ---------------------------------------------------------------------------
// "Continue restricted" memory (this session only)
// ---------------------------------------------------------------------------

const DECLINED_KEY = "rally:workspace-trust-declined";

function declinedSet(): Set<string> {
  try {
    const raw = sessionStorage.getItem(DECLINED_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return new Set(
      Array.isArray(parsed)
        ? parsed.filter((v): v is string => typeof v === "string")
        : [],
    );
  } catch {
    return new Set();
  }
}

function declineKey(directory: string, fingerprint: string): string {
  return `${directory}\n${fingerprint}`;
}

/** Remember a restricted continue for this exact definition set. */
export function rememberRestrictedContinue(
  directory: string,
  fingerprint: string,
): void {
  try {
    const set = declinedSet();
    set.add(declineKey(directory, fingerprint));
    sessionStorage.setItem(DECLINED_KEY, JSON.stringify([...set]));
  } catch {
    // Session storage unavailable: the modal may reappear on the next
    // project refresh, which is annoying but fail-safe.
  }
}

/** Whether the owner already chose restricted for this fingerprint. */
export function restrictedContinueRemembered(
  directory: string,
  fingerprint: string,
): boolean {
  return declinedSet().has(declineKey(directory, fingerprint));
}

/** Human label for a held kind, for the modal list. */
export function heldKindLabel(kind: string): string {
  switch (kind) {
    case "mcp":
      return "MCP server";
    case "plugin":
      return "Plugin";
    case "skill":
      return "Skills";
    case "agent":
      return "Agent";
    case "command":
      return "Command";
    case "permission":
      return "Permission";
    case "features":
      return "Features";
    case "shell":
      return "Shell";
    case "model":
      return "Model";
    case "provider":
      return "Provider";
    case "formatter":
      return "Formatter";
    case "lsp":
      return "Language server";
    case "instructions":
      return "Instructions";
    case "reference":
      return "References";
    case "settings":
      return "Settings";
    default:
      return kind;
  }
}
