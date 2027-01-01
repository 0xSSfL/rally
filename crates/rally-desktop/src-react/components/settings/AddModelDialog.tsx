/**
 * Add provider wizard + edit-custom-model dialog.
 *
 * Add mode is a three-step wizard, mirroring the TUI connect flow:
 *   1. Service — the full catalog (every connectable service) plus a
 *      Custom OpenAI-compatible card.
 *   2. Account — existing accounts for the service (switch / rename /
 *      remove) and a new-account form: label ("Account 1", "Account 2", …),
 *      sign-in method (API key / OAuth / env), API key + optional base-URL
 *      override for key accounts. Each API-key account is saved as its own
 *      provider entry, so accounts keep distinct credentials, model lists
 *      and routing.
 *   3. Models — catalog models (merged with any the endpoint reported on
 *      Test & fetch) as a searchable checkbox list. API-key accounts save
 *      the selected models on the account entry; OAuth/env accounts get
 *      every catalog model automatically and the selection is pinned
 *      locally so those models list first.
 *
 * A saved API key is never shown: the server only reports `hasApiKey`, key
 * fields are password inputs that start empty, and a typed key is sent
 * once on save/test and never read back.
 *
 * Pure merge/selection/payload logic lives in lib/providerCatalog.ts and
 * lib/customModels.ts (unit-tested); HTTP lives in lib/api.ts.
 */
import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";

import {
  activateCredential,
  cancelIntegrationOAuth,
  completeIntegrationOAuth,
  deleteCredential,
  deleteCustomProvider,
  errorMessage,
  getIntegrationOAuthStatus,
  listCustomModels,
  listIntegrations,
  listProviderCatalog,
  renameCredential,
  saveCustomModel,
  saveCustomProviderAccount,
  startIntegrationOAuth,
  testCustomModel,
  type CatalogModel,
  type CatalogProvider,
  type CustomModel,
  type CustomModelTestResult,
  type CustomProvider,
  type Integration,
  type MergedProvider,
  type OAuthAttempt,
  type ProviderAccount,
} from "../../lib/api";
import {
  buildSavePayload,
  buildTestPayload,
  formForEdit,
  hasFormErrors,
  notifyCustomModelsChanged,
  validateCustomModelForm,
  type CustomModelForm,
  type CustomModelFormErrors,
  type DiscoveredModel,
} from "../../lib/customModels";
import { isHttpUrl } from "../../lib/browser";
import { formatContextTokens } from "../../lib/format";
import {
  accountLabels,
  accountProviderId,
  authBadges,
  buildAccountSavePayload,
  buildRenameCustomAccountPayload,
  customAccount,
  customProviderId,
  defaultSelectedModelIds,
  mergeDiscoveredModels,
  mergeProviders,
  nextAccountLabel,
  PINNED_MODELS_KEY,
  pinModelKeys,
  providerInitials,
  searchModels,
  searchProviders,
  selectAllModelIds,
  selectedModels,
  standaloneCustomProviders,
  toggleModelId,
} from "../../lib/providerCatalog";
import { Icon } from "../icons";
import { Badge, Button, TextInput } from "../ui";

export interface AddModelDialogProps {
  /** Editing this saved model instead of adding a provider/account. */
  edit?: { provider: CustomProvider; model: CustomModel };
  /** Preselect a catalog service (step 2) — e.g. "Add account" in Providers. */
  initialCatalogProviderId?: string;
  /** Legacy: preselect a saved custom provider. Resolved to its catalog
   *  service when it is an account entry, else the Custom card. */
  initialProviderId?: string;
  /** Open straight on the Custom OpenAI-compatible card. */
  forceCustom?: boolean;
  /** Legacy alias of forceCustom (Settings "Add provider"). */
  forceNewProvider?: boolean;
  /** Prefill the Custom card (adding another account of a custom service). */
  initialCustom?: { name: string; baseUrl: string };
  onClose: () => void;
  /** Called after a successful save (the changed event fires too). */
  onSaved?: () => void;
}

const CUSTOM_ID = "__custom__";

export default function AddModelDialog(props: AddModelDialogProps) {
  if (props.edit) return <EditCustomModelDialog {...props} edit={props.edit} />;
  return <AddProviderWizard {...props} />;
}

// ---------------------------------------------------------------------------
// Dialog shell (focus trap, Escape, backdrop)
// ---------------------------------------------------------------------------

function DialogShell({
  title,
  help,
  busy,
  wide,
  onClose,
  footer,
  children,
}: {
  title: string;
  help: string;
  busy: boolean;
  wide?: boolean;
  onClose: () => void;
  footer: ReactNode;
  children: ReactNode;
}) {
  const uid = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  const dialogRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const opener = document.activeElement as HTMLElement | null;
    return () => opener?.focus?.();
  }, []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busy) {
        event.preventDefault();
        onClose();
        return;
      }
      if (event.key !== "Tab" || !dialogRef.current) return;
      const focusable = dialogRef.current.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), select:not([disabled]), [href], [tabindex]:not([tabindex="-1"])',
      );
      if (focusable.length === 0) return;
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  return (
    <div className="fixed inset-0 z-50">
      <div
        aria-hidden="true"
        className="absolute inset-0 bg-black/60 backdrop-blur-sm"
        onMouseDown={(event) => {
          if (event.target === event.currentTarget && !busy) onClose();
        }}
      />
      <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-4">
        <div
          ref={dialogRef}
          role="dialog"
          aria-modal="true"
          aria-labelledby={`${uid}-title`}
          aria-describedby={`${uid}-help`}
          className={`pointer-events-auto flex max-h-[90vh] w-full flex-col overflow-hidden rounded-2xl border border-border bg-canvas shadow-2xl ${
            wide ? "max-w-2xl" : "max-w-xl"
          }`}
        >
          <header className="flex shrink-0 items-start gap-3 border-b border-border px-5 py-4">
            <span className="grid size-8 shrink-0 place-items-center rounded-lg border border-border bg-surface text-accent">
              <Icon name="plug" className="size-4" />
            </span>
            <div className="min-w-0 flex-1">
              <h2 id={`${uid}-title`} className="text-base font-semibold text-foreground">
                {title}
              </h2>
              <p id={`${uid}-help`} className="mt-0.5 text-sm text-muted">
                {help}
              </p>
            </div>
            <button
              type="button"
              onClick={onClose}
              disabled={busy}
              aria-label={`Close ${title.toLowerCase()}`}
              className="grid size-8 shrink-0 place-items-center rounded-md text-muted outline-none hover:bg-surface hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50"
            >
              <Icon name="x" className="size-4" />
            </button>
          </header>
          <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">{children}</div>
          <footer className="flex shrink-0 flex-wrap items-center gap-2 border-t border-border px-5 py-3">
            {footer}
          </footer>
        </div>
      </div>
    </div>
  );
}

function Field({
  label,
  htmlFor,
  error,
  hint,
  className,
  children,
}: {
  label: string;
  htmlFor: string;
  error?: string;
  hint?: string;
  className?: string;
  children: ReactNode;
}) {
  return (
    <div className={className}>
      <label htmlFor={htmlFor} className="mb-1 block text-sm text-foreground">
        {label}
      </label>
      {children}
      {hint && !error && <p className="mt-1 text-sm text-muted">{hint}</p>}
      {error && (
        <p role="alert" className="mt-1 text-sm text-danger">
          {error}
        </p>
      )}
    </div>
  );
}

function CheckField({
  label,
  hint,
  checked,
  disabled,
  onChange,
}: {
  label: string;
  hint?: string;
  checked: boolean;
  disabled: boolean;
  onChange: (value: boolean) => void;
}) {
  return (
    <label className="flex items-start gap-2 text-sm text-foreground">
      <input
        type="checkbox"
        checked={checked}
        disabled={disabled}
        onChange={(event) => onChange(event.currentTarget.checked)}
        className="mt-0.5 size-4 shrink-0 accent-current"
      />
      <span>
        {label}
        {hint && <span className="block text-sm text-muted">{hint}</span>}
      </span>
    </label>
  );
}

function Alert({ children }: { children: ReactNode }) {
  return (
    <p
      role="alert"
      className="rounded-lg border border-danger/40 px-3 py-2 text-sm text-danger"
    >
      {children}
    </p>
  );
}

function validHttpUrl(value: string): boolean {
  try {
    const url = new URL(value);
    return url.protocol === "http:" || url.protocol === "https:";
  } catch {
    return false;
  }
}

// ---------------------------------------------------------------------------
// Add provider wizard
// ---------------------------------------------------------------------------

type MethodKey = string; // "api-key" | "oauth:<methodId>" | "env"

interface MethodOption {
  key: MethodKey;
  label: string;
  kind: "api-key" | "oauth" | "env";
  methodId?: string;
}

function methodOptions(provider: MergedProvider | null): MethodOption[] {
  if (!provider) return [{ key: "api-key", label: "API key", kind: "api-key" }];
  const options: MethodOption[] = [];
  const hasKeyMethod = provider.methods.some((method) => method.type === "key");
  // API-key accounts are saved as account provider entries; offer them when
  // the service accepts keys or has no integration row restricting methods.
  if (hasKeyMethod || !provider.integration) {
    options.push({ key: "api-key", label: "API key", kind: "api-key" });
  }
  for (const method of provider.methods) {
    if (method.type === "oauth" && method.id) {
      options.push({
        key: `oauth:${method.id}`,
        label: method.label ?? "Sign in (OAuth)",
        kind: "oauth",
        methodId: method.id,
      });
    }
  }
  const envNames = [
    ...new Set([
      ...provider.env,
      ...provider.methods.flatMap((method) =>
        method.type === "env" ? (method.names ?? []) : [],
      ),
    ]),
  ];
  if (envNames.length > 0) {
    options.push({ key: "env", label: "Environment variable", kind: "env" });
  }
  if (options.length === 0) {
    options.push({ key: "api-key", label: "API key", kind: "api-key" });
  }
  return options;
}

function AddProviderWizard(props: AddModelDialogProps) {
  const { onClose, onSaved } = props;
  const uid = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  const fieldId = (name: string) => `${uid}-${name}`;

  const [loading, setLoading] = useState(true);
  const [loadErrors, setLoadErrors] = useState<string[]>([]);
  const [catalog, setCatalog] = useState<CatalogProvider[]>([]);
  const [integrations, setIntegrations] = useState<Integration[]>([]);
  const [customProviders, setCustomProviders] = useState<CustomProvider[]>([]);

  const [step, setStep] = useState<1 | 2 | 3>(1);
  const [query, setQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(null);

  // New-account form
  const [showNewAccount, setShowNewAccount] = useState(true);
  const [showExisting, setShowExisting] = useState(false);
  const [label, setLabel] = useState("Account 1");
  const [methodKey, setMethodKey] = useState<MethodKey>("api-key");
  const [apiKey, setApiKey] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [customName, setCustomName] = useState(props.initialCustom?.name ?? "");
  const [formError, setFormError] = useState("");

  // Test & fetch
  const [testResult, setTestResult] = useState<CustomModelTestResult | null>(null);
  const [discovered, setDiscovered] = useState<DiscoveredModel[]>([]);

  // OAuth
  const [attempt, setAttempt] = useState<OAuthAttempt | null>(null);
  const [oauthCode, setOauthCode] = useState("");
  const [oauthDone, setOauthDone] = useState(false);
  const [oauthStatus, setOauthStatus] = useState("");

  // Models step
  const [modelQuery, setModelQuery] = useState("");
  const [selectedModelIds, setSelectedModelIds] = useState<Set<string>>(new Set());
  const [manualModels, setManualModels] = useState<DiscoveredModel[]>([]);
  const [manualModelId, setManualModelId] = useState("");

  // Account row actions
  const [busy, setBusy] = useState<string | null>(null);
  const [actionError, setActionError] = useState("");
  const [renaming, setRenaming] = useState<{ id: string; value: string } | null>(null);
  const [confirmRemoveId, setConfirmRemoveId] = useState<string | null>(null);

  const merged = useMemo(
    () => mergeProviders(catalog, integrations, customProviders),
    [catalog, integrations, customProviders],
  );
  const standalone = useMemo(
    () => standaloneCustomProviders(customProviders),
    [customProviders],
  );
  const provider: MergedProvider | null =
    selectedId && selectedId !== CUSTOM_ID
      ? (merged.find((row) => row.id === selectedId) ?? null)
      : null;
  const isCustom = selectedId === CUSTOM_ID;
  const accounts: ProviderAccount[] = isCustom
    ? standalone.map(customAccount)
    : (provider?.accounts ?? []);
  const options = useMemo(() => methodOptions(provider), [provider]);
  const method = options.find((option) => option.key === methodKey) ?? options[0];
  const takenIds = useMemo(
    () => [
      ...customProviders.map((row) => row.providerId),
      ...catalog.map((row) => row.providerId),
      ...integrations.map((row) => row.id),
    ],
    [customProviders, catalog, integrations],
  );
  const availableModels: CatalogModel[] = useMemo(
    () =>
      mergeDiscoveredModels(
        mergeDiscoveredModels(provider?.models ?? [], discovered),
        manualModels,
      ),
    [provider, discovered, manualModels],
  );
  const visibleProviders = searchProviders(merged, query);
  const customCardVisible =
    !query.trim() ||
    "custom provider add custom openai-compatible endpoint local gateway inferway".includes(
      query.trim().toLowerCase(),
    ) ||
    standalone.some((row) =>
      row.providerName.toLowerCase().includes(query.trim().toLowerCase()),
    );

  const loadAll = async (): Promise<{
    catalog: CatalogProvider[];
    integrations: Integration[];
    customProviders: CustomProvider[];
  }> => {
    const [catalogResult, integrationsResult, customResult] = await Promise.allSettled([
      listProviderCatalog(),
      listIntegrations(),
      listCustomModels(),
    ]);
    const errors: string[] = [];
    const nextCatalog =
      catalogResult.status === "fulfilled" ? catalogResult.value : [];
    if (catalogResult.status === "rejected") {
      errors.push(
        `Couldn't load the provider catalog (${errorMessage(catalogResult.reason)}).`,
      );
    }
    const nextIntegrations =
      integrationsResult.status === "fulfilled" ? integrationsResult.value : [];
    if (integrationsResult.status === "rejected") {
      errors.push(
        `Couldn't load connected accounts (${errorMessage(integrationsResult.reason)}).`,
      );
    }
    const nextCustom = customResult.status === "fulfilled" ? customResult.value : [];
    if (customResult.status === "rejected") {
      errors.push(
        `Couldn't load saved custom providers (${errorMessage(customResult.reason)}).`,
      );
    }
    setCatalog(nextCatalog);
    setIntegrations(nextIntegrations);
    setCustomProviders(nextCustom);
    setLoadErrors(errors);
    return {
      catalog: nextCatalog,
      integrations: nextIntegrations,
      customProviders: nextCustom,
    };
  };

  const choose = (
    id: string,
    data: {
      catalog: CatalogProvider[];
      integrations: Integration[];
      customProviders: CustomProvider[];
    },
  ) => {
    const rows = mergeProviders(data.catalog, data.integrations, data.customProviders);
    const row = id === CUSTOM_ID ? null : rows.find((entry) => entry.id === id);
    const rowAccounts =
      id === CUSTOM_ID
        ? standaloneCustomProviders(data.customProviders).map(customAccount)
        : (row?.accounts ?? []);
    const nextLabel = nextAccountLabel(accountLabels(rowAccounts));
    setSelectedId(id);
    setStep(2);
    setShowNewAccount(id === CUSTOM_ID || rowAccounts.length === 0);
    setShowExisting(false);
    setLabel(nextLabel);
    setMethodKey(methodOptions(row ?? null)[0].key);
    setApiKey("");
    setBaseUrl(
      id === CUSTOM_ID
        ? (props.initialCustom?.baseUrl ?? "")
        : (row?.baseUrl ?? ""),
    );
    setCustomName(props.initialCustom?.name ?? "");
    setFormError("");
    setActionError("");
    setTestResult(null);
    setDiscovered([]);
    setManualModels([]);
    setAttempt(null);
    setOauthCode("");
    setOauthDone(false);
    setOauthStatus("");
    setSelectedModelIds(defaultSelectedModelIds(row?.models ?? []));
    setModelQuery("");
    setRenaming(null);
    setConfirmRemoveId(null);
  };

  // Initial load + preselection.
  useEffect(() => {
    let cancelled = false;
    void loadAll()
      .then((data) => {
        if (cancelled) return;
        const preselect =
          props.initialCatalogProviderId ??
          (props.initialProviderId
            ? (data.customProviders.find(
                (row) => row.providerId === props.initialProviderId,
              )?.canonicalProviderId ?? props.initialProviderId)
            : undefined);
        if (props.forceCustom || props.forceNewProvider) {
          choose(CUSTOM_ID, data);
        } else if (
          preselect &&
          mergeProviders(data.catalog, data.integrations, data.customProviders).some(
            (row) => row.id === preselect,
          )
        ) {
          choose(preselect, data);
        } else if (props.initialProviderId) {
          choose(CUSTOM_ID, data);
        }
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
    // Mount-only: props are the dialog's opening state.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const reload = async () => {
    await loadAll();
  };

  useEffect(() => {
    if (step === 2 && !loading && accounts.length === 0) setShowNewAccount(true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [step, loading, accounts.length]);

  const runAccountAction = async (key: string, work: () => Promise<unknown>) => {
    setBusy(key);
    setActionError("");
    try {
      await work();
      notifyCustomModelsChanged();
      await reload();
      setRenaming(null);
      setConfirmRemoveId(null);
    } catch (cause) {
      setActionError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  // OAuth polling while an attempt is open.
  useEffect(() => {
    if (!attempt || oauthDone || !provider) return;
    let cancelled = false;
    const timer = window.setInterval(() => {
      void getIntegrationOAuthStatus(provider.id, attempt.attemptID)
        .then((status) => {
          if (cancelled) return;
          if (status.status === "complete") {
            setOauthDone(true);
            setOauthStatus("Signed in.");
            notifyCustomModelsChanged();
            void reload();
            setStep(3);
          } else if (status.status === "failed" || status.status === "expired") {
            setAttempt(null);
            setFormError(
              status.message ??
                (status.status === "expired"
                  ? "The sign-in attempt expired — start again."
                  : "Sign-in failed — try again."),
            );
          }
        })
        .catch(() => {
          // A transient poll failure shouldn't kill the attempt.
        });
    }, 2000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [attempt, oauthDone, provider?.id]);

  const close = () => {
    if (attempt && provider && !oauthDone) {
      void cancelIntegrationOAuth(provider.id, attempt.attemptID).catch(() => undefined);
    }
    onClose();
  };

  const startOAuth = async () => {
    if (!provider || !method?.methodId) return;
    setBusy("oauth-start");
    setFormError("");
    try {
      const started = await startIntegrationOAuth(provider.id, {
        methodID: method.methodId,
        label: label.trim() || undefined,
      });
      setAttempt(started);
      setOauthStatus("Waiting for sign-in to finish…");
    } catch (cause) {
      setFormError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const completeOAuth = async () => {
    if (!provider || !attempt) return;
    setBusy("oauth-complete");
    setFormError("");
    try {
      await completeIntegrationOAuth(provider.id, attempt.attemptID, {
        code: oauthCode.trim() || undefined,
      });
      setOauthDone(true);
      setOauthStatus("Signed in.");
      notifyCustomModelsChanged();
      await reload();
      setStep(3);
    } catch (cause) {
      setFormError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const cancelOAuth = async () => {
    if (!provider || !attempt) return;
    const attemptID = attempt.attemptID;
    setAttempt(null);
    setOauthStatus("");
    await cancelIntegrationOAuth(provider.id, attemptID).catch(() => undefined);
  };

  const effectiveBaseUrl = baseUrl.trim() || provider?.baseUrl || "";

  const testAndFetch = async () => {
    if (!effectiveBaseUrl) {
      setFormError(
        "No base URL is known for this service — type one above to test, or continue with the catalog models.",
      );
      return;
    }
    if (!validHttpUrl(effectiveBaseUrl)) {
      setFormError("Enter a full http:// or https:// base URL.");
      return;
    }
    setBusy("test");
    setFormError("");
    setTestResult(null);
    try {
      const result = await testCustomModel({
        baseUrl: effectiveBaseUrl,
        ...(apiKey.trim() ? { apiKey: apiKey.trim() } : {}),
      });
      setTestResult(result);
      if (result.models && result.models.length > 0) {
        setDiscovered(result.models);
        setSelectedModelIds((current) => {
          const next = new Set(current);
          for (const model of result.models!) next.add(model.modelId);
          return next;
        });
      }
    } catch (cause) {
      setFormError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const validateAccountStep = (): string => {
    if (isCustom) {
      if (!customName.trim()) return "Give it a name, e.g. Inferway.";
      if (!baseUrl.trim()) return "Paste the base URL, e.g. https://api.example.com/v1.";
      if (!validHttpUrl(baseUrl.trim())) {
        return "Enter a full http:// or https:// base URL.";
      }
      return "";
    }
    if (!label.trim()) return "Give this account a label, e.g. Account 1.";
    if (method?.kind === "api-key") {
      if (!apiKey.trim()) return "Paste the API key for this account.";
      if (baseUrl.trim() && !validHttpUrl(baseUrl.trim())) {
        return "Base URL must be a full http:// or https:// URL, or blank to use the default.";
      }
    }
    if (method?.kind === "oauth" && !oauthDone) {
      return "Finish sign-in first, then choose models.";
    }
    return "";
  };

  const continueToModels = () => {
    const error = validateAccountStep();
    setFormError(error);
    if (!error) setStep(3);
  };

  const save = async () => {
    const chosen = selectedModels(availableModels, selectedModelIds);
    if (method?.kind === "api-key") {
      if (chosen.length === 0) {
        setFormError(
          isCustom
            ? "No models selected — use Test & fetch models, or add a model ID manually."
            : "Select at least one model for this account.",
        );
        return;
      }
      setBusy("save");
      setFormError("");
      try {
        await saveCustomProviderAccount(
          buildAccountSavePayload({
            catalogProvider: provider?.catalog ?? (provider
              ? {
                  providerId: provider.id,
                  name: provider.name,
                  baseUrl: provider.baseUrl,
                  package: provider.package,
                }
              : undefined),
            customProviderName: isCustom ? customName : undefined,
            providerId: isCustom
              ? customProviderId(customName, takenIds)
              : accountProviderId(provider!.id, label, takenIds),
            accountLabel: isCustom ? "" : label,
            baseUrl,
            apiKey,
            models: chosen,
          }),
        );
        setApiKey("");
        notifyCustomModelsChanged();
        onSaved?.();
        onClose();
      } catch (cause) {
        setFormError(errorMessage(cause));
      } finally {
        setBusy(null);
      }
      return;
    }
    // OAuth / env: every catalog model is available automatically; the
    // selection is pinned locally so those models list first.
    if (provider) {
      try {
        const parsed: unknown = JSON.parse(
          window.localStorage.getItem(PINNED_MODELS_KEY) ?? "[]",
        );
        const existing = Array.isArray(parsed)
          ? parsed.filter((value): value is string => typeof value === "string")
          : [];
        window.localStorage.setItem(
          PINNED_MODELS_KEY,
          JSON.stringify(
            pinModelKeys(existing, provider.id, chosen.map((model) => model.modelId)),
          ),
        );
      } catch {
        // Storage can be unavailable; the account itself is connected.
      }
    }
    notifyCustomModelsChanged();
    onSaved?.();
    onClose();
  };

  const updateLabel = (value: string) => {
    setLabel(value);
  };

  const serviceName = isCustom ? customName.trim() || "Custom provider" : provider?.name;
  const stepHelp =
    step === 1
      ? "Choose a service to connect, or add a custom provider with its base URL and API key."
      : step === 2
        ? isCustom
          ? "Name, base URL, API key — then test & fetch its models."
          : `Accounts for ${serviceName ?? "this service"}. Add another account to keep separate keys and models side by side.`
        : isCustom
          ? `Models for ${serviceName}. Only the selected models are added.`
          : method?.kind === "api-key"
            ? `Models for ${serviceName} · ${label}. Only the selected models are added to this account.`
            : `Models for ${serviceName}. All of them are available; selected ones are pinned first in your model list.`;

  const footer = (
    <>
      {step > 1 && (
        <Button
          variant="ghost"
          disabled={busy !== null}
          onClick={() => {
            if (step === 2 && attempt && !oauthDone) void cancelOAuth();
            setStep((current) => (current === 3 ? 2 : 1));
          }}
        >
          <Icon name="arrowLeft" className="size-4" />
          Back
        </Button>
      )}
      <span className="flex-1" />
      <span className="text-sm text-muted" aria-label={`Step ${step} of 3`}>
        {step} / 3 ·{" "}
        {step === 1 ? "Service" : step === 2 ? (isCustom ? "Provider" : "Account") : "Models"}
      </span>
      <Button variant="ghost" onClick={close} disabled={busy !== null}>
        Cancel
      </Button>
      {step === 2 && showNewAccount && (
        <Button variant="primary" onClick={continueToModels} disabled={busy !== null}>
          Continue
        </Button>
      )}
      {step === 3 && (
        <Button variant="primary" onClick={() => void save()} disabled={busy !== null}>
          {busy === "save"
            ? "Saving…"
            : method?.kind === "api-key"
              ? `Add ${isCustom ? serviceName : label.trim() || "account"} (${selectedModelIds.size} models)`
              : `Pin ${selectedModelIds.size} models`}
        </Button>
      )}
    </>
  );

  return (
    <DialogShell
      title={isCustom && step > 1 ? "Add custom provider" : "Add provider"}
      help={stepHelp}
      busy={busy !== null}
      wide
      onClose={close}
      footer={footer}
    >
      {loadErrors.map((error) => (
        <div key={error} className="mb-3">
          <Alert>{error}</Alert>
        </div>
      ))}
      {actionError && (
        <div className="mb-3">
          <Alert>{actionError}</Alert>
        </div>
      )}
      {formError && step !== 1 && (
        <div className="mb-3">
          <Alert>{formError}</Alert>
        </div>
      )}

      {step === 1 && (
        <div>
          <div className="relative mb-3">
            <Icon
              name="search"
              className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted"
            />
            <TextInput
              autoFocus
              value={query}
              onChange={(event) => setQuery(event.currentTarget.value)}
              placeholder="Search services…"
              aria-label="Search services"
              className="w-full pl-8"
            />
          </div>
          {loading ? (
            <p className="py-10 text-center text-sm text-muted">Loading services…</p>
          ) : (
            <div className="grid gap-2 sm:grid-cols-2">
              {customCardVisible && (
                <ServiceCard
                  initials="+"
                  name="Add custom provider"
                  detail="Name, base URL and API key — e.g. Inferway"
                  badges={[]}
                  accounts={0}
                  models={0}
                  connected={false}
                  onClick={() =>
                    choose(CUSTOM_ID, { catalog, integrations, customProviders })
                  }
                />
              )}
              {visibleProviders.map((row) => (
                <ServiceCard
                  key={row.id}
                  initials={providerInitials(row.name)}
                  name={row.name}
                  detail={row.id}
                  badges={authBadges(row)}
                  accounts={row.accounts.length}
                  models={row.models.length}
                  connected={row.connected}
                  onClick={() =>
                    choose(row.id, { catalog, integrations, customProviders })
                  }
                />
              ))}
              {!customCardVisible && visibleProviders.length === 0 && (
                <p className="py-8 text-center text-sm text-muted sm:col-span-2">
                  No services match “{query.trim()}”.
                </p>
              )}
            </div>
          )}
        </div>
      )}

      {step === 2 && (
        <div className="flex flex-col gap-4">
          {accounts.length > 0 && (
            <section
              aria-label={isCustom ? "Existing custom providers" : "Existing accounts"}
              className={isCustom ? "order-2 border-t border-border pt-3" : undefined}
            >
              {isCustom ? (
                <button
                  type="button"
                  aria-expanded={showExisting}
                  onClick={() => setShowExisting((value) => !value)}
                  className="mb-2 flex items-center gap-1.5 text-sm text-muted outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-accent"
                >
                  <span aria-hidden="true">{showExisting ? "▾" : "▸"}</span>
                  Existing custom providers ({accounts.length})
                </button>
              ) : (
                <h3 className="mb-2 text-sm font-medium text-foreground">
                  Accounts
                </h3>
              )}
              {(!isCustom || showExisting) && (
              <div className="divide-y divide-border rounded-lg border border-border">
                {accounts.map((account) => (
                  <AccountRow
                    key={`${account.kind}:${account.id}`}
                    account={account}
                    serviceName={provider?.name}
                    busy={busy}
                    renaming={renaming?.id === account.id ? renaming.value : null}
                    confirmRemove={confirmRemoveId === account.id}
                    onRenameStart={() =>
                      setRenaming({ id: account.id, value: account.label })
                    }
                    onRenameChange={(value) => setRenaming({ id: account.id, value })}
                    onRenameCancel={() => setRenaming(null)}
                    onRenameSave={(value) =>
                      void runAccountAction(`rename:${account.id}`, () =>
                        account.kind === "credential"
                          ? renameCredential(account.id, value.trim())
                          : saveCustomProviderAccount(
                              buildRenameCustomAccountPayload(
                                account.provider!,
                                value,
                                provider?.name ??
                                  (account.provider!.accountLabel
                                    ? undefined
                                    : account.provider!.providerName),
                              ),
                            ),
                      )
                    }
                    onSwitch={() =>
                      void runAccountAction(`switch:${account.id}`, () =>
                        activateCredential(account.id),
                      )
                    }
                    onRemoveStart={() => setConfirmRemoveId(account.id)}
                    onRemoveCancel={() => setConfirmRemoveId(null)}
                    onRemoveConfirm={() =>
                      void runAccountAction(`remove:${account.id}`, () =>
                        account.kind === "credential"
                          ? deleteCredential(account.id)
                          : deleteCustomProvider(account.id),
                      )
                    }
                  />
                ))}
              </div>
              )}
              {!showNewAccount && !isCustom && (
                <Button
                  className="mt-3"
                  disabled={busy !== null}
                  onClick={() => {
                    setLabel(nextAccountLabel(accountLabels(accounts)));
                    setShowNewAccount(true);
                  }}
                >
                  <Icon name="plus" className="size-4" />
                  Add another account
                </Button>
              )}
            </section>
          )}

          {showNewAccount && (
            <section
              aria-label={isCustom ? "Add custom provider" : "New account"}
              className={`flex flex-col gap-3 ${isCustom ? "order-1" : ""}`}
            >
              {!isCustom && (
                <h3 className="text-sm font-medium text-foreground">
                  {accounts.length > 0 ? "Add another account" : "Connect account"}
                </h3>
              )}
              {!isCustom && (
              <Field
                label="Account label"
                htmlFor={fieldId("label")}
                hint="Shown next to this account's models, e.g. Account 1 / Account 2."
              >
                <TextInput
                  id={fieldId("label")}
                  value={label}
                  disabled={busy !== null}
                  onChange={(event) => updateLabel(event.currentTarget.value)}
                  placeholder="Account 1"
                  autoComplete="off"
                  className="w-full"
                />
              </Field>
              )}

              {options.length > 1 && (
                <fieldset>
                  <legend className="mb-1 text-sm text-foreground">Sign-in method</legend>
                  <div className="flex flex-wrap gap-2">
                    {options.map((option) => (
                      <label
                        key={option.key}
                        className={`flex cursor-pointer items-center gap-2 rounded-lg border px-3 py-2 text-sm ${
                          method?.key === option.key
                            ? "border-accent bg-accent/10 text-foreground"
                            : "border-border text-muted hover:text-foreground"
                        }`}
                      >
                        <input
                          type="radio"
                          name={fieldId("method")}
                          checked={method?.key === option.key}
                          disabled={busy !== null || attempt !== null}
                          onChange={() => {
                            setMethodKey(option.key);
                            setFormError("");
                          }}
                          className="size-4 accent-current"
                        />
                        {option.label}
                      </label>
                    ))}
                  </div>
                </fieldset>
              )}

              {provider &&
                provider.methods.some(
                  (entry) => entry.type === "command" || entry.type === "external",
                ) && (
                  <p className="text-sm text-muted">
                    This service also offers{" "}
                    {provider.methods
                      .filter(
                        (entry) => entry.type === "command" || entry.type === "external",
                      )
                      .map((entry) => entry.label ?? entry.type)
                      .join(", ")}{" "}
                    sign-in — available in the TUI connect flow.
                  </p>
                )}

              {method?.kind === "api-key" && (
                <>
                  {isCustom && (
                    <Field
                      label="Name"
                      htmlFor={fieldId("customName")}
                      className="order-1"
                    >
                      <TextInput
                        id={fieldId("customName")}
                        value={customName}
                        disabled={busy !== null}
                        onChange={(event) => setCustomName(event.currentTarget.value)}
                        placeholder="Inferway"
                        autoComplete="off"
                        autoFocus
                        className="w-full"
                      />
                    </Field>
                  )}
                  <Field
                    label="API key"
                    htmlFor={fieldId("apiKey")}
                    className={isCustom ? "order-3" : "order-1"}
                    hint={
                      isCustom
                        ? undefined
                        : "Stored on the server for this account only, never shown again."
                    }
                  >
                    <TextInput
                      id={fieldId("apiKey")}
                      type="password"
                      value={apiKey}
                      disabled={busy !== null}
                      onChange={(event) => setApiKey(event.currentTarget.value)}
                      placeholder={isCustom ? "sk-… (optional)" : "sk-…"}
                      autoComplete="new-password"
                      className="w-full font-mono"
                    />
                  </Field>
                  <Field
                    label={isCustom ? "Base URL" : "Base URL (optional override)"}
                    htmlFor={fieldId("baseUrl")}
                    className="order-2"
                    hint={
                      isCustom
                        ? undefined
                        : provider?.baseUrl
                          ? `Default is ${provider.baseUrl} — clear the field to inherit it, or type a proxy/gateway URL.`
                          : "Leave blank to use the service default, or type a proxy/gateway URL."
                    }
                  >
                    <TextInput
                      id={fieldId("baseUrl")}
                      type="url"
                      value={baseUrl}
                      disabled={busy !== null}
                      onChange={(event) => setBaseUrl(event.currentTarget.value)}
                      placeholder="https://api.example.com/v1"
                      autoComplete="off"
                      spellCheck={false}
                      className="w-full font-mono"
                    />
                  </Field>
                  <div className="order-4 flex flex-wrap items-center gap-2">
                    <Button
                      variant={isCustom ? "primary" : undefined}
                      onClick={() => void testAndFetch()}
                      disabled={busy !== null || !effectiveBaseUrl}
                    >
                      {busy === "test" ? "Testing…" : "Test & fetch models"}
                    </Button>
                    {!effectiveBaseUrl && !isCustom && (
                      <span className="text-sm text-muted">
                        No base URL known — catalog models will be used.
                      </span>
                    )}
                  </div>
                  <div aria-live="polite" className="order-5">
                    {testResult && (
                      <p
                        className={`rounded-lg border px-3 py-2 text-sm ${
                          testResult.ok
                            ? "border-accent/40 bg-accent/10 text-foreground"
                            : "border-danger/40 text-danger"
                        }`}
                      >
                        {testResult.ok ? "Connection works" : "Connection failed"}
                        {testResult.status ? ` (HTTP ${testResult.status})` : ""}
                        {testResult.message ? ` — ${testResult.message}` : ""}
                        {testResult.models && testResult.models.length > 0
                          ? ` Found ${testResult.models.length} model${testResult.models.length === 1 ? "" : "s"}.`
                          : testResult.ok
                            ? isCustom
                              ? " No models found — continue and add a model ID."
                              : " The endpoint listed no models; catalog models will be used."
                            : ""}
                      </p>
                    )}
                  </div>
                </>
              )}

              {method?.kind === "oauth" && (
                <div className="flex flex-col gap-3">
                  {!attempt && !oauthDone && (
                    <div>
                      <Button
                        variant="primary"
                        disabled={busy !== null}
                        onClick={() => void startOAuth()}
                      >
                        {busy === "oauth-start" ? "Starting…" : `Sign in to ${provider?.name}`}
                      </Button>
                      <p className="mt-2 text-sm text-muted">
                        Opens the service's sign-in page; the account is saved as “
                        {label.trim() || "Account"}”. No API key is pasted or shown.
                      </p>
                    </div>
                  )}
                  {attempt && !oauthDone && (
                    <div className="rounded-lg border border-border bg-surface px-3 py-3">
                      {attempt.instructions && (
                        <p className="text-sm text-foreground">{attempt.instructions}</p>
                      )}
                      {attempt.url && (
                        <p className="mt-2 break-all text-sm">
                          {/* Server-supplied: only http/https renders as a
                              link; anything else stays plain text. */}
                          {isHttpUrl(attempt.url) ? (
                            <a
                              href={attempt.url}
                              target="_blank"
                              rel="noreferrer"
                              className="text-accent hover:underline"
                            >
                              {attempt.url}
                            </a>
                          ) : (
                            <span className="text-muted">{attempt.url}</span>
                          )}
                        </p>
                      )}
                      {(attempt.mode === "code" || attempt.paste) && (
                        <div className="mt-3 flex flex-wrap items-end gap-2">
                          <div className="min-w-48 flex-1">
                            <Field label="Sign-in code" htmlFor={fieldId("oauthCode")}>
                              <TextInput
                                id={fieldId("oauthCode")}
                                value={oauthCode}
                                disabled={busy !== null}
                                onChange={(event) => setOauthCode(event.currentTarget.value)}
                                placeholder="Paste the code from the sign-in page"
                                autoComplete="off"
                                spellCheck={false}
                                className="w-full font-mono"
                              />
                            </Field>
                          </div>
                          <Button
                            variant="primary"
                            disabled={busy !== null || !oauthCode.trim()}
                            onClick={() => void completeOAuth()}
                          >
                            {busy === "oauth-complete" ? "Completing…" : "Complete sign-in"}
                          </Button>
                        </div>
                      )}
                      <div className="mt-3 flex flex-wrap items-center gap-2">
                        <span className="text-sm text-muted" aria-live="polite">
                          {oauthStatus}
                        </span>
                        <span className="flex-1" />
                        <Button variant="ghost" onClick={() => void cancelOAuth()}>
                          Cancel sign-in
                        </Button>
                      </div>
                    </div>
                  )}
                  {oauthDone && (
                    <p className="rounded-lg border border-accent/40 bg-accent/10 px-3 py-2 text-sm text-foreground">
                      Signed in as “{label.trim()}”. Continue to choose models.
                    </p>
                  )}
                </div>
              )}

              {method?.kind === "env" && provider && (
                <div className="rounded-lg border border-border bg-surface px-3 py-3 text-sm text-foreground">
                  <p>
                    Set{" "}
                    {[
                      ...new Set([
                        ...provider.env,
                        ...provider.methods.flatMap((entry) =>
                          entry.type === "env" ? (entry.names ?? []) : [],
                        ),
                      ]),
                    ].map((name) => (
                      <code key={name} className="mx-0.5 rounded bg-canvas px-1 py-0.5 font-mono text-11">
                        {name}
                      </code>
                    ))}{" "}
                    in the rally server's environment and restart it. The key itself is
                    never typed or shown here. Continue to pin the models you use most.
                  </p>
                </div>
              )}
            </section>
          )}
        </div>
      )}

      {step === 3 && (
        <div>
          <div className="mb-3 flex flex-wrap items-center gap-2">
            <div className="relative min-w-48 flex-1">
              <Icon
                name="search"
                className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted"
              />
              <TextInput
                autoFocus
                value={modelQuery}
                onChange={(event) => setModelQuery(event.currentTarget.value)}
                placeholder="Search models…"
                aria-label="Search models"
                className="w-full pl-8"
              />
            </div>
            <Button
              size="xs"
              disabled={busy !== null}
              onClick={() => setSelectedModelIds(selectAllModelIds(availableModels))}
            >
              Select all
            </Button>
            <Button
              size="xs"
              disabled={busy !== null}
              onClick={() => setSelectedModelIds(new Set())}
            >
              Select none
            </Button>
            <span className="text-sm tabular-nums text-muted">
              {selectedModelIds.size} of {availableModels.length} selected
            </span>
          </div>

          {availableModels.length === 0 ? (
            <p className="py-6 text-center text-sm text-muted">
              {isCustom
                ? "No models yet — go back and use Test & fetch models, or add a model ID below."
                : "The catalog lists no models for this service — add a model ID below."}
            </p>
          ) : (
            <div className="max-h-80 divide-y divide-border overflow-y-auto rounded-lg border border-border">
              {searchModels(availableModels, modelQuery).map((model) => (
                <label
                  key={model.modelId}
                  className="flex cursor-pointer items-center gap-3 px-3 py-2 hover:bg-surface"
                >
                  <input
                    type="checkbox"
                    checked={selectedModelIds.has(model.modelId)}
                    disabled={busy !== null}
                    onChange={() =>
                      setSelectedModelIds((current) => toggleModelId(current, model.modelId))
                    }
                    className="size-4 shrink-0 accent-current"
                    aria-label={`Include ${model.name}`}
                  />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-sm text-foreground">
                      {model.name}
                    </span>
                    <span className="block truncate font-mono text-11 text-muted">
                      {model.modelId}
                    </span>
                  </span>
                  <span className="flex shrink-0 flex-wrap justify-end gap-1">
                    {model.context && (
                      <Badge tone="muted">{formatContextTokens(model.context)} ctx</Badge>
                    )}
                    {model.tools && <Badge tone="muted">tools</Badge>}
                    {model.imageInput && <Badge tone="muted">image in</Badge>}
                    {model.imageOutput && <Badge tone="muted">image out</Badge>}
                    {model.disabled && <Badge tone="muted">disabled</Badge>}
                  </span>
                </label>
              ))}
              {searchModels(availableModels, modelQuery).length === 0 && (
                <p className="py-6 text-center text-sm text-muted">
                  No models match “{modelQuery.trim()}”.
                </p>
              )}
            </div>
          )}

          <div className="mt-3 flex flex-wrap items-end gap-2">
            <div className="min-w-48 flex-1">
              <Field label="Add a model ID manually" htmlFor={fieldId("manualModel")}>
                <TextInput
                  id={fieldId("manualModel")}
                  value={manualModelId}
                  disabled={busy !== null}
                  onChange={(event) => setManualModelId(event.currentTarget.value)}
                  placeholder="vendor/model-name"
                  autoComplete="off"
                  spellCheck={false}
                  className="w-full font-mono"
                />
              </Field>
            </div>
            <Button
              disabled={busy !== null || !manualModelId.trim() || /\s/.test(manualModelId.trim())}
              onClick={() => {
                const modelId = manualModelId.trim();
                setManualModels((current) =>
                  current.some((entry) => entry.modelId === modelId)
                    ? current
                    : [...current, { modelId }],
                );
                setSelectedModelIds((current) => new Set(current).add(modelId));
                setManualModelId("");
              }}
            >
              Add model
            </Button>
          </div>

          <p className="mt-3 text-sm text-muted">
            {isCustom
              ? `Saving adds “${serviceName}” with these models.`
              : method?.kind === "api-key"
                ? `Saving creates the “${serviceName} · ${label.trim()}” account with its own key and these models — other accounts of this service are untouched.`
              : "All catalog models stay available on this account; the selected ones are pinned first in your model list (stored locally)."}
          </p>
        </div>
      )}
    </DialogShell>
  );
}

function ServiceCard({
  initials,
  name,
  detail,
  badges,
  accounts,
  models,
  connected,
  onClick,
}: {
  initials: string;
  name: string;
  detail: string;
  badges: string[];
  accounts: number;
  models: number;
  connected: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="flex items-start gap-3 rounded-xl border border-border bg-surface/40 px-3 py-3 text-left outline-none transition-colors hover:border-accent/60 hover:bg-surface focus-visible:ring-2 focus-visible:ring-accent"
    >
      <span
        aria-hidden="true"
        className="grid size-10 shrink-0 place-items-center rounded-lg border border-border bg-canvas text-sm font-semibold text-accent"
      >
        {initials}
      </span>
      <span className="min-w-0 flex-1">
        <span className="flex items-center gap-1.5">
          <span className="truncate text-sm font-medium text-foreground">{name}</span>
          {connected && (
            <span className="shrink-0 text-accent" title="Connected">
              <Icon name="check" className="size-3.5" />
              <span className="sr-only">Connected</span>
            </span>
          )}
        </span>
        <span className="block truncate text-11 text-muted">{detail}</span>
        <span className="mt-1.5 flex flex-wrap gap-1">
          {badges.map((badge) => (
            <Badge key={badge} tone="muted">
              {badge}
            </Badge>
          ))}
          {accounts > 0 && (
            <Badge tone="accent">
              {accounts} account{accounts === 1 ? "" : "s"}
            </Badge>
          )}
          {models > 0 && (
            <Badge tone="muted">
              {models} model{models === 1 ? "" : "s"}
            </Badge>
          )}
        </span>
      </span>
      <Icon name="chevronRight" className="mt-1 size-4 shrink-0 text-muted" />
    </button>
  );
}

export function AccountRow({
  account,
  serviceName,
  busy,
  renaming,
  confirmRemove,
  onRenameStart,
  onRenameChange,
  onRenameCancel,
  onRenameSave,
  onSwitch,
  onRemoveStart,
  onRemoveCancel,
  onRemoveConfirm,
}: {
  account: ProviderAccount;
  serviceName?: string;
  busy: string | null;
  renaming: string | null;
  confirmRemove: boolean;
  onRenameStart: () => void;
  onRenameChange: (value: string) => void;
  onRenameCancel: () => void;
  onRenameSave: (value: string) => void;
  onSwitch: () => void;
  onRemoveStart: () => void;
  onRemoveCancel: () => void;
  onRemoveConfirm: () => void;
}) {
  const rowBusy = busy !== null;
  const methodLabel =
    account.method === "oauth"
      ? "OAuth"
      : account.method === "env"
        ? "Env"
        : account.method === "external"
          ? "External"
          : "API key";
  return (
    <div className="px-3 py-2.5">
      <div className="flex flex-wrap items-center gap-2">
        <span className="min-w-0 flex-1 truncate text-sm text-foreground">
          {account.label}
        </span>
        <Badge tone="muted">{methodLabel}</Badge>
        {account.kind === "credential" && account.active && (
          <Badge tone="accent">Active</Badge>
        )}
        {account.kind === "custom" && account.provider && (
          <Badge tone="muted">
            {account.provider.models.length} model
            {account.provider.models.length === 1 ? "" : "s"}
          </Badge>
        )}
        {account.kind !== "env" && renaming === null && !confirmRemove && (
          <>
            {account.kind === "credential" && !account.active && (
              <Button size="xs" disabled={rowBusy} onClick={onSwitch}>
                {busy === `switch:${account.id}` ? "Switching…" : "Switch"}
              </Button>
            )}
            <Button size="xs" variant="ghost" disabled={rowBusy} onClick={onRenameStart}>
              Rename
            </Button>
            <Button size="xs" variant="ghost" disabled={rowBusy} onClick={onRemoveStart}>
              Remove
            </Button>
          </>
        )}
      </div>
      {account.kind === "custom" && (
        <p className="mt-1 text-11 text-muted">
          Models under{" "}
          <code className="font-mono">{account.id}</code> route through this
          account{serviceName ? ` of ${serviceName}` : ""} — pick them in the model
          list to use it.
          {account.provider?.hasApiKey ? " Key saved, never shown." : ""}
        </p>
      )}
      {account.statusMessage && (
        <p className="mt-1 text-11 text-warning">{account.statusMessage}</p>
      )}
      {renaming !== null && (
        <div className="mt-2 flex flex-wrap items-center gap-2">
          <TextInput
            autoFocus
            value={renaming}
            disabled={rowBusy}
            onChange={(event) => onRenameChange(event.currentTarget.value)}
            aria-label={`New label for ${account.label}`}
            className="min-w-40 flex-1"
          />
          <Button
            size="xs"
            variant="primary"
            disabled={rowBusy || !renaming.trim()}
            onClick={() => onRenameSave(renaming)}
          >
            {busy === `rename:${account.id}` ? "Saving…" : "Save"}
          </Button>
          <Button size="xs" variant="ghost" disabled={rowBusy} onClick={onRenameCancel}>
            Cancel
          </Button>
        </div>
      )}
      {confirmRemove && (
        <div className="mt-2 flex flex-wrap items-center gap-2">
          <span className="text-sm text-muted">
            Remove “{account.label}”
            {account.kind === "custom"
              ? " and its models and saved key?"
              : " and disconnect it?"}
          </span>
          <Button size="xs" variant="outline" disabled={rowBusy} onClick={onRemoveConfirm}>
            {busy === `remove:${account.id}` ? "Removing…" : "Confirm remove"}
          </Button>
          <Button size="xs" variant="ghost" disabled={rowBusy} onClick={onRemoveCancel}>
            Cancel
          </Button>
        </div>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Edit a saved custom/account model (compact form; key never shown)
// ---------------------------------------------------------------------------

function EditCustomModelDialog(
  props: AddModelDialogProps & { edit: { provider: CustomProvider; model: CustomModel } },
) {
  const { edit, onClose, onSaved } = props;
  const uid = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  const fieldId = (name: string) => `${uid}-${name}`;

  const [providers, setProviders] = useState<CustomProvider[]>([edit.provider]);
  const [form, setForm] = useState<CustomModelForm>(() =>
    formForEdit(edit.provider, edit.model),
  );
  const [errors, setErrors] = useState<CustomModelFormErrors>({});
  const [saveError, setSaveError] = useState("");
  const [busy, setBusy] = useState<"test" | "save" | null>(null);
  const [testResult, setTestResult] = useState<CustomModelTestResult | null>(null);
  const [testError, setTestError] = useState("");

  useEffect(() => {
    let cancelled = false;
    void listCustomModels()
      .then((rows) => {
        if (!cancelled && rows.length > 0) setProviders(rows);
      })
      .catch(() => {
        // Duplicate checks fall back to the edited provider alone.
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const update = (patch: Partial<CustomModelForm>) => {
    setForm((current) => ({ ...current, ...patch }));
    setTestResult(null);
    setTestError("");
  };

  const runTest = async () => {
    const validation = validateCustomModelForm(form, providers);
    if (validation.baseUrl) {
      setErrors(validation);
      return;
    }
    if (!form.baseUrl.trim()) {
      setTestError(
        "This account inherits the catalog base URL — type one above to test a specific endpoint.",
      );
      return;
    }
    setBusy("test");
    setTestResult(null);
    setTestError("");
    try {
      setTestResult(await testCustomModel(buildTestPayload(form)));
    } catch (cause) {
      setTestError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const save = async () => {
    const validation = validateCustomModelForm(form, providers);
    setErrors(validation);
    if (hasFormErrors(validation)) return;
    setBusy("save");
    setSaveError("");
    try {
      await saveCustomModel(buildSavePayload(form));
      notifyCustomModelsChanged();
      onSaved?.();
      onClose();
    } catch (cause) {
      setSaveError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const footer = (
    <>
      <Button onClick={() => void runTest()} disabled={busy !== null}>
        {busy === "test" ? "Testing…" : "Test connection"}
      </Button>
      <span className="flex-1" />
      <Button variant="ghost" onClick={onClose} disabled={busy !== null}>
        Cancel
      </Button>
      <Button variant="primary" onClick={() => void save()} disabled={busy !== null}>
        {busy === "save" ? "Saving…" : "Save changes"}
      </Button>
    </>
  );

  return (
    <DialogShell
      title="Edit model"
      help={`${edit.provider.providerName} — a model stays on its account; remove and re-add it to move it. The saved API key is never shown.`}
      busy={busy !== null}
      onClose={onClose}
      footer={footer}
    >
      {saveError && (
        <div className="mb-3">
          <Alert>Couldn't save: {saveError}</Alert>
        </div>
      )}
      <div className="flex flex-col gap-3">
        <div className="grid gap-3 sm:grid-cols-2">
          <Field label="Provider" htmlFor={fieldId("providerName")}>
            <TextInput
              id={fieldId("providerName")}
              value={form.providerName}
              disabled={busy !== null}
              onChange={(event) => update({ providerName: event.currentTarget.value })}
              autoComplete="off"
              className="w-full"
            />
            <p className="mt-1 font-mono text-11 text-muted">{form.providerId}</p>
          </Field>
          <Field
            label="Base URL"
            htmlFor={fieldId("baseUrl")}
            error={errors.baseUrl}
            hint={
              form.canonicalProviderId
                ? "Blank inherits the catalog default for this service."
                : "OpenAI-compatible root, usually ending in /v1."
            }
          >
            <TextInput
              id={fieldId("baseUrl")}
              type="url"
              value={form.baseUrl}
              disabled={busy !== null}
              onChange={(event) => update({ baseUrl: event.currentTarget.value })}
              placeholder={
                form.canonicalProviderId
                  ? "Inherited from catalog"
                  : "https://api.example.com/v1"
              }
              autoComplete="off"
              spellCheck={false}
              className="w-full font-mono"
            />
          </Field>
        </div>
        <Field
          label="API key"
          htmlFor={fieldId("apiKey")}
          error={errors.apiKey}
          hint={
            form.hasSavedApiKey
              ? "A key is saved for this account. It is never shown — leave blank to keep it, or type a replacement."
              : "Optional for keyless local endpoints. Stored on the server, never shown again."
          }
        >
          <TextInput
            id={fieldId("apiKey")}
            type="password"
            value={form.apiKey}
            disabled={busy !== null || form.clearApiKey}
            onChange={(event) => update({ apiKey: event.currentTarget.value })}
            placeholder={form.hasSavedApiKey ? "Saved — leave blank to keep it" : "sk-… (optional)"}
            autoComplete="new-password"
            className="w-full font-mono"
          />
        </Field>
        {form.hasSavedApiKey && (
          <label className="flex items-center gap-2 text-sm text-foreground">
            <input
              type="checkbox"
              checked={form.clearApiKey}
              disabled={busy !== null || form.apiKey.trim().length > 0}
              onChange={(event) => update({ clearApiKey: event.currentTarget.checked })}
              className="size-4 accent-current"
            />
            Remove the saved API key when saving
          </label>
        )}

        <div className="grid gap-3 sm:grid-cols-2">
          <Field
            label="Model ID"
            htmlFor={fieldId("modelId")}
            error={errors.modelId}
            hint="Exact id the endpoint expects."
          >
            <TextInput
              id={fieldId("modelId")}
              autoFocus
              value={form.modelId}
              disabled={busy !== null}
              onChange={(event) => update({ modelId: event.currentTarget.value })}
              autoComplete="off"
              spellCheck={false}
              className="w-full font-mono"
            />
          </Field>
          <Field label="Display name" htmlFor={fieldId("name")}>
            <TextInput
              id={fieldId("name")}
              value={form.name}
              disabled={busy !== null}
              onChange={(event) => update({ name: event.currentTarget.value })}
              placeholder={form.modelId.trim() || "Defaults to the model ID"}
              autoComplete="off"
              className="w-full"
            />
          </Field>
          <Field
            label="Context window (tokens)"
            htmlFor={fieldId("context")}
            error={errors.context}
          >
            <TextInput
              id={fieldId("context")}
              type="number"
              min={1}
              step={1}
              inputMode="numeric"
              value={form.context}
              disabled={busy !== null}
              onChange={(event) => update({ context: event.currentTarget.value })}
              placeholder="e.g. 128000"
              className="w-full tabular-nums"
            />
          </Field>
          <Field
            label="Max output (tokens)"
            htmlFor={fieldId("output")}
            error={errors.output}
          >
            <TextInput
              id={fieldId("output")}
              type="number"
              min={1}
              step={1}
              inputMode="numeric"
              value={form.output}
              disabled={busy !== null}
              onChange={(event) => update({ output: event.currentTarget.value })}
              placeholder="e.g. 8192"
              className="w-full tabular-nums"
            />
          </Field>
        </div>
        <div className="grid gap-2 sm:grid-cols-2">
          <CheckField
            label="Tool calling"
            checked={form.tools}
            disabled={busy !== null}
            onChange={(tools) => update({ tools })}
          />
          <CheckField
            label="Enabled"
            hint="Disabled models stay saved but leave the catalog."
            checked={form.enabled}
            disabled={busy !== null}
            onChange={(enabled) => update({ enabled })}
          />
          <CheckField
            label="Image input"
            checked={form.imageInput}
            disabled={busy !== null}
            onChange={(imageInput) => update({ imageInput })}
          />
          <CheckField
            label="Image output"
            checked={form.imageOutput}
            disabled={busy !== null}
            onChange={(imageOutput) => update({ imageOutput })}
          />
        </div>
        <div aria-live="polite">
          {busy === "test" && <p className="text-sm text-muted">Testing connection…</p>}
          {testError && <Alert>Test failed: {testError}</Alert>}
          {testResult && (
            <p
              className={`rounded-lg border px-3 py-2 text-sm ${
                testResult.ok
                  ? "border-accent/40 bg-accent/10 text-foreground"
                  : "border-danger/40 text-danger"
              }`}
            >
              {testResult.ok ? "Connection works" : "Connection failed"}
              {testResult.status ? ` (HTTP ${testResult.status})` : ""}
              {testResult.message ? ` — ${testResult.message}` : ""}
              {testResult.modelFound === true && " The endpoint lists this model."}
              {testResult.modelFound === false &&
                " The endpoint did not list this model id — check it before saving."}
            </p>
          )}
        </div>
      </div>
    </DialogShell>
  );
}

