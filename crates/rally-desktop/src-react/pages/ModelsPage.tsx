import { Link } from "@tanstack/react-router";
import { useEffect, useMemo, useState } from "react";

import { Icon } from "../components/icons";
import { OpenAiImageGenerationNote } from "../components/OpenAiImageGenerationNote";
import AddModelDialog from "../components/settings/AddModelDialog";
import { Badge, Button, EmptyState, Page, Select, TextInput } from "../components/ui";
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
import { PINNED_MODELS_KEY } from "../lib/providerCatalog";
import { useConnection, useRemote } from "../lib/hooks";
import { isImageGenerationModel, isOpenAiProvider } from "../lib/imageGeneration";

type ModelSort = "provider" | "name" | "context";

/** Stable identity across providers: the same model id can exist twice. */
function modelKey(model: ModelInfo): string {
  return `${model.providerID ?? ""}/${model.modelID ?? model.id}`;
}

function contextOf(model: ModelInfo): number | undefined {
  return model.limit?.context ?? model.contextLength;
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
  const [sort, setSort] = useState<ModelSort>("provider");
  const [pinned, setPinned] = useState<Set<string>>(() => readPinnedModels());
  const [dialog, setDialog] = useState<{ edit?: CustomRow } | null>(null);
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

  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase();
    const matches = needle
      ? allModels.filter((model) =>
          [model.name, model.modelID, model.id, providerName(model.providerID), model.providerID]
            .filter(Boolean)
            .some((field) => field!.toLowerCase().includes(needle)),
        )
      : [...allModels];
    const byName = (a: ModelInfo, b: ModelInfo) =>
      (a.name ?? a.id).localeCompare(b.name ?? b.id);
    matches.sort((a, b) => {
      // Locally pinned models always lead, whatever the sort.
      const pinnedDelta = Number(pinned.has(modelKey(b))) - Number(pinned.has(modelKey(a)));
      if (pinnedDelta !== 0) return pinnedDelta;
      if (sort === "context") return (contextOf(b) ?? 0) - (contextOf(a) ?? 0) || byName(a, b);
      if (sort === "name") return byName(a, b);
      return (
        providerName(a.providerID).localeCompare(providerName(b.providerID)) || byName(a, b)
      );
    });
    return matches;
  }, [allModels, query, sort, pinned, providerName]);

  const content = (
    <>
      <div className="mx-auto mb-3 flex max-w-4xl flex-wrap items-center gap-3">
        <p className="min-w-48 flex-1 text-sm text-muted">
          Add a provider to connect a service account — its models are added
          automatically. Multiple accounts of one service stay separate, each
          with its own key and models.
        </p>
        <Button variant="primary" onClick={() => setDialog({})}>
          <Icon name="plus" className="size-4" />
          Add provider
        </Button>
      </div>
      {actionError && (
        <p
          role="alert"
          className="mx-auto mb-3 max-w-4xl rounded-lg border border-danger/40 px-3 py-2 text-sm text-danger"
        >
          {actionError}
        </p>
      )}
      {dialog && (
        <AddModelDialog edit={dialog.edit} onClose={() => setDialog(null)} />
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
          title="No models available"
          description="Add a provider — pick a service, connect an account, and its models appear here. Custom OpenAI-compatible endpoints work too."
          action={
            <span className="flex items-center gap-3">
              <Button variant="primary" onClick={() => setDialog({})}>
                <Icon name="plus" className="size-4" />
                Add provider
              </Button>
              <Link to="/settings/$section" params={{ section: "providers" }} className="text-sm text-accent hover:underline">Providers</Link>
            </span>
          }
        />
      ) : (
        <div className="mx-auto max-w-4xl">
          {(providers.some((provider) => isOpenAiProvider(provider.id, provider.name)) ||
            models.some((model) => isOpenAiProvider(model.providerID))) && (
            <OpenAiImageGenerationNote className="mb-3" />
          )}
          <div className="mb-3 flex flex-wrap items-center gap-2">
            <div className="relative min-w-48 flex-1">
              <Icon
                name="search"
                className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted"
              />
              <TextInput
                value={query}
                onChange={(event) => setQuery(event.currentTarget.value)}
                placeholder="Search models or providers…"
                aria-label="Search models"
                className="w-full pl-8"
              />
            </div>
            <label className="flex items-center gap-2 text-sm text-muted">
              Sort
              <Select
                value={sort}
                onChange={(event) => setSort(event.currentTarget.value as ModelSort)}
                aria-label="Sort models"
              >
                <option value="provider">Provider</option>
                <option value="name">Name</option>
                <option value="context">Context (largest)</option>
              </Select>
            </label>
          </div>

          {visible.length === 0 ? (
            <EmptyState
              icon="search"
              title="No models match"
              description={`Nothing matches “${query.trim()}”. Try a model or provider name.`}
            />
          ) : (
            <div className="overflow-hidden rounded-lg border border-border">
              <table className="w-full text-left text-sm">
                <thead className="bg-surface text-muted">
                  <tr>
                    <th className="w-10 px-3 py-2 font-medium">
                      <span className="sr-only">Pin</span>
                    </th>
                    <th className="px-3 py-2 font-medium">Model</th>
                    <th className="px-3 py-2 font-medium">ID</th>
                    <th className="px-3 py-2 font-medium">Provider</th>
                    <th className="px-3 py-2 text-right font-medium">Context</th>
                    <th className="px-3 py-2 text-right font-medium">Max output</th>
                    <th className="px-3 py-2 text-right font-medium">
                      <span className="sr-only">Custom model actions</span>
                    </th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border">
                  {visible.map((model) => {
                    const key = modelKey(model);
                    const isPinned = pinned.has(key);
                    const context = contextOf(model);
                    const custom = customByKey.get(key);
                    const busy = busyKey === key;
                    return (
                      <tr
                        key={key}
                        className={`hover:bg-surface ${custom?.model.disabled ? "opacity-60" : ""}`}
                      >
                        <td className="px-3 py-2">
                          <button
                            type="button"
                            onClick={() => togglePin(key)}
                            aria-pressed={isPinned}
                            aria-label={`${isPinned ? "Unpin" : "Pin"} ${model.name ?? model.id} (stored locally)`}
                            title={isPinned ? "Unpin (pinned locally)" : "Pin locally"}
                            className={`grid size-6 place-items-center rounded outline-none focus-visible:ring-2 focus-visible:ring-accent ${
                              isPinned
                                ? "text-accent"
                                : "text-muted/50 hover:text-foreground"
                            }`}
                          >
                            <Icon name="pin" className="size-3.5" />
                          </button>
                        </td>
                        <td className="px-3 py-2 text-foreground">
                          {model.name ?? model.id}
                          {isPinned && (
                            <span className="ml-2 align-middle">
                              <Badge tone="accent">pinned locally</Badge>
                            </span>
                          )}
                          {isImageGenerationModel(model) && (
                            <span className="ml-2 align-middle">
                              <Badge tone="muted">image generation</Badge>
                            </span>
                          )}
                          {custom && (
                            <span className="ml-2 align-middle">
                              <Badge tone="muted">
                                {custom.provider.accountLabel ?? "custom"}
                              </Badge>
                            </span>
                          )}
                          {custom?.model.disabled && (
                            <span className="ml-2 align-middle">
                              <Badge tone="muted">disabled</Badge>
                            </span>
                          )}
                        </td>
                        <td className="max-w-56 truncate px-3 py-2 font-mono text-11 text-muted" title={model.modelID ?? model.id}>{model.modelID ?? model.id}</td>
                        <td className="px-3 py-2 text-muted">{providerName(model.providerID)}</td>
                        <td
                          className="px-3 py-2 text-right tabular-nums text-muted"
                          title={context ? `${context.toLocaleString("en-US")} tokens` : undefined}
                        >
                          {formatContextTokens(context)}
                        </td>
                        <td
                          className="px-3 py-2 text-right tabular-nums text-muted"
                          title={
                            model.limit?.output
                              ? `${model.limit.output.toLocaleString("en-US")} tokens`
                              : undefined
                          }
                        >
                          {formatContextTokens(model.limit?.output)}
                        </td>
                        <td className="px-3 py-2">
                          {custom &&
                            (confirmRemove === key ? (
                              <span className="flex items-center justify-end gap-1 whitespace-nowrap">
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
                              <span className="flex items-center justify-end gap-1 whitespace-nowrap">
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
                                  aria-pressed={!custom.model.disabled}
                                  aria-label={`${custom.model.disabled ? "Enable" : "Disable"} ${custom.model.name}`}
                                  onClick={() => void toggleCustomEnabled(custom)}
                                >
                                  {busy
                                    ? "Saving…"
                                    : custom.model.disabled
                                      ? "Enable"
                                      : "Disable"}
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
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
              <p className="border-t border-border bg-surface px-3 py-2 text-11 tabular-nums text-muted">
                Showing {visible.length} of {allModels.length} model{allModels.length === 1 ? "" : "s"} ·{" "}
                {providers.length} provider{providers.length === 1 ? "" : "s"} configured. Pins are
                stored locally in this app, not on the server.
              </p>
            </div>
          )}
        </div>
      )}
    </>
  );
  if (embedded) return content;
  return (
    <Page
      title="Models"
      description="Model catalog from your provider accounts. Add a provider to connect another service or account."
      actions={<Link to="/settings/$section" params={{ section: "providers" }} className="text-sm text-accent hover:underline">Providers</Link>}
    >
      {content}
    </Page>
  );
}
