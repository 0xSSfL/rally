/**
 * Provider catalog + accounts: pure merge/selection/payload logic for the
 * Add provider wizard and the Providers settings list.
 *
 * Three server sources describe "services you can connect":
 *
 *   GET /api/rally/provider-catalog
 *        -> { providers: [{ providerId, name, baseUrl?, package?, env: [],
 *             models: [{ modelId, name, context?, output?, tools,
 *                        imageInput, imageOutput, disabled }] }] }
 *   GET /api/integration
 *        -> [{ id, name, metadata?, methods: [{ type, id?, label?, names? }],
 *              connections: [{ type: "credential", id, label, method, status? }
 *                            | { type: "env", name, status? }] }]
 *           The first credential connection is the active account.
 *   GET /api/rally/custom-models (lib/customModels.ts)
 *        Account entries saved by the wizard carry `canonicalProviderId`
 *        (the catalog service) + `accountLabel`; each account is its own
 *        provider entry, so Account 1 / Account 2 route with distinct
 *        credentials and model lists. Entries without a canonical id are
 *        standalone custom OpenAI-compatible providers.
 *
 * Nothing here ever holds a secret: parsers copy only the fields above, so
 * a key mistakenly present in a payload cannot reach the UI.
 */
import type {
  CustomModelBatchEntry,
  CustomProvider,
  CustomProviderAccountSavePayload,
  DiscoveredModel,
} from "./customModels";

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

export interface CatalogModel {
  modelId: string;
  name: string;
  context?: number;
  output?: number;
  tools: boolean;
  imageInput: boolean;
  imageOutput: boolean;
  disabled: boolean;
}

export interface CatalogProvider {
  providerId: string;
  name: string;
  baseUrl?: string;
  package?: string;
  env: string[];
  models: CatalogModel[];
}

export type IntegrationMethodType = "key" | "oauth" | "command" | "external" | "env";

export interface IntegrationMethod {
  type: IntegrationMethodType;
  id?: string;
  label?: string;
  /** Environment variable names (env methods). */
  names?: string[];
}

export interface IntegrationConnection {
  type: "credential" | "env";
  /** Credential id (credential connections only). */
  id?: string;
  /** Account label (credential) — never a secret. */
  label?: string;
  /** How the credential was created: "key" | "oauth" | "external". */
  method?: string;
  /** Environment variable name (env connections only). */
  name?: string;
  status?: { status: string; message?: string; url?: string };
}

export interface Integration {
  id: string;
  name: string;
  methods: IntegrationMethod[];
  connections: IntegrationConnection[];
}

/** One connected account of a service, from any of the three sources. */
export interface ProviderAccount {
  kind: "credential" | "custom" | "env";
  /** Credential id, custom providerId, or env var name. */
  id: string;
  label: string;
  /** "key" | "oauth" | "external" | "env" | "api-key" (custom entries). */
  method: string;
  /** The account the server routes through for the canonical provider id.
   *  Custom account entries are always "active" for their own provider id —
   *  switching between them is choosing that provider's models. */
  active: boolean;
  statusMessage?: string;
  /** The saved entry (custom accounts only). */
  provider?: CustomProvider;
}

export interface MergedProvider {
  id: string;
  name: string;
  baseUrl?: string;
  package?: string;
  env: string[];
  models: CatalogModel[];
  methods: IntegrationMethod[];
  accounts: ProviderAccount[];
  connected: boolean;
  catalog?: CatalogProvider;
  integration?: Integration;
}

/** OAuth sign-in attempt (Integration.AttemptEncoded). */
export interface OAuthAttempt {
  attemptID: string;
  url?: string;
  instructions?: string;
  mode: "auto" | "code";
  paste?: boolean;
}

export interface OAuthAttemptStatus {
  status: "pending" | "complete" | "failed" | "expired" | string;
  message?: string;
}

/** Local pin storage shared with the Models page (`provider/model` keys). */
export const PINNED_MODELS_KEY = "rally.pinned-models";

// ---------------------------------------------------------------------------
// Parsing (defensive; copy only known, non-secret fields)
// ---------------------------------------------------------------------------

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asString(value: unknown): string | undefined {
  return typeof value === "string" && value ? value : undefined;
}

function asPositiveInt(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value > 0
    ? Math.floor(value)
    : undefined;
}

function asStringList(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((entry): entry is string => typeof entry === "string" && entry.length > 0)
    : [];
}

export function parseCatalogModel(value: unknown): CatalogModel | null {
  const model = asRecord(value);
  const modelId = asString(model?.modelId);
  if (!model || !modelId) return null;
  return {
    modelId,
    name: asString(model.name) ?? modelId,
    context: asPositiveInt(model.context),
    output: asPositiveInt(model.output),
    tools: model.tools === true,
    imageInput: model.imageInput === true,
    imageOutput: model.imageOutput === true,
    disabled: model.disabled === true,
  };
}

export function parseProviderCatalog(payload: unknown): CatalogProvider[] {
  const root = asRecord(payload);
  const rows = Array.isArray(root?.providers)
    ? root.providers
    : Array.isArray(payload)
      ? payload
      : [];
  const providers: CatalogProvider[] = [];
  const seen = new Set<string>();
  for (const row of rows) {
    const provider = asRecord(row);
    const providerId = asString(provider?.providerId) ?? asString(provider?.id);
    if (!provider || !providerId || seen.has(providerId)) continue;
    seen.add(providerId);
    const models: CatalogModel[] = [];
    const seenModels = new Set<string>();
    for (const entry of Array.isArray(provider.models) ? provider.models : []) {
      const model = parseCatalogModel(entry);
      if (model && !seenModels.has(model.modelId)) {
        seenModels.add(model.modelId);
        models.push(model);
      }
    }
    providers.push({
      providerId,
      name: asString(provider.name) ?? providerId,
      baseUrl: asString(provider.baseUrl),
      package: asString(provider.package),
      env: asStringList(provider.env),
      models,
    });
  }
  return providers;
}

const METHOD_TYPES: ReadonlySet<string> = new Set([
  "key",
  "oauth",
  "command",
  "external",
  "env",
]);

export function parseIntegrations(payload: unknown): Integration[] {
  const rows = Array.isArray(payload) ? payload : [];
  const integrations: Integration[] = [];
  for (const row of rows) {
    const integration = asRecord(row);
    const id = asString(integration?.id);
    if (!integration || !id) continue;
    const methods: IntegrationMethod[] = [];
    for (const entry of Array.isArray(integration.methods) ? integration.methods : []) {
      const method = asRecord(entry);
      const type = asString(method?.type);
      if (!method || !type || !METHOD_TYPES.has(type)) continue;
      methods.push({
        type: type as IntegrationMethodType,
        id: asString(method.id),
        label: asString(method.label),
        names: asStringList(method.names),
      });
    }
    const connections: IntegrationConnection[] = [];
    for (const entry of Array.isArray(integration.connections)
      ? integration.connections
      : []) {
      const connection = asRecord(entry);
      const type = asString(connection?.type);
      if (!connection || (type !== "credential" && type !== "env")) continue;
      const status = asRecord(connection.status);
      connections.push({
        type,
        id: asString(connection.id),
        label: asString(connection.label),
        method: asString(connection.method),
        name: asString(connection.name),
        ...(status && asString(status.status)
          ? {
              status: {
                status: asString(status.status)!,
                message: asString(status.message),
                url: asString(status.url),
              },
            }
          : {}),
      });
    }
    integrations.push({
      id,
      name: asString(integration.name) ?? id,
      methods,
      connections,
    });
  }
  return integrations;
}

export function parseOAuthAttempt(payload: unknown): OAuthAttempt {
  const root = asRecord(payload) ?? {};
  return {
    attemptID: asString(root.attemptID) ?? asString(root.attemptId) ?? "",
    url: asString(root.url),
    instructions: asString(root.instructions),
    mode: root.mode === "code" ? "code" : "auto",
    paste: root.paste === true,
  };
}

export function parseOAuthAttemptStatus(payload: unknown): OAuthAttemptStatus {
  const root = asRecord(payload) ?? {};
  return {
    status: asString(root.status) ?? "pending",
    message: asString(root.message),
  };
}

// ---------------------------------------------------------------------------
// Merging catalog + integrations + custom account entries
// ---------------------------------------------------------------------------

/** Services shown first in the catalog, in this order; the rest by name. */
export const POPULAR_PROVIDER_IDS: readonly string[] = [
  "opencode",
  "opencode-go",
  "openai",
  "github-copilot",
  "anthropic",
  "google",
];

export function compareProviders(a: MergedProvider, b: MergedProvider): number {
  const rank = (id: string) => {
    const index = POPULAR_PROVIDER_IDS.indexOf(id);
    return index === -1 ? POPULAR_PROVIDER_IDS.length : index;
  };
  return rank(a.id) - rank(b.id) || a.name.localeCompare(b.name) || a.id.localeCompare(b.id);
}

/** Accounts of one integration: credential connections in server order
 *  (the first is active), then env connections. */
export function integrationAccounts(integration: Integration): ProviderAccount[] {
  const accounts: ProviderAccount[] = [];
  let credentialSeen = false;
  for (const connection of integration.connections) {
    if (connection.type === "credential" && connection.id) {
      accounts.push({
        kind: "credential",
        id: connection.id,
        label: connection.label ?? "Account",
        method: connection.method ?? "key",
        active: !credentialSeen,
        statusMessage: connection.status?.message,
      });
      credentialSeen = true;
    } else if (connection.type === "env" && connection.name) {
      accounts.push({
        kind: "env",
        id: connection.name,
        label: connection.name,
        method: "env",
        active: true,
        statusMessage: connection.status?.message,
      });
    }
  }
  return accounts;
}

export function customAccount(provider: CustomProvider): ProviderAccount {
  return {
    kind: "custom",
    id: provider.providerId,
    label: provider.accountLabel ?? provider.providerName,
    method: "api-key",
    active: true,
    provider,
  };
}

/**
 * Merge the three sources by service id. Catalog and integration rows union;
 * custom entries with a `canonicalProviderId` attach as accounts of that
 * service (creating a stub row if the catalog/integration lists lack it, so
 * a saved account never disappears). Standalone custom providers (no
 * canonical id) are not services here — see {@link standaloneCustomProviders}.
 */
export function mergeProviders(
  catalog: CatalogProvider[],
  integrations: Integration[],
  customProviders: CustomProvider[],
): MergedProvider[] {
  const byId = new Map<string, MergedProvider>();
  const ensure = (id: string, name: string): MergedProvider => {
    let row = byId.get(id);
    if (!row) {
      row = {
        id,
        name,
        env: [],
        models: [],
        methods: [],
        accounts: [],
        connected: false,
      };
      byId.set(id, row);
    }
    return row;
  };

  for (const provider of catalog) {
    const row = ensure(provider.providerId, provider.name);
    row.name = provider.name;
    row.baseUrl = provider.baseUrl;
    row.package = provider.package;
    row.env = provider.env;
    row.models = provider.models;
    row.catalog = provider;
  }
  for (const integration of integrations) {
    const row = ensure(integration.id, integration.name);
    if (!row.catalog) row.name = integration.name;
    row.methods = integration.methods;
    row.integration = integration;
    row.accounts.push(...integrationAccounts(integration));
    const envNames = integration.methods.flatMap((method) => method.names ?? []);
    if (row.env.length === 0 && envNames.length > 0) row.env = envNames;
  }
  for (const provider of customProviders) {
    if (!provider.canonicalProviderId) continue;
    const row = ensure(provider.canonicalProviderId, provider.canonicalProviderId);
    row.accounts.push(customAccount(provider));
  }
  for (const row of byId.values()) {
    row.connected = row.accounts.length > 0;
  }
  return [...byId.values()].sort(compareProviders);
}

/** Custom providers that are their own service (no catalog parent). */
export function standaloneCustomProviders(
  customProviders: CustomProvider[],
): CustomProvider[] {
  return customProviders.filter((provider) => !provider.canonicalProviderId);
}

/** Auth badges for a catalog card: "API key" / "OAuth" / "Env" / ….
 *  A catalog-only service (no integration row) connects by API key through
 *  an account entry, so it still gets the API key badge. */
export function authBadges(provider: MergedProvider): string[] {
  const badges: string[] = [];
  const add = (badge: string) => {
    if (!badges.includes(badge)) badges.push(badge);
  };
  for (const method of provider.methods) {
    if (method.type === "key") add("API key");
    else if (method.type === "oauth") add("OAuth");
    else if (method.type === "env") add("Env");
    else if (method.type === "command") add("Command");
    else if (method.type === "external") add("External");
  }
  if (provider.env.length > 0) add("Env");
  if (provider.catalog && !badges.includes("API key")) add("API key");
  if (badges.length === 0) add("API key");
  return badges;
}

/** Tile initials for a service name: "GitHub Copilot" -> "GC", "OpenAI" -> "OA". */
export function providerInitials(name: string): string {
  const words = name
    .replace(/[^A-Za-z0-9 ]+/g, " ")
    .split(/\s+/)
    .filter(Boolean);
  if (words.length === 0) return "?";
  if (words.length === 1) {
    const word = words[0];
    const capitals = word.replace(/[^A-Z]/g, "");
    if (capitals.length >= 2) return capitals.slice(0, 2);
    return word.slice(0, 2).toUpperCase();
  }
  return (words[0][0] + words[1][0]).toUpperCase();
}

export function searchProviders(
  providers: MergedProvider[],
  query: string,
): MergedProvider[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return providers;
  return providers.filter((provider) =>
    [provider.name, provider.id, ...provider.env]
      .some((field) => field.toLowerCase().includes(needle)),
  );
}

// ---------------------------------------------------------------------------
// Account labels and provider ids
// ---------------------------------------------------------------------------

/** Smallest unused "Account N" label (case-insensitive). */
export function nextAccountLabel(existingLabels: Iterable<string>): string {
  const used = new Set<number>();
  for (const label of existingLabels) {
    const match = /^\s*account\s+(\d+)\s*$/i.exec(label);
    if (match) used.add(Number(match[1]));
  }
  let n = 1;
  while (used.has(n)) n += 1;
  return `Account ${n}`;
}

export function accountLabels(accounts: ProviderAccount[]): string[] {
  return accounts.map((account) => account.label);
}

export function slugify(value: string): string {
  const slug = value
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return slug || "provider";
}

function uniqueId(base: string, takenIds: Iterable<string>): string {
  const taken = new Set(takenIds);
  if (!taken.has(base)) return base;
  let n = 2;
  while (taken.has(`${base}-${n}`)) n += 1;
  return `${base}-${n}`;
}

/** Provider id for a catalog account: "openai" + "Account 1" ->
 *  "openai-account-1", uniquified against every taken provider id. */
export function accountProviderId(
  catalogProviderId: string,
  accountLabel: string,
  takenIds: Iterable<string>,
): string {
  return uniqueId(`${slugify(catalogProviderId)}-${slugify(accountLabel)}`, takenIds);
}

/** Provider id for a standalone custom account: "My Gateway" + "Account 2"
 *  -> "my-gateway-account-2". */
export function customAccountProviderId(
  providerName: string,
  accountLabel: string,
  takenIds: Iterable<string>,
): string {
  return uniqueId(`${slugify(providerName)}-${slugify(accountLabel)}`, takenIds);
}

/** Auto-generated provider id for a new custom provider: "Inferway" ->
 *  "inferway" ("inferway-2" when taken). The Add custom provider form asks
 *  only for name / base URL / API key — this id is never shown or typed. */
export function customProviderId(
  providerName: string,
  takenIds: Iterable<string>,
): string {
  return uniqueId(slugify(providerName), takenIds);
}

// ---------------------------------------------------------------------------
// Model selection
// ---------------------------------------------------------------------------

export function searchModels(models: CatalogModel[], query: string): CatalogModel[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return models;
  return models.filter(
    (model) =>
      model.name.toLowerCase().includes(needle) ||
      model.modelId.toLowerCase().includes(needle),
  );
}

/** Default selection: every model the catalog does not mark disabled. */
export function defaultSelectedModelIds(models: CatalogModel[]): Set<string> {
  return new Set(models.filter((model) => !model.disabled).map((model) => model.modelId));
}

export function selectAllModelIds(models: CatalogModel[]): Set<string> {
  return new Set(models.map((model) => model.modelId));
}

export function toggleModelId(selected: ReadonlySet<string>, modelId: string): Set<string> {
  const next = new Set(selected);
  if (next.has(modelId)) next.delete(modelId);
  else next.add(modelId);
  return next;
}

/**
 * Merge models an endpoint reported (test & fetch) into the catalog list:
 * catalog entries keep their metadata, discovered-only models append with
 * conservative defaults (tool calling on — the usual OpenAI-compatible
 * chat behaviour — images unknown/off).
 */
export function mergeDiscoveredModels(
  catalogModels: CatalogModel[],
  discovered: DiscoveredModel[],
): CatalogModel[] {
  const merged = [...catalogModels];
  const seen = new Set(catalogModels.map((model) => model.modelId));
  for (const entry of discovered) {
    if (!entry.modelId || seen.has(entry.modelId)) continue;
    seen.add(entry.modelId);
    merged.push({
      modelId: entry.modelId,
      name: entry.name ?? entry.modelId,
      tools: true,
      imageInput: false,
      imageOutput: false,
      disabled: false,
    });
  }
  return merged;
}

export function selectedModels(
  models: CatalogModel[],
  selectedIds: ReadonlySet<string>,
): CatalogModel[] {
  return models.filter((model) => selectedIds.has(model.modelId));
}

// ---------------------------------------------------------------------------
// Payload builders
// ---------------------------------------------------------------------------

function toBatchEntry(model: CatalogModel): CustomModelBatchEntry {
  return {
    modelId: model.modelId,
    name: model.name,
    ...(model.context ? { context: model.context } : {}),
    ...(model.output ? { output: model.output } : {}),
    tools: model.tools,
    imageInput: model.imageInput,
    imageOutput: model.imageOutput,
    disabled: model.disabled,
  };
}

export interface AccountSaveInput {
  /** Catalog service, when this account belongs to one. */
  catalogProvider?: Pick<CatalogProvider, "providerId" | "name" | "baseUrl" | "package">;
  /** Standalone custom service name (no catalog parent). */
  customProviderName?: string;
  providerId: string;
  accountLabel: string;
  /** Typed base URL. For a catalog account, blank or the catalog default
   *  is sent as "" so the server inherits the catalog value. */
  baseUrl: string;
  apiKey?: string;
  models: CatalogModel[];
}

/**
 * Batch PUT body for one API-key account. The display name is
 * "Service · Account N" so model lists show which account routes a model.
 * The catalog package is omitted (inherited); only a base-URL override is
 * sent for catalog accounts.
 */
export function buildAccountSavePayload(
  input: AccountSaveInput,
): CustomProviderAccountSavePayload {
  const label = input.accountLabel.trim();
  const serviceName = input.catalogProvider?.name ?? input.customProviderName?.trim() ?? "";
  const typedBaseUrl = input.baseUrl.trim();
  const inheritsBaseUrl =
    input.catalogProvider !== undefined &&
    (typedBaseUrl === "" || typedBaseUrl === (input.catalogProvider.baseUrl ?? ""));
  return {
    providerId: input.providerId.trim(),
    providerName: label ? `${serviceName} · ${label}` : serviceName,
    baseUrl: inheritsBaseUrl ? "" : typedBaseUrl,
    ...(input.apiKey?.trim() ? { apiKey: input.apiKey.trim() } : {}),
    ...(input.catalogProvider
      ? { canonicalProviderId: input.catalogProvider.providerId }
      : {}),
    ...(label ? { accountLabel: label } : {}),
    models: input.models.map(toBatchEntry),
    replaceModels: true,
  };
}

/**
 * Rename a saved custom account entry: same provider id, models and saved
 * key (no `apiKey` sent), new label and "Service · Label" display name.
 * `serviceName` is the catalog name when known; otherwise it is recovered
 * from the current display name by stripping the old label suffix.
 */
export function buildRenameCustomAccountPayload(
  provider: CustomProvider,
  newLabel: string,
  serviceName?: string,
): CustomProviderAccountSavePayload {
  const label = newLabel.trim();
  const suffix = provider.accountLabel ? ` · ${provider.accountLabel}` : "";
  const baseName =
    serviceName?.trim() ||
    (suffix && provider.providerName.endsWith(suffix)
      ? provider.providerName.slice(0, -suffix.length)
      : provider.providerName);
  return {
    providerId: provider.providerId,
    providerName:
      serviceName?.trim() || provider.canonicalProviderId || provider.accountLabel
        ? `${baseName} · ${label}`
        : label,
    baseUrl: provider.baseUrl,
    ...(provider.canonicalProviderId
      ? { canonicalProviderId: provider.canonicalProviderId }
      : {}),
    accountLabel: label,
    models: provider.models.map((model) => toBatchEntry(model)),
    replaceModels: true,
  };
}

/**
 * Pin keys for an OAuth/env account: the selected catalog models are pinned
 * locally (`provider/model`, the Models page format) ahead of existing pins.
 * All catalog models stay available — pins only order them first.
 */
export function pinModelKeys(
  existingPins: readonly string[],
  providerId: string,
  modelIds: Iterable<string>,
): string[] {
  const fresh = [...modelIds].map((modelId) => `${providerId}/${modelId}`);
  const freshSet = new Set(fresh);
  return [...fresh, ...existingPins.filter((pin) => !freshSet.has(pin))];
}
