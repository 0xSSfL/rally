/**
 * Local-model presets: one-click, user-editable bundles for models Rally
 * already discovers on this machine (LM Studio, Ollama, vLLM — see
 * `rally_core::local_providers`). A preset can only name those three
 * providers, so applying one can never fall back to a cloud or paid model;
 * the server enforces the same rule (`rally_local_presets.rs`).
 *
 * Honesty rules for settings:
 * - Model + reasoning effort actually apply (default-model pref + the
 *   composer's persisted variant), and only when the catalog offers the
 *   effort variant. Local discovery currently reports no variants, so
 *   effort normally shows as unsupported — never invented.
 * - Temperature, context size and the system/task template are recorded
 *   with the preset but Rally has no per-thread consumer for them yet;
 *   the UI labels them "recorded, not applied" instead of implying they
 *   take effect. Set temperature/context in the local server itself.
 * - Capabilities come from the catalog row exactly as discovery reported
 *   them. "Not reported" is shown as such; nothing is upgraded to a yes.
 */
import { api, type ModelInfo } from "./api";
import { variantIds } from "./modelVariants";

export const LOCAL_PROVIDER_IDS = ["lmstudio", "ollama", "vllm"] as const;
export type LocalProviderId = (typeof LOCAL_PROVIDER_IDS)[number];

export const LOCAL_PROVIDER_NAMES: Record<LocalProviderId, string> = {
  lmstudio: "LM Studio",
  ollama: "Ollama",
  vllm: "vLLM",
};

/** Default local origins discovery probes (shown when nothing is found). */
export const LOCAL_PROVIDER_ORIGINS: Record<LocalProviderId, string> = {
  lmstudio: "http://127.0.0.1:1234",
  ollama: "http://127.0.0.1:11434",
  vllm: "http://127.0.0.1:8000",
};

export function isLocalProviderId(value: string | undefined): value is LocalProviderId {
  return LOCAL_PROVIDER_IDS.includes(value as LocalProviderId);
}

export interface LocalPreset {
  id: string;
  name: string;
  providerId: LocalProviderId;
  modelId: string;
  effort?: string;
  temperature?: number;
  contextTokens?: number;
  template: string;
  createdAt: number;
  updatedAt: number;
}

export interface LocalPresetSelection {
  /** Catalog model id (`ModelInfo.id`), as persisted in the prefs pair. */
  defaultModel: string;
  /** Provider of `defaultModel`; absent only for a legacy bare selection. */
  providerId?: string;
  effort?: string;
}

export interface LocalPresetsState {
  presets: LocalPreset[];
  activePresetId?: string;
  previousSelection?: LocalPresetSelection;
}

export interface LocalPresetProbeResult {
  providerId: string;
  endpoint: string;
  reachable: boolean;
  pingMs?: number;
  firstTokenMs?: number;
  modelFound?: boolean;
  message: string;
}

// ---------------------------------------------------------------------------
// Parsing (defensive: an older server may omit fields)
// ---------------------------------------------------------------------------

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asPositiveNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value > 0 ? value : undefined;
}

export function parseLocalPresetsState(payload: unknown): LocalPresetsState {
  const root = asRecord(payload) ?? {};
  const presets: LocalPreset[] = [];
  for (const entry of Array.isArray(root.presets) ? root.presets : []) {
    const row = asRecord(entry);
    if (!row || typeof row.id !== "string" || !row.id) continue;
    if (typeof row.providerId !== "string" || !isLocalProviderId(row.providerId)) continue;
    if (typeof row.modelId !== "string" || !row.modelId) continue;
    presets.push({
      id: row.id,
      name: typeof row.name === "string" && row.name ? row.name : row.modelId,
      providerId: row.providerId,
      modelId: row.modelId,
      ...(typeof row.effort === "string" && row.effort ? { effort: row.effort } : {}),
      ...(typeof row.temperature === "number" && Number.isFinite(row.temperature)
        ? { temperature: row.temperature }
        : {}),
      ...(asPositiveNumber(row.contextTokens)
        ? { contextTokens: Math.floor(row.contextTokens as number) }
        : {}),
      template: typeof row.template === "string" ? row.template : "",
      createdAt: typeof row.createdAt === "number" ? row.createdAt : 0,
      updatedAt: typeof row.updatedAt === "number" ? row.updatedAt : 0,
    });
  }
  const previous = asRecord(root.previousSelection);
  return {
    presets,
    ...(typeof root.activePresetId === "string" && root.activePresetId
      ? { activePresetId: root.activePresetId }
      : {}),
    ...(previous
      ? {
          previousSelection: {
            defaultModel: typeof previous.defaultModel === "string" ? previous.defaultModel : "",
            ...(typeof previous.providerId === "string" && previous.providerId
              ? { providerId: previous.providerId }
              : {}),
            ...(typeof previous.effort === "string" && previous.effort
              ? { effort: previous.effort }
              : {}),
          },
        }
      : {}),
  };
}

export function parseProbeResult(payload: unknown): LocalPresetProbeResult {
  const root = asRecord(payload) ?? {};
  return {
    providerId: typeof root.providerId === "string" ? root.providerId : "",
    endpoint: typeof root.endpoint === "string" ? root.endpoint : "",
    reachable: root.reachable === true,
    ...(asPositiveNumber(root.pingMs) !== undefined || root.pingMs === 0
      ? { pingMs: root.pingMs as number }
      : {}),
    ...(asPositiveNumber(root.firstTokenMs) !== undefined || root.firstTokenMs === 0
      ? { firstTokenMs: root.firstTokenMs as number }
      : {}),
    ...(typeof root.modelFound === "boolean" ? { modelFound: root.modelFound } : {}),
    message: typeof root.message === "string" ? root.message : "",
  };
}

// ---------------------------------------------------------------------------
// API
// ---------------------------------------------------------------------------

export async function fetchLocalPresets(): Promise<LocalPresetsState> {
  return parseLocalPresetsState(await api<unknown>("/rally/local-presets"));
}

export interface LocalPresetSavePayload {
  id?: string;
  name: string;
  providerId: LocalProviderId;
  modelId: string;
  effort?: string;
  temperature?: number;
  contextTokens?: number;
  template: string;
}

export async function saveLocalPreset(
  payload: LocalPresetSavePayload,
): Promise<LocalPresetsState> {
  return parseLocalPresetsState(
    await api<unknown>("/rally/local-presets", { method: "POST", body: payload }),
  );
}

export async function deleteLocalPreset(id: string): Promise<LocalPresetsState> {
  return parseLocalPresetsState(
    await api<unknown>(`/rally/local-presets/${encodeURIComponent(id)}`, { method: "DELETE" }),
  );
}

export async function applyLocalPreset(
  id: string,
  currentSelection: LocalPresetSelection,
): Promise<LocalPresetsState> {
  return parseLocalPresetsState(
    await api<unknown>("/rally/local-presets/apply", {
      method: "POST",
      body: { id, currentSelection },
    }),
  );
}

export async function revertLocalPreset(): Promise<LocalPresetsState> {
  return parseLocalPresetsState(
    await api<unknown>("/rally/local-presets/revert", { method: "POST", body: {} }),
  );
}

export async function probeLocalPreset(
  providerId: LocalProviderId,
  modelId: string | undefined,
  firstToken: boolean,
): Promise<LocalPresetProbeResult> {
  return parseProbeResult(
    await api<unknown>("/rally/local-presets/probe", {
      method: "POST",
      body: { providerId, ...(modelId ? { modelId } : {}), firstToken },
    }),
  );
}

// ---------------------------------------------------------------------------
// Discovered local models + capability honesty
// ---------------------------------------------------------------------------

/** Catalog rows that came from local discovery, grouped by provider. */
export function localModelsByProvider(
  models: readonly ModelInfo[],
): Record<LocalProviderId, ModelInfo[]> {
  const grouped: Record<LocalProviderId, ModelInfo[]> = { lmstudio: [], ollama: [], vllm: [] };
  for (const model of models) {
    if (isLocalProviderId(model.providerID)) grouped[model.providerID].push(model);
  }
  return grouped;
}

/**
 * The id a preset stores: the provider-side id the local server lists
 * (`modelID` when it differs from the catalog `id`). Distinct from the
 * persisted default-model selection, which uses the catalog id + provider
 * (see {@link planApply}).
 */
export function modelIdOf(model: ModelInfo): string {
  return model.modelID ?? model.id;
}

export type CapabilityState = "supported" | "not-reported";

export interface CapabilityReport {
  tools: CapabilityState;
  vision: CapabilityState;
  /** Reasoning-effort variant ids the catalog offers (empty = unsupported). */
  efforts: string[];
  /** Catalog context limit; discovery leaves the 200k default in place when
   *  the server did not report one, so this may be a default, not a fact. */
  contextTokens?: number;
  /** Temperature support is never reported for discovered local models. */
  temperature: CapabilityState;
}

export function capabilityReport(model: ModelInfo | undefined): CapabilityReport {
  if (!model) {
    return { tools: "not-reported", vision: "not-reported", efforts: [], temperature: "not-reported" };
  }
  const input = model.capabilities?.input ?? [];
  const context = model.limit?.context ?? model.contextLength;
  return {
    tools: model.capabilities?.tools === true ? "supported" : "not-reported",
    vision: input.includes("image") ? "supported" : "not-reported",
    efforts: variantIds(model.variants),
    ...(typeof context === "number" && context > 0 ? { contextTokens: context } : {}),
    temperature: "not-reported",
  };
}

/** Find the catalog row a preset names (undefined once the server is gone). */
export function catalogRowFor(
  preset: Pick<LocalPreset, "providerId" | "modelId">,
  models: readonly ModelInfo[],
): ModelInfo | undefined {
  return models.find(
    (model) => model.providerID === preset.providerId && modelIdOf(model) === preset.modelId,
  );
}

// ---------------------------------------------------------------------------
// Form validation (mirrors the server; the server is the authority)
// ---------------------------------------------------------------------------

export interface LocalPresetForm {
  id?: string;
  name: string;
  providerId: LocalProviderId;
  modelId: string;
  effort: string;
  temperature: string;
  contextTokens: string;
  template: string;
}

export function formForPreset(preset: LocalPreset): LocalPresetForm {
  return {
    id: preset.id,
    name: preset.name,
    providerId: preset.providerId,
    modelId: preset.modelId,
    effort: preset.effort ?? "",
    temperature: preset.temperature !== undefined ? String(preset.temperature) : "",
    contextTokens: preset.contextTokens !== undefined ? String(preset.contextTokens) : "",
    template: preset.template,
  };
}

export type LocalPresetFormErrors = Partial<
  Record<"name" | "modelId" | "effort" | "temperature" | "contextTokens" | "template", string>
>;

export function validatePresetForm(
  form: LocalPresetForm,
  efforts: readonly string[],
): LocalPresetFormErrors {
  const errors: LocalPresetFormErrors = {};
  if (!form.name.trim()) errors.name = "Give the preset a name.";
  if (form.name.trim().length > 80) errors.name = "At most 80 characters.";
  if (!form.modelId.trim()) errors.modelId = "Pick a discovered local model.";
  if (/\s/.test(form.modelId.trim())) errors.modelId = "Model IDs can't contain spaces.";
  if (form.effort && !efforts.includes(form.effort)) {
    errors.effort =
      efforts.length === 0
        ? "This model reports no reasoning-effort variants, so effort can't be set."
        : `Pick one of: ${efforts.join(", ")}.`;
  }
  if (form.temperature.trim()) {
    const value = Number(form.temperature);
    if (!Number.isFinite(value) || value < 0 || value > 2) {
      errors.temperature = "Temperature must be between 0 and 2, or blank.";
    }
  }
  if (form.contextTokens.trim()) {
    const value = Number(form.contextTokens);
    if (!Number.isInteger(value) || value <= 0) {
      errors.contextTokens = "Context must be a positive whole number of tokens, or blank.";
    }
  }
  if (form.template.length > 20_000) errors.template = "At most 20,000 characters.";
  return errors;
}

export function buildSavePayload(form: LocalPresetForm): LocalPresetSavePayload {
  return {
    ...(form.id ? { id: form.id } : {}),
    name: form.name.trim(),
    providerId: form.providerId,
    modelId: form.modelId.trim(),
    ...(form.effort ? { effort: form.effort } : {}),
    ...(form.temperature.trim() ? { temperature: Number(form.temperature) } : {}),
    ...(form.contextTokens.trim() ? { contextTokens: Number(form.contextTokens) } : {}),
    template: form.template,
  };
}

// ---------------------------------------------------------------------------
// Apply / revert selection logic (pure; the component performs the writes)
// ---------------------------------------------------------------------------

/**
 * What applying `preset` does to the client selection, given the catalog.
 * `warnings` names anything recorded-but-not-applied or ambiguous, so the
 * UI can say it plainly instead of implying a clean switch.
 */
export interface ApplyPlan {
  /**
   * New default-model pref: the catalog id (`ModelInfo.id`, the composer's
   * convention) when the row is discovered, else the preset's provider-side
   * id (the composer normalizes it within the provider once the row
   * returns — see lib/modelSelection.ts).
   */
  defaultModel: string;
  /**
   * Provider persisted together with `defaultModel`. Ids are not unique
   * across providers, so the pair is what keeps a local preset from
   * resolving to a same-named cloud/paid model.
   */
  providerId: LocalProviderId;
  /** Effort variant to persist for the model, when it offers one. */
  effort: string | null;
  warnings: string[];
}

export function planApply(
  preset: LocalPreset,
  models: readonly ModelInfo[],
): ApplyPlan {
  const warnings: string[] = [];
  const row = catalogRowFor(preset, models);
  if (!row) {
    warnings.push(
      `${LOCAL_PROVIDER_NAMES[preset.providerId]} isn't listing ${preset.modelId} right now — the preset still selects it, but new threads will fail until the local server is back. No cloud fallback is used.`,
    );
  }
  const efforts = capabilityReport(row).efforts;
  let effort: string | null = null;
  if (preset.effort) {
    if (efforts.includes(preset.effort)) {
      effort = preset.effort;
    } else {
      warnings.push(
        `Effort “${preset.effort}” isn't offered by this model anymore, so Default effort is used instead.`,
      );
    }
  }
  if (preset.temperature !== undefined || preset.contextTokens !== undefined || preset.template) {
    warnings.push(
      "Temperature, context size and template are recorded with the preset but not applied by Rally yet — set temperature/context in your local server.",
    );
  }
  return {
    defaultModel: row?.id ?? preset.modelId,
    providerId: preset.providerId,
    effort,
    warnings,
  };
}

/** Latency comparison rows, fastest reachable first; unreachable last. */
export function compareProbes(
  results: readonly LocalPresetProbeResult[],
): LocalPresetProbeResult[] {
  return [...results].sort((a, b) => {
    if (a.reachable !== b.reachable) return a.reachable ? -1 : 1;
    const aMs = a.firstTokenMs ?? a.pingMs ?? Number.POSITIVE_INFINITY;
    const bMs = b.firstTokenMs ?? b.pingMs ?? Number.POSITIVE_INFINITY;
    return aMs - bMs;
  });
}

export function formatMs(ms: number | undefined): string {
  if (ms === undefined) return "—";
  return ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(2)} s`;
}
