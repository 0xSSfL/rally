import { Link, useParams } from "@tanstack/react-router";
import { useEffect, useState, type ReactNode } from "react";

import { Icon, RallyLogo } from "../components/icons";
import { OpenAiImageGenerationNote } from "../components/OpenAiImageGenerationNote";
import { SandboxSettings } from "../components/SandboxSettings";
import { EnvironmentsSettings } from "../components/settings/EnvironmentsSettings";
import { MemorySettings } from "../components/settings/MemorySettings";
import { PolicySettings } from "../components/settings/PolicySettings";
import { WorkspaceTrustSettings } from "../components/settings/WorkspaceTrustSettings";
import { ProviderHealthSettings } from "../components/settings/ProviderHealthSettings";
import { SkillsPluginsSettings } from "../components/settings/SkillsPluginsSettings";
import AddModelDialog, { AccountRow } from "../components/settings/AddModelDialog";
import ModelsPage from "./ModelsPage";
import SchedulerPage from "./SchedulerPage";
import { KeybindingsSettings } from "../components/settings/KeybindingsSettings";
import { LocalPresetsSettings } from "../components/settings/LocalPresetsSettings";
import { AppearanceSettings } from "../components/settings/AppearanceSettings";
import { DormantSettings } from "../components/settings/DormantSettings";
import { NotificationsSettings } from "../components/settings/NotificationsSettings";
import { UpdatesSettings } from "../components/settings/UpdatesSettings";
import { ThemeImportSettings } from "../components/settings/ThemeImportSettings";
import { Badge, Button, Card, Row, Select, TextInput, Toggle } from "../components/ui";
import {
  activateCredential,
  deleteCredential,
  deleteCustomProvider,
  displayServerUrl,
  errorMessage,
  getInfo,
  listCustomModels,
  listIntegrations,
  listModels,
  listProjects,
  listProviderCatalog,
  listProviders,
  listSessions,
  renameCredential,
  saveCustomProviderAccount,
  type ProviderAccount,
  type ProviderInfo,
} from "../lib/api";
import {
  CUSTOM_MODELS_CHANGED_EVENT,
  notifyCustomModelsChanged,
  type CustomProvider,
} from "../lib/customModels";
import {
  buildRenameCustomAccountPayload,
  customAccount,
  mergeProviders,
  providerInitials,
  standaloneCustomProviders,
  type MergedProvider,
} from "../lib/providerCatalog";
import { useRemote } from "../lib/hooks";
import { assessService, GUI_BUILD, GUI_VERSION } from "../lib/serviceVersion";
import { isOpenAiProvider } from "../lib/imageGeneration";
import { formatChord } from "../lib/keymap";
import {
  decodeModelSelection,
  encodeModelSelection,
} from "../lib/modelSelection";
import {
  setPref,
  setSubmitMode,
  updatePrefs,
  usePrefs,
  useSubmitMode,
  type SubmitMode,
  type ThreadSort,
} from "../lib/prefs";
import { isSettingsSection, sectionLabel } from "../lib/settings";
import {
  cancelVoiceModelDownload,
  DARIJA_CATALOG_NOTE,
  DARIJA_LANGUAGE_NOTE,
  downloadVoiceModel,
  filterVoiceCandidates,
  filterVoiceModels,
  formatModelSize,
  formatVoiceLanguages,
  getVoiceState,
  onVoiceDownloadProgress,
  parseVoiceError,
  removeVoiceModel,
  selectVoiceModel,
  setVoiceAutoSend,
  setVoiceLanguage,
  VOICE_CATALOG_LANGUAGE_FILTERS,
  VOICE_DESKTOP_REQUIRED_MESSAGE,
  VOICE_LANGUAGES,
  voiceNativeAvailable,
  type VoiceCandidateInfo,
  type VoiceCatalogLanguageFilter,
  type VoiceDownloadProgress,
  type VoiceLanguage,
  type VoiceModelInfo,
  type VoiceState,
} from "../lib/voice";

/**
 * Settings sections (audit W2): every control here either changes real
 * behaviour and persists on this device (lib/prefs.ts, lib/theme.ts,
 * lib/fontSize.ts), shows real server data, or is explicitly marked
 * unavailable. There is no generic fallthrough card — an unknown or removed
 * section slug gets an honest empty state.
 */
export default function SettingsSectionPage() {
  const { section } = useParams({ from: "/settings/$section" });
  const label = sectionLabel(section);
  const prefs = usePrefs();
  const submitMode = useSubmitMode();
  const { data: providers, reload: reloadProviders } = useRemote(listProviders, [], [section]);
  const { data: sessions } = useRemote(listSessions, [], [section]);
  const { data: models, reload: reloadModels } = useRemote(listModels, [], [section]);

  // A custom provider/model saved from here (or from Models) refreshes both
  // lists without leaving Settings.
  useEffect(() => {
    const refresh = () => {
      reloadProviders();
      reloadModels();
    };
    window.addEventListener(CUSTOM_MODELS_CHANGED_EVENT, refresh);
    return () => window.removeEventListener(CUSTOM_MODELS_CHANGED_EVENT, refresh);
  }, [reloadProviders, reloadModels]);
  const { data: projects, error: projectsError } = useRemote(listProjects, [], [section]);
  const { data: info } = useRemote(getInfo, {}, [section]);
  const { data: serverUrl } = useRemote(displayServerUrl, "—", [section]);

  const connectionCard = (
    <Card title="Connection" description="Where this client sends its requests.">
      <Row label="Server URL" hint="Credentials are always masked.">
        <code className="rounded bg-canvas px-2 py-1 text-11 text-muted">{serverUrl}</code>
      </Row>
      <Row label="Server version" hint="Reported by the running rally server.">
        <Badge tone="muted">{info.version ?? "unknown"}</Badge>
      </Row>
      <Row
        label="Desktop updates"
        hint="Checked against GitHub releases; downloads verified against SHA256SUMS."
      >
        <Link
          to="/settings/$section"
          params={{ section: "updates" }}
          replace
          className="text-sm text-accent hover:underline"
        >
          Check for updates
        </Link>
      </Row>
    </Card>
  );

  const cards: ReactNode[] = [];

  if (!isSettingsSection(section)) {
    cards.push(
      <Card title="No such settings section">
        <p className="text-sm text-muted">
          “{section}” isn’t a settings section — it may have been removed because it had
          no working controls behind it.{" "}
          <Link
            to="/settings/$section"
            params={{ section: "general" }}
            replace
            className="text-accent hover:underline"
          >
            Go to General settings
          </Link>
          .
        </p>
      </Card>,
    );
  } else {
    switch (section) {
      case "general":
        cards.push(
          <DormantSettings key="dormant" />,
          <Card title="Sidebar" description="How the thread list looks and sorts.">
            <Row label="Show sidebar" hint="Start with the thread sidebar expanded.">
              <Toggle
                label="Show sidebar"
                checked={prefs.showSidebar}
                onChange={(value) => setPref("showSidebar", value)}
              />
            </Row>
            <Row label="Thread sort order">
              <Select
                value={prefs.threadSort}
                onChange={(event) =>
                  setPref("threadSort", event.currentTarget.value as ThreadSort)
                }
                aria-label="Thread sort order"
              >
                <option value="recent">Most recent</option>
                <option value="name">Name</option>
                <option value="status">Status</option>
              </Select>
            </Row>
          </Card>,
          connectionCard,
        );
        break;

      case "notifications":
        cards.push(<NotificationsSettings key="notifications" />);
        break;

      case "appearance":
        cards.push(
          <AppearanceSettings key="appearance" />,
          <ThemeImportSettings key="theme-import" />,
        );
        break;

      case "chat":
        cards.push(
          <Card title="Chat" description="How prompts and replies are shown.">
            <Row
              label="Send prompt with"
              hint={
                submitMode === "enter"
                  ? "Enter sends the prompt. Shift+Enter inserts a new line."
                  : `${formatChord("mod+enter")} sends the prompt. Enter inserts a new line.`
              }
            >
              <Select
                value={submitMode}
                onChange={(event) =>
                  setSubmitMode(event.currentTarget.value as SubmitMode)
                }
                aria-label="Send prompt with"
              >
                <option value="enter">Enter</option>
                <option value="mod-enter">{formatChord("mod+enter")}</option>
              </Select>
            </Row>
            <Row label="Show reasoning" hint="Show the collapsed “Thinking” fold in transcripts.">
              <Toggle
                label="Show reasoning"
                checked={prefs.showReasoning}
                onChange={(value) => setPref("showReasoning", value)}
              />
            </Row>
            <Row label="Default model" hint="Used for new threads on this device.">
              {/* Provider+model persist together: ids repeat across
                  providers, so each option encodes the pair. */}
              <Select
                value={encodeModelSelection({
                  modelId: prefs.defaultModel,
                  providerId: prefs.defaultModelProvider,
                })}
                onChange={(event) => {
                  const selection = decodeModelSelection(event.currentTarget.value);
                  updatePrefs({
                    defaultModel: selection.modelId,
                    defaultModelProvider: selection.providerId,
                  });
                }}
                aria-label="Default model"
              >
                <option value={encodeModelSelection({ modelId: "", providerId: "" })}>
                  Server default
                </option>
                {prefs.defaultModel &&
                  !models.some(
                    (model) =>
                      model.id === prefs.defaultModel &&
                      (model.providerID ?? "") === prefs.defaultModelProvider,
                  ) && (
                    <option
                      value={encodeModelSelection({
                        modelId: prefs.defaultModel,
                        providerId: prefs.defaultModelProvider,
                      })}
                    >
                      {prefs.defaultModel}
                      {prefs.defaultModelProvider
                        ? ` (${prefs.defaultModelProvider})`
                        : ""}
                    </option>
                  )}
                {models.map((model) => (
                  <option
                    key={`${model.providerID ?? ""}\0${model.id}`}
                    value={encodeModelSelection({
                      modelId: model.id,
                      providerId: model.providerID ?? "",
                    })}
                  >
                    {model.name ?? model.id}
                    {model.providerID ? ` (${model.providerID})` : ""}
                  </option>
                ))}
              </Select>
            </Row>
          </Card>,
        );
        break;

      case "voice":
        cards.push(<VoiceSettings key="voice" />);
        break;

      case "keybindings":
        cards.push(<KeybindingsSettings key="keybindings" />);
        break;

      case "providers":
        cards.push(<ProvidersSection key="providers" providers={providers} />);
        break;

      case "models":
        cards.push(
          <Card
            key="models"
            title="Models"
            description="Search your models, pin favourites, add a custom provider."
          >
            <ModelsPage embedded />
          </Card>,
          <LocalPresetsSettings key="local-presets" />,
        );
        break;

      case "scheduler":
        cards.push(
          <Card
            key="scheduler"
            title="Scheduled automations"
            description="Prompts, shell commands and Code Mode programs on a timer. The agent can create and manage these too — shell and code actions still ask for approval in their owner session."
          >
            <SchedulerPage embedded />
          </Card>,
        );
        break;

      case "threads":
        cards.push(
          <Card title="Threads" description="Recent conversations from the server.">
            {sessions.length === 0 ? (
              <p className="py-6 text-center text-sm text-muted">No threads yet.</p>
            ) : (
              <div className="flex flex-col divide-y divide-border">
                {sessions.slice(0, 8).map((session) => (
                  <Link key={session.id} to="/thread/$id" params={{ id: session.id }} className="flex items-center gap-3 py-2 text-sm text-foreground hover:text-accent">
                    <Icon name="chat" className="size-4 text-muted" />
                    <span className="min-w-0 flex-1 truncate">{session.title ?? "Untitled thread"}</span>
                    <Icon name="chevronRight" className="size-3 text-muted" />
                  </Link>
                ))}
              </div>
            )}
          </Card>,
        );
        break;

      case "environments":
        cards.push(
          <EnvironmentsSettings key="environments" />,
          <SandboxSettings key="sandbox" />,
        );
        break;

      case "memory":
        cards.push(<MemorySettings key="memory" />);
        break;

      case "skills":
        cards.push(<SkillsPluginsSettings key="skills" kind="skills" />);
        break;

      case "plugins":
        cards.push(<SkillsPluginsSettings key="plugins" kind="plugins" />);
        break;

      case "permissions":
        cards.push(
          <PolicySettings key="permissions" />,
          <WorkspaceTrustSettings key="workspace-trust" />,
        );
        break;

      case "projects":
        cards.push(
          <Card title="Projects" description="Workspaces known to the server.">
            {projectsError && projects.length === 0 ? (
              <p role="alert" className="py-6 text-center text-sm text-danger">
                Could not load projects: {projectsError}
              </p>
            ) : projects.length === 0 ? (
              <p className="py-6 text-center text-sm text-muted">No projects registered.</p>
            ) : (
              <div className="flex flex-col divide-y divide-border">
                {projects.map((project) => (
                  <div key={project.id} className="flex items-center gap-3 py-2">
                    <Icon name="folder" className="size-4 text-muted" />
                    <span className="min-w-0 flex-1 truncate text-sm text-foreground">{project.name ?? project.worktree ?? project.id}</span>
                    <span className="truncate text-11 text-muted" title={project.worktree}>{project.worktree}</span>
                  </div>
                ))}
              </div>
            )}
          </Card>,
        );
        break;

      case "updates":
        cards.push(<UpdatesSettings key="updates" />);
        break;

      case "about":
        cards.push(
          connectionCard,
          <Card title="About rally" description="Build and connection information.">
            <div className="flex items-center gap-4 border-b border-border py-3">
              <RallyLogo className="size-12 shrink-0" />
              <div className="min-w-0">
                <p className="text-lg font-semibold tracking-tight text-foreground">rally.</p>
                <p className="text-sm text-muted">One fast TUI and GUI for all your coding agents.</p>
              </div>
            </div>
            <Row label="GUI build"><Badge tone="muted">{GUI_BUILD ?? GUI_VERSION}</Badge></Row>
            <Row label="Service build"><Badge tone="muted">{info.rally?.build ?? "unknown (old service)"}</Badge></Row>
            <Row label="Service status">
              <span className="text-sm text-foreground">
                {assessService(info).status === "ok"
                  ? "Up to date for this GUI"
                  : assessService(info).status === "mismatch"
                    ? "Out of date — run `rally upgrade`"
                    : "Unknown"}
              </span>
            </Row>
            <Row label="Hostname"><span className="text-sm text-foreground">{info.hostname ?? "unknown"}</span></Row>
            <Row label="Process ID"><span className="text-sm text-foreground">{info.pid ?? "—"}</span></Row>
            <Row label="Connect"><Link to="/connect" className="text-sm text-accent hover:underline">Connect to a server</Link></Row>
          </Card>,
        );
        break;

      default:
        // A catalog section without a case above is a bug; say so plainly
        // instead of rendering placeholder controls.
        cards.push(
          <Card title={label}>
            <p className="text-sm text-muted">
              This section has no settings yet.
            </p>
          </Card>,
        );
    }
  }

  return (
    <div className="mx-auto flex max-w-3xl flex-col gap-6">
      <div>
        <h1 className="text-lg font-semibold tracking-tight text-foreground">{label}</h1>
        <p className="mt-1 text-sm text-muted">
          {section === "skills"
            ? "Skills are instruction packs agents can load. Changes save to rally's config and apply after a restart."
            : section === "notifications"
              ? "Everything rally tells you about — toasts, desktop notices and sounds — in one place."
              : section === "plugins"
              ? "Plugins are code extensions loaded by the server. Config changes apply after a restart; updating a package plugin reloads it immediately."
              : section === "updates"
                ? "Desktop updates from rally's GitHub releases, verified against the release SHA256SUMS. Nothing installs without your confirmation."
                : "Manage how rally behaves on this device. Preferences are saved here, not on the server."}
        </p>
      </div>
      {cards.map((card, index) => (
        <div key={index}>{card}</div>
      ))}
    </div>
  );
}

/**
 * Providers settings: service accounts grouped by service. Credential
 * accounts (OAuth/API key sign-ins) can be switched (the first is active),
 * renamed and removed; wizard-saved API-key accounts are distinct provider
 * entries ("Service · Account N") with their own key/models — models under
 * that entry route through that account. "Add provider" / "Add account"
 * open the catalog wizard (components/settings/AddModelDialog.tsx).
 */
function ProvidersSection({ providers }: { providers: ProviderInfo[] }) {
  const [dialog, setDialog] = useState<{
    initialCatalogProviderId?: string;
    forceCustom?: boolean;
    initialCustom?: { name: string; baseUrl: string };
  } | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [actionError, setActionError] = useState("");
  const [renaming, setRenaming] = useState<{ id: string; value: string } | null>(null);
  const [confirmRemoveId, setConfirmRemoveId] = useState<string | null>(null);

  const { data, loading, reload } = useRemote(
    async (): Promise<{
      groups: MergedProvider[];
      standalone: CustomProvider[];
      errors: string[];
    }> => {
      const [catalogResult, integrationsResult, customResult] =
        await Promise.allSettled([
          listProviderCatalog(),
          listIntegrations(),
          listCustomModels(),
        ]);
      const errors: string[] = [];
      if (catalogResult.status === "rejected") {
        errors.push(
          `Couldn't load the provider catalog (${errorMessage(catalogResult.reason)}).`,
        );
      }
      if (integrationsResult.status === "rejected") {
        errors.push(
          `Couldn't load connected accounts (${errorMessage(integrationsResult.reason)}).`,
        );
      }
      if (customResult.status === "rejected") {
        errors.push(
          `Couldn't load saved custom providers (${errorMessage(customResult.reason)}).`,
        );
      }
      const custom =
        customResult.status === "fulfilled" ? customResult.value : [];
      const merged = mergeProviders(
        catalogResult.status === "fulfilled" ? catalogResult.value : [],
        integrationsResult.status === "fulfilled" ? integrationsResult.value : [],
        custom,
      );
      return {
        groups: merged.filter((row) => row.accounts.length > 0),
        standalone: standaloneCustomProviders(custom),
        errors,
      };
    },
    { groups: [], standalone: [], errors: [] },
    [],
  );

  useEffect(() => {
    const refresh = () => reload();
    window.addEventListener(CUSTOM_MODELS_CHANGED_EVENT, refresh);
    return () => window.removeEventListener(CUSTOM_MODELS_CHANGED_EVENT, refresh);
  }, [reload]);

  const runAction = async (key: string, work: () => Promise<unknown>) => {
    setBusy(key);
    setActionError("");
    try {
      await work();
      notifyCustomModelsChanged();
      setRenaming(null);
      setConfirmRemoveId(null);
    } catch (cause) {
      setActionError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const accountRow = (account: ProviderAccount, serviceName?: string) => (
    <AccountRow
      key={`${account.kind}:${account.id}`}
      account={account}
      serviceName={serviceName}
      busy={busy}
      renaming={renaming?.id === account.id ? renaming.value : null}
      confirmRemove={confirmRemoveId === account.id}
      onRenameStart={() => setRenaming({ id: account.id, value: account.label })}
      onRenameChange={(value) => setRenaming({ id: account.id, value })}
      onRenameCancel={() => setRenaming(null)}
      onRenameSave={(value) =>
        void runAction(`rename:${account.id}`, () =>
          account.kind === "credential"
            ? renameCredential(account.id, value.trim())
            : saveCustomProviderAccount(
                buildRenameCustomAccountPayload(
                  account.provider!,
                  value,
                  serviceName ??
                    (account.provider!.accountLabel
                      ? undefined
                      : account.provider!.providerName),
                ),
              ),
        )
      }
      onSwitch={() =>
        void runAction(`switch:${account.id}`, () => activateCredential(account.id))
      }
      onRemoveStart={() => setConfirmRemoveId(account.id)}
      onRemoveCancel={() => setConfirmRemoveId(null)}
      onRemoveConfirm={() =>
        void runAction(`remove:${account.id}`, () =>
          account.kind === "credential"
            ? deleteCredential(account.id)
            : deleteCustomProvider(account.id),
        )
      }
    />
  );

  const hasAccounts = data.groups.length > 0 || data.standalone.length > 0;

  return (
    <div className="flex flex-col gap-4">
    <Card
      title="Providers"
      description="Service accounts and keys. Add a provider to connect a service — its models are added automatically; multiple accounts stay separate."
      actions={
        <span className="flex flex-wrap gap-2">
          <Button onClick={() => setDialog({ forceCustom: true })}>
            <Icon name="plus" className="size-4" />
            Add custom provider
          </Button>
          <Button variant="primary" onClick={() => setDialog({})}>
            <Icon name="plus" className="size-4" />
            Add provider
          </Button>
        </span>
      }
    >
      {dialog && (
        <AddModelDialog
          initialCatalogProviderId={dialog.initialCatalogProviderId}
          forceCustom={dialog.forceCustom}
          initialCustom={dialog.initialCustom}
          onClose={() => setDialog(null)}
        />
      )}
      {data.errors.map((error) => (
        <p
          key={error}
          role="alert"
          className="mb-3 rounded-lg border border-danger/40 px-3 py-2 text-sm text-danger"
        >
          {error}
        </p>
      ))}
      {actionError && (
        <p
          role="alert"
          className="mb-3 rounded-lg border border-danger/40 px-3 py-2 text-sm text-danger"
        >
          {actionError}
        </p>
      )}

      {loading && !hasAccounts ? (
        <p className="py-6 text-center text-sm text-muted">Loading accounts…</p>
      ) : hasAccounts ? (
        <div className="flex flex-col gap-4">
          {data.groups.map((group) => (
            <section key={group.id} aria-label={`${group.name} accounts`}>
              <div className="mb-2 flex items-center gap-2">
                <span
                  aria-hidden="true"
                  className="grid size-7 shrink-0 place-items-center rounded-md border border-border bg-canvas text-11 font-semibold text-accent"
                >
                  {providerInitials(group.name)}
                </span>
                <span className="min-w-0 flex-1 truncate text-sm font-medium text-foreground">
                  {group.name}
                </span>
                <Badge tone="muted">{group.id}</Badge>
                <Button
                  size="xs"
                  onClick={() => setDialog({ initialCatalogProviderId: group.id })}
                >
                  <Icon name="plus" className="size-3.5" />
                  Add account
                </Button>
              </div>
              <div className="divide-y divide-border rounded-lg border border-border">
                {group.accounts.map((account) => accountRow(account, group.name))}
              </div>
            </section>
          ))}
          {data.standalone.length > 0 && (
            <section aria-label="Custom providers">
              <div className="mb-2 flex items-center gap-2">
                <span
                  aria-hidden="true"
                  className="grid size-7 shrink-0 place-items-center rounded-md border border-border bg-canvas text-11 font-semibold text-accent"
                >
                  +
                </span>
                <span className="min-w-0 flex-1 truncate text-sm font-medium text-foreground">
                  Custom providers
                </span>
                <Button size="xs" onClick={() => setDialog({ forceCustom: true })}>
                  <Icon name="plus" className="size-3.5" />
                  Add custom provider
                </Button>
              </div>
              <div className="divide-y divide-border rounded-lg border border-border">
                {data.standalone.map((provider) => {
                  const baseName =
                    provider.accountLabel &&
                    provider.providerName.endsWith(` · ${provider.accountLabel}`)
                      ? provider.providerName.slice(
                          0,
                          -` · ${provider.accountLabel}`.length,
                        )
                      : provider.providerName;
                  return (
                    <div key={provider.providerId}>
                      <div className="flex items-center gap-2 px-3 pt-2.5">
                        <span className="min-w-0 flex-1 truncate text-sm font-medium text-foreground">
                          {baseName}
                        </span>
                        <span className="truncate font-mono text-11 text-muted">
                          {provider.baseUrl}
                        </span>
                      </div>
                      {accountRow(customAccount(provider))}
                    </div>
                  );
                })}
              </div>
            </section>
          )}
        </div>
      ) : providers.length === 0 ? (
        <p className="py-6 text-center text-sm text-muted">
          No provider accounts yet. Add a provider to connect your first service.
        </p>
      ) : (
        <div className="flex flex-col divide-y divide-border">
          {providers.map((provider) => (
            <div key={provider.id} className="flex items-center gap-3 py-2">
              <Icon name="bot" className="size-4 text-muted" />
              <span className="min-w-0 flex-1 truncate text-sm text-foreground">
                {provider.name ?? provider.id}
              </span>
              <Badge tone="muted">{provider.id}</Badge>
            </div>
          ))}
        </div>
      )}

      {providers.some((provider) => isOpenAiProvider(provider.id, provider.name)) && (
        <OpenAiImageGenerationNote className="mt-3" />
      )}
      <p className="mt-3 text-sm text-muted">
        API keys are stored on the server per account and never shown. Switching a
        signed-in account changes which one the service routes through; API-key
        accounts are separate provider entries, so choosing their models chooses
        the account.{" "}
        <Link
          to="/settings/$section"
          params={{ section: "models" }}
          className="text-accent hover:underline"
        >
          Browse their models
        </Link>
      </p>
    </Card>
    <ProviderHealthSettings />
    </div>
  );
}

/**
 * Voice status rows: dictation is enabled by default in every composer
 * (the only setup is installing a speech model, explicitly, below).
 * Text-to-speech (read-aloud on replies) exists and is on by default
 * with an opt-out toggle. Live voice conversation does not exist in
 * rally yet, so it is stated as not available — never a fake toggle.
 * When it ships it will be on by default with an opt-out here.
 */
function VoiceStatusRows() {
  const prefs = usePrefs();
  return (
    <div>
      <Row
        label="Dictation"
        hint="The microphone is in every composer (Ctrl+D). It transcribes locally with a speech model you install in Settings — models are never downloaded without your explicit consent to the size shown."
      >
        <Badge tone="accent">Enabled by default</Badge>
      </Row>
      <Row
        label="Text-to-speech (read aloud)"
        hint="On by default: every reply has a read-aloud button using your system's speech voice. Turn it off here to opt out and hide the button."
      >
        <Toggle
          label="Text-to-speech (read aloud)"
          checked={prefs.readAloud}
          onChange={(value) => setPref("readAloud", value)}
        />
      </Row>
      <Row
        label="Live voice conversation"
        hint="Talking with an agent live is not available yet. When it ships, it will be on by default with an opt-out here."
      >
        <Badge tone="muted">Not available yet</Badge>
      </Row>
    </div>
  );
}

function VoiceSubsection({
  title,
  description,
  children,
}: {
  title: string;
  description: string;
  children: ReactNode;
}) {
  return (
    <section className="border-t border-border pt-4">
      <h3 className="text-sm font-medium text-foreground">{title}</h3>
      <p className="mt-0.5 text-sm text-muted">{description}</p>
      <div className="mt-3">{children}</div>
    </section>
  );
}

/**
 * Voice dictation settings: the speech-model catalog is browsed by search
 * and language here; models are installed, selected and removed — never
 * downloaded implicitly — and benchmark-track candidates are listed
 * honestly as not installable yet. Language and auto-send persist to the
 * shared `voice.*` config (the same file the TUI writes). In the browser
 * preview there is no desktop shell to run dictation, so this shows the
 * honest needs-desktop-app state instead of fake controls.
 */
function VoiceSettings() {
  const native = voiceNativeAvailable();
  const [state, setState] = useState<VoiceState | null>(null);
  const [error, setError] = useState("");
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<{
    action: "remove";
    model: VoiceModelInfo;
  } | null>(null);
  const [installError, setInstallError] = useState<{
    modelId: string;
    message: string;
  } | null>(null);
  const [installNotice, setInstallNotice] = useState<{
    modelId: string;
    message: string;
  } | null>(null);
  const [progress, setProgress] = useState<VoiceDownloadProgress | null>(null);
  const [catalogQuery, setCatalogQuery] = useState("");
  const [catalogLanguage, setCatalogLanguage] =
    useState<VoiceCatalogLanguageFilter>("all");

  useEffect(() => {
    if (!native) return;
    let live = true;
    getVoiceState()
      .then((next) => {
        if (live) setState(next);
      })
      .catch((caught) => {
        if (live) setError(parseVoiceError(caught).message);
      });
    let unlisten: (() => void) | undefined;
    void onVoiceDownloadProgress((next) => {
      if (live) setProgress(next);
    }).then((stop) => {
      if (live) unlisten = stop;
      else stop();
    });
    return () => {
      live = false;
      unlisten?.();
    };
  }, [native]);

  if (!native) {
    return (
      <Card
        title="Voice"
        description="Voice is enabled by default — there is nothing to switch on first."
      >
        <VoiceStatusRows />
        <VoiceSubsection
          title="Speech model"
          description="Dictate prompts with a local speech model."
        >
          <p className="text-sm text-muted">{VOICE_DESKTOP_REQUIRED_MESSAGE}</p>
          <p className="mt-2 text-sm text-muted">
            Open rally in the desktop app to install a voice model and manage
            dictation settings.
          </p>
        </VoiceSubsection>
      </Card>
    );
  }

  async function run(
    action: string,
    work: () => Promise<void>,
    onError?: (message: string) => void,
    onCancelled?: () => void,
  ) {
    setBusy(action);
    setError("");
    setStatus("");
    try {
      await work();
    } catch (caught) {
      const voiceError = parseVoiceError(caught);
      if (voiceError.kind === "cancelled") {
        if (onCancelled) onCancelled();
        else setStatus("Download cancelled. Nothing was installed.");
      } else if (onError) {
        onError(voiceError.message);
      } else {
        setError(voiceError.message);
      }
    } finally {
      setBusy(null);
    }
  }

  // Install is reversible and low-risk, so it never interrupts with a
  // confirmation popup: the row itself morphs through downloading,
  // verifying and installed states while the catalog stays browsable.
  function install(model: VoiceModelInfo) {
    setConfirm(null);
    setInstallError(null);
    setInstallNotice(null);
    setProgress(null);
    void run(
      `install:${model.id}`,
      async () => {
        const next = await downloadVoiceModel(model.id);
        setState(next);
        setProgress(null);
        setStatus(
          next.selectedModel === model.id && next.backend === "native"
            ? `${model.name} installed and selected for dictation.`
            : `${model.name} installed. Select it to use it for dictation.`,
        );
      },
      (message) => {
        setProgress(null);
        setInstallError({ modelId: model.id, message });
      },
      () => {
        setProgress(null);
        setInstallNotice({
          modelId: model.id,
          message: "Download cancelled. Nothing was installed.",
        });
      },
    );
  }

  function remove(model: VoiceModelInfo) {
    setConfirm(null);
    void run(`remove:${model.id}`, async () => {
      setState(await removeVoiceModel(model.id));
      setStatus(`${model.name} removed.`);
    });
  }

  function select(model: VoiceModelInfo) {
    void run(`select:${model.id}`, async () => {
      setState(await selectVoiceModel(model.id));
      setStatus(`${model.name} selected for dictation.`);
    });
  }

  const candidates: VoiceCandidateInfo[] = state?.candidates ?? [];
  const visibleCandidates = filterVoiceCandidates(
    candidates,
    catalogQuery,
    catalogLanguage,
  );
  const filteredModels = filterVoiceModels(
    state?.models ?? [],
    catalogQuery,
    catalogLanguage,
  );
  // A model being downloaded or awaiting install/remove confirmation stays
  // visible even if the search/filter would hide it, so its progress and
  // Cancel control can never be filtered out from under the user.
  const pinnedModelIds = new Set(
    [
      state?.downloading,
      confirm?.model.id,
      installError?.modelId,
      installNotice?.modelId,
      busy?.startsWith("install:") ? busy.slice("install:".length) : null,
    ].filter(
      (id): id is string => Boolean(id),
    ),
  );
  const visibleModels = [
    ...filteredModels,
    ...(state?.models ?? []).filter(
      (model) =>
        pinnedModelIds.has(model.id) &&
        !filteredModels.some((visible) => visible.id === model.id),
    ),
  ];
  const catalogFiltering =
    catalogQuery.trim().length > 0 || catalogLanguage !== "all";
  const catalogEmpty =
    state !== null && visibleModels.length === 0 && visibleCandidates.length === 0;

  return (
    <Card
      title="Voice"
      description="Voice is enabled by default — there is nothing to switch on first."
    >
      <VoiceStatusRows />
      <VoiceSubsection
        title="Speech models"
        description="Browse local speech models by language, accuracy, speed and size. Each model lists its exact download size and RAM use; installs run inline in the row and can be cancelled — nothing downloads automatically."
      >
        {state?.configError && (
          <p role="alert" className="mb-3 text-sm text-warning">
            {state.configError}
          </p>
        )}
        {state && !state.nativeAvailable && (
          <p className="mb-3 text-sm text-warning">
            Native speech-to-text is not compiled into this build, so dictation
            cannot run until rally is rebuilt with the native-stt feature.
          </p>
        )}
        {state?.backend === "python" && (
          <p className="mb-3 text-sm text-muted">
            The backend is the Python compatibility worker (voice.backend).
            Selecting a model below switches dictation to the native backend.
          </p>
        )}
        {state?.modelDir && (
          <p className="mb-3 text-sm text-muted">
            Custom model directory: <code>{state.modelDir}</code> — selecting a
            model below clears it.
          </p>
        )}
        {!state && !error && (
          <p className="py-6 text-center text-sm text-muted">
            Checking installed models…
          </p>
        )}
        {state && (
          <div className="mb-1">
            <div className="relative">
              <Icon
                name="search"
                className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted"
              />
              <TextInput
                type="search"
                value={catalogQuery}
                onChange={(event) => setCatalogQuery(event.currentTarget.value)}
                placeholder="Search voice models…"
                aria-label="Search voice models"
                className="w-full pl-8"
              />
            </div>
            <div
              role="group"
              aria-label="Filter voice models by language"
              className="mt-2.5 flex flex-wrap items-center gap-1.5"
            >
              {VOICE_CATALOG_LANGUAGE_FILTERS.map((filter) => (
                <button
                  key={filter.value}
                  type="button"
                  aria-pressed={catalogLanguage === filter.value}
                  onClick={() => setCatalogLanguage(filter.value)}
                  className={`rounded-full border px-2.5 py-1 text-xs font-medium outline-none transition-colors focus-visible:ring-2 focus-visible:ring-accent ${
                    catalogLanguage === filter.value
                      ? "border-accent/40 bg-accent/10 text-accent"
                      : "border-border bg-canvas text-muted hover:text-foreground"
                  }`}
                >
                  {filter.label}
                </button>
              ))}
              <span aria-live="polite" className="ml-auto text-11 text-muted">
                {visibleModels.length} installable
                {candidates.length > 0 &&
                  ` · ${visibleCandidates.length} benchmark`}
              </span>
            </div>
            {catalogLanguage === "darija" && (
              <p className="mt-2.5 rounded-lg border border-border bg-canvas px-3 py-2 text-xs text-muted">
                {DARIJA_CATALOG_NOTE}
              </p>
            )}
          </div>
        )}
        {catalogEmpty && (
          <div className="py-6 text-center">
            <p className="text-sm text-muted">
              No voice models match
              {catalogQuery.trim() && (
                <>
                  {" "}
                  “<span className="text-foreground">{catalogQuery.trim()}</span>”
                </>
              )}
              {catalogLanguage !== "all" &&
                ` for ${
                  VOICE_CATALOG_LANGUAGE_FILTERS.find(
                    (filter) => filter.value === catalogLanguage,
                  )?.label ?? catalogLanguage
                }`}
              .
            </p>
            {catalogFiltering && (
              <Button
                size="xs"
                variant="ghost"
                className="mt-2"
                onClick={() => {
                  setCatalogQuery("");
                  setCatalogLanguage("all");
                }}
              >
                Clear search and filters
              </Button>
            )}
          </div>
        )}
        {state && !catalogEmpty && visibleModels.length === 0 && (
          <p className="border-b border-border py-3 text-sm text-muted">
            No installable models match — only benchmark candidates below.
          </p>
        )}
        {visibleModels.map((model) => {
          const downloading =
            busy === `install:${model.id}` || state?.downloading === model.id;
          const modelLanguages = formatVoiceLanguages(model.languages);
          const modelMeta = [
            model.engine,
            modelLanguages,
            model.licence
              ? model.licence.length <= 24 && !/licen[cs]e/i.test(model.licence)
                ? `${model.licence} licence`
                : model.licence
              : null,
          ].filter(Boolean);
          const modelTraits = [
            model.qualityLabel ? `Accuracy: ${model.qualityLabel}` : null,
            model.speedLabel ? `Speed: ${model.speedLabel}` : null,
          ].filter(Boolean);
          const confirming = confirm?.model.id === model.id;
          const downloadProgress =
            progress?.model === model.id ? progress : null;
          return (
            <div
              key={model.id}
              className="border-b border-border py-3 last:border-b-0"
            >
              <div className="flex flex-wrap items-center gap-3">
                <Icon name="mic" className="size-4 shrink-0 text-muted" />
                <div className="min-w-48 flex-1">
                  <p className="flex flex-wrap items-center gap-2 text-sm text-foreground">
                    {model.name}
                    {model.recommended && <Badge tone="accent">Recommended</Badge>}
                  </p>
                  {modelMeta.length > 0 && (
                    <p className="mt-0.5 text-11 text-muted">
                      {modelMeta.join(" · ")}
                    </p>
                  )}
                  <p className="mt-0.5 text-11 text-muted">
                    {modelTraits.length > 0 && `${modelTraits.join(" · ")} · `}
                    {formatModelSize(model.bytes)} download ·{" "}
                    {model.bytes.toLocaleString()} bytes · ~
                    {model.estimatedRamMb} MB RAM when loaded
                  </p>
                  {model.darijaNote &&
                    (catalogLanguage === "darija" ||
                      catalogLanguage === "ar") && (
                      <p className="mt-0.5 text-11 text-muted">
                        {model.darijaNote}
                      </p>
                    )}
                </div>
                {model.selected && <Badge tone="accent">Selected</Badge>}
                <Badge tone={downloading ? "accent" : "muted"}>
                  {downloading
                    ? downloadProgress?.kind === "verifying"
                      ? "Verifying"
                      : "Downloading"
                    : model.installed
                      ? "Installed"
                      : "Not installed"}
                </Badge>
                {!model.installed ? (
                  // One morphing button node: Install → Cancel → Retry,
                  // so keyboard focus survives state transitions.
                  <Button
                    size="xs"
                    variant={downloading ? "ghost" : "primary"}
                    disabled={!downloading && busy !== null}
                    aria-disabled={
                      downloading &&
                      downloadProgress?.kind === "verifying"
                        ? true
                        : undefined
                    }
                    className={
                      downloading &&
                      downloadProgress?.kind === "verifying"
                        ? "opacity-50"
                        : ""
                    }
                    onClick={() =>
                      downloading
                        ? downloadProgress?.kind === "verifying"
                          ? undefined
                          : void cancelVoiceModelDownload().catch((caught) =>
                              setError(parseVoiceError(caught).message),
                            )
                        : install(model)
                    }
                  >
                    {downloading
                      ? "Cancel download"
                      : installError?.modelId === model.id
                        ? "Retry install"
                        : `Install ${formatModelSize(model.bytes)}`}
                  </Button>
                ) : (
                  <>
                    {model.installed && !model.selected && (
                      <Button
                        size="xs"
                        disabled={busy !== null}
                        onClick={() => select(model)}
                      >
                        Select
                      </Button>
                    )}
                    {model.installed && (
                      <Button
                        size="xs"
                        variant="ghost"
                        disabled={busy !== null}
                        onClick={() => setConfirm({ action: "remove", model })}
                      >
                        Remove
                      </Button>
                    )}
                  </>
                )}
              </div>
              {downloading && downloadProgress?.kind === "downloading" &&
                downloadProgress.received !== null &&
                downloadProgress.total !== null && (
                  <div className="mt-3">
                    <div
                      role="progressbar"
                      aria-label={`Downloading ${model.name}`}
                      aria-valuemin={0}
                      aria-valuemax={downloadProgress.total}
                      aria-valuenow={downloadProgress.received}
                      className="h-1.5 overflow-hidden rounded-full bg-canvas"
                    >
                      <div
                        className="h-full bg-accent transition-all"
                        style={{
                          width: `${Math.min(
                            100,
                            Math.round(
                              (downloadProgress.received /
                                downloadProgress.total) *
                                100,
                            ),
                          )}%`,
                        }}
                      />
                    </div>
                    <p className="mt-1 text-11 text-muted">
                      {formatModelSize(downloadProgress.received)} of{" "}
                      {formatModelSize(downloadProgress.total)} ·{" "}
                      {Math.min(
                        100,
                        Math.round(
                          (downloadProgress.received /
                            downloadProgress.total) *
                            100,
                        ),
                      )}
                      %
                    </p>
                  </div>
                )}
              {downloading && !downloadProgress && (
                <p className="mt-3 text-sm text-muted" aria-live="polite">
                  Starting download…
                </p>
              )}
              {downloading && downloadProgress?.kind === "verifying" && (
                <p className="mt-3 text-sm text-muted" aria-live="polite">
                  Verifying checksum…
                </p>
              )}
              {installError?.modelId === model.id && !downloading && (
                <p role="alert" className="mt-3 text-sm text-danger">
                  {installError.message}
                </p>
              )}
              {installNotice?.modelId === model.id && !downloading && (
                <p className="mt-3 text-sm text-muted" aria-live="polite">
                  {installNotice.message}
                </p>
              )}
              {confirming && confirm.action === "remove" && (
                <div className="mt-3 rounded-lg border border-border bg-canvas p-2.5">
                  <p className="text-xs text-foreground">
                    Remove the {model.name} speech model? It frees{" "}
                    {formatModelSize(model.bytes)} on disk.
                    {model.selected
                      ? " It is the selected model, so dictation will report no voice model installed until another model is installed and selected."
                      : " You can install it again here."}
                  </p>
                  <div className="mt-2 flex gap-2">
                    <Button size="xs" variant="ghost" disabled={busy !== null} onClick={() => setConfirm(null)}>
                      Cancel
                    </Button>
                    <Button size="xs" variant="secondary" disabled={busy !== null} onClick={() => remove(model)}>
                      Remove model
                    </Button>
                  </div>
                </div>
              )}
            </div>
          );
        })}
        {state && candidates.length > 0 && (
          <div className="mt-4 border-t border-border pt-4">
            <h3 className="text-sm font-medium text-foreground">
              Benchmark track — not installable yet
            </h3>
            <p className="mt-0.5 text-sm text-muted">
              Models being evaluated for accuracy, speed, language coverage
              and licence. They cannot be installed or selected until they
              pass validation.
            </p>
            {visibleCandidates.length === 0 ? (
              <p className="py-3 text-sm text-muted">
                No benchmark candidates match this search or language.
              </p>
            ) : (
              visibleCandidates.map((candidate) => {
                const candidateMeta = [
                  candidate.engine,
                  formatVoiceLanguages(candidate.languages),
                  candidate.licence
              ? candidate.licence.length <= 24 && !/licen[cs]e/i.test(candidate.licence)
                ? `${candidate.licence} licence`
                : candidate.licence
              : null,
                  candidate.sizeLabel,
                ].filter(Boolean);
                return (
                  <div
                    key={candidate.id}
                    className="border-b border-border py-3 last:border-b-0 last:pb-0"
                  >
                    <div className="flex flex-wrap items-center gap-3">
                      <Icon name="mic" className="size-4 shrink-0 text-muted" />
                      <div className="min-w-48 flex-1">
                        <p className="flex flex-wrap items-center gap-2 text-sm text-foreground">
                          {candidate.name}
                          {candidate.kind && (
                            <Badge tone="muted">
                              {candidate.kind.toUpperCase()}
                            </Badge>
                          )}
                        </p>
                        {candidateMeta.length > 0 && (
                          <p className="mt-0.5 text-11 text-muted">
                            {candidateMeta.join(" · ")}
                          </p>
                        )}
                        {candidate.statusNote && (
                          <p className="mt-0.5 text-11 text-muted">
                            {candidate.statusNote}
                          </p>
                        )}
                      </div>
                      <Badge tone="muted">Benchmark</Badge>
                    </div>
                  </div>
                );
              })
            )}
          </div>
        )}
      </VoiceSubsection>
      <VoiceSubsection
        title="Dictation settings"
        description="How dictated prompts are transcribed and delivered."
      >
        {!state && !error && (
          <p className="py-6 text-center text-sm text-muted">
            Loading voice settings…
          </p>
        )}
        {state && (
          <>
            <Row label="Language" hint={DARIJA_LANGUAGE_NOTE}>
              <Select
                value={state.language}
                disabled={busy !== null}
                onChange={(event) => {
                  const language = event.currentTarget.value as VoiceLanguage;
                  void run("language", async () => {
                    const settings = await setVoiceLanguage(language);
                    setState((previous) =>
                      previous ? { ...previous, ...settings } : previous,
                    );
                    setStatus("Voice language saved.");
                  });
                }}
                aria-label="Voice language"
              >
                {VOICE_LANGUAGES.map((language) => (
                  <option key={language.value} value={language.value}>
                    {language.label}
                  </option>
                ))}
              </Select>
            </Row>
            <Row
              label="Send automatically"
              hint="Send the transcript as soon as dictation finishes, instead of leaving it in the composer to review."
            >
              <Toggle
                label="Send automatically"
                checked={state.autoSend}
                onChange={(enabled) => {
                  if (busy !== null) return;
                  void run("autoSend", async () => {
                    const settings = await setVoiceAutoSend(enabled);
                    setState((previous) =>
                      previous ? { ...previous, ...settings } : previous,
                    );
                    setStatus(
                      enabled
                        ? "Transcripts will send automatically."
                        : "Transcripts will wait in the composer for review.",
                    );
                  });
                }}
              />
            </Row>
          </>
        )}
      </VoiceSubsection>
      {error && (
        <p role="alert" className="mt-3 text-sm text-danger">
          {error}
        </p>
      )}
      {status && <p className="mt-3 text-sm text-muted">{status}</p>}
    </Card>
  );
}
