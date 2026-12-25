/**
 * Memory (Obsidian) learning loop client.
 *
 * The control server is the authority: config (vault path, retrieval /
 * reviewed write-back / lesson-capture opt-ins, per-environment grants)
 * lives in `memory.json` on this PC and is enforced server-side, so a
 * client cannot grant itself or an environment access. localStorage only
 * mirrors the last known values so the page renders instantly and an
 * older server degrades to honest local preferences.
 *
 * Everything defaults **off** (opt-in). The vault is never copied to an
 * environment: remote sessions search/propose through the control proxy
 * and receive excerpt-capped answers, never files.
 */
import { api } from "./api";

const VAULT_PATH_KEY = "rally.memory.vault-path";
const RETRIEVAL_KEY = "rally.memory.retrieval";
const WRITEBACK_KEY = "rally.memory.reviewed-writeback";
const LESSON_KEY = "rally.memory.lesson-capture";

export interface MemoryConfig {
  vaultPath: string;
  retrievalEnabled: boolean;
  writebackEnabled: boolean;
  lessonCaptureEnabled: boolean;
  environmentAccess: Record<string, boolean>;
  decayHalfLifeDays: number;
  proposalTtlDays: number;
}

export const DEFAULT_MEMORY_CONFIG: MemoryConfig = {
  vaultPath: "",
  retrievalEnabled: false,
  writebackEnabled: false,
  lessonCaptureEnabled: false,
  environmentAccess: {},
  decayHalfLifeDays: 180,
  proposalTtlDays: 30,
};

/** Normalize whatever the server answered into a complete config. */
export function normalizeMemoryConfig(raw: unknown): MemoryConfig {
  if (!raw || typeof raw !== "object") return { ...DEFAULT_MEMORY_CONFIG };
  const row = raw as Record<string, unknown>;
  const access: Record<string, boolean> = {};
  if (row.environmentAccess && typeof row.environmentAccess === "object") {
    for (const [name, enabled] of Object.entries(
      row.environmentAccess as Record<string, unknown>,
    )) {
      if (enabled === true) access[name] = true;
    }
  }
  return {
    vaultPath: typeof row.vaultPath === "string" ? row.vaultPath : "",
    retrievalEnabled: row.retrievalEnabled === true,
    writebackEnabled: row.writebackEnabled === true,
    lessonCaptureEnabled: row.lessonCaptureEnabled === true,
    environmentAccess: access,
    decayHalfLifeDays:
      typeof row.decayHalfLifeDays === "number" ? row.decayHalfLifeDays : 180,
    proposalTtlDays:
      typeof row.proposalTtlDays === "number" ? row.proposalTtlDays : 30,
  };
}

export async function fetchMemoryConfig(): Promise<MemoryConfig> {
  const config = normalizeMemoryConfig(await api<unknown>("/rally/memory/config"));
  mirrorMemoryConfig(config);
  return config;
}

export async function saveMemoryConfig(
  config: MemoryConfig,
): Promise<MemoryConfig> {
  const saved = normalizeMemoryConfig(
    await api<unknown>("/rally/memory/config", { method: "PUT", body: config }),
  );
  mirrorMemoryConfig(saved);
  return saved;
}

export interface MemoryProposal {
  id: string;
  kind: string;
  title: string;
  body: string;
  targetPath: string;
  environmentId?: string | null;
  sessionId?: string | null;
  evidence: string[];
  status: string;
  createdMs: number;
  expiresMs: number;
  conflictWith: string[];
  decidedMs?: number | null;
  decisionNote?: string | null;
  savedPath?: string | null;
}

export interface MemoryQueue {
  proposals: MemoryProposal[];
  recentlySaved: MemoryProposal[];
}

export async function fetchMemoryQueue(): Promise<MemoryQueue> {
  const raw = await api<Partial<MemoryQueue>>("/rally/memory/proposals");
  return {
    proposals: Array.isArray(raw?.proposals) ? raw.proposals : [],
    recentlySaved: Array.isArray(raw?.recentlySaved) ? raw.recentlySaved : [],
  };
}

export async function decideMemoryProposal(
  id: string,
  decision: "approve" | "reject",
  force = false,
): Promise<MemoryProposal> {
  return api<MemoryProposal>(
    `/rally/memory/proposals/${encodeURIComponent(id)}/decision`,
    { method: "POST", body: { decision, force } },
  );
}

// ---------------------------------------------------------------------------
// localStorage mirror (rendering fallback only — never the authority)
// ---------------------------------------------------------------------------

function mirrorMemoryConfig(config: MemoryConfig): void {
  try {
    if (config.vaultPath) localStorage.setItem(VAULT_PATH_KEY, config.vaultPath);
    else localStorage.removeItem(VAULT_PATH_KEY);
    localStorage.setItem(RETRIEVAL_KEY, config.retrievalEnabled ? "1" : "0");
    localStorage.setItem(WRITEBACK_KEY, config.writebackEnabled ? "1" : "0");
    localStorage.setItem(LESSON_KEY, config.lessonCaptureEnabled ? "1" : "0");
  } catch {
    // Storage unavailable; server config still holds the truth.
  }
}

export function memoryVaultPath(): string {
  try {
    return localStorage.getItem(VAULT_PATH_KEY) ?? "";
  } catch {
    return "";
  }
}

export function setMemoryVaultPath(path: string): void {
  try {
    if (path.trim()) localStorage.setItem(VAULT_PATH_KEY, path.trim());
    else localStorage.removeItem(VAULT_PATH_KEY);
  } catch {
    // See mirrorMemoryConfig.
  }
}

/** Read-only retrieval opt-in. Default **off** until the owner enables it. */
export function memoryRetrievalEnabled(): boolean {
  try {
    return localStorage.getItem(RETRIEVAL_KEY) === "1";
  } catch {
    return false;
  }
}

export function setMemoryRetrievalEnabled(enabled: boolean): void {
  try {
    localStorage.setItem(RETRIEVAL_KEY, enabled ? "1" : "0");
  } catch {
    // See mirrorMemoryConfig.
  }
}

/** Reviewed write-back opt-in. Default **off**. */
export function memoryWritebackEnabled(): boolean {
  try {
    return localStorage.getItem(WRITEBACK_KEY) === "1";
  } catch {
    return false;
  }
}

export function setMemoryWritebackEnabled(enabled: boolean): void {
  try {
    localStorage.setItem(WRITEBACK_KEY, enabled ? "1" : "0");
  } catch {
    // See mirrorMemoryConfig.
  }
}

/** Session-end lesson capture opt-in. Default **off**. */
export function memoryLessonCaptureEnabled(): boolean {
  try {
    return localStorage.getItem(LESSON_KEY) === "1";
  } catch {
    return false;
  }
}

export function setMemoryLessonCaptureEnabled(enabled: boolean): void {
  try {
    localStorage.setItem(LESSON_KEY, enabled ? "1" : "0");
  } catch {
    // See mirrorMemoryConfig.
  }
}
