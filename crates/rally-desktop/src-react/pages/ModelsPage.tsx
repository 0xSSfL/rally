import { Link } from "@tanstack/react-router";
import { useEffect, useMemo, useState } from "react";

import { Icon } from "../components/icons";
import AddModelDialog from "../components/settings/AddModelDialog";
import { Badge, Button, EmptyState, Page, TextInput } from "../components/ui";
import {
  deleteCustomModel,
  errorMessage,
  listCustomModels,
  listModels,
  listProviders,
  saveCustomModel,
  type CustomModel,
  type CustomProvider,
  type ModelInfo,
} from "../lib/api";
import {
  buildSavePayload,
  CUSTOM_MODELS_CHANGED_EVENT,
  customModelKey,
  formForEdit,
  notifyCustomModelsChanged,
} from "../lib/customModels";
import { formatContextTokens, providerDisplayName } from "../lib/format";
import { PINNED_MODELS_KEY, providerInitials } from "../lib/providerCatalog";
import { useConnection, useRemote } from "../lib/hooks";
import { isImageGenerationModel } from "../lib/imageGeneration";
import { isFreeModel, type ModelCostTier } from "../lib/usage";

/** Stable identity across providers: the same model id can exist twice. */
function modelKey(model: ModelInfo): string {
  return `${model.providerID ?? ""}/${model.modelID ?? model.id}`;
}

function contextOf(model: ModelInfo): number | undefined {
  return model.limit?.context ?? model.contextLength;
}

function freeOf(model: ModelInfo): boolean {
  return isFreeModel({
    id: model.id,
    modelID: model.modelID,
    providerID: model.providerID,
    name: model.name,
    cost: Array.isArray(model.cost) ? (model.cost as ModelCostTier[]) : undefined,
  });
}

/** Pins are a local client preference (the server has no favourite flag). */
function readPinnedModels(): Set<string> {
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(PINNED_MODELS_KEY) ?? "[]");
    return new Set(
      Array.isArray(parsed) ? parsed.filter((value): value is string => typeof value === "string") : [],
    );
  } catch {
    return new Set();
  }
}

interface CustomRow {
  provider: CustomProvider;
  model: CustomModel;
}

/** Small switch. Custom models: on/off on the server. Catalog models:
 *  pinned first in this list (stored locally) — the server has no
 *  per-model disable for catalog entries, so the toggle never fakes one. */
function Toggle({
  checked,
  disabled,
  label,
  title,
  onClick,
}: {
  checked: boolean;
  disabled?: boolean;
  label: string;
  title: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      title={title}
      disabled={disabled}
      onClick={onClick}
      className={`relative h-5 w-9 shrink-0 rounded-full outline-none transition-colors focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50 ${
        checked ? "bg-accent" : "bg-border"
      }`}
    >
      <span
        aria-hidden="true"
        className={`absolute top-0.5 size-4 rounded-full bg-white transition-all ${
          checked ? "left-[18px]" : "left-0.5"
        }`}
      />
    </button>
  );
}

export default function ModelsPage({ embedded = false }: { embedded?: boolean } = {}) {
  const { data: models, loading, reload: reloadModels } = useRemote(listModels, [], []);
  const connection = useConnection();
  const { data: providers, reload: reloadProviders } = useRemote(listProviders, [], []);
  // Saved custom providers/models. A failure (older server, offline) just
  // means no Edit/Remove actions — the catalog itself still renders.
  const { data: customProviders, reload: reloadCustom } = useRemote(
    () => listCustomModels().catch(() => [] as CustomProvider[]),
    [],
    [],
  );
  const [query, setQuery] = useState("");
  const [pinned, setPinned] = useState<Set<string>>(() => readPinnedModels());
  const [dialog, setDialog] = useState<{ edit?: CustomRow; forceCustom?: boolean } | null>(null);
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [actionError, setActionError] = useState("");

  // Saving/removing/toggling a custom model (here or in Providers) refreshes
  // the catalog, the provider list and the custom rows together.
  useEffect(() => {
    const refresh = () => {
      reloadModels();
      reloadProviders();
      reloadCustom();
    };
    window.addEventListener(CUSTOM_MODELS_CHANGED_EVENT, refresh);
    return () => window.removeEventListener(CUSTOM_MODELS_CHANGED_EVENT, refresh);
  }, [reloadModels, reloadProviders, reloadCustom]);

  const customByKey = useMemo(() => {
    const map = new Map<string, CustomRow>();
    for (const provider of customProviders) {
      for (const model of provider.models) {
        map.set(customModelKey(provider.providerId, model.modelId), { provider, model });
      }
    }
    return map;
  }, [customProviders]);

  // Disabled custom models drop out of the server catalog; keep them as rows
  // here so they can be re-enabled, edited or removed.
  const allModels = useMemo<ModelInfo[]>(() => {
    const catalogKeys = new Set(models.map(modelKey));
    const missing = [...customByKey.entries()]
      .filter(([key]) => !catalogKeys.has(key))
      .map(([, { provider, model }]): ModelInfo => ({
        id: model.modelId,
        modelID: model.modelId,
        providerID: provider.providerId,
        name: model.name,
        limit: { context: model.context, output: model.output },
      }));
    return [...models, ...missing];
  }, [models, customByKey]);

  const providerName = useMemo(() => {
    const serverNames = new Map(providers.map((provider) => [provider.id, provider.name]));
    // Account entries carry the account in their name ("OpenAI · Account 2");
    // that wins over the server's plain service name so routing is visible.
    for (const provider of customProviders) {
      serverNames.set(provider.providerId, provider.providerName);
    }
    return (providerID: string | undefined): string =>
      providerID ? providerDisplayName(providerID, serverNames.get(providerID)) : "Unknown";
  }, [providers, customProviders]);

  const toggleCustomEnabled = async (row: CustomRow) => {
    const key = customModelKey(row.provider.providerId, row.model.modelId);
    setBusyKey(key);
    setActionError("");
    try {
      const form = formForEdit(row.provider, row.model);
      await saveCustomModel(
        buildSavePayload({ ...form, enabled: row.model.disabled }),
      );
      notifyCustomModelsChanged();
    } catch (cause) {
      setActionError(
        `Couldn't ${row.model.disabled ? "enable" : "disable"} ${row.model.name}: ${errorMessage(cause)}`,
      );
    } finally {
      setBusyKey(null);
    }
  };

  const removeCustom = async (row: CustomRow) => {
    const key = customModelKey(row.provider.providerId, row.model.modelId);
    setBusyKey(key);
    setActionError("");
    try {
      await deleteCustomModel(row.provider.providerId, row.model.modelId);
      setConfirmRemove(null);
      notifyCustomModelsChanged();
    } catch (cause) {
      setActionError(`Couldn't remove ${row.model.name}: ${errorMessage(cause)}`);
    } finally {
      setBusyKey(null);
    }
  };

  const togglePin = (key: string) => {
    setPinned((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      try {
        window.localStorage.setItem(PINNED_MODELS_KEY, JSON.stringify([...next]));
      } catch {
        // Storage can be unavailable; the pin still applies this session.
      }
      return next;
    });
  };

  // Search, then group by provider. Pinned models lead their group.
  const groups = useMemo(() => {
    const needle = query.trim().toLowerCase();
    const matches = needle
      ? allModels.filter((model) =>
          [model.name, model.modelID, model.id, providerName(model.providerID), model.providerID]
            .filter(Boolean)
            .some((field) => field!.toLowerCase().includes(needle)),
        )
      : allModels;
    const byProvider = new Map<string, ModelInfo[]>();
    for (const model of matches) {
      const name = providerName(model.providerID);
      const rows = byProvider.get(name) ?? [];
      rows.push(model);
      byProvider.set(name, rows);
    }
    return [...byProvider.entries()]
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([name, rows]) => ({
        name,
        rows: rows.sort((a, b) => {
          const pinnedDelta =
            Number(pinned.has(modelKey(b))) - Number(pinned.has(modelKey(a)));
          if (pinnedDelta !== 0) return pinnedDelta;
          return (a.name ?? a.id).localeCompare(b.name ?? b.id);
        }),
      }));
  }, [allModels, query, pinned, providerName]);

  const visibleCount = groups.reduce((sum, group) => sum + group.rows.length, 0);

  const addButtons = (
    <span className="flex flex-wrap gap-2">
      <Button onClick={() => setDialog({})}>
        <Icon name="plus" className="size-4" />
        Add provider
      </Button>
      <Button variant="primary" onClick={() => setDialog({ forceCustom: true })}>
        <Icon name="plus" className="size-4" />
        Add custom provider
      </Button>
    </span>
  );

  const content = (
    <div className="mx-auto max-w-4xl">
      <div className="mb-3 flex flex-wrap items-center gap-2">
        <div className="relative min-w-48 flex-1">
          <Icon
            name="search"
            className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted"
          />
          <TextInput
            value={query}
            onChange={(event) => setQuery(event.currentTarget.value)}
            placeholder="Search models…"
            aria-label="Search models"
            className="w-full pl-8"
          />
        </div>
        {addButtons}
      </div>

      {actionError && (
        <p
          role="alert"
          className="mb-3 rounded-lg border border-danger/40 px-3 py-2 text-sm text-danger"
        >
          {actionError}
        </p>
      )}
      {dialog && (
        <AddModelDialog
          edit={dialog.edit}
          forceCustom={dialog.forceCustom}
          onClose={() => setDialog(null)}
        />
      )}

      {loading && models.length === 0 ? (
        <p className="py-10 text-center text-sm text-muted">Loading models…</p>
      ) : connection.status === "offline" && models.length === 0 ? (
        <EmptyState
          icon="cube"
          title="Can't reach the rally server"
          description="Your models are not gone — the server did not answer. Use Retry in the banner above once it is running again."
        />
      ) : allModels.length === 0 ? (
        <EmptyState
          icon="cube"
          title="No models yet"
          description="Add a provider, or a custom provider with its base URL and API key."
          action={addButtons}
        />
      ) : visibleCount === 0 ? (
        <EmptyState
          icon="search"
          title="No models match"
          description={`Nothing matches “${query.trim()}”.`}
        />
      ) : (
        <>
          <div className="flex flex-col gap-5">
            {groups.map((group) => (
              <section key={group.name} aria-label={`${group.name} models`}>
                <h3 className="mb-1.5 flex items-center gap-2">
                  <span
                    aria-hidden="true"
                    className="grid size-6 shrink-0 place-items-center rounded-md border border-border bg-surface text-11 font-semibold text-accent"
                  >
                    {providerInitials(group.name)}
                  </span>
                  <span className="truncate text-sm font-medium text-foreground">
                    {group.name}
                  </span>
                  <span className="text-sm tabular-nums text-muted">
                    {group.rows.length}
                  </span>
                </h3>
                <div className="divide-y divide-border overflow-hidden rounded-lg border border-border">
                  {group.rows.map((model) => {
                    const key = modelKey(model);
                    const custom = customByKey.get(key);
                    const busy = busyKey === key;
                    const context = contextOf(model);
                    const name = model.name ?? model.id;
                    return (
                      <div
                        key={key}
                        className={`flex items-center gap-3 px-3 py-2.5 hover:bg-surface ${
                          custom?.model.disabled ? "opacity-60" : ""
                        }`}
                      >
                        <span className="min-w-0 flex-1">
                          <span className="flex flex-wrap items-center gap-1.5">
                            <span className="truncate text-sm text-foreground">{name}</span>
                            {freeOf(model) && <Badge tone="accent">Free</Badge>}
                            {isImageGenerationModel(model) && (
                              <Badge tone="muted">Image</Badge>
                            )}
                          </span>
                          <span className="block truncate font-mono text-11 text-muted">
                            {model.modelID ?? model.id}
                          </span>
                        </span>
                        <span
                          className="shrink-0 text-sm tabular-nums text-muted"
                          title={
                            context
                              ? `${context.toLocaleString("en-US")} token context`
                              : undefined
                          }
                        >
                          {context ? `${formatContextTokens(context)} ctx` : "—"}
                        </span>
                        {custom &&
                          (confirmRemove === key ? (
                            <span className="flex shrink-0 items-center gap-1 whitespace-nowrap">
                              <span className="text-sm text-muted">Remove?</span>
                              <Button
                                size="xs"
                                variant="outline"
                                disabled={busy}
                                onClick={() => void removeCustom(custom)}
                              >
                                {busy ? "Removing…" : "Confirm"}
                              </Button>
                              <Button
                                size="xs"
                                variant="ghost"
                                disabled={busy}
                                onClick={() => setConfirmRemove(null)}
                              >
                                Cancel
                              </Button>
                            </span>
                          ) : (
                            <span className="flex shrink-0 items-center gap-1 whitespace-nowrap">
                              <Button
                                size="xs"
                                variant="ghost"
                                disabled={busy}
                                aria-label={`Edit ${custom.model.name}`}
                                onClick={() => setDialog({ edit: custom })}
                              >
                                Edit
                              </Button>
                              <Button
                                size="xs"
                                variant="ghost"
                                disabled={busy}
                                aria-label={`Remove ${custom.model.name}`}
                                onClick={() => setConfirmRemove(key)}
                              >
                                Remove
                              </Button>
                            </span>
                          ))}
                        {custom ? (
                          <Toggle
                            checked={!custom.model.disabled}
                            disabled={busy}
                            label={`${custom.model.disabled ? "Enable" : "Disable"} ${name}`}
                            title={custom.model.disabled ? "Enable model" : "Disable model"}
                            onClick={() => void toggleCustomEnabled(custom)}
                          />
                        ) : (
                          <Toggle
                            checked={pinned.has(key)}
                            label={`${pinned.has(key) ? "Unpin" : "Pin"} ${name}`}
                            title={pinned.has(key) ? "Pinned first" : "Pin first"}
                            onClick={() => togglePin(key)}
                          />
                        )}
                      </div>
                    );
                  })}
                </div>
              </section>
            ))}
          </div>
          <p className="mt-3 text-sm tabular-nums text-muted">
            {visibleCount} of {allModels.length} models · Toggle pins a model
            first; custom models toggle on/off.
          </p>
        </>
      )}
    </div>
  );
  if (embedded) return content;
  return (
    <Page
      title="Models"
      description="Search your models, pin favourites, add a custom provider."
      actions={<Link to="/settings/$section" params={{ section: "providers" }} className="text-sm text-accent hover:underline">Providers</Link>}
    >
      {content}
    </Page>
  );
}
