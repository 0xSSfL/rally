/**
 * Resolving a persisted default-model selection against the catalog.
 *
 * One id convention: a persisted selection names the catalog id
 * (`ModelInfo.id`, what the composer sends) plus its provider. The
 * provider-side id (`ModelInfo.modelID`, when it differs) is only matched
 * as an input alias within the named provider — e.g. a local preset
 * applied while its server was undiscovered stored the provider-side id —
 * and the result is always normalized back to the catalog id.
 *
 * The provider is part of the selection because ids are not unique across
 * providers: a local Ollama model and a cloud model can share an id, and
 * resolving by bare id (first catalog match) could route a local preset to
 * the paid cloud model. A legacy bare id with no provider therefore only
 * resolves when exactly one provider offers it; ambiguous legacy values
 * are refused (null) instead of guessed.
 */
import type { ModelInfo } from "./api";

export interface ModelSelection {
  /** Catalog model id (`ModelInfo.id`). */
  modelId: string;
  providerId: string;
}

/**
 * Resolve `modelId` (+ `providerId`, "" for a legacy bare id) against the
 * catalog. Returns null only for an ambiguous legacy bare id. With a
 * provider named, a catalog miss returns the pair as stored: the send then
 * fails honestly against that provider (e.g. local server down) instead of
 * falling back to a same-named model elsewhere.
 */
export function resolveModelSelection(
  models: readonly ModelInfo[],
  modelId: string,
  providerId: string,
): ModelSelection | null {
  if (!modelId) return { modelId: "", providerId: "" };
  if (providerId) {
    const rows = models.filter((model) => model.providerID === providerId);
    const row =
      rows.find((model) => model.id === modelId) ??
      rows.find((model) => model.modelID === modelId);
    return row
      ? { modelId: row.id, providerId }
      : { modelId, providerId };
  }
  // Legacy bare id: catalog-id matches only, and only when unambiguous.
  const matches = models.filter((model) => model.id === modelId);
  const providers = new Set(matches.map((model) => model.providerID ?? ""));
  if (providers.size > 1) return null;
  const only = matches[0];
  return { modelId, providerId: only?.providerID ?? "" };
}

/** Encode a selection as one `<option>` value (Settings default-model). */
export function encodeModelSelection(selection: ModelSelection): string {
  return JSON.stringify([selection.providerId, selection.modelId]);
}

export function decodeModelSelection(value: string): ModelSelection {
  try {
    const parsed: unknown = JSON.parse(value);
    if (
      Array.isArray(parsed) &&
      typeof parsed[0] === "string" &&
      typeof parsed[1] === "string"
    ) {
      return { providerId: parsed[0], modelId: parsed[1] };
    }
  } catch {
    // Not an encoded pair: treat as a legacy bare model id.
  }
  return { providerId: "", modelId: value };
}
