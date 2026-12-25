/**
 * Pure helpers for Settings → Skills / Plugins.
 *
 * The wire shapes are deliberately structural and tolerant: `GET /api/skill`
 * and `GET /api/plugin` come from the generated server schema, while
 * `GET /api/rally/extensions` returns the config-installed entries plus the
 * permission policies that disable a skill/plugin. Older or parallel
 * servers may spell a field slightly differently (`state.type` vs
 * `state.status`, a config entry as an object instead of a string), so
 * normalization lives here, once, and the component renders the result.
 * Nothing here fetches — see lib/api.ts for the endpoints.
 */

/** One row of `GET /api/skill` (only the fields the GUI reads). */
export interface SkillLike {
  id?: string;
  name: string;
  description?: string;
  /** True when the agent may load the skill on its own initiative. */
  autoinvoke?: boolean;
  path?: string;
  /** Full SKILL.md text, when the server reports it. */
  content?: string;
  source?: unknown;
  [key: string]: unknown;
}

export interface PluginSourceLike {
  /** `builtin | package | local | sdk` (generated `Plugin.Source`). */
  type?: string;
  /** npm package spec (package source). */
  target?: string;
  version?: string;
  outdated?: boolean;
  updating?: boolean;
  /** Filesystem path (local source). */
  path?: string;
  [key: string]: unknown;
}

export interface PluginStateLike {
  /** `active | failed` (generated `Plugin.State`); `type` on some servers. */
  status?: string;
  type?: string;
  error?: string;
  ref?: string;
  [key: string]: unknown;
}

/** One row of `GET /api/plugin` (only the fields the GUI reads). */
export interface PluginLike {
  id?: string;
  name?: string;
  description?: string;
  source?: PluginSourceLike;
  features?: {
    server?: boolean;
    tui?: boolean;
    rpc?: boolean;
    gui?: boolean;
    [key: string]: unknown;
  };
  state?: PluginStateLike;
  [key: string]: unknown;
}

/** One permission policy row, e.g. deny `skill.use` for one skill id. */
export interface ExtensionPolicy {
  action: string;
  resource: string;
  effect: "allow" | "ask" | "deny";
}

/** Normalized `GET /api/rally/extensions`. */
export interface ExtensionsInfo {
  /** Config-installed skill entries (folder paths / http(s) URLs), verbatim. */
  skills: string[];
  /** Config-installed plugin entries (npm specs / local paths), verbatim. */
  plugins: string[];
  policies: ExtensionPolicy[];
  /**
   * Plugin entries whose config object carries `options` (the server
   * redacts the options themselves to this presence flag). Removing such
   * an entry deletes its options too, so the remove flow discloses it.
   */
  pluginHasOptions: string[];
  /** The global config file read/written (`…/rally.json`), when reported. */
  configFile?: string;
  /**
   * A `rally.jsonc` beside `configFile` outranks it at load time, so the
   * entries shown (and changes saved here) may not be the ones in effect.
   */
  shadowedByJsonc: boolean;
  /**
   * POST outcome only: whether the config file was actually written.
   * `false` is a deduplicated no-op (already installed / absent /
   * already effectively enabled or disabled) — the GUI must not claim
   * a change happened. Absent on GET.
   */
  changed?: boolean;
}

export type ExtensionKind = "skill" | "plugin";
export type ExtensionAction = "install" | "remove" | "disable" | "enable";

export const EMPTY_EXTENSIONS: ExtensionsInfo = {
  skills: [],
  plugins: [],
  policies: [],
  pluginHasOptions: [],
  shadowedByJsonc: false,
};

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function stringField(record: Record<string, unknown>, keys: readonly string[]): string | undefined {
  for (const key of keys) {
    const value = record[key];
    if (typeof value === "string" && value.trim().length > 0) return value.trim();
  }
  return undefined;
}

/**
 * Config entries are strings in rally's config; tolerate object rows
 * (`{path}`, `{target}`, `{value}`, …) so a server that enriches them does
 * not blank the remove buttons.
 */
export function normalizeExtensionEntries(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  const entries: string[] = [];
  for (const entry of value) {
    if (typeof entry === "string" && entry.trim().length > 0) {
      entries.push(entry.trim());
      continue;
    }
    const record = asRecord(entry);
    if (!record) continue;
    const text = stringField(record, ["package", "value", "path", "target", "url", "name", "id", "source"]);
    if (text) entries.push(text);
  }
  return [...new Set(entries)];
}

/**
 * Permission rows, exact wire shape only: `{action, resource, effect}`.
 * Anything else is not a policy the server would evaluate, so inventing a
 * deny from a stray flag would render phantom disabled rows.
 */
export function normalizeExtensionPolicies(value: unknown): ExtensionPolicy[] {
  if (!Array.isArray(value)) return [];
  const policies: ExtensionPolicy[] = [];
  for (const entry of value) {
    const record = asRecord(entry);
    if (!record) continue;
    const { action, resource, effect } = record;
    if (
      typeof action === "string" &&
      action.length > 0 &&
      typeof resource === "string" &&
      resource.length > 0 &&
      (effect === "allow" || effect === "ask" || effect === "deny")
    ) {
      policies.push({ action, resource, effect });
    }
  }
  return policies;
}

/**
 * Plugin entries plus which of them carry config `options`
 * (`{package, hasOptions: true}` — the options themselves are never sent).
 */
export function normalizePluginEntries(value: unknown): {
  entries: string[];
  hasOptions: string[];
} {
  const entries = normalizeExtensionEntries(value);
  const hasOptions: string[] = [];
  if (Array.isArray(value)) {
    for (const entry of value) {
      const record = asRecord(entry);
      if (!record || record.hasOptions !== true) continue;
      const text = stringField(record, ["package", "value", "path", "target", "url", "name", "id", "source"]);
      if (text && entries.includes(text) && !hasOptions.includes(text)) hasOptions.push(text);
    }
  }
  return { entries, hasOptions };
}

/** True when removing this plugin entry also deletes options saved in config. */
export function pluginEntryHasOptions(
  info: Pick<ExtensionsInfo, "pluginHasOptions"> | null | undefined,
  entry: string,
): boolean {
  if (!info) return false;
  const bare = entry.startsWith("-") ? entry.slice(1) : entry;
  return info.pluginHasOptions.some(
    (candidate) => candidate === entry || candidate === bare || candidate === `-${bare}`,
  );
}

/**
 * Warning for a `rally.jsonc` shadowing the global `rally.json` this page
 * edits, or null when nothing shadows it. The copy names the file so the
 * user can merge/remove the shadowing file themselves.
 */
export function shadowedConfigWarning(
  info: Pick<ExtensionsInfo, "configFile" | "shadowedByJsonc"> | null | undefined,
): string | null {
  if (!info?.shadowedByJsonc) return null;
  const file = info.configFile ?? "rally.json";
  return (
    `A rally.jsonc beside ${file} shadows it: rally.jsonc takes precedence when rally ` +
    `loads config, so the entries below — and changes saved here to rally.json — may ` +
    `not be the ones in effect. Merge your changes into rally.jsonc (or remove it), ` +
    `then restart rally.`
  );
}

/** Normalize whatever `GET /api/rally/extensions` answered. */
export function normalizeExtensions(value: unknown): ExtensionsInfo {
  const record = asRecord(value);
  if (!record) return { ...EMPTY_EXTENSIONS, pluginHasOptions: [] };
  const plugins = normalizePluginEntries(record.plugins);
  return {
    skills: normalizeExtensionEntries(record.skills),
    plugins: plugins.entries,
    policies: normalizeExtensionPolicies(record.policies ?? record.permissions),
    pluginHasOptions: plugins.hasOptions,
    configFile: stringField(record, ["configFile"]),
    shadowedByJsonc: record.shadowedByJsonc === true,
    ...(typeof record.changed === "boolean" ? { changed: record.changed } : {}),
  };
}

/**
 * True when the payload at least looks like an extensions answer. An empty
 * object `{}` (a route that answered with nothing) is NOT available state:
 * treating it as "no entries" would enable install/remove against a server
 * that never reported its config.
 */
export function looksLikeExtensions(value: unknown): boolean {
  const record = asRecord(value);
  return Boolean(
    record &&
      (Array.isArray(record.skills) ||
        Array.isArray(record.plugins) ||
        Array.isArray(record.policies) ||
        Array.isArray(record.permissions)),
  );
}

// ---------------------------------------------------------------------------
// Disabled state (permission policies)
// ---------------------------------------------------------------------------

/**
 * Server wildcard matcher (`Wildcard.match`): `*` matches anything, `?` one
 * character, a trailing `" *"` also matches nothing, backslashes read as
 * `/`. The policy resource is the pattern; the entry is the input.
 */
export function wildcardMatches(value: string, pattern: string): boolean {
  const input = value.replace(/\\/g, "/");
  let source = "";
  for (const char of pattern.replace(/\\/g, "/")) {
    if (char === "*") source += ".*";
    else if (char === "?") source += ".";
    else source += char.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  }
  if (source.endsWith(" .*")) source = `${source.slice(0, -3)}( .*)?`;
  return new RegExp(`^${source}$`, "s").test(input);
}

/**
 * Disabled, exactly as the server evaluates it: only policies whose action
 * is precisely `action` (`skill.use` / `plugin.use` — no aliases, no
 * wildcard action) and whose resource pattern matches `resource` count,
 * and the last such policy wins, so a later `allow`/`ask` re-enables.
 */
export function isDisabledByPolicy(
  policies: readonly ExtensionPolicy[],
  action: "skill.use" | "plugin.use",
  resource: string | undefined,
): boolean {
  if (!resource) return false;
  let disabled = false;
  for (const policy of policies) {
    if (policy.action !== action) continue;
    if (!wildcardMatches(resource, policy.resource)) continue;
    disabled = policy.effect === "deny";
  }
  return disabled;
}

/** A skill is disabled only by a `skill.use` deny matching its id — never its name or path. */
export function isSkillDisabled(
  skill: SkillLike,
  policies: readonly ExtensionPolicy[],
): boolean {
  return isDisabledByPolicy(policies, "skill.use", skill.id);
}

/**
 * `@scope/name@1.2.3` → `@scope/name`; `name@1.2.3` → `name`. An absolute
 * path is kept whole (the server's `plugin_policy_target`): the `@` in
 * `/abs/dir@v2/plugin` is a folder name, not a version.
 */
export function pluginTargetWithoutVersion(target: string | undefined): string | undefined {
  if (!target) return undefined;
  if (/^[\\/]/.test(target) || /^[a-zA-Z]:[\\/]/.test(target)) return target;
  const at = target.lastIndexOf("@");
  return at > 0 ? target.slice(0, at) : target;
}

/**
 * The resource `plugin.use` matches for a loaded plugin: its configured
 * target (package) or path (local), version-stripped. Built-in/SDK plugins
 * have no configured target, so they cannot be disabled this way.
 */
export function pluginPolicyResource(plugin: PluginLike): string | undefined {
  if (plugin.source?.type === "builtin" || plugin.source?.type === "sdk") return undefined;
  return pluginTargetWithoutVersion(plugin.source?.target ?? plugin.source?.path);
}

/** True for plugins rally ships/hosts itself — no disable toggle exists for them. */
export function isBuiltinPlugin(plugin: PluginLike): boolean {
  return plugin.source?.type === "builtin" || plugin.source?.type === "sdk";
}

/**
 * A plugin is disabled only by a `plugin.use` deny matching its configured
 * target/path (version-stripped) — never its id or display name.
 */
export function isPluginDisabled(
  plugin: PluginLike,
  policies: readonly ExtensionPolicy[],
): boolean {
  return isDisabledByPolicy(policies, "plugin.use", pluginPolicyResource(plugin));
}

/**
 * Resources effectively denied for `kind`, in first-seen order. A disabled
 * skill/plugin is absent from the loaded list after a restart, so Settings
 * renders these as rows of their own (with an Enable toggle) instead of
 * letting the entry vanish with no way back. A resource counts only when
 * the last policy matching it (exact action, wildcard resource) denies.
 */
export function disabledPolicyResources(
  policies: readonly ExtensionPolicy[],
  kind: ExtensionKind,
): string[] {
  const action = kind === "skill" ? "skill.use" : "plugin.use";
  const resources: string[] = [];
  for (const policy of policies) {
    if (policy.action === action && !resources.includes(policy.resource)) {
      resources.push(policy.resource);
    }
  }
  return resources.filter((resource) => isDisabledByPolicy(policies, action, resource));
}

// ---------------------------------------------------------------------------
// Labels
// ---------------------------------------------------------------------------

/**
 * Where a skill came from, read from its path (the server reports no
 * source field): `skill://…` is built in, an http(s) path or a path inside
 * the download cache (`…/cache/skills/…`, where discovery URLs land) is
 * remote, anything else on disk is a local folder.
 */
export function skillSourceLabel(skill: SkillLike): string {
  const path = skill.path ?? "";
  if (path) {
    if (/^skill:\/\//i.test(path)) return "Built-in";
    if (/^https?:\/\//i.test(path)) return "Remote URL";
    if (/(^|[\\/])cache[\\/]skills([\\/]|$)/i.test(path) || /(^|[\\/])\.cache([\\/]|$)/.test(path)) {
      return "Remote URL";
    }
    return "Local folder";
  }
  const source = typeof skill.source === "string" ? skill.source : undefined;
  const record = asRecord(skill.source);
  const sourceType = source ?? (record ? stringField(record, ["type", "kind"]) : undefined);
  if (sourceType === "builtin" || sourceType === "bundled") return "Built-in";
  if (sourceType === "url" || sourceType === "remote" || sourceType === "https") return "Remote URL";
  if (sourceType === "local" || sourceType === "folder" || sourceType === "path") return "Local folder";
  return "Installed";
}

/**
 * Auto-invoke unless explicitly off: the server omits `autoinvoke` for
 * ordinary skills (only `disable-model-invocation` sets it false), so
 * `undefined` means the agent may load it on its own initiative.
 */
export function skillAutoInvoke(skill: SkillLike): boolean {
  return skill.autoinvoke !== false;
}

/** Where a plugin came from, e.g. `npm package · name@1.2.3`. */
export function pluginSourceLabel(plugin: PluginLike): string {
  const source = plugin.source;
  switch (source?.type) {
    case "builtin":
      return "Built-in";
    case "sdk":
      return "SDK";
    case "local":
      return source.path ? `Local · ${source.path}` : "Local";
    case "package": {
      const spec = source.target
        ? source.version && !source.target.includes("@", 1)
          ? `${source.target}@${source.version}`
          : source.target
        : undefined;
      return spec ? `npm package · ${spec}` : "npm package";
    }
    default:
      return source?.target ?? source?.path ?? "Installed";
  }
}

/** Best human name for a plugin row (id, else package/path tail). */
export function pluginDisplayName(plugin: PluginLike): string {
  if (plugin.name) return plugin.name;
  if (plugin.id) return plugin.id;
  const target = plugin.source?.target;
  if (target) return target;
  const path = plugin.source?.path?.replace(/[\\/]+$/, "");
  if (path) return path.split(/[\\/]/).pop() || path;
  return "Plugin";
}

/** Stable identity used for toggles, overrides and list keys. */
export function pluginKey(plugin: PluginLike): string {
  return (
    plugin.id ??
    plugin.source?.target ??
    plugin.source?.path ??
    plugin.name ??
    pluginDisplayName(plugin)
  );
}

export function skillKey(skill: SkillLike): string {
  return skill.id ?? skill.name;
}

export interface PluginStatus {
  status: "active" | "failed" | "unknown";
  error?: string;
}

/** Generated `Plugin.State` is `{status:"active"}` / `{status:"failed",error}`. */
export function pluginStatus(plugin: PluginLike): PluginStatus {
  const raw = plugin.state?.status ?? plugin.state?.type;
  if (raw === "active" || raw === "loaded" || raw === "running") return { status: "active" };
  if (raw === "failed" || raw === "error") {
    return { status: "failed", error: plugin.state?.error };
  }
  return { status: "unknown", error: plugin.state?.error };
}

export function pluginOutdated(plugin: PluginLike): boolean {
  return plugin.source?.type === "package" && plugin.source.outdated === true;
}

/** Feature badges a plugin declares (`server`, `tui`, `rpc`, `gui`). */
export function pluginFeatures(plugin: PluginLike): string[] {
  const features = plugin.features;
  if (!features) return [];
  return (["server", "tui", "rpc", "gui"] as const).filter((name) => features[name] === true);
}

// ---------------------------------------------------------------------------
// Search filter
// ---------------------------------------------------------------------------

function matchesQuery(query: string, haystack: string): boolean {
  const tokens = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (tokens.length === 0) return true;
  const text = haystack.toLowerCase();
  return tokens.every((token) => text.includes(token));
}

export function filterSkills<T extends SkillLike>(skills: readonly T[], query: string): T[] {
  return skills.filter((skill) =>
    matchesQuery(
      query,
      [skill.name, skill.id, skill.description, skill.path, skillSourceLabel(skill)]
        .filter(Boolean)
        .join(" "),
    ),
  );
}

export function filterPlugins<T extends PluginLike>(plugins: readonly T[], query: string): T[] {
  return plugins.filter((plugin) =>
    matchesQuery(
      query,
      [
        pluginDisplayName(plugin),
        plugin.id,
        plugin.description,
        pluginSourceLabel(plugin),
        plugin.source?.type,
        plugin.source?.target,
        plugin.source?.path,
        pluginStatus(plugin).status,
        pluginOutdated(plugin) ? "outdated update" : "",
      ]
        .filter(Boolean)
        .join(" "),
    ),
  );
}

export function filterEntries(entries: readonly string[], query: string): string[] {
  return entries.filter((entry) => matchesQuery(query, entry));
}

// ---------------------------------------------------------------------------
// Config-installed matching (which rows get a Remove button)
// ---------------------------------------------------------------------------

function stripTrailingSlash(value: string): string {
  return value.replace(/[\\/]+$/, "");
}

/** Separators normalized so `C:\a\b` and `C:/a/b` compare equal; nothing else is forgiven. */
function normalizePath(value: string): string {
  return stripTrailingSlash(value.replace(/\\/g, "/"));
}

function pathDirname(value: string): string {
  const normalized = normalizePath(value);
  const at = normalized.lastIndexOf("/");
  return at > 0 ? normalized.slice(0, at) : normalized;
}

function pathBasename(value: string): string {
  const normalized = normalizePath(value);
  return normalized.split("/").filter(Boolean).pop() ?? "";
}

/**
 * The path suffix a `~/…` or relative config entry names, or null for an
 * absolute/URL/bare-name entry. The GUI does not know the home or project
 * directory the loader resolved the entry against (`~/` → home, relative →
 * the location directory), so it matches the loaded absolute path by this
 * suffix instead of pretending the entry is absolute. A bare single name
 * (`documents`) is not a path entry — it could be an id — so it only counts
 * with an explicit `~/`, `./` or `../` prefix; a multi-segment relative
 * path (`skills/documents`) counts as written. Leading `./`/`../` segments
 * are resolution, not part of the suffix.
 */
/** Lexically collapse `.`/`..` segments (no symlink resolution). */
function resolvePathSegments(value: string): string {
  const drive = /^[a-zA-Z]:/.test(value) ? value.slice(0, 2) : "";
  const rest = drive ? value.slice(2) : value;
  const absolute = rest.startsWith("/");
  const segments: string[] = [];
  for (const segment of rest.split("/")) {
    if (!segment || segment === ".") continue;
    if (segment === "..") {
      if (segments.length > 0 && segments[segments.length - 1] !== "..") segments.pop();
      else if (!absolute) segments.push(segment);
      continue;
    }
    segments.push(segment);
  }
  return `${drive}${absolute ? "/" : ""}${segments.join("/")}`;
}

function entryPathSuffix(entry: string): string | null {
  const clean = normalizePath(entry.trim());
  if (!clean || /^[a-z][a-z0-9+.-]*:\/\//i.test(clean)) return null;
  if (/^\//.test(clean) || /^[a-zA-Z]:\//.test(clean)) return null; // absolute: exact only
  const home = clean === "~" ? "" : clean.startsWith("~/") ? clean.slice(2) : null;
  if (home !== null) return resolvePathSegments(home) || null;
  const explicitRelative = /^(?:\.\.?\/)+/.test(clean);
  const suffix = resolvePathSegments(clean.replace(/^(?:\.\.?\/)+/, ""));
  if (!suffix || suffix === "." || suffix === "..") return null;
  if (!explicitRelative && !suffix.includes("/")) return null;
  return suffix;
}

/** True when `target` is `suffix` or ends with it on a segment boundary. */
function pathEndsWithSuffix(target: string, suffix: string): boolean {
  return target === suffix || target.endsWith(`/${suffix}`);
}

/**
 * True when a config entry names precisely `target` (a loaded skill folder
 * / file, or a plugin's local path): exact for absolute entries, suffix
 * match for `~/`/relative entries (see `entryPathSuffix`).
 */
function entryNamesPath(entry: string, target: string): boolean {
  if (resolvePathSegments(normalizePath(entry)) === resolvePathSegments(target)) return true;
  const suffix = entryPathSuffix(entry);
  return suffix !== null && pathEndsWithSuffix(resolvePathSegments(target), suffix);
}

/**
 * True when `target` lives strictly below the folder `entry` names:
 * prefix for absolute entries, segment-boundary containment for the
 * `~/`/relative suffix.
 */
function entryContainsPath(entry: string, target: string): boolean {
  const clean = resolvePathSegments(normalizePath(entry));
  const resolved = resolvePathSegments(target);
  if (resolved.startsWith(`${clean}/`)) return true;
  const suffix = entryPathSuffix(entry);
  return (
    suffix !== null &&
    `/${resolved}/`.includes(`/${suffix}/`) &&
    !pathEndsWithSuffix(resolved, suffix)
  );
}

/**
 * The config entry that installed this skill, if any. A skill's folder is
 * the entry when the entry is precisely the directory holding its
 * `SKILL.md`, or the entry names the skill file itself — exactly for
 * absolute entries, by path suffix for `~/`/relative entries (the loader
 * expands those against home / the location directory, which the GUI does
 * not know). A parent/collection folder, a discovery URL, or a bare name
 * that merely equals a path segment is NOT this skill's install:
 * attributing Remove to it would delete every skill in the collection.
 */
export function configEntryForSkill(
  skill: SkillLike,
  entries: readonly string[],
): string | undefined {
  if (!skill.path) return undefined;
  const path = normalizePath(skill.path);
  const folder = pathBasename(path) === "SKILL.md" ? pathDirname(path) : undefined;
  for (const entry of entries) {
    if (entryNamesPath(entry, path) || (folder !== undefined && entryNamesPath(entry, folder))) {
      return entry;
    }
  }
  return undefined;
}

/**
 * The config entry that installed this plugin, if any: the entry is the
 * plugin's configured target (same package, version aside) or precisely
 * its local path — exactly for absolute/`file://` entries, by path suffix
 * for `~/`/relative entries. Id/display-name and bare segment matches do
 * not count, so Remove never deletes an unrelated entry.
 */
export function configEntryForPlugin(
  plugin: PluginLike,
  entries: readonly string[],
): string | undefined {
  const target = plugin.source?.target;
  const path = plugin.source?.path ? normalizePath(plugin.source.path) : undefined;
  for (const entry of entries) {
    // A leading `-` is the disabled-entry marker, not part of the name.
    const bare = entry.startsWith("-") ? entry.slice(1) : entry;
    // `file:///x` configures the local path `/x`; `file:./x` a relative one.
    const asPath = bare.replace(/^file:\/\/(localhost)?/i, "").replace(/^file:/i, "");
    if (path && entryNamesPath(asPath, path)) return entry;
    // The configured target verbatim (a relative/`~/` path target included).
    if (target && bare === target) return entry;
    if (
      target &&
      pluginTargetWithoutVersion(bare) === pluginTargetWithoutVersion(target) &&
      // A path entry that merely ends like the target is not the package.
      !/^[\\/]/.test(bare) &&
      !bare.startsWith("~/") &&
      !bare.startsWith("~\\") &&
      !/^\.\.?\//.test(bare) &&
      !bare.includes("\\")
    ) {
      return entry;
    }
  }
  return undefined;
}

/**
 * True when a skill config entry is a collection rather than one skill: a
 * discovery base URL always is (http or https — its `index.json` lists
 * many skills), a folder named `skill`/`skills` is the conventional
 * collection root even before anything under it has loaded, and any local
 * folder is once a loaded skill lives strictly below it (the scan is
 * recursive) without the folder being that skill's own directory —
 * `~/`/relative entries matched by path suffix, like Remove matching. A
 * collection's skills appear as their own rows, so the entry itself must
 * not warn "restart to load" forever, and it has no single skill id to
 * toggle by folder basename.
 */
export function isSkillCollectionEntry(
  entry: string,
  skills: readonly SkillLike[],
): boolean {
  if (/^https?:\/\//i.test(entry)) return true;
  // A loaded skill whose own folder/file this entry names: single-skill,
  // even when that folder happens to be called `skills`.
  if (skills.some((skill) => configEntryForSkill(skill, [entry]) !== undefined)) return false;
  const base = pathBasename(entry).toLowerCase();
  if (base === "skill" || base === "skills") return true;
  return skills.some((skill) => {
    if (!skill.path) return false;
    return entryContainsPath(entry, normalizePath(skill.path));
  });
}

export interface ConfigEntryToggle {
  /** Value to send to disable/enable (skill id, or plugin target/path). */
  value: string;
  disabled: boolean;
  /**
   * Plugin entry carries the `-` disabled marker: enabling must rewrite
   * the entry (the install action does that), not just drop a deny policy.
   */
  marker?: boolean;
  /**
   * A deny policy also disables it: enabling a marked plugin must both
   * rewrite the entry AND lift the policy, or it stays disabled.
   */
  policyDenied?: boolean;
}

/**
 * Enable/disable state for a config-only row (configured, not loaded).
 * Plugins toggle by their entry itself. A single-skill folder toggles by
 * the skill id the server will derive from it — the folder name (or the
 * `.md` file name) — because `skill.use` matches ids, not paths. A
 * collection (discovery URL, a `skill`/`skills` folder, or a folder
 * holding nested skills) has no single id to toggle — including before
 * anything under it has loaded — so it returns null instead of toggling
 * a phantom id named after the collection folder, and its skills toggle
 * on their own rows once loaded.
 */
export function configEntryToggle(
  kind: ExtensionKind,
  entry: string,
  policies: readonly ExtensionPolicy[],
  skills: readonly SkillLike[] = [],
): ConfigEntryToggle | null {
  if (kind === "plugin") {
    const marker = entry.startsWith("-");
    const value = marker ? entry.slice(1) : entry;
    const policyDenied = isDisabledByPolicy(
      policies,
      "plugin.use",
      pluginTargetWithoutVersion(value),
    );
    return { value, marker, policyDenied, disabled: marker || policyDenied };
  }
  if (isSkillCollectionEntry(entry, skills)) return null;
  const base = pathBasename(entry);
  const value =
    base === "SKILL.md"
      ? pathBasename(pathDirname(entry))
      : base.replace(/\.md$/i, "");
  if (!value) return null;
  const policyDenied = isDisabledByPolicy(policies, "skill.use", value);
  return { value, policyDenied, disabled: policyDenied };
}

// ---------------------------------------------------------------------------
// Install input validation (client mirror; the server re-validates)
// ---------------------------------------------------------------------------

/** Backend cap on a config value (`MAX_VALUE_CHARS`), in characters. */
export const EXTENSION_VALUE_MAX_CHARS = 1024;

/**
 * The backend's own value rules, mirrored: non-empty, at most 1024
 * characters, no control characters, and no leading `-` (the
 * disabled-entry marker, not a name). Everything else printable is
 * allowed — the value only ever lands as a JSON string, never in a shell —
 * so paths with spaces or backslashes and URLs with `?query`/`#fragment`
 * are legitimate. There is deliberately no charset ban beyond this.
 */
function extensionValueProblem(input: string, emptyMessage: string): string | null {
  if (!input) return emptyMessage;
  if ([...input].length > EXTENSION_VALUE_MAX_CHARS) {
    return `At most ${EXTENSION_VALUE_MAX_CHARS} characters here.`;
  }
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f-\u009f]/.test(input)) {
    return "No control characters or newlines here.";
  }
  if (input.startsWith("-")) {
    return "A leading “-” is the disabled-entry marker, not a name.";
  }
  return null;
}

function isAbsoluteLocalPath(value: string): boolean {
  return (
    value.startsWith("/") ||
    value.startsWith("~/") ||
    value.startsWith("~\\") ||
    /^[a-zA-Z]:[\\/]/.test(value) ||
    value.startsWith("\\\\")
  );
}

/**
 * Skills install from a local folder or an http(s) discovery base URL —
 * nothing else. The folder may be absolute, `~/…`, or relative (`./…`,
 * `../…`, `skills/my-skill` — resolved against the location directory,
 * like the loader), and may contain spaces/backslashes. The URL is a
 * base: rally fetches `{url}/index.json` and downloads the skills it
 * lists; it is not a SKILL.md URL, and a `?query`/`#fragment` is allowed.
 */
export function validateSkillInstallInput(value: string): string | null {
  const input = value.trim();
  const problem = extensionValueProblem(
    input,
    "Enter a skill folder path or an http(s) discovery base URL.",
  );
  if (problem) return problem;
  if (/^https?:\/\//i.test(input)) {
    if (/\s/.test(input)) return "A discovery URL cannot contain spaces — check the address.";
    try {
      const url = new URL(input);
      return url.hostname ? null : "That discovery URL has no host.";
    } catch {
      return "That discovery URL does not parse.";
    }
  }
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(input) || /^file:/i.test(input)) {
    return "Only http(s) discovery base URLs are accepted for skills — for a local folder, enter its path.";
  }
  // Any other value is a folder path: absolute, `~/…`, Windows, or
  // relative. Spaces, backslashes, `?`/`#` and parentheses are all fine
  // in a folder name.
  return null;
}

/**
 * npm package spec: `name` or `@scope/name`, optionally `@version` where
 * the version may be a semver range (`^1.2.3`, `~1`, `>=1.2.3`, `1.x`,
 * `*`), a dist-tag (`latest`), or a prerelease/build version. No spaces
 * or slashes in the version — a spaced value is a path, not a package.
 */
const NPM_PACKAGE =
  /^(?:@[a-z0-9][a-z0-9._-]*\/)?[a-z0-9][a-z0-9._-]*(?:@[~^<>=*a-z0-9][a-z0-9._+|~^<>=*-]*)?$/i;

/** True for a local plugin path (absolute, `~/…`, Windows, or relative). */
function isLocalPluginPath(input: string): boolean {
  return (
    isAbsoluteLocalPath(input) ||
    input.startsWith("./") ||
    input.startsWith("../") ||
    input.startsWith(".\\") ||
    input.startsWith("..\\") ||
    input.startsWith("file:") ||
    // A separator makes it a relative path (`plugins/my plugin`); a bare
    // name is an npm package, and a scoped package starts with `@`.
    ((input.includes("/") || input.includes("\\")) && !input.startsWith("@"))
  );
}

/**
 * Plugins install from an npm package spec or a local path. Local paths
 * may contain spaces, backslashes and `?`/`#`; package names may not
 * contain spaces.
 */
export function validatePluginInstallInput(value: string): string | null {
  const input = value.trim();
  const problem = extensionValueProblem(
    input,
    "Enter an npm package name or a local plugin path.",
  );
  if (problem) return problem;
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(input) && !/^file:\/\//i.test(input)) {
    return "Plugins install from an npm package or a local path, not a URL.";
  }
  if (isLocalPluginPath(input)) return null;
  if (NPM_PACKAGE.test(input)) return null;
  return "Enter an npm package (name, @scope/name, optionally @version or @^range) or a local path.";
}

// ---------------------------------------------------------------------------
// Skill install preview
// ---------------------------------------------------------------------------

/** Preview text cap; anything past it is cut and the cut is disclosed. */
export const PREVIEW_MAX_CHARS = 512 * 1024;

export function truncatePreview(
  text: string,
  max: number = PREVIEW_MAX_CHARS,
): { text: string; truncated: boolean } {
  return text.length > max
    ? { text: text.slice(0, max), truncated: true }
    : { text, truncated: false };
}

/**
 * The value actually saved for a skill install. A discovery URL is a
 * base — the loader fetches `{base}/index.json` — so an input already
 * ending in `/index.json` (or a trailing slash) is normalized to the
 * base, exactly as preview derives it; otherwise installing the previewed
 * `…/index.json` address would save a base that fetches
 * `…/index.json/index.json`. A `?query`/`#fragment` is kept, after the
 * stripped suffix. Local folder paths are saved as entered (trimmed).
 */
export function normalizeSkillInstallValue(value: string): string {
  const input = value.trim();
  if (!/^https?:\/\//i.test(input)) return input;
  const match = /^(https?:\/\/[^?#]*?)([?#].*)?$/i.exec(input);
  if (!match) return input;
  const base = match[1]!
    .replace(/\/+$/, "")
    .replace(/\/index\.json$/i, "")
    .replace(/\/+$/, "");
  return `${base}${match[2] ?? ""}`;
}

/**
 * The index a discovery base URL is previewed from: `{base}/index.json`,
 * with the same `index.json`-suffix normalization install applies, and
 * any query/fragment kept after the index path.
 */
export function skillDiscoveryIndexUrl(value: string): string {
  const base = normalizeSkillInstallValue(value);
  const match = /^(https?:\/\/[^?#]*?)([?#].*)?$/i.exec(base);
  if (!match) return `${base.replace(/\/+$/, "")}/index.json`;
  return `${match[1]}/index.json${match[2] ?? ""}`;
}

export interface SkillIndexPreview {
  /** Markdown listing of the skills the index declares. */
  text: string;
  count: number;
  truncated: boolean;
}

const INDEX_PREVIEW_MAX_SKILLS = 100;
const INDEX_PREVIEW_MAX_FILES = 50;

/**
 * Render a discovery `index.json` (`{skills:[{name, version?, files[]}]}`)
 * as a listing for review. This shows what the source declares — names,
 * versions, files — not the SKILL.md contents themselves. Returns null
 * when the payload is not an index at all.
 */
export function formatSkillIndexPreview(value: unknown): SkillIndexPreview | null {
  const record = asRecord(value);
  if (!record || !Array.isArray(record.skills)) return null;
  const skills = record.skills
    .map((entry) => asRecord(entry))
    .filter((entry): entry is Record<string, unknown> => entry !== null)
    .filter((entry) => typeof entry.name === "string" && entry.name.length > 0);
  let truncated = skills.length > INDEX_PREVIEW_MAX_SKILLS;
  const lines: string[] = [];
  for (const skill of skills.slice(0, INDEX_PREVIEW_MAX_SKILLS)) {
    const version = typeof skill.version === "string" ? ` (${skill.version})` : "";
    lines.push(`- **${String(skill.name)}**${version}`);
    const files = Array.isArray(skill.files)
      ? skill.files.filter((file): file is string => typeof file === "string")
      : [];
    if (files.length > INDEX_PREVIEW_MAX_FILES) truncated = true;
    for (const file of files.slice(0, INDEX_PREVIEW_MAX_FILES)) {
      lines.push(`  - \`${file}\``);
    }
    if (files.length > INDEX_PREVIEW_MAX_FILES) {
      lines.push(`  - …and ${files.length - INDEX_PREVIEW_MAX_FILES} more files`);
    }
  }
  if (skills.length > INDEX_PREVIEW_MAX_SKILLS) {
    lines.push(`- …and ${skills.length - INDEX_PREVIEW_MAX_SKILLS} more skills`);
  }
  return {
    text: lines.length > 0 ? lines.join("\n") : "_The index lists no skills._",
    count: skills.length,
    truncated,
  };
}

// ---------------------------------------------------------------------------
// Slash commands (local GUI commands + server `GET /api/command`)
// ---------------------------------------------------------------------------

export interface SlashCommandLike {
  name: string;
  hint: string;
  /** True for server commands: accepting inserts `/name `; sending executes it on the session. */
  server?: boolean;
}

/**
 * Local commands first and always winning a name clash (the GUI owns
 * `/skills`, `/plugins`, `/settings`, …); server commands fill in the rest.
 */
export function mergeSlashCommands<T extends SlashCommandLike>(
  local: readonly T[],
  server: readonly { name: string; description?: string }[],
): Array<T | SlashCommandLike> {
  const seen = new Set(local.map((command) => command.name.toLowerCase()));
  const merged: Array<T | SlashCommandLike> = [...local];
  for (const command of server) {
    const name = command.name.replace(/^\//, "").trim();
    if (!name || seen.has(name.toLowerCase())) continue;
    seen.add(name.toLowerCase());
    merged.push({
      name,
      hint: command.description?.trim() || "Server command",
      server: true,
    });
  }
  return merged;
}

export interface ServerCommandInvocation {
  name: string;
  /** Arguments after the command name (may be empty). */
  text: string;
}

/**
 * A draft that invokes a known server command: `/name arguments…` at the
 * very start, where `name` is a server command the GUI has seen (local GUI
 * commands never reach here — they win the name clash in the merge, and
 * the caller only passes server names). Anything else is a plain prompt,
 * including a `/word` the server never advertised.
 */
export function parseServerCommand(
  draft: string,
  serverNames: ReadonlySet<string>,
): ServerCommandInvocation | null {
  const match = /^\/([^\s/]+)(?:\s+([\s\S]*))?$/.exec(draft.trim());
  if (!match) return null;
  const name = match[1]!;
  if (!serverNames.has(name)) return null;
  return { name, text: (match[2] ?? "").trim() };
}
