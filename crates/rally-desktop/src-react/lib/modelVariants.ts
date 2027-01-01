/**
 * Model reasoning-effort variants, exactly as the server catalog offers them.
 *
 * The catalog row for a model carries `variants: [{ id }, …]` in catalog
 * order (e.g. `opencode/deepseek-v4.1-flash-free` offers `low`, `high`,
 * `max` — there is no `medium`). The composer must offer those ids and
 * nothing else: inventing a fixed low/medium/high ladder both hides `max`
 * and can send an effort the model never offered.
 *
 * A choice is `string | null`: `null` is Default (no variant on the wire;
 * the server treats a missing variant and `"default"` alike). A non-null
 * choice rides on `ModelRef.variant` and the server maps it to the
 * provider's reasoning-effort parameter. Choices are never silently mapped
 * to a "close" variant: a variant the newly picked model does not offer
 * resets to Default, and a server rejection is surfaced to the user with
 * the draft kept, never retried at a lower effort.
 */

/** One catalog variant row (`GET /api/model` → `variants`). */
export interface ModelVariantInfo {
  id: string;
}

/** The composer's effort choice: a catalog variant id, or null = Default. */
export type ModelVariantChoice = string | null;

/**
 * Catalog variant ids in catalog order, de-duplicated. Malformed rows,
 * empty ids and the server's `"default"` sentinel (no overlay) are dropped
 * so the menu can lead with its own Default row exactly once.
 */
export function variantIds(
  variants: readonly ModelVariantInfo[] | null | undefined,
): string[] {
  const ids: string[] = [];
  for (const variant of variants ?? []) {
    const id = variant?.id;
    if (typeof id !== "string" || id.length === 0 || id === "default") continue;
    if (!ids.includes(id)) ids.push(id);
  }
  return ids;
}

/** Menu/cycle options: Default first, then the catalog ids in order. */
export function variantOptions(
  variants: readonly ModelVariantInfo[] | null | undefined,
): ModelVariantChoice[] {
  return [null, ...variantIds(variants)];
}

/** Normalize a wire/session variant: missing, empty and `"default"` are Default. */
export function normalizeVariant(
  variant: string | null | undefined,
): ModelVariantChoice {
  return variant && variant !== "default" ? variant : null;
}

/**
 * Display label for a choice. `none` is the catalog's thinking-off variant,
 * so it says so; every other id is shown capitalized, never renamed.
 */
export function variantLabel(variant: ModelVariantChoice): string {
  if (variant === null) return "Default";
  if (variant === "none") return "None (thinking off)";
  return variant.charAt(0).toUpperCase() + variant.slice(1);
}

/** Compact label for the composer pill (`none` keeps its menu wording there). */
export function variantShortLabel(variant: ModelVariantChoice): string {
  if (variant === "none") return "None";
  return variantLabel(variant);
}

/**
 * Keep `current` only when the model offers it; otherwise Default. This is
 * the stale-choice reset (a remembered `medium` on a `[low, high, max]`
 * model) — deliberately not a mapping to the nearest offered effort.
 */
export function resolveVariant(
  current: ModelVariantChoice,
  variants: readonly ModelVariantInfo[] | null | undefined,
): ModelVariantChoice {
  return current !== null && variantIds(variants).includes(current)
    ? current
    : null;
}

/**
 * Next choice for `/effort`: Default → each catalog id in order → Default.
 * A stale current choice (not offered) resets to Default instead of
 * guessing a position in the cycle. With no variants this stays Default.
 */
export function cycleVariant(
  current: ModelVariantChoice,
  variants: readonly ModelVariantInfo[] | null | undefined,
): ModelVariantChoice {
  const options = variantOptions(variants);
  const index = options.indexOf(normalizeVariant(current));
  if (index < 0) return null;
  return options[(index + 1) % options.length] ?? null;
}

// ---------------------------------------------------------------------------
// Per-model persistence
// ---------------------------------------------------------------------------

/**
 * localStorage key holding one JSON map of `provider/model` → variant id
 * (or explicit `null` for a user-chosen Default, which must beat the
 * keep-current rule when switching back to that model).
 */
export const MODEL_VARIANT_STORAGE_KEY = "rally.model-variant";

/** The slice of `Storage` this module needs; injectable for tests. */
export interface ModelVariantStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

function defaultStorage(): ModelVariantStorage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

/** Map key for one model: `provider/model` (empty when either is unknown). */
export function modelVariantKey(providerID: string, modelID: string): string {
  return providerID && modelID ? `${providerID}/${modelID}` : "";
}

function readVariantMap(
  storage: ModelVariantStorage | null,
): Record<string, ModelVariantChoice> {
  if (!storage) return {};
  try {
    const raw = storage.getItem(MODEL_VARIANT_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
      return {};
    }
    const map: Record<string, ModelVariantChoice> = {};
    for (const [key, value] of Object.entries(parsed)) {
      if (typeof value === "string" && value.length > 0) {
        map[key] = normalizeVariant(value);
      } else if (value === null) {
        map[key] = null;
      }
    }
    return map;
  } catch {
    return {};
  }
}

/** A persisted choice, distinguishing "never chosen" from explicit Default. */
export interface PersistedVariant {
  present: boolean;
  variant: ModelVariantChoice;
}

/**
 * The remembered choice for `provider/model`. When `variants` is given the
 * remembered id is validated against it: a stale id (catalog changed)
 * resets to Default rather than being sent or mapped. Without `variants`
 * (catalog not loaded yet) the raw choice is returned for later validation.
 */
export function readPersistedVariant(
  providerID: string,
  modelID: string,
  variants?: readonly ModelVariantInfo[] | null,
  storage: ModelVariantStorage | null = defaultStorage(),
): PersistedVariant {
  const key = modelVariantKey(providerID, modelID);
  if (!key) return { present: false, variant: null };
  const map = readVariantMap(storage);
  if (!(key in map)) return { present: false, variant: null };
  const remembered = map[key] ?? null;
  return {
    present: true,
    variant: variants === undefined ? remembered : resolveVariant(remembered, variants),
  };
}

/**
 * Remember an explicit choice for `provider/model` (Default included).
 * Best-effort: a hardened webview may deny storage and the composer still
 * works for the session.
 */
export function persistVariant(
  providerID: string,
  modelID: string,
  variant: ModelVariantChoice,
  storage: ModelVariantStorage | null = defaultStorage(),
): void {
  const key = modelVariantKey(providerID, modelID);
  if (!key || !storage) return;
  try {
    const map = readVariantMap(storage);
    map[key] = normalizeVariant(variant);
    storage.setItem(MODEL_VARIANT_STORAGE_KEY, JSON.stringify(map));
  } catch {
    // Ignore quota / privacy-mode failures; the in-memory choice stands.
  }
}

/**
 * The choice after switching to a model: its remembered choice when one
 * exists (explicit Default included), else the current choice kept only
 * when the new model offers it, else Default. Never maps to a near effort.
 */
export function variantForModelChange(
  current: ModelVariantChoice,
  variants: readonly ModelVariantInfo[] | null | undefined,
  persisted: PersistedVariant,
): ModelVariantChoice {
  if (persisted.present) return resolveVariant(persisted.variant, variants);
  return resolveVariant(current, variants);
}

// ---------------------------------------------------------------------------
// ModelRef comparison
// ---------------------------------------------------------------------------

/** Structural `ModelRef` (lib/api.ts) without an import cycle. */
export interface ModelRefLike {
  id: string;
  providerID: string;
  variant?: string;
}

/**
 * True when two refs name a different model or variant, so the session must
 * be switched before prompting. Missing/`"default"` variants compare equal,
 * matching the server's own switch check.
 */
export function modelRefsDiffer(
  a: ModelRefLike | null | undefined,
  b: ModelRefLike | null | undefined,
): boolean {
  if (!a || !b) return a !== b;
  return (
    a.id !== b.id ||
    a.providerID !== b.providerID ||
    normalizeVariant(a.variant) !== normalizeVariant(b.variant)
  );
}

export const LAST_MODEL_STORAGE_KEY = "rally.last-model";

export interface LastModel {
  providerID: string;
  id: string;
}

/** Last model actually used/picked, for a blank new-thread composer. */
export function readLastModel(
  storage: ModelVariantStorage | null = defaultStorage(),
): LastModel | null {
  if (!storage) return null;
  try {
    const parsed: unknown = JSON.parse(storage.getItem(LAST_MODEL_STORAGE_KEY) ?? "null");
    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) return null;
    const record = parsed as Record<string, unknown>;
    return typeof record.providerID === "string" &&
      record.providerID.length > 0 &&
      typeof record.id === "string" &&
      record.id.length > 0
      ? { providerID: record.providerID, id: record.id }
      : null;
  } catch {
    return null;
  }
}

export function persistLastModel(
  providerID: string,
  id: string,
  storage: ModelVariantStorage | null = defaultStorage(),
): void {
  if (!providerID || !id || !storage) return;
  try {
    storage.setItem(LAST_MODEL_STORAGE_KEY, JSON.stringify({ providerID, id }));
  } catch {
    // Best-effort, like variant persistence.
  }
}
