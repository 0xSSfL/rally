import { useEffect, useState } from "react";

import { Badge, Button, Card, Checkbox, Select, TextInput } from "../ui";
import { errorMessage, listModels, type ModelInfo } from "../../lib/api";
import {
  applyLocalPreset,
  buildSavePayload,
  capabilityReport,
  catalogRowFor,
  compareProbes,
  deleteLocalPreset,
  fetchLocalPresets,
  formForPreset,
  formatMs,
  LOCAL_PROVIDER_IDS,
  LOCAL_PROVIDER_NAMES,
  LOCAL_PROVIDER_ORIGINS,
  localModelsByProvider,
  modelIdOf,
  planApply,
  probeLocalPreset,
  revertLocalPreset,
  saveLocalPreset,
  validatePresetForm,
  type LocalPreset,
  type LocalPresetForm,
  type LocalPresetProbeResult,
  type LocalPresetsState,
  type LocalProviderId,
} from "../../lib/localPresets";
import { persistVariant, readPersistedVariant } from "../../lib/modelVariants";
import { getPrefs, updatePrefs } from "../../lib/prefs";

const BLANK_FORM: LocalPresetForm = {
  name: "",
  providerId: "ollama",
  modelId: "",
  effort: "",
  temperature: "",
  contextTokens: "",
  template: "",
};

function CapabilityBadges({ model }: { model: ModelInfo | undefined }) {
  const report = capabilityReport(model);
  const badge = (label: string, supported: boolean) => (
    <Badge key={label} tone={supported ? "accent" : "muted"}>
      {label}: {supported ? "supported" : "not reported"}
    </Badge>
  );
  return (
    <div className="flex flex-wrap gap-1.5">
      {badge("Tools", report.tools === "supported")}
      {badge("Vision", report.vision === "supported")}
      <Badge tone={report.efforts.length > 0 ? "accent" : "muted"}>
        Reasoning effort: {report.efforts.length > 0 ? report.efforts.join(", ") : "not reported"}
      </Badge>
      <Badge tone="muted">
        Context:{" "}
        {report.contextTokens
          ? `${report.contextTokens.toLocaleString()} tokens (catalog value; may be the default when the server didn't report one)`
          : "not reported"}
      </Badge>
      {badge("Temperature", false)}
    </div>
  );
}

/**
 * Settings → Models → Local model presets. One-click bundles over the
 * models Rally already discovers from LM Studio / Ollama / vLLM. Applying
 * selects the local model (and its effort variant when offered) for new
 * threads and records the displaced selection so it can be restored;
 * there is no cloud fallback anywhere in this flow.
 */
export function LocalPresetsSettings() {
  const [state, setState] = useState<LocalPresetsState>({ presets: [] });
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [form, setForm] = useState<LocalPresetForm | null>(null);
  const [probes, setProbes] = useState<LocalPresetProbeResult[]>([]);
  const [firstToken, setFirstToken] = useState(false);

  const reload = async () => {
    try {
      const [presets, catalog] = await Promise.all([fetchLocalPresets(), listModels()]);
      setState(presets);
      setModels(catalog);
      setError(null);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  useEffect(() => {
    void reload();
  }, []);

  const grouped = localModelsByProvider(models);
  const discoveredCount = LOCAL_PROVIDER_IDS.reduce((n, id) => n + grouped[id].length, 0);

  const run = async (key: string, action: () => Promise<void>) => {
    setBusy(key);
    setNotice(null);
    try {
      await action();
      setError(null);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const apply = (preset: LocalPreset) =>
    run(`apply-${preset.id}`, async () => {
      // Capture the displaced selection as the persisted provider+model
      // pair — never a first-catalog-match guess, which could record (and
      // later restore) a same-named model from another provider.
      const prefs = getPrefs();
      const currentModel = prefs.defaultModel;
      const currentProvider = prefs.defaultModelProvider;
      const currentEffort = currentProvider
        ? readPersistedVariant(currentProvider, currentModel).variant
        : null;
      const next = await applyLocalPreset(preset.id, {
        defaultModel: currentModel,
        ...(currentProvider ? { providerId: currentProvider } : {}),
        ...(currentEffort ? { effort: currentEffort } : {}),
      });
      const plan = planApply(preset, models);
      updatePrefs({
        defaultModel: plan.defaultModel,
        defaultModelProvider: plan.providerId,
      });
      if (preset.effort) {
        // Keyed by catalog id (what the composer reads); also under the
        // provider-side id when they differ, for the undiscovered case.
        persistVariant(preset.providerId, plan.defaultModel, plan.effort);
        if (preset.modelId !== plan.defaultModel) {
          persistVariant(preset.providerId, preset.modelId, plan.effort);
        }
      }
      setState(next);
      setNotice(
        [
          `Applied “${preset.name}” — new threads use ${preset.modelId} on ${LOCAL_PROVIDER_NAMES[preset.providerId]}.`,
          ...plan.warnings,
        ].join(" "),
      );
    });

  const revert = () =>
    run("revert", async () => {
      const next = await revertLocalPreset();
      const previous = next.previousSelection;
      updatePrefs({
        defaultModel: previous?.defaultModel ?? "",
        defaultModelProvider: previous?.providerId ?? "",
      });
      if (previous?.providerId && previous.defaultModel) {
        persistVariant(previous.providerId, previous.defaultModel, previous.effort ?? null);
      }
      // The server consumed the recorded selection; mirror that locally.
      setState({ ...next, previousSelection: undefined });
      setNotice(
        previous?.defaultModel
          ? `Reverted — new threads use ${previous.defaultModel} again.`
          : "Reverted — new threads use the server default model again.",
      );
    });

  const compareLatency = () =>
    run("probe", async () => {
      const results: LocalPresetProbeResult[] = [];
      for (const providerId of LOCAL_PROVIDER_IDS) {
        const modelId =
          state.presets.find((preset) => preset.providerId === providerId)?.modelId ??
          (grouped[providerId][0] ? modelIdOf(grouped[providerId][0]) : undefined);
        results.push(await probeLocalPreset(providerId, modelId, firstToken));
      }
      setProbes(compareProbes(results));
    });

  const formModel =
    form &&
    models.find(
      (model) => model.providerID === form.providerId && modelIdOf(model) === form.modelId.trim(),
    );
  const formEfforts = capabilityReport(formModel ?? undefined).efforts;
  const formErrors = form ? validatePresetForm(form, formEfforts) : {};

  const submitForm = () => {
    if (!form || Object.keys(formErrors).length > 0) return;
    void run("save", async () => {
      setState(await saveLocalPreset(buildSavePayload(form)));
      setForm(null);
      setNotice(`Saved preset “${form.name.trim()}”.`);
    });
  };

  return (
    <Card
      title="Local model presets"
      description="One-click bundles for models on this machine (LM Studio, Ollama, vLLM). Applying a preset selects that local model for new threads and remembers what it replaced — never a cloud or paid fallback."
      actions={
        <Button
          size="xs"
          variant="primary"
          disabled={busy !== null}
          onClick={() => setForm({ ...BLANK_FORM })}
        >
          New preset
        </Button>
      }
    >
      <div className="flex flex-col gap-4">
        {error && (
          <p role="alert" className="text-sm text-danger">
            {error}
          </p>
        )}
        {notice && <p className="text-sm text-muted">{notice}</p>}

        <p className="text-sm text-muted">
          {discoveredCount > 0
            ? `Discovered ${discoveredCount} local model${discoveredCount === 1 ? "" : "s"}: ${LOCAL_PROVIDER_IDS.filter(
                (id) => grouped[id].length > 0,
              )
                .map((id) => `${LOCAL_PROVIDER_NAMES[id]} (${grouped[id].length})`)
                .join(", ")}.`
            : `No local models discovered yet. Start LM Studio (${LOCAL_PROVIDER_ORIGINS.lmstudio}), Ollama (${LOCAL_PROVIDER_ORIGINS.ollama}) or vLLM (${LOCAL_PROVIDER_ORIGINS.vllm}) and Rally picks them up automatically — or create a preset now and apply it once the server is running.`}
        </p>

        {(state.activePresetId || state.previousSelection) && (
          <div className="flex flex-wrap items-center gap-2 rounded-lg border border-border bg-canvas px-3 py-2">
            <span className="text-sm text-foreground">
              {state.activePresetId
                ? `Active preset: ${
                    state.presets.find((preset) => preset.id === state.activePresetId)?.name ??
                    state.activePresetId
                  }`
                : "A preset selection is in effect (the preset was deleted)."}
            </span>
            <Button size="xs" disabled={busy !== null} onClick={() => void revert()}>
              Revert to previous selection
              {state.previousSelection?.defaultModel
                ? ` (${state.previousSelection.defaultModel})`
                : " (server default)"}
            </Button>
          </div>
        )}

        {state.presets.length === 0 && !form && (
          <p className="py-2 text-center text-sm text-muted">
            No presets yet. Create one from a discovered local model.
          </p>
        )}

        {state.presets.map((preset) => {
          const row = catalogRowFor(preset, models);
          const active = state.activePresetId === preset.id;
          return (
            <section
              key={preset.id}
              aria-label={`Preset ${preset.name}`}
              className="flex flex-col gap-2 rounded-lg border border-border px-3 py-3"
            >
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-sm font-medium text-foreground">{preset.name}</span>
                {active && <Badge tone="accent">Active</Badge>}
                <span className="text-sm text-muted">
                  {LOCAL_PROVIDER_NAMES[preset.providerId]} · {preset.modelId}
                  {row ? "" : " · not currently discovered"}
                </span>
                <span className="ml-auto flex gap-1">
                  <Button
                    size="xs"
                    variant="primary"
                    disabled={busy !== null || active}
                    onClick={() => void apply(preset)}
                  >
                    Apply
                  </Button>
                  <Button
                    size="xs"
                    disabled={busy !== null}
                    onClick={() => setForm(formForPreset(preset))}
                  >
                    Edit
                  </Button>
                  <Button
                    size="xs"
                    variant="ghost"
                    disabled={busy !== null}
                    onClick={() =>
                      void run(`delete-${preset.id}`, async () => {
                        setState(await deleteLocalPreset(preset.id));
                        setNotice(`Deleted preset “${preset.name}”.`);
                      })
                    }
                  >
                    Delete
                  </Button>
                </span>
              </div>
              <CapabilityBadges model={row} />
              <p className="text-sm text-muted">
                {[
                  preset.effort ? `Effort: ${preset.effort}` : "Effort: Default",
                  preset.temperature !== undefined
                    ? `Temperature: ${preset.temperature} (recorded, not applied)`
                    : null,
                  preset.contextTokens !== undefined
                    ? `Context: ${preset.contextTokens.toLocaleString()} (recorded, not applied)`
                    : null,
                  preset.template ? "Template: saved (recorded, not applied)" : null,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </p>
            </section>
          );
        })}

        {form && (
          <section
            aria-label={form.id ? "Edit preset" : "New preset"}
            className="flex flex-col gap-3 rounded-lg border border-border px-3 py-3"
          >
            <div className="flex flex-wrap gap-2">
              <TextInput
                aria-label="Preset name"
                placeholder="Preset name, e.g. Desk coder"
                value={form.name}
                onChange={(event) => setForm({ ...form, name: event.currentTarget.value })}
              />
              <Select
                aria-label="Local provider"
                value={form.providerId}
                onChange={(event) =>
                  setForm({
                    ...form,
                    providerId: event.currentTarget.value as LocalProviderId,
                    modelId: "",
                    effort: "",
                  })
                }
              >
                {LOCAL_PROVIDER_IDS.map((id) => (
                  <option key={id} value={id}>
                    {LOCAL_PROVIDER_NAMES[id]}
                    {grouped[id].length > 0 ? ` (${grouped[id].length} discovered)` : ""}
                  </option>
                ))}
              </Select>
              <TextInput
                aria-label="Model id"
                placeholder="Model id"
                list="local-preset-models"
                value={form.modelId}
                onChange={(event) =>
                  setForm({ ...form, modelId: event.currentTarget.value, effort: "" })
                }
              />
              <datalist id="local-preset-models">
                {grouped[form.providerId].map((model) => (
                  <option key={modelIdOf(model)} value={modelIdOf(model)}>
                    {model.name ?? modelIdOf(model)}
                  </option>
                ))}
              </datalist>
            </div>
            {grouped[form.providerId].length === 0 && (
              <p className="text-sm text-muted">
                {LOCAL_PROVIDER_NAMES[form.providerId]} isn't listing models right now (
                {LOCAL_PROVIDER_ORIGINS[form.providerId]}). You can still type the exact model id
                and save the preset for when it's running.
              </p>
            )}
            <CapabilityBadges model={formModel ?? undefined} />
            <div className="flex flex-wrap gap-2">
              <Select
                aria-label="Reasoning effort"
                value={form.effort}
                disabled={formEfforts.length === 0}
                onChange={(event) => setForm({ ...form, effort: event.currentTarget.value })}
              >
                <option value="">
                  {formEfforts.length === 0 ? "Effort: not reported by this model" : "Effort: Default"}
                </option>
                {formEfforts.map((effort) => (
                  <option key={effort} value={effort}>
                    Effort: {effort}
                  </option>
                ))}
              </Select>
              <TextInput
                aria-label="Temperature (recorded, not applied)"
                placeholder="Temperature 0–2 (recorded only)"
                inputMode="decimal"
                value={form.temperature}
                onChange={(event) => setForm({ ...form, temperature: event.currentTarget.value })}
              />
              <TextInput
                aria-label="Context tokens (recorded, not applied)"
                placeholder="Context tokens (recorded only)"
                inputMode="numeric"
                value={form.contextTokens}
                onChange={(event) =>
                  setForm({ ...form, contextTokens: event.currentTarget.value })
                }
              />
            </div>
            <textarea
              aria-label="System/task template (recorded, not applied)"
              placeholder="Your system/task template, in your own words. Saved with the preset; Rally doesn't inject it into threads yet."
              rows={4}
              value={form.template}
              onChange={(event) => setForm({ ...form, template: event.currentTarget.value })}
              className="rounded-lg border border-border bg-canvas px-2.5 py-2 text-sm text-foreground outline-none placeholder:text-muted focus:border-accent"
            />
            {Object.values(formErrors).map((message) => (
              <p key={message} role="alert" className="text-sm text-danger">
                {message}
              </p>
            ))}
            <div className="flex gap-1">
              <Button
                size="xs"
                variant="primary"
                disabled={busy !== null || Object.keys(formErrors).length > 0}
                onClick={submitForm}
              >
                {form.id ? "Save changes" : "Create preset"}
              </Button>
              <Button size="xs" variant="ghost" disabled={busy !== null} onClick={() => setForm(null)}>
                Cancel
              </Button>
            </div>
          </section>
        )}

        <section aria-label="Local latency comparison" className="flex flex-col gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-sm font-medium text-foreground">Latency comparison</span>
            <label className="flex items-center gap-1.5 text-sm text-muted">
              <Checkbox
                label="Include first-token check"
                checked={firstToken}
                onChange={setFirstToken}
              />
              Include first-token (sends one benign 1-token reply request)
            </label>
            <Button size="xs" disabled={busy !== null} onClick={() => void compareLatency()}>
              {busy === "probe" ? "Probing…" : "Probe local servers"}
            </Button>
          </div>
          {probes.length === 0 ? (
            <p className="text-sm text-muted">
              Probes each local server's models list on this machine/LAN only. Unreachable servers
              say so — no numbers are invented.
            </p>
          ) : (
            <div className="flex flex-col divide-y divide-border">
              {probes.map((probe) => (
                <div key={probe.providerId} className="flex flex-wrap items-center gap-2 py-2">
                  <span className="text-sm text-foreground">
                    {LOCAL_PROVIDER_NAMES[probe.providerId as LocalProviderId] ?? probe.providerId}
                  </span>
                  <code className="text-11 text-muted">{probe.endpoint}</code>
                  {probe.reachable ? (
                    <span className="text-sm text-muted">
                      ping {formatMs(probe.pingMs)}
                      {probe.firstTokenMs !== undefined
                        ? ` · first token ${formatMs(probe.firstTokenMs)}`
                        : ""}
                      {probe.modelFound === false ? " · preset model not listed" : ""}
                    </span>
                  ) : (
                    <span className="text-sm text-muted">{probe.message}</span>
                  )}
                </div>
              ))}
            </div>
          )}
        </section>
      </div>
    </Card>
  );
}
