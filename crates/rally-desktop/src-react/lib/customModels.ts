/**
 * Custom (user-declared, OpenAI-compatible) providers and models.
 *
 * Pure form/validation/payload logic for the Add model dialog, kept apart
 * from the component so it is unit-testable. The HTTP calls live in
 * lib/api.ts; the wire contract is:
 *
 *   GET  /api/rally/custom-models
 *        -> { providers: [{ providerId, providerName, baseUrl, hasApiKey,
 *             canonicalProviderId?, accountLabel?,
 *             models: [{ modelId, name, context, output, tools,
 *                        imageInput, imageOutput, disabled }] }] }
 *   POST /api/rally/custom-models/test
 *        { providerId?, baseUrl, apiKey?, modelId? }
 *        -> { ok, status, message, modelFound?, models?: [{ modelId, name? }] }
 *   PUT  /api/rally/custom-models
 *        { providerId, providerName, baseUrl, apiKey?, clearApiKey?,
 *          modelId, originalModelId?, name, context?, output?,
 *          tools, imageInput, imageOutput, disabled }
 *        — or the account batch form (CustomProviderAccountSavePayload):
 *        { providerId, providerName, baseUrl, apiKey?, canonicalProviderId?,
 *          accountLabel?, package?, models: [...], replaceModels: true }
 *          An empty baseUrl with a canonicalProviderId inherits the catalog
 *          provider's base URL (and package, when omitted).
 *   POST /api/rally/custom-models/delete  { providerId, modelId }
 *   POST /api/rally/custom-models/delete-provider  { providerId }
 *
 * The server never returns a saved API key — only `hasApiKey`. Nothing in
 * this module (or the dialog) ever holds or displays a saved key: the form's
 * `apiKey` starts empty and is only sent when the user typed a new one.
 */

export interface CustomModel {
  modelId: string;
  name: string;
  context?: number;
  output?: number;
  tools: boolean;
  imageInput: boolean;
  imageOutput: boolean;
  disabled: boolean;
}

export interface CustomProvider {
  providerId: string;
  providerName: string;
  /** Empty when a canonical (catalog) provider's base URL is inherited. */
  baseUrl: string;
  /** Catalog provider this entry is an account of, e.g. "openai". Absent
   *  for a standalone custom OpenAI-compatible provider. */
  canonicalProviderId?: string;
  /** Human account label, e.g. "Account 1". Distinct accounts of one
   *  service are distinct provider entries with distinct credentials. */
  accountLabel?: string;
  /** A key is saved server-side. The key itself is never sent to the client. */
  hasApiKey: boolean;
  models: CustomModel[];
}

export interface DiscoveredModel {
  modelId: string;
  name?: string;
}

export interface CustomModelTestResult {
  ok: boolean;
  status: number;
  message: string;
  modelFound?: boolean;
  /** Models the endpoint listed (when the server fetched them). */
  models?: DiscoveredModel[];
}

export interface CustomModelTestPayload {
  providerId?: string;
  baseUrl: string;
  apiKey?: string;
  modelId?: string;
}

export interface CustomModelSavePayload {
  providerId: string;
  providerName: string;
  baseUrl: string;
  canonicalProviderId?: string;
  accountLabel?: string;
  apiKey?: string;
  clearApiKey?: boolean;
  modelId: string;
  originalModelId?: string;
  name: string;
  context?: number;
  output?: number;
  tools: boolean;
  imageInput: boolean;
  imageOutput: boolean;
  disabled: boolean;
}

/** One model entry of the account batch save. */
export interface CustomModelBatchEntry {
  modelId: string;
  name?: string;
  context?: number;
  output?: number;
  tools: boolean;
  imageInput: boolean;
  imageOutput: boolean;
  disabled: boolean;
}

/**
 * Batch PUT body that creates/updates one account provider entry with its
 * whole model list at once (the Add provider wizard's API-key save, and
 * account renames). `baseUrl: ""` + `canonicalProviderId` inherits the
 * catalog base URL; an omitted `package` inherits the catalog package.
 * A payload without `apiKey` keeps the saved key.
 */
export interface CustomProviderAccountSavePayload {
  providerId: string;
  providerName: string;
  baseUrl: string;
  apiKey?: string;
  canonicalProviderId?: string;
  accountLabel?: string;
  package?: string;
  models: CustomModelBatchEntry[];
  replaceModels: true;
}

/** Fired after a custom model/provider is saved, removed or toggled, so the
 *  Models catalog and the Providers list reload without a page refresh. */
export const CUSTOM_MODELS_CHANGED_EVENT = "rally:custom-models-changed";

export function notifyCustomModelsChanged(): void {
  if (typeof window !== "undefined") {
    window.dispatchEvent(new Event(CUSTOM_MODELS_CHANGED_EVENT));
  }
}

/** Stable identity of a custom model across providers. */
export function customModelKey(providerId: string, modelId: string): string {
  return `${providerId}/${modelId}`;
}

// ---------------------------------------------------------------------------
// Parsing the GET response (defensive: an older server may omit fields)
// ---------------------------------------------------------------------------

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asPositiveInt(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value > 0
    ? Math.floor(value)
    : undefined;
}

export function parseCustomProviders(payload: unknown): CustomProvider[] {
  const root = asRecord(payload);
  const rows = Array.isArray(root?.providers) ? root.providers : [];
  const providers: CustomProvider[] = [];
  for (const row of rows) {
    const provider = asRecord(row);
    if (!provider || typeof provider.providerId !== "string" || !provider.providerId) continue;
    const models: CustomModel[] = [];
    for (const entry of Array.isArray(provider.models) ? provider.models : []) {
      const model = asRecord(entry);
      if (!model || typeof model.modelId !== "string" || !model.modelId) continue;
      models.push({
        modelId: model.modelId,
        name: typeof model.name === "string" && model.name ? model.name : model.modelId,
        context: asPositiveInt(model.context),
        output: asPositiveInt(model.output),
        tools: model.tools === true,
        imageInput: model.imageInput === true,
        imageOutput: model.imageOutput === true,
        disabled: model.disabled === true,
      });
    }
    providers.push({
      providerId: provider.providerId,
      providerName:
        typeof provider.providerName === "string" && provider.providerName
          ? provider.providerName
          : provider.providerId,
      baseUrl: typeof provider.baseUrl === "string" ? provider.baseUrl : "",
      ...(typeof provider.canonicalProviderId === "string" && provider.canonicalProviderId
        ? { canonicalProviderId: provider.canonicalProviderId }
        : {}),
      ...(typeof provider.accountLabel === "string" && provider.accountLabel
        ? { accountLabel: provider.accountLabel }
        : {}),
      hasApiKey: provider.hasApiKey === true,
      models,
    });
  }
  return providers;
}

/** Defensive parse of the test-connection result (models list included). */
export function parseCustomModelTestResult(payload: unknown): CustomModelTestResult {
  const root = asRecord(payload) ?? {};
  const models: DiscoveredModel[] = [];
  for (const entry of Array.isArray(root.models) ? root.models : []) {
    const model = asRecord(entry);
    if (!model || typeof model.modelId !== "string" || !model.modelId) continue;
    models.push({
      modelId: model.modelId,
      ...(typeof model.name === "string" && model.name ? { name: model.name } : {}),
    });
  }
  return {
    ok: root.ok === true,
    status: typeof root.status === "number" ? root.status : 0,
    message: typeof root.message === "string" ? root.message : "",
    ...(typeof root.modelFound === "boolean" ? { modelFound: root.modelFound } : {}),
    ...(models.length > 0 ? { models } : {}),
  };
}

// ---------------------------------------------------------------------------
// Form state
// ---------------------------------------------------------------------------

export interface CustomModelForm {
  /** "existing" picks a saved custom provider; "new" declares one. */
  providerMode: "existing" | "new";
  providerId: string;
  /** Catalog provider this account entry belongs to (edit mode). When set,
   *  an empty base URL means "inherit the catalog default". */
  canonicalProviderId?: string;
  accountLabel?: string;
  providerName: string;
  baseUrl: string;
  /** A newly typed key only. Never prefilled from the server. */
  apiKey: string;
  /** The selected provider already has a key saved server-side. */
  hasSavedApiKey: boolean;
  /** Remove the saved key on save (edit/existing only). */
  clearApiKey: boolean;
  modelId: string;
  /** Set when editing: the model id as saved, so a rename can be sent. */
  originalModelId?: string;
  name: string;
  /** Token limits as typed; empty means "let the server/provider decide". */
  context: string;
  output: string;
  tools: boolean;
  imageInput: boolean;
  imageOutput: boolean;
  enabled: boolean;
}

const BLANK_MODEL = {
  apiKey: "",
  clearApiKey: false,
  modelId: "",
  name: "",
  context: "",
  output: "",
  tools: true,
  imageInput: false,
  imageOutput: false,
  enabled: true,
} as const;

/** Form for adding a model: an existing provider when one is picked (or the
 *  first saved one), otherwise a blank new-provider form. */
export function formForNewModel(
  providers: CustomProvider[],
  options: { providerId?: string; forceNewProvider?: boolean } = {},
): CustomModelForm {
  const selected = options.forceNewProvider
    ? undefined
    : (providers.find((provider) => provider.providerId === options.providerId) ?? providers[0]);
  if (!selected) {
    return {
      ...BLANK_MODEL,
      providerMode: "new",
      providerId: "",
      providerName: "",
      baseUrl: "",
      hasSavedApiKey: false,
    };
  }
  return { ...BLANK_MODEL, ...providerFields(selected) };
}

/** Form for editing a saved custom model. The API key field stays empty:
 *  blank means "keep the saved key" (see `hasSavedApiKey`). */
export function formForEdit(provider: CustomProvider, model: CustomModel): CustomModelForm {
  return {
    ...providerFields(provider),
    apiKey: "",
    clearApiKey: false,
    modelId: model.modelId,
    originalModelId: model.modelId,
    name: model.name,
    context: model.context ? String(model.context) : "",
    output: model.output ? String(model.output) : "",
    tools: model.tools,
    imageInput: model.imageInput,
    imageOutput: model.imageOutput,
    enabled: !model.disabled,
  };
}

function providerFields(provider: CustomProvider) {
  return {
    providerMode: "existing" as const,
    providerId: provider.providerId,
    canonicalProviderId: provider.canonicalProviderId,
    accountLabel: provider.accountLabel,
    providerName: provider.providerName,
    baseUrl: provider.baseUrl,
    hasSavedApiKey: provider.hasApiKey,
  };
}

/** Switch the form to another saved provider, keeping the model fields.
 *  Any typed key is dropped — it belonged to the previous provider. */
export function applyProviderSelection(
  form: CustomModelForm,
  provider: CustomProvider,
): CustomModelForm {
  return { ...form, ...providerFields(provider), apiKey: "", clearApiKey: false };
}

/** Switch the form to declaring a new provider, keeping the model fields. */
export function applyNewProvider(form: CustomModelForm): CustomModelForm {
  return {
    ...form,
    providerMode: "new",
    providerId: "",
    canonicalProviderId: undefined,
    accountLabel: undefined,
    providerName: "",
    baseUrl: "",
    apiKey: "",
    hasSavedApiKey: false,
    clearApiKey: false,
  };
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

export type CustomModelFormErrors = Partial<
  Record<
    | "providerId"
    | "providerName"
    | "baseUrl"
    | "apiKey"
    | "modelId"
    | "name"
    | "context"
    | "output",
    string
  >
>;

const PROVIDER_ID_PATTERN = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;

function parseTokenLimit(value: string): number | undefined | null {
  const trimmed = value.trim();
  if (!trimmed) return undefined;
  if (!/^\d+$/.test(trimmed)) return null;
  const parsed = Number(trimmed);
  return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : null;
}

export function validateCustomModelForm(
  form: CustomModelForm,
  providers: CustomProvider[] = [],
): CustomModelFormErrors {
  const errors: CustomModelFormErrors = {};

  const providerId = form.providerId.trim();
  if (!providerId) {
    errors.providerId = "Provider ID is required.";
  } else if (!PROVIDER_ID_PATTERN.test(providerId)) {
    errors.providerId =
      "Use letters, numbers, dots, dashes or underscores — no spaces or slashes.";
  } else if (
    form.providerMode === "new" &&
    providers.some((provider) => provider.providerId === providerId)
  ) {
    errors.providerId = `“${providerId}” already exists — pick it above instead of re-creating it.`;
  }

  if (!form.providerName.trim()) errors.providerName = "Provider name is required.";

  const baseUrl = form.baseUrl.trim();
  if (!baseUrl && !form.canonicalProviderId) {
    errors.baseUrl = "Base URL is required, e.g. https://api.example.com/v1.";
  } else if (baseUrl) {
    let url: URL | null = null;
    try {
      url = new URL(baseUrl);
    } catch {
      url = null;
    }
    if (!url || (url.protocol !== "http:" && url.protocol !== "https:")) {
      errors.baseUrl = "Enter a full http:// or https:// URL, e.g. https://api.example.com/v1.";
    }
  }

  if (form.clearApiKey && form.apiKey.trim()) {
    errors.apiKey = "Either type a replacement key or clear the saved one — not both.";
  }

  const modelId = form.modelId.trim();
  if (!modelId) {
    errors.modelId = "Model ID is required — the exact id the provider expects.";
  } else if (/\s/.test(modelId)) {
    errors.modelId = "Model IDs can't contain spaces.";
  } else if (form.originalModelId === undefined) {
    const owner = providers.find((provider) => provider.providerId === providerId);
    if (owner?.models.some((model) => model.modelId === modelId)) {
      errors.modelId = `“${modelId}” already exists on this provider — edit it from the Models list instead.`;
    }
  }

  const context = parseTokenLimit(form.context);
  if (context === null) errors.context = "Context must be a whole number of tokens, or blank.";
  const output = parseTokenLimit(form.output);
  if (output === null) errors.output = "Max output must be a whole number of tokens, or blank.";
  if (
    context !== undefined &&
    context !== null &&
    output !== undefined &&
    output !== null &&
    output > context
  ) {
    errors.output = "Max output can't be larger than the context window.";
  }

  return errors;
}

export function hasFormErrors(errors: CustomModelFormErrors): boolean {
  return Object.keys(errors).length > 0;
}

// ---------------------------------------------------------------------------
// Payloads
// ---------------------------------------------------------------------------

/** PUT body. A blank key field sends no `apiKey` at all, so the saved key
 *  is kept; `clearApiKey` is only sent when explicitly requested. */
export function buildSavePayload(form: CustomModelForm): CustomModelSavePayload {
  const modelId = form.modelId.trim();
  const context = parseTokenLimit(form.context);
  const output = parseTokenLimit(form.output);
  return {
    providerId: form.providerId.trim(),
    providerName: form.providerName.trim(),
    baseUrl: form.baseUrl.trim(),
    ...(form.canonicalProviderId ? { canonicalProviderId: form.canonicalProviderId } : {}),
    ...(form.accountLabel ? { accountLabel: form.accountLabel } : {}),
    ...(form.apiKey.trim() ? { apiKey: form.apiKey.trim() } : {}),
    ...(form.clearApiKey ? { clearApiKey: true } : {}),
    modelId,
    ...(form.originalModelId !== undefined && form.originalModelId !== modelId
      ? { originalModelId: form.originalModelId }
      : {}),
    name: form.name.trim() || modelId,
    ...(context ? { context } : {}),
    ...(output ? { output } : {}),
    tools: form.tools,
    imageInput: form.imageInput,
    imageOutput: form.imageOutput,
    disabled: !form.enabled,
  };
}

/**
 * Test-connection body. `providerId` is included only for a saved provider
 * whose key should be reused (blank key field, not clearing it) — that is
 * how the server knows which saved key to test with, since the key itself
 * is never shown to the client. A typed key is sent as-is; clearing the
 * saved key tests keylessly.
 */
export function buildTestPayload(form: CustomModelForm): CustomModelTestPayload {
  const reuseSavedKey =
    form.providerMode === "existing" && !form.apiKey.trim() && !form.clearApiKey;
  return {
    ...(reuseSavedKey ? { providerId: form.providerId.trim() } : {}),
    baseUrl: form.baseUrl.trim(),
    ...(form.apiKey.trim() ? { apiKey: form.apiKey.trim() } : {}),
    ...(form.modelId.trim() ? { modelId: form.modelId.trim() } : {}),
  };
}
