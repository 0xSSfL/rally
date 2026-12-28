/**
 * Provider health (Phase 1a): passive observations from the server registry.
 * Unknown quota/slots are absent, never zeroes. No probing on read — actions
 * are explicit owner clicks only.
 */
import { api } from "./api";

export type ProviderHealthState =
  | "ok"
  | "rate_limited"
  | "quota_exhausted"
  | "auth_failed"
  | "overloaded"
  | "unreachable";

export interface ProviderQuotaWindow {
  remaining?: number;
  limit?: number;
  resetsAt?: number;
  source: string;
  fetchedAt: number;
  stale: boolean;
}

export interface ProviderHealthRow {
  providerID: string;
  account?: string;
  modelID: string;
  state: ProviderHealthState | string;
  available: boolean;
  retryAt?: number;
  remainingMs?: number;
  failures: number;
  lastOk?: number;
  lastError?: number;
  errorKind?: string;
  quota?: ProviderQuotaWindow;
  slots?: { limit: number; inUse: number; rpm?: number };
  nextFallback?: string;
}

export interface ProviderFailover {
  at: number;
  sessionId?: string;
  fromProvider: string;
  fromAccount?: string;
  fromModel: string;
  toProvider: string;
  toAccount?: string;
  toModel: string;
  reason: string;
  errorKind?: string;
  retryAt?: number;
}

export interface ProviderHealth {
  generatedAt: number;
  records: ProviderHealthRow[];
  nextChangeAt?: number;
  lastFailover?: ProviderFailover;
  chain: string[];
  failoverEnabled: boolean;
  exclusiveChain: boolean;
  allowedProviders: string[];
  freeOnly: boolean;
  maxCostPerMillion?: number;
  waitForReset: boolean;
  maxWaitMs: number;
}

export type ProviderHealthAction = "clear_cooldown" | "retry_now" | "test_provider";

export interface ProviderHealthActionOutcome {
  ok: boolean;
  message: string;
  health: ProviderHealth;
}

const EMPTY: ProviderHealth = { generatedAt: 0, records: [], chain: [], failoverEnabled: false, exclusiveChain: true, allowedProviders: [], freeOnly: false, waitForReset: true, maxWaitMs: 7_200_000 };

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function num(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

function str(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

/** Validate the wire payload; malformed rows are dropped, never invented. */
export function parseProviderHealth(value: unknown): ProviderHealth {
  if (!isRecord(value)) return EMPTY;
  const records: ProviderHealthRow[] = [];
  if (Array.isArray(value.records)) {
    for (const raw of value.records) {
      if (!isRecord(raw)) continue;
      const providerID = str(raw.providerID);
      const modelID = str(raw.modelID);
      const state = str(raw.state);
      if (!providerID || !modelID || !state) continue;
      const quotaRaw = isRecord(raw.quota) ? raw.quota : undefined;
      const slotsRaw = isRecord(raw.slots) ? raw.slots : undefined;
      records.push({
        providerID,
        account: str(raw.account),
        modelID,
        state,
        available: raw.available === true,
        retryAt: num(raw.retryAt),
        remainingMs: num(raw.remainingMs),
        failures: num(raw.failures) ?? 0,
        lastOk: num(raw.lastOk),
        lastError: num(raw.lastError),
        errorKind: str(raw.errorKind),
        quota: quotaRaw
          ? {
              remaining: num(quotaRaw.remaining),
              limit: num(quotaRaw.limit),
              resetsAt: num(quotaRaw.resetsAt),
              source: str(quotaRaw.source) ?? "unknown",
              fetchedAt: num(quotaRaw.fetchedAt) ?? 0,
              stale: quotaRaw.stale === true,
            }
          : undefined,
        slots:
          slotsRaw && num(slotsRaw.limit) !== undefined
            ? { limit: num(slotsRaw.limit)!, inUse: num(slotsRaw.inUse) ?? 0, rpm: num(slotsRaw.rpm) }
            : undefined,
        nextFallback: str(raw.nextFallback),
      });
    }
  }
  const failoverRaw = isRecord(value.lastFailover) ? value.lastFailover : undefined;
  const lastFailover: ProviderFailover | undefined =
    failoverRaw && str(failoverRaw.fromModel) && str(failoverRaw.toModel)
      ? {
          at: num(failoverRaw.at) ?? 0,
          sessionId: str(failoverRaw.sessionId),
          fromProvider: str(failoverRaw.fromProvider) ?? "",
          fromAccount: str(failoverRaw.fromAccount),
          fromModel: str(failoverRaw.fromModel)!,
          toProvider: str(failoverRaw.toProvider) ?? "",
          toAccount: str(failoverRaw.toAccount),
          toModel: str(failoverRaw.toModel)!,
          reason: str(failoverRaw.reason) ?? "other",
          errorKind: str(failoverRaw.errorKind),
          retryAt: num(failoverRaw.retryAt),
        }
      : undefined;
  return {
    generatedAt: num(value.generatedAt) ?? 0,
    records,
    nextChangeAt: num(value.nextChangeAt),
    lastFailover,
    chain: Array.isArray(value.chain) ? value.chain.filter((c): c is string => typeof c === "string") : [],
    failoverEnabled: value.failoverEnabled === true,
    exclusiveChain: value.exclusiveChain !== false,
    allowedProviders: Array.isArray(value.allowedProviders) ? value.allowedProviders.filter((c): c is string => typeof c === "string") : [],
    freeOnly: value.freeOnly === true,
    maxCostPerMillion: num(value.maxCostPerMillion),
    waitForReset: value.waitForReset !== false,
    maxWaitMs: num(value.maxWaitMs) ?? 7_200_000,
  };
}

export async function fetchProviderHealth(): Promise<ProviderHealth> {
  return parseProviderHealth(await api<unknown>("/rally/provider-health"));
}

export async function providerHealthAction(
  action: ProviderHealthAction,
  row: Pick<ProviderHealthRow, "providerID" | "account" | "modelID">,
): Promise<ProviderHealthActionOutcome> {
  const raw = await api<unknown>("/rally/provider-health/action", {
    method: "POST",
    body: { action, providerID: row.providerID, account: row.account, modelID: row.modelID },
  });
  const record = isRecord(raw) ? raw : {};
  return {
    ok: record.ok === true,
    message: str(record.message) ?? "No result reported",
    health: parseProviderHealth(record.health),
  };
}

export function healthStateLabel(state: string): string {
  switch (state) {
    case "ok":
      return "Healthy";
    case "rate_limited":
      return "Rate limited";
    case "quota_exhausted":
      return "Quota exhausted";
    case "auth_failed":
      return "Auth failed";
    case "overloaded":
      return "Overloaded";
    case "unreachable":
      return "Unreachable";
    default:
      return state;
  }
}

export function reasonLabel(reason: string): string {
  switch (reason) {
    case "rate_limit":
      return "rate limit";
    case "quota":
      return "quota exhausted";
    case "auth":
      return "auth failed";
    case "overloaded":
      return "overloaded";
    case "unreachable":
      return "unreachable";
    case "timeout":
      return "timeout";
    default:
      return reason;
  }
}

/**
 * `retry 00:16 · in 42m` from an epoch-ms retry instant; empty when
 * unknown/past. Under ten minutes it counts seconds (`in 3m 05s`, `in 42s`)
 * so a 1s UI tick visibly counts down to the reset.
 */
export function retryLabel(retryAt: number | undefined, now: number): string {
  if (!retryAt || retryAt <= now) return "";
  const clock = new Date(retryAt).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const seconds = Math.ceil((retryAt - now) / 1000);
  const wait =
    seconds < 60
      ? `${seconds}s`
      : seconds < 600
        ? `${Math.floor(seconds / 60)}m ${String(seconds % 60).padStart(2, "0")}s`
        : Math.ceil(seconds / 60) >= 60
          ? `${Math.floor(Math.ceil(seconds / 60) / 60)}h ${Math.ceil(seconds / 60) % 60}m`
          : `${Math.ceil(seconds / 60)}m`;
  return `retry ${clock} · in ${wait}`;
}

export function rowLabel(row: Pick<ProviderHealthRow, "providerID" | "account" | "modelID">): string {
  return row.account ? `${row.providerID}/${row.account} / ${row.modelID}` : `${row.providerID} / ${row.modelID}`;
}

/** The health row for the composer's selected model, if one was observed. */
export function healthForModel(
  health: ProviderHealth | null,
  providerID: string | undefined,
  modelID: string | undefined,
): ProviderHealthRow | undefined {
  if (!health || !providerID || !modelID) return undefined;
  return health.records.find((row) => row.providerID === providerID && row.modelID === modelID);
}

/** Parse a transcript failover synthetic (`metadata.notice === "provider-failover"`). */
export function parseFailoverNotice(message: {
  type?: string;
  metadata?: Record<string, unknown>;
}): ProviderFailover | null {
  if (message.type !== "synthetic" || !isRecord(message.metadata)) return null;
  if (message.metadata.notice !== "provider-failover") return null;
  const raw = isRecord(message.metadata.failover) ? message.metadata.failover : null;
  if (!raw) return null;
  const fromModel = str(raw.from_model) ?? str(raw.fromModel);
  const toModel = str(raw.to_model) ?? str(raw.toModel);
  if (!fromModel || !toModel) return null;
  return {
    at: num(raw.at) ?? 0,
    sessionId: str(raw.session_id) ?? str(raw.sessionId),
    fromProvider: str(raw.from_provider) ?? str(raw.fromProvider) ?? "",
    fromAccount: str(raw.from_account) ?? str(raw.fromAccount),
    fromModel,
    toProvider: str(raw.to_provider) ?? str(raw.toProvider) ?? "",
    toAccount: str(raw.to_account) ?? str(raw.toAccount),
    toModel,
    reason: str(raw.reason) ?? "other",
    errorKind: str(raw.error_kind) ?? str(raw.errorKind),
    retryAt: num(raw.retry_at) ?? num(raw.retryAt),
  };
}

export function failoverLine(event: ProviderFailover, now: number): string {
  const from = event.fromProvider ? `${event.fromProvider}/${event.fromModel}` : event.fromModel;
  const to = event.toProvider ? `${event.toProvider}/${event.toModel}` : event.toModel;
  const retry = retryLabel(event.retryAt, now);
  return `Switched ${from} → ${to} · ${reasonLabel(event.reason)}${retry ? ` · ${retry}` : ""}`;
}
