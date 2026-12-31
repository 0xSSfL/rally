/**
 * Settings → Skills / Plugins.
 *
 * Skills are instructions (SKILL.md) the agent can load; plugins are code
 * that runs inside rally. Both list what the running server actually
 * loaded (`GET /api/skill`, `GET /api/plugin`), while install / remove /
 * disable / enable edit rally's global config (`rally.json`, all
 * projects — never a project config) through `GET|POST
 * /api/rally/extensions` — so a change is saved immediately but only takes
 * effect after a restart, which the page says plainly after every change.
 * (Updating a package plugin is the exception: the server installs and
 * reloads it, no restart.)
 *
 * Rows the loaded list cannot show still render, so nothing becomes
 * unreachable: config entries the running server has not loaded yet, and
 * disabled entries — a disabled skill/plugin is absent from the loaded
 * list after a restart, so its deny policy (`skill.use` / `plugin.use`)
 * becomes a row of its own with an Enable toggle. Toggle state always
 * reads back from the returned/refetched config state, never from a
 * local override that could mask what the server actually saved.
 *
 * Disabling writes a permission policy (deny `skill.use` for the skill
 * id, `plugin.use` for the configured target/path, version-stripped);
 * built-in/SDK plugins have no configured target and cannot be disabled.
 */
import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";

import {
  checkPlugins,
  errorMessage,
  getExtensions,
  listPluginsOrThrow,
  listSkillsOrThrow,
  pickFolder,
  postExtension,
  updatePlugins,
  type ExtensionsInfo,
  type PluginInfo,
  type SkillInfo,
} from "../../lib/api";
import { readFile } from "../../lib/files";
import {
  configEntryForPlugin,
  configEntryForSkill,
  configEntryToggle,
  disabledPolicyResources,
  filterEntries,
  filterPlugins,
  filterSkills,
  formatSkillIndexPreview,
  isBuiltinPlugin,
  isPluginDisabled,
  isSkillCollectionEntry,
  isSkillDisabled,
  normalizeSkillInstallValue,
  pluginDisplayName,
  pluginEntryHasOptions,
  pluginFeatures,
  pluginKey,
  pluginOutdated,
  pluginPolicyResource,
  pluginSourceLabel,
  pluginStatus,
  pluginTargetWithoutVersion,
  shadowedConfigWarning,
  skillAutoInvoke,
  skillDiscoveryIndexUrl,
  skillKey,
  skillSourceLabel,
  truncatePreview,
  validatePluginInstallInput,
  validateSkillInstallInput,
  type ConfigEntryToggle,
  type ExtensionAction,
  type ExtensionKind,
} from "../../lib/skillsPlugins";
import { Icon } from "../icons";
import { Markdown } from "../Markdown";
import { Badge, Button, Card, TextInput, Toggle } from "../ui";

export type SkillsPluginsKind = "skills" | "plugins";

const RESTART_NOTE =
  "Saved to your global rally.json (applies across all projects). Restart rally for the change to take effect — the running server keeps its current set until then.";

function WarningBadge({ children }: { children: ReactNode }) {
  return (
    <span className="inline-flex items-center rounded-md border border-warning/50 bg-warning/10 px-1.5 py-0.5 text-11 font-medium text-warning">
      {children}
    </span>
  );
}

function DangerBadge({ children }: { children: ReactNode }) {
  return (
    <span className="inline-flex items-center rounded-md border border-danger/50 bg-danger/10 px-1.5 py-0.5 text-11 font-medium text-danger">
      {children}
    </span>
  );
}

/** Expandable SKILL.md: rendered Markdown plus the exact raw text. */
function SkillContentView({ content }: { content: string }) {
  return (
    <div className="mt-3 rounded-lg border border-border bg-canvas p-3">
      <div className="max-h-80 overflow-y-auto">
        <Markdown text={content} size="compact" />
      </div>
      <details className="mt-3 border-t border-border pt-2">
        <summary className="cursor-pointer text-xs text-muted hover:text-foreground">
          Raw SKILL.md
        </summary>
        <pre className="mt-2 max-h-80 overflow-auto whitespace-pre-wrap break-words font-mono text-xs leading-relaxed text-foreground">
          {content}
        </pre>
      </details>
    </div>
  );
}

export function SkillsPluginsSettings({ kind }: { kind: SkillsPluginsKind }) {
  const isSkills = kind === "skills";
  const extensionKind: ExtensionKind = isSkills ? "skill" : "plugin";
  const noun = isSkills ? "skill" : "plugin";
  const Noun = isSkills ? "Skill" : "Plugin";

  const [skills, setSkills] = useState<SkillInfo[]>([]);
  const [plugins, setPlugins] = useState<PluginInfo[]>([]);
  const [extensions, setExtensions] = useState<ExtensionsInfo | null>(null);
  const [extensionsError, setExtensionsError] = useState("");
  const [listError, setListError] = useState("");
  const [loading, setLoading] = useState(true);
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [restartRequired, setRestartRequired] = useState(false);
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());

  const [installValue, setInstallValue] = useState("");
  const [installError, setInstallError] = useState("");
  const [reviewed, setReviewed] = useState(false);
  const [preview, setPreview] = useState("");
  const [previewNote, setPreviewNote] = useState("");
  const [previewTruncated, setPreviewTruncated] = useState(false);
  const [previewError, setPreviewError] = useState("");
  const [previewing, setPreviewing] = useState(false);

  /**
   * Refetch the loaded list and the config state independently: whichever
   * answers replaces its rows, whichever fails keeps the rows already on
   * screen and surfaces its error instead of a false empty list.
   */
  const reload = useCallback(async () => {
    setLoading(true);
    try {
      const [list, config] = await Promise.allSettled([
        isSkills ? listSkillsOrThrow() : listPluginsOrThrow(),
        getExtensions(),
      ]);
      if (list.status === "fulfilled") {
        if (isSkills) setSkills(list.value as SkillInfo[]);
        else setPlugins(list.value as PluginInfo[]);
        setListError("");
      } else {
        setListError(errorMessage(list.reason));
      }
      if (config.status === "fulfilled") {
        setExtensions(config.value);
        setExtensionsError("");
      } else {
        setExtensionsError(errorMessage(config.reason));
      }
    } finally {
      setLoading(false);
    }
  }, [isSkills]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const policies = extensions?.policies ?? [];
  const configEntries = (isSkills ? extensions?.skills : extensions?.plugins) ?? [];
  const extensionsAvailable = extensions !== null;

  const visibleSkills = useMemo(() => filterSkills(skills, query), [skills, query]);
  const visiblePlugins = useMemo(() => filterPlugins(plugins, query), [plugins, query]);

  /** Config entries with no loaded row (awaiting restart, disabled, or a collection). */
  const unloadedEntries = useMemo(() => {
    const matched = new Set<string>();
    if (isSkills) {
      for (const skill of skills) {
        const entry = configEntryForSkill(skill, configEntries);
        if (entry) matched.add(entry);
      }
    } else {
      for (const plugin of plugins) {
        const entry = configEntryForPlugin(plugin, configEntries);
        if (entry) matched.add(entry);
      }
    }
    return filterEntries(
      configEntries.filter((entry) => !matched.has(entry)),
      query,
    );
    // configEntries is derived from extensions each render; key on it via join.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isSkills, skills, plugins, configEntries.join("\n"), query]);

  /**
   * Disabled entries with no loaded or config row to carry their Enable
   * toggle: after a restart a disabled skill/plugin is simply absent, so
   * its deny policy renders as a row of its own.
   */
  const disabledRows = useMemo(() => {
    const represented = new Set<string>();
    if (isSkills) {
      for (const skill of skills) if (skill.id) represented.add(skill.id);
      for (const entry of configEntries) {
        const toggle = configEntryToggle("skill", entry, policies, skills);
        if (toggle) represented.add(toggle.value);
        represented.add(entry);
      }
    } else {
      for (const plugin of plugins) {
        const resource = pluginPolicyResource(plugin);
        if (resource) represented.add(resource);
      }
      for (const entry of configEntries) {
        const bare = entry.startsWith("-") ? entry.slice(1) : entry;
        const resource = pluginTargetWithoutVersion(bare);
        if (resource) represented.add(resource);
      }
    }
    return filterEntries(
      disabledPolicyResources(policies, extensionKind).filter(
        (resource) => !represented.has(resource),
      ),
      query,
    );
    // policies/configEntries are derived from extensions each render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isSkills, extensionKind, skills, plugins, configEntries.join("\n"), JSON.stringify(policies), query]);

  const outdatedTargets = useMemo(
    () =>
      plugins
        .filter(pluginOutdated)
        .map((plugin) => plugin.source.target)
        .filter((target): target is string => Boolean(target)),
    [plugins],
  );

  async function run(
    key: string,
    work: () => Promise<string | { message: string; restart?: boolean }>,
    options: { restart?: boolean; reloadAfter?: boolean } = {},
  ) {
    if (busy) return;
    const { restart = true, reloadAfter = true } = options;
    setBusy(key);
    setError("");
    try {
      const result = await work();
      setNotice(typeof result === "string" ? result : result.message);
      if (restart && (typeof result === "string" || result.restart !== false)) {
        setRestartRequired(true);
      }
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy("");
      // Refetch even after a failure: a partial plugin update reloads what
      // installed, and toggle state must read back from the server.
      if (reloadAfter) await reload();
    }
  }

  /**
   * Post one config change and adopt the state the server returns, if
   * any. Returns the server's `changed` flag: `false` is a deduplicated
   * no-op (nothing was written), so callers must not claim a change.
   */
  async function postAndAdopt(
    action: ExtensionAction,
    value: string,
  ): Promise<boolean | undefined> {
    const state = await postExtension(extensionKind, action, value);
    if (state) setExtensions(state);
    return state?.changed;
  }

  function toggleDisabled(
    value: string,
    currentlyDisabled: boolean,
    marker = false,
    policyDenied = false,
  ) {
    // Enabling a `-entry` plugin rewrites the entry (install does that);
    // dropping a deny policy alone would leave the marker in place. When
    // BOTH hold, both must be lifted or it stays disabled after restart.
    const action: ExtensionAction =
      currentlyDisabled && marker ? "install" : currentlyDisabled ? "enable" : "disable";
    void run(`${action}:${value}`, async () => {
      let changed = await postAndAdopt(action, value);
      if (currentlyDisabled && marker && policyDenied) {
        const lifted = await postAndAdopt("enable", value);
        changed = changed === false && lifted === false ? false : true;
      }
      if (changed === false) {
        return {
          message: `${Noun} “${value}” was already ${currentlyDisabled ? "enabled" : "disabled"} in config — nothing changed.`,
          restart: false,
        };
      }
      return currentlyDisabled
        ? `${Noun} “${value}” enabled in config — restart rally to load it.`
        : `${Noun} “${value}” disabled in config — restart rally for it to stop loading.`;
    });
  }

  function removeEntry(entry: string) {
    // A plugin entry saved as `{package, options}` loses its options with
    // the entry — disclose that before confirming; the options themselves
    // are never shown here (they can hold secrets).
    const hasOptions = !isSkills && pluginEntryHasOptions(extensions, entry);
    if (
      !window.confirm(
        `Remove ${noun} “${entry}” from your global rally.json? Files on disk are not deleted.` +
          (hasOptions
            ? " This entry also has options saved in rally.json — removing it deletes those options too, and they cannot be recovered from here."
            : ""),
      )
    ) {
      return;
    }
    void run(`remove:${entry}`, async () => {
      const changed = await postAndAdopt("remove", entry);
      if (changed === false) {
        return {
          message: `“${entry}” was not in your global rally.json as shown — nothing was removed.`,
          restart: false,
        };
      }
      return `Removed “${entry}” from your global rally.json — restart rally for the change to take effect.`;
    });
  }

  function resetPreview() {
    setPreview("");
    setPreviewNote("");
    setPreviewTruncated(false);
    setPreviewError("");
  }

  async function browseInstallFolder() {
    const picked = await pickFolder(
      isSkills
        ? "Choose a skill folder (containing SKILL.md, or a folder of skills)"
        : "Choose a local plugin folder",
    );
    if (picked) {
      // A new source is a new review: the confirmation never carries over.
      setInstallValue(picked);
      setInstallError("");
      setReviewed(false);
      resetPreview();
    } else {
      setNotice("No folder chosen — type the folder path instead.");
    }
  }

  /**
   * Preview before installing. A discovery base URL previews its
   * `{url}/index.json` listing (what the source declares, not the SKILL.md
   * contents); a local folder previews its top-level SKILL.md, with the
   * recursive-collection caveat stated. A failed preview never blocks
   * install — the review checkbox is the gate — but it says so instead of
   * pretending the content was shown, and any truncation is disclosed.
   */
  async function previewSkill() {
    const value = installValue.trim();
    const problem = validateSkillInstallInput(value);
    if (problem) {
      setInstallError(problem);
      return;
    }
    setPreviewing(true);
    resetPreview();
    try {
      if (/^https?:\/\//i.test(value)) {
        const indexUrl = skillDiscoveryIndexUrl(value);
        const response = await fetch(indexUrl);
        if (!response.ok) throw new Error(`HTTP ${response.status} from ${indexUrl}`);
        const raw = await response.text();
        const cut = truncatePreview(raw);
        let parsed: unknown;
        try {
          parsed = JSON.parse(cut.text) as unknown;
        } catch {
          throw new Error(`${indexUrl} did not answer with a skill index (JSON)`);
        }
        const listing = formatSkillIndexPreview(parsed);
        if (!listing) throw new Error(`${indexUrl} is not a skill index ({skills: [...]})`);
        setPreview(listing.text);
        setPreviewTruncated(cut.truncated || listing.truncated);
        setPreviewNote(
          `Listing from ${indexUrl}: ${listing.count} skill${listing.count === 1 ? "" : "s"} declared. ` +
            "This shows names and files only — the SKILL.md contents are downloaded from the " +
            "same source when rally loads them, so review those at the source too.",
        );
      } else {
        const folder = value.replace(/[\\/]+$/, "");
        // Install accepts `~/…`/relative folders (the loader resolves
        // them), but preview reads through the file API, which needs the
        // absolute folder — say so instead of failing obscurely.
        if (!/^(\/|[a-zA-Z]:[\\/]|\\\\)/.test(folder)) {
          throw new Error(
            "preview needs the absolute folder path (Browse… picks one); installing a ~/ or relative path still works",
          );
        }
        const contents = await readFile(folder, "SKILL.md");
        if (contents.binary) throw new Error("SKILL.md looks like a binary file.");
        const cut = truncatePreview(contents.text);
        setPreview(cut.text);
        setPreviewTruncated(contents.truncated || cut.truncated);
        setPreviewNote(
          "Top-level SKILL.md only. A skill folder is scanned recursively, so this folder " +
            "may also contain nested skills that this preview does not show.",
        );
      }
    } catch (cause) {
      setPreviewError(
        `Could not preview from “${value}” (${errorMessage(cause)}). ` +
          "Open the source yourself and review it before installing. " +
          "A local folder is scanned recursively and may hold nested skills; " +
          "a URL must be a discovery base serving index.json.",
      );
    } finally {
      setPreviewing(false);
    }
  }

  function install() {
    const value = installValue.trim();
    const problem = isSkills
      ? validateSkillInstallInput(value)
      : validatePluginInstallInput(value);
    if (problem) {
      setInstallError(problem);
      return;
    }
    if (!reviewed) {
      setInstallError(
        isSkills
          ? "Review the skill's instructions first, then tick the confirmation."
          : "Tick the confirmation first — plugins run code with your privileges.",
      );
      return;
    }
    setInstallError("");
    // Same normalization preview applies: a discovery `…/index.json`
    // address is saved as its base URL, not as a base that would fetch
    // `…/index.json/index.json`.
    const saved = isSkills ? normalizeSkillInstallValue(value) : value;
    void run(`install:${saved}`, async () => {
      const changed = await postAndAdopt("install", saved);
      setInstallValue("");
      resetPreview();
      setReviewed(false);
      if (changed === false) {
        return {
          message: `“${saved}” is already in your global rally.json — nothing changed.`,
          restart: false,
        };
      }
      return `Saved “${saved}” to your global rally.json — restart to load; it may fail to load if the source is invalid.`;
    });
  }

  function checkUpdates() {
    void run(
      "check-updates",
      async () => {
        const fresh = await checkPlugins();
        setPlugins(fresh);
        const outdated = fresh.filter(pluginOutdated).length;
        // A package whose check fails also shows as not outdated, so the
        // honest claim is only that the check completed and flags are shown.
        return outdated > 0
          ? `Update check completed: ${outdated} plugin${outdated === 1 ? "" : "s"} flagged outdated above.`
          : "Update check completed — no plugins flagged outdated above. A failed check for a package also shows as not outdated, so this does not prove every plugin is current.";
      },
      // No restart, and no reload: refetching the plain list would wipe
      // the outdated flags this check just produced.
      { restart: false, reloadAfter: false },
    );
  }

  function updateAll(targets: string[], label: string) {
    void run(
      `update:${label}`,
      async () => {
        await updatePlugins(targets);
        return `Updated ${label} — installed and reloaded in the running server; no restart needed.`;
      },
      { restart: false },
    );
  }

  const toggleExpanded = (key: string) =>
    setExpanded((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });

  const enabledToggle = (value: string, disabled: boolean, marker = false, policyDenied = false) => (
    <span
      className="flex items-center gap-2"
      title={
        extensionsAvailable
          ? disabled
            ? `Enable this ${noun} (takes effect after a restart)`
            : `Disable this ${noun} (takes effect after a restart)`
          : "Needs the extensions endpoint on the server"
      }
    >
      <span className="text-xs text-muted">{disabled ? "Disabled" : "Enabled"}</span>
      <span className={extensionsAvailable && !busy ? "" : "pointer-events-none opacity-50"}>
        <Toggle
          label={`${disabled ? "Enable" : "Disable"} ${value}`}
          checked={!disabled}
          onChange={() => {
            if (extensionsAvailable && !busy) toggleDisabled(value, disabled, marker, policyDenied);
          }}
        />
      </span>
    </span>
  );

  const removeButton = (entry: string) => (
    <Button
      size="xs"
      variant="ghost"
      disabled={Boolean(busy)}
      onClick={() => removeEntry(entry)}
    >
      <Icon name="trash" className="size-3.5" />
      Remove
    </Button>
  );

  const skillRow = (skill: SkillInfo) => {
    const key = skillKey(skill);
    const disabled = isSkillDisabled(skill, policies);
    const configEntry = configEntryForSkill(skill, configEntries);
    const open = expanded.has(key);
    return (
      <div key={key} className="border-b border-border py-3 last:border-b-0">
        <div className="flex flex-wrap items-start gap-3">
          <div className="min-w-0 flex-1">
            <p className="flex flex-wrap items-center gap-2 text-sm font-medium text-foreground">
              <Icon name="spark" className="size-4 shrink-0 text-muted" />
              {skill.name}
              {skill.id && skill.id !== skill.name && (
                <span className="font-mono text-11 text-muted">{skill.id}</span>
              )}
              <Badge tone="muted">{skillSourceLabel(skill)}</Badge>
              {skillAutoInvoke(skill) ? (
                <Badge tone="accent">Auto-invoke</Badge>
              ) : (
                <Badge tone="muted">Manual only</Badge>
              )}
              {disabled && <WarningBadge>Disabled</WarningBadge>}
            </p>
            {skill.description && (
              <p className="mt-1 text-sm leading-relaxed text-muted">{skill.description}</p>
            )}
            {skill.path && (
              <p className="mt-1 truncate font-mono text-11 text-muted" title={skill.path}>
                {skill.path}
              </p>
            )}
          </div>
          <div className="flex shrink-0 flex-wrap items-center gap-2">
            {skill.id ? (
              enabledToggle(skill.id, disabled)
            ) : (
              <span className="text-xs text-muted" title="The server did not report a skill id">
                No skill id · cannot disable
              </span>
            )}
            {skill.content ? (
              <Button size="xs" variant="outline" onClick={() => toggleExpanded(key)}>
                <Icon name={open ? "chevronDown" : "chevronRight"} className="size-3.5" />
                {open ? "Hide SKILL.md" : "View SKILL.md"}
              </Button>
            ) : (
              <span className="text-xs text-muted" title="The server did not report SKILL.md content">
                No SKILL.md reported
              </span>
            )}
            {configEntry && removeButton(configEntry)}
          </div>
        </div>
        {open && skill.content && <SkillContentView content={skill.content} />}
      </div>
    );
  };

  const pluginRow = (plugin: PluginInfo) => {
    const key = pluginKey(plugin);
    const name = pluginDisplayName(plugin);
    const status = pluginStatus(plugin);
    const disabled = isPluginDisabled(plugin, policies);
    const configEntry = configEntryForPlugin(plugin, configEntries);
    const outdated = pluginOutdated(plugin);
    const toggleValue = plugin.source.target ?? plugin.source.path;
    return (
      <div key={key} className="border-b border-border py-3 last:border-b-0">
        <div className="flex flex-wrap items-start gap-3">
          <div className="min-w-0 flex-1">
            <p className="flex flex-wrap items-center gap-2 text-sm font-medium text-foreground">
              <Icon name="plug" className="size-4 shrink-0 text-muted" />
              {name}
              {plugin.source.type === "builtin" && <Badge tone="muted">Built-in</Badge>}
              {plugin.source.type === "sdk" && <Badge tone="muted">SDK</Badge>}
              {status.status === "active" && <Badge tone="accent">Active</Badge>}
              {status.status === "failed" && <DangerBadge>Failed</DangerBadge>}
              {status.status === "unknown" && <Badge tone="muted">Status unknown</Badge>}
              {outdated && <WarningBadge>Update available</WarningBadge>}
              {disabled && <WarningBadge>Disabled</WarningBadge>}
              {configEntry && pluginEntryHasOptions(extensions, configEntry) && (
                <Badge tone="muted">Has config options</Badge>
              )}
              {pluginFeatures(plugin).map((feature) => (
                <Badge key={feature} tone="muted">
                  {feature}
                </Badge>
              ))}
            </p>
            {plugin.description && (
              <p className="mt-1 text-sm leading-relaxed text-muted">{plugin.description}</p>
            )}
            <p className="mt-1 truncate text-xs text-muted" title={pluginSourceLabel(plugin)}>
              {pluginSourceLabel(plugin)}
              {plugin.source.version && plugin.source.type !== "package"
                ? ` · v${plugin.source.version}`
                : ""}
            </p>
            {status.status === "failed" && status.error && (
              <p role="alert" className="mt-1 text-sm text-danger">
                {status.error}
              </p>
            )}
          </div>
          <div className="flex shrink-0 flex-wrap items-center gap-2">
            {isBuiltinPlugin(plugin) ? (
              <span
                className="text-xs text-muted"
                title="Built-in/SDK plugins are part of rally itself, not config entries"
              >
                {plugin.source.type === "sdk" ? "SDK" : "Built-in"} · cannot disable
              </span>
            ) : toggleValue ? (
              enabledToggle(toggleValue, disabled)
            ) : (
              <span className="text-xs text-muted" title="No configured target or path reported">
                No target reported · cannot disable
              </span>
            )}
            {outdated && plugin.source.target && (
              <Button
                size="xs"
                variant="outline"
                disabled={Boolean(busy)}
                onClick={() => updateAll([plugin.source.target!], `“${name}”`)}
              >
                <Icon name="download" className="size-3.5" />
                Update
              </Button>
            )}
            {configEntry && removeButton(configEntry)}
          </div>
        </div>
      </div>
    );
  };

  /** A config entry with no loaded row: collection, disabled, or awaiting restart. */
  const configRow = (entry: string) => {
    const toggle: ConfigEntryToggle | null = configEntryToggle(
      extensionKind,
      entry,
      policies,
      skills,
    );
    const collection = isSkills && isSkillCollectionEntry(entry, skills);
    const disabled = toggle?.disabled ?? false;
    return (
      <div key={`config:${entry}`} className="border-b border-border py-3 last:border-b-0">
        <div className="flex flex-wrap items-start gap-3">
          <div className="min-w-0 flex-1">
            <p className="flex flex-wrap items-center gap-2 text-sm font-medium text-foreground">
              <Icon name={isSkills ? "spark" : "plug"} className="size-4 shrink-0 text-muted" />
              <span className="min-w-0 truncate font-mono text-xs" title={entry}>
                {entry}
              </span>
              {disabled ? (
                <WarningBadge>Disabled</WarningBadge>
              ) : collection ? (
                <Badge tone="muted">Configured collection</Badge>
              ) : (
                <WarningBadge>Configured · restart to load</WarningBadge>
              )}
              {!isSkills && pluginEntryHasOptions(extensions, entry) && (
                <Badge tone="muted">Has config options</Badge>
              )}
            </p>
            <p className="mt-1 text-sm text-muted">
              {collection
                ? "A collection source: its skills appear as their own rows above once loaded (restart rally after adding it), and toggle there. Removing it removes the whole collection from your global rally.json."
                : disabled
                  ? `In your global rally.json but disabled, so the server does not load it. Enable it here, then restart rally to load it.`
                  : "In your global rally.json, but the running server has not loaded it yet. Restart rally to load it — it may fail to load if the source is invalid."}
              {!isSkills && pluginEntryHasOptions(extensions, entry)
                ? " This entry has options saved in rally.json; removing it deletes those options too."
                : ""}
              {isSkills && toggle && toggle.value !== entry
                ? ` The toggle applies to skill id “${toggle.value}”.`
                : ""}
            </p>
          </div>
          <div className="flex shrink-0 flex-wrap items-center gap-2">
            {toggle && enabledToggle(toggle.value, toggle.disabled, toggle.marker, toggle.policyDenied)}
            {removeButton(entry)}
          </div>
        </div>
      </div>
    );
  };

  /** A deny policy with no other row: the disabled entry itself, after a restart. */
  const disabledRow = (resource: string) => {
    const pattern = resource.includes("*") || resource.includes("?");
    return (
      <div key={`disabled:${resource}`} className="border-b border-border py-3 last:border-b-0">
        <div className="flex flex-wrap items-start gap-3">
          <div className="min-w-0 flex-1">
            <p className="flex flex-wrap items-center gap-2 text-sm font-medium text-foreground">
              <Icon name={isSkills ? "spark" : "plug"} className="size-4 shrink-0 text-muted" />
              <span className="min-w-0 truncate font-mono text-xs" title={resource}>
                {resource}
              </span>
              <WarningBadge>Disabled</WarningBadge>
              <Badge tone="muted">Not loaded</Badge>
            </p>
            <p className="mt-1 text-sm text-muted">
              {pattern
                ? `Disabled by a wildcard policy in your global rally.json, so matching ${noun}s do not load. A pattern cannot be toggled here — edit the policy in rally.json, then restart rally.`
                : `Disabled by policy in your global rally.json, so the server does not load it. Enable it here, then restart rally to load it.`}
            </p>
          </div>
          {!pattern && (
            <div className="flex shrink-0 flex-wrap items-center gap-2">
              {enabledToggle(resource, true)}
            </div>
          )}
        </div>
      </div>
    );
  };

  const loadedCount = isSkills ? skills.length : plugins.length;
  const visibleCount = isSkills ? visibleSkills.length : visiblePlugins.length;
  const extraCount = unloadedEntries.length + disabledRows.length;

  return (
    <div className="flex flex-col gap-6">
      <Card
        title={isSkills ? "Installed skills" : "Installed plugins"}
        description={
          isSkills
            ? "Instruction packs (SKILL.md) agents can load — automatically when auto-invoke is on, or when you pick one with $ in the composer."
            : "Code extensions loaded by the running server, with where each came from and whether it started cleanly."
        }
        actions={
          <>
            {!isSkills && (
              <>
                <Button size="xs" variant="outline" disabled={Boolean(busy)} onClick={checkUpdates}>
                  <Icon name="refresh" className="size-3.5" />
                  {busy === "check-updates" ? "Checking…" : "Check updates"}
                </Button>
                <Button
                  size="xs"
                  variant="primary"
                  disabled={Boolean(busy) || outdatedTargets.length === 0}
                  title={
                    outdatedTargets.length === 0
                      ? "No outdated package plugins — check for updates first"
                      : `Update ${outdatedTargets.join(", ")}`
                  }
                  onClick={() =>
                    updateAll(
                      outdatedTargets,
                      `${outdatedTargets.length} outdated plugin${outdatedTargets.length === 1 ? "" : "s"}`,
                    )
                  }
                >
                  <Icon name="download" className="size-3.5" />
                  Update{outdatedTargets.length > 0 ? ` (${outdatedTargets.length})` : ""}
                </Button>
              </>
            )}
            <Button size="xs" variant="ghost" disabled={loading} onClick={() => void reload()}>
              <Icon name="refresh" className="size-3.5" />
              Refresh
            </Button>
          </>
        }
      >
        <label className="relative block">
          <Icon
            name="search"
            className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted"
          />
          <TextInput
            value={query}
            onChange={(event) => setQuery(event.currentTarget.value)}
            placeholder={
              isSkills
                ? "Search skills by name, description or path"
                : "Search plugins by name, package, path or status"
            }
            aria-label={isSkills ? "Search skills" : "Search plugins"}
            autoComplete="off"
            spellCheck={false}
            className="w-full pl-8"
          />
        </label>

        {extensionsAvailable && (
          <p className="mt-3 text-xs leading-relaxed text-muted">
            Install, remove and disable edit your{" "}
            <strong className="font-medium text-foreground">global rally.json</strong>
            {extensions?.configFile ? (
              <>
                {" "}
                (<code className="break-all">{extensions.configFile}</code>)
              </>
            ) : null}{" "}
            — it applies across all projects, not just the current one. Entries from a
            project config are not shown or edited here.
          </p>
        )}
        {shadowedConfigWarning(extensions) && (
          <p
            role="alert"
            className="mt-3 flex items-start gap-2 rounded-lg border border-warning/50 bg-warning/10 px-3 py-2 text-sm text-foreground"
          >
            <Icon name="alertTriangle" className="mt-0.5 size-4 shrink-0 text-warning" />
            <span>
              <strong className="font-medium">rally.jsonc shadows rally.json.</strong>{" "}
              {shadowedConfigWarning(extensions)}
            </span>
          </p>
        )}
        {restartRequired && (
          <p
            role="status"
            className="mt-3 flex items-start gap-2 rounded-lg border border-warning/50 bg-warning/10 px-3 py-2 text-sm text-foreground"
          >
            <Icon name="alertTriangle" className="mt-0.5 size-4 shrink-0 text-warning" />
            <span>
              <strong className="font-medium">Restart required.</strong> {RESTART_NOTE}
            </span>
          </p>
        )}
        {notice && (
          <p role="status" className="mt-3 text-sm text-muted">
            {notice}
          </p>
        )}
        {error && (
          <p role="alert" className="mt-3 text-sm text-danger">
            {error}
          </p>
        )}
        {listError && (
          <p role="alert" className="mt-3 text-sm text-danger">
            Could not load the {noun} list from the server: {listError}.{" "}
            {loadedCount > 0
              ? "Showing the last list that loaded."
              : "This does not mean no " + noun + "s are installed — try Refresh."}
          </p>
        )}
        {!extensionsAvailable && !loading && (
          <p role="alert" className="mt-3 text-sm text-warning">
            Install, remove and disable need the extensions endpoint
            (<code>/api/rally/extensions</code>), which this server did not answer
            {extensionsError ? `: ${extensionsError}` : ""}. The list above is still live.
          </p>
        )}
        {extensionsAvailable && extensionsError && (
          <p role="alert" className="mt-3 text-sm text-warning">
            Could not refetch rally's config state: {extensionsError}. Showing the last
            state that loaded.
          </p>
        )}

        <div className="mt-2">
          {loading && loadedCount === 0 && extraCount === 0 ? (
            <p className="py-6 text-center text-sm text-muted">Loading {noun}s…</p>
          ) : visibleCount === 0 && extraCount === 0 ? (
            listError ? (
              <p className="py-6 text-center text-sm text-muted">
                The {noun} list could not be loaded — see the error above.
              </p>
            ) : (
              <p className="py-6 text-center text-sm text-muted">
                {query.trim()
                  ? `No ${noun}s match “${query.trim()}”.`
                  : isSkills
                    ? "No skills installed yet. Add a skill folder or discovery base URL below, restart rally, then pick it with $ in the composer."
                    : "No plugins loaded. Install an npm package or a local plugin below, then restart rally."}
              </p>
            )
          ) : (
            <>
              {isSkills ? visibleSkills.map(skillRow) : visiblePlugins.map(pluginRow)}
              {unloadedEntries.map(configRow)}
              {disabledRows.map(disabledRow)}
            </>
          )}
        </div>
        {(loadedCount > 0 || extraCount > 0) && (
          <p className="mt-2 text-xs text-muted">
            Showing {visibleCount} of {loadedCount} loaded {noun}
            {loadedCount === 1 ? "" : "s"}
            {unloadedEntries.length > 0
              ? ` · ${unloadedEntries.length} config-only entr${unloadedEntries.length === 1 ? "y" : "ies"}`
              : ""}
            {disabledRows.length > 0
              ? ` · ${disabledRows.length} disabled ${noun}${disabledRows.length === 1 ? "" : "s"} not loaded`
              : ""}
            {configEntries.length > 0
              ? ` · Remove only appears for the ${configEntries.length} config-installed entr${configEntries.length === 1 ? "y" : "ies"}`
              : ""}
            .
          </p>
        )}
      </Card>

      <Card
        title={isSkills ? "Install a skill" : "Install a plugin"}
        description={
          isSkills
            ? "From a local folder (scanned recursively for skills), or an http(s) discovery base URL whose index.json lists the skills to download. Saved to your global rally.json (all projects); restart rally to load it."
            : "From an npm package or a local path. Saved to your global rally.json (all projects); restart rally to load it."
        }
      >
        <div
          role="alert"
          className="flex items-start gap-2 rounded-lg border border-warning/50 bg-warning/10 px-3 py-2 text-sm leading-relaxed text-foreground"
        >
          <Icon name="shield" className="mt-0.5 size-4 shrink-0 text-warning" />
          {isSkills ? (
            <span>
              <strong className="font-medium">Skills are instructions, not code</strong> — but
              instructions steer the agent, so a hostile SKILL.md can talk it into harmful
              actions. Preview the content below and review it before installing, and only
              install skills from sources you trust.
            </span>
          ) : (
            <span>
              <strong className="font-medium">Plugins run code with your full user privileges</strong>{" "}
              inside rally. The sandbox only fences shell commands the agent runs — it does not
              fence plugin code. Only install plugins from sources you trust, and review local
              plugin code before installing it.
            </span>
          )}
        </div>

        <label className="mt-4 block">
          <span className="mb-1.5 block text-sm font-medium text-foreground">
            {isSkills
              ? "Skill folder path or discovery base URL (http/https)"
              : "npm package or local plugin path"}
          </span>
          <span className="flex flex-wrap gap-2">
            <TextInput
              value={installValue}
              onChange={(event) => {
                // A changed source is a new review: reset the confirmation
                // and any preview of the previous source.
                setInstallValue(event.currentTarget.value);
                setInstallError("");
                setReviewed(false);
                resetPreview();
              }}
              placeholder={
                isSkills
                  ? "/home/you/skills/my-skill, ./skills/my-skill  or  https://example.com/skills"
                  : "@scope/plugin-name  or  /home/you/plugins/my-plugin"
              }
              aria-label={
                isSkills
                  ? "Skill folder path or discovery base URL (http/https)"
                  : "npm package or local plugin path"
              }
              autoComplete="off"
              spellCheck={false}
              className="min-w-0 flex-1 font-mono"
            />
            <Button variant="secondary" onClick={() => void browseInstallFolder()}>
              <Icon name="folder" className="size-4 text-muted" />
              Browse…
            </Button>
            {isSkills && (
              <Button
                variant="outline"
                disabled={previewing || !installValue.trim()}
                onClick={() => void previewSkill()}
              >
                <Icon name="book" className="size-4 text-muted" />
                {previewing ? "Previewing…" : "Preview"}
              </Button>
            )}
          </span>
          {isSkills && (
            <span className="mt-1.5 block text-xs leading-relaxed text-muted">
              A URL is a discovery base, not a SKILL.md link: rally fetches{" "}
              <code>{"{url}/index.json"}</code> and downloads the skills it lists (an
              address already ending in <code>/index.json</code> is saved as its base).
              A local folder — absolute, <code>~/…</code> or relative — is scanned
              recursively, so it may install several nested skills at once.
            </span>
          )}
        </label>

        {preview && (
          <div className="mt-3">
            <p className="text-xs font-medium uppercase tracking-wide text-muted">
              Preview — review before installing
            </p>
            <SkillContentView content={preview} />
            {previewNote && <p className="mt-2 text-xs leading-relaxed text-muted">{previewNote}</p>}
            {previewTruncated && (
              <p role="status" className="mt-2 text-xs font-medium text-warning">
                Preview truncated — only the first part is shown above. Review the full
                source before installing.
              </p>
            )}
          </div>
        )}
        {previewError && (
          <p role="alert" className="mt-3 text-sm text-warning">
            {previewError}
          </p>
        )}
        {installError && (
          <p role="alert" className="mt-3 text-sm text-danger">
            {installError}
          </p>
        )}

        <div className="mt-4 flex flex-wrap items-center gap-3">
          <label className="flex min-w-0 flex-1 cursor-pointer items-start gap-2 text-sm text-muted">
            <input
              type="checkbox"
              checked={reviewed}
              onChange={(event) => setReviewed(event.currentTarget.checked)}
              className="mt-0.5 size-4 shrink-0 accent-[var(--color-accent)]"
            />
            <span>
              {isSkills
                ? preview
                  ? "I reviewed the preview above and trust this source."
                  : "I reviewed this skill's SKILL.md at its source and trust it."
                : "I trust this source and understand the plugin will run code with my full user privileges."}
            </span>
          </label>
          <Button
            variant="primary"
            disabled={Boolean(busy) || !extensionsAvailable || !installValue.trim()}
            title={
              extensionsAvailable
                ? undefined
                : "Needs the extensions endpoint on the server"
            }
            onClick={install}
          >
            <Icon name="download" className="size-4" />
            {busy.startsWith("install:") ? "Installing…" : `Install ${noun}`}
          </Button>
        </div>
        <p className="mt-3 text-xs leading-relaxed text-muted">
          Installing, removing and disabling save to your global rally.json
          {extensions?.configFile ? (
            <>
              {" "}
              (<code className="break-all">{extensions.configFile}</code>)
            </>
          ) : null}{" "}
          — across all projects, not just the current one — and need a restart to take
          effect. Updating a package plugin installs and reloads it immediately, no
          restart. Remove only deletes the config entry — files on disk stay.
        </p>
      </Card>
    </div>
  );
}
