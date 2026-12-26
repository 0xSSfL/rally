//! Per-key fold helpers over the entry list (spec 01 §6.6). Entries are folded from lowest to
//! highest priority; each function reproduces the corresponding domain plugin's rule.

use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use rally_schema::types::PermissionRule;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::schema::{
    Agent, AgentInstructions, AgentMode, Capabilities, Compatibility, Cost, CostCache, Experimental, FormatterEntry, Info,
    McpServer, McpTimeout, ModelSelection, Provider, ProviderModel, Reference, Ruleset, ToolOutput, Variant, Warming,
    WebSearch,
};
use crate::schema::Entry;

fn documents(entries: &[Entry]) -> impl Iterator<Item = (&Option<PathBuf>, &Info)> {
    entries.iter().filter_map(|e| match e {
        Entry::Document { path, info, .. } => Some((path, info)),
        Entry::Directory { .. } => None,
    })
}

/// `Config.latest(entries, key)`: the value of the last document defining it.
pub fn latest<'a, T>(entries: &'a [Entry], get: impl Fn(&'a Info) -> Option<&'a T>) -> Option<&'a T> {
    entries.iter().rev().filter_map(Entry::info).find_map(get)
}

/// `shell`: latest defined; empty strings are ignored by the consumer.
pub fn shell(entries: &[Entry]) -> Option<&str> {
    latest(entries, |i| i.shell.as_ref()).map(String::as_str).filter(|s| !s.is_empty())
}

/// `model`: latest defined (whole selection).
pub fn model(entries: &[Entry]) -> Option<&ModelSelection> {
    latest(entries, |i| i.model.as_ref())
}

/// `default_agent`: latest defined (pass JSON + Markdown agent documents).
pub fn default_agent(entries: &[Entry]) -> Option<&str> {
    latest(entries, |i| i.default_agent.as_ref()).map(String::as_str)
}

/// `snapshots`: latest defined.
pub fn snapshots(entries: &[Entry]) -> Option<bool> {
    latest(entries, |i| i.snapshots.as_ref()).copied()
}

/// Tool output defaults (`core/src/tool-output.ts`).
pub const TOOL_OUTPUT_MAX_LINES: u64 = 2000;
pub const TOOL_OUTPUT_MAX_BYTES: u64 = 51200;

/// `tool_output`: latest defined object (not field-merged).
pub fn tool_output(entries: &[Entry]) -> Option<&ToolOutput> {
    latest(entries, |i| i.tool_output.as_ref())
}

/// Web search default selection: `None` = unchanged, `Some(None)` = disabled, `Some(Some(id))`.
pub fn websearch(entries: &[Entry]) -> Option<Option<&str>> {
    latest(entries, |i| i.websearch.as_ref()).map(|w| match w {
        WebSearch::Disabled => None,
        WebSearch::Provider(p) => Some(p.as_str()),
    })
}

/// Research execution policy: the latest document defining `research` (whole object, like
/// `tool_output`). `None` keeps today's unbounded behavior.
pub fn research(entries: &[Entry]) -> Option<&crate::schema::Research> {
    latest(entries, |i| i.research.as_ref())
}

/// Warming defaults (`core/src/plugin/warming.ts`).
pub const WARMING_PROMPT: &str =
    "This is a keep-alive request. Do not perform any work or use tools. Reply with exactly: OK";

/// `Config.latest(entries, "warming")`: the latest defined top-level `warming`. The warming plugin
/// (`rally_core::warming`) merges it with the request model's `cache.warming` and resolves `"auto"` from its `cache.ttl`.
pub fn warming(entries: &[Entry]) -> Option<&Warming> {
    latest(entries, |i| i.warming.as_ref())
}

/// `features`: latest document that has `features` (whole object). Prefer the per-key
/// readers below; whole-object reads let a later document shadow earlier keys.
pub fn features(entries: &[Entry]) -> Option<&Experimental> {
    latest(entries, |i| i.features.as_ref())
}

/// `experimental` (legacy alias of `features`): latest document that has it (whole object).
pub fn experimental(entries: &[Entry]) -> Option<&Experimental> {
    latest(entries, |i| i.experimental.as_ref())
}

/// One field of the `features`/`experimental` sections, folded per key: the latest
/// document that sets it under `features` wins; only when no document sets it there
/// does the latest `experimental` value count. A document that sets other keys never
/// shadows this one, so a global opt-out survives a project document.
fn section_value<'a, T>(entries: &'a [Entry], get: impl Fn(&'a Experimental) -> Option<&'a T>) -> Option<&'a T> {
    latest(entries, |i| i.features.as_ref().and_then(&get))
        .or_else(|| latest(entries, |i| i.experimental.as_ref().and_then(&get)))
}

/// A registry flag's configured value (`features.<key>`, legacy `experimental.<key>`
/// below it), or `None` when no document sets it and the default applies.
pub fn flag_value(entries: &[Entry], key: &str) -> Option<bool> {
    // `flag(key)` returns a copy, so read the sections directly instead of borrowing.
    let from = |section: fn(&Info) -> Option<&Experimental>| {
        entries.iter().rev().filter_map(Entry::info).find_map(|i| section(i).and_then(|e| e.flag(key)))
    };
    from(|i| i.features.as_ref()).or_else(|| from(|i| i.experimental.as_ref()))
}

/// `features.part_rows` (legacy `experimental.part_rows`) as configured, if set.
pub fn part_rows_value(entries: &[Entry]) -> Option<bool> {
    section_value(entries, |e| e.part_rows.as_ref()).copied()
}

/// Per-part session rows: on by default, `features.part_rows: false` opts out.
pub fn part_rows(entries: &[Entry]) -> bool {
    part_rows_value(entries).unwrap_or(true)
}

/// `features.image_generate` (legacy `experimental.image_generate`), read per field.
/// `None` means the tool is on with no preferred model.
pub fn image_generate(entries: &[Entry]) -> Option<&crate::schema::ImageGenerate> {
    section_value(entries, |e| e.image_generate.as_ref())
}

/// `features.worktree_parent` (legacy `experimental.worktree_parent`), per field.
pub fn worktree_parent(entries: &[Entry]) -> Option<&str> {
    section_value(entries, |e| e.worktree_parent.as_ref()).map(String::as_str)
}

/// `features.subagent_depth ?? 1` (legacy `experimental.subagent_depth` below it).
pub fn subagent_depth(entries: &[Entry]) -> u64 {
    section_value(entries, |e| e.subagent_depth.as_ref()).copied().unwrap_or(1)
}

/// `features.subagent_max_active`: the caller's live-tree ceiling. `None` when no
/// document sets it, which means no ceiling at all; an explicit number is the cap.
pub fn subagent_max_active(entries: &[Entry]) -> Option<u64> {
    section_value(entries, |e| e.subagent_max_active.as_ref()).copied()
}

/// Resource-aware concurrent-subagent ceiling (Claude Code 2.1.349: default 20 -> 64, or 32 with
/// <=4 GiB RAM). Opt-in for Rally: config `features.subagent_max_active` wins; else
/// `RALLY_MAX_CONCURRENT_SUBAGENTS=<n>` sets an explicit cap and `=auto` picks 64/32 by total RAM;
/// unset/invalid/`0`/`off` keeps the historical unbounded behaviour. Pure core for tests.
pub fn subagent_concurrency_cap(configured: Option<u64>, env: Option<&str>, total_ram_bytes: Option<u64>) -> Option<u64> {
    if let Some(cap) = configured {
        return Some(cap);
    }
    match env.map(str::trim) {
        Some("auto") => Some(match total_ram_bytes {
            Some(ram) if ram <= 4 * 1024 * 1024 * 1024 => 32,
            _ => 64,
        }),
        Some(value) => value.parse::<u64>().ok().filter(|cap| *cap > 0),
        None => None,
    }
}

/// [`subagent_concurrency_cap`] with the process env and `/proc/meminfo` total RAM (Linux).
pub fn subagent_max_active_resolved(entries: &[Entry]) -> Option<u64> {
    let env = std::env::var("RALLY_MAX_CONCURRENT_SUBAGENTS").ok();
    let ram = std::fs::read_to_string("/proc/meminfo").ok().and_then(|text| {
        text.lines().find_map(|line| {
            line.strip_prefix("MemTotal:")?.split_whitespace().next()?.parse::<u64>().ok().map(|kb| kb * 1024)
        })
    });
    subagent_concurrency_cap(subagent_max_active(entries), env.as_deref(), ram)
}

/// `features.subagent_claim_enforce`: safety exception, off by default (a hard write
/// failure mid-rewrite is worse than a warning); read per field, `false` when unset.
pub fn subagent_claim_enforce(entries: &[Entry]) -> bool {
    section_value(entries, |e| e.subagent_claim_enforce.as_ref()).copied().unwrap_or(false)
}

/// `features.subagent_claim_ttl_ms`: read per field like [`subagent_claim_enforce`].
/// `None` when no document sets it; the claim tool applies its 600000 ms default.
pub fn subagent_claim_ttl_ms(entries: &[Entry]) -> Option<u64> {
    section_value(entries, |e| e.subagent_claim_ttl_ms.as_ref()).copied()
}

/// `features.subagent_triage`: when true, a team spawn on a trivially small task is
/// refused. Read per field; `true` when no document sets it.
pub fn subagent_triage(entries: &[Entry]) -> bool {
    section_value(entries, |e| e.subagent_triage.as_ref()).copied().unwrap_or(true)
}

/// `features.subagent_models`: the hard bound on the models a `subagent` may be spawned
/// on, read per field. `None` when no document sets it; an empty list means any model.
pub fn subagent_models(entries: &[Entry]) -> Option<&[String]> {
    section_value(entries, |e| e.subagent_models.as_ref()).map(Vec::as_slice)
}

/// `features.subagent_ladders`: the explicit per-parent ladder override, model lists
/// keyed by the parent's `"providerID/modelID"`, read per field. `None` when unset.
pub fn subagent_ladders(entries: &[Entry]) -> Option<&std::collections::BTreeMap<String, Vec<String>>> {
    section_value(entries, |e| e.subagent_ladders.as_ref())
}

/// What the turn-config responder needs from `fleet`: whether to accept a driver's credential and
/// which devices may send one. Read per field from the latest documents, so a later config that
/// only names `trusted_devices` does not silently turn acceptance back off.
///
/// `(accept, trusted)` with `accept` false when no document says otherwise: a machine has to opt in
/// before it will take a secret from a peer, and silence is not an opt-in.
///
/// `trusted` is `None` when no document names a list — the account's relay group is then the trust
/// boundary, which is what the fleet rail already assumes. An *explicit* empty list is `Some([])`
/// and trusts nobody: someone who wrote `"trusted_devices": []` meant that, and reading it as
/// "everyone" would invert a deliberate restriction.
pub fn fleet(entries: &[Entry]) -> (bool, Option<Vec<String>>) {
    let accept = latest(entries, |i| i.fleet.as_ref().and_then(|f| f.accept_turn_config.as_ref())).copied().unwrap_or(false);
    let trusted = latest(entries, |i| i.fleet.as_ref().and_then(|f| f.trusted_devices.as_ref())).cloned();
    (accept, trusted)
}

/// Compaction settings overlaid field-wise (defaults: auto true, background true, keep 15000, buffer unset).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CompactionSettings {
    pub auto: Option<bool>,
    pub background: Option<bool>,
    pub buffer: Option<crate::schema::CompactionBuffer>,
    pub keep: Option<u64>,
}

pub fn compaction(entries: &[Entry]) -> CompactionSettings {
    let mut out = CompactionSettings::default();
    for (_, info) in documents(entries) {
        let Some(c) = &info.compaction else { continue };
        if c.auto.is_some() {
            out.auto = c.auto;
        }
        if c.background.is_some() {
            out.background = c.background;
        }
        if c.buffer.is_some() {
            out.buffer = c.buffer.clone();
        }
        if let Some(t) = c.keep.as_ref().and_then(|k| k.tokens) {
            out.keep = Some(t);
        }
    }
    out
}

/// Image settings overlaid field-wise (defaults `true`, `2000`, `2000`, `5242880`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImageSettings {
    pub auto_resize: bool,
    pub max_width: u64,
    pub max_height: u64,
    pub max_base64_bytes: u64,
}

impl Default for ImageSettings {
    fn default() -> Self {
        ImageSettings { auto_resize: true, max_width: 2000, max_height: 2000, max_base64_bytes: 5_242_880 }
    }
}

pub fn media_image(entries: &[Entry]) -> ImageSettings {
    let mut out = ImageSettings::default();
    for (_, info) in documents(entries) {
        let Some(c) = info.media.as_ref().and_then(|m| m.image.as_ref()) else { continue };
        if let Some(v) = c.auto_resize {
            out.auto_resize = v;
        }
        if let Some(v) = c.max_width {
            out.max_width = v;
        }
        if let Some(v) = c.max_height {
            out.max_height = v;
        }
        if let Some(v) = c.max_base64_bytes {
            out.max_base64_bytes = v;
        }
    }
    out
}

/// `worktree.directory` of the last defining document, resolved: `~/` → home, else resolved
/// against the project's canonical checkout.
pub fn worktree_directory(entries: &[Entry], home: &Path, project_canonical: &Path) -> Option<PathBuf> {
    let mut out = None;
    for (_, info) in documents(entries) {
        let Some(w) = &info.worktree else { continue };
        out = Some(match w.directory.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => crate::discovery::lexical(&project_canonical.join(&w.directory)),
        });
    }
    out
}

/// `watcher.ignore`: concatenated across documents.
pub fn watcher_ignore(entries: &[Entry]) -> Vec<String> {
    documents(entries).flat_map(|(_, i)| i.watcher.iter().flat_map(|w| w.ignore.iter().flatten().cloned())).collect()
}

/// Folded formatter configuration.
#[derive(Debug, Clone, PartialEq)]
pub enum FormatterConfig {
    Enabled(bool),
    Entries(IndexMap<String, FormatterEntry>),
}

/// `formatter`: a boolean resets everything before it; an object merges per formatter name
/// (`{...prev, ...item, environment: {...prev.environment, ...item.environment}}`).
pub fn formatter(entries: &[Entry]) -> Option<FormatterConfig> {
    let mut result: Option<FormatterConfig> = None;
    for (_, info) in documents(entries) {
        match &info.formatter {
            None => {}
            Some(crate::schema::Formatter::Enabled(b)) => result = Some(FormatterConfig::Enabled(*b)),
            Some(crate::schema::Formatter::Entries(items)) => {
                let mut merged = match result.take() {
                    Some(FormatterConfig::Entries(m)) => m,
                    _ => IndexMap::new(),
                };
                for (name, item) in items {
                    let prev = merged.get(name).cloned().unwrap_or_default();
                    let mut environment = prev.environment.clone().unwrap_or_default();
                    environment.extend(item.environment.clone().unwrap_or_default());
                    merged.insert(
                        name.clone(),
                        FormatterEntry {
                            disabled: item.disabled.or(prev.disabled),
                            command: item.command.clone().or(prev.command),
                            environment: Some(environment),
                            extensions: item.extensions.clone().or(prev.extensions),
                        },
                    );
                }
                result = Some(FormatterConfig::Entries(merged));
            }
        }
    }
    result
}

/// `mcp.timeout`: `Object.assign` of all documents' timeouts in order.
pub fn mcp_timeout(entries: &[Entry]) -> McpTimeout {
    let mut out = McpTimeout::default();
    for (_, info) in documents(entries) {
        if let Some(t) = info.mcp.as_ref().and_then(|m| m.timeout.as_ref()) {
            out.assign(t);
        }
    }
    out
}

/// MCP client timeout defaults (ms).
pub const MCP_DEFAULT_STARTUP_MS: u64 = 30_000;
pub const MCP_DEFAULT_CATALOG_MS: u64 = 30_000;
pub const MCP_DEFAULT_EXECUTION_MS: u64 = 43_200_000;

/// `mcp.servers`: per name the last document's server replaces the whole entry; final timeout =
/// `{...globalTimeout, ...server.timeout}`. (Servers already registered by other plugins must not
/// be overwritten by the consumer.)
pub fn mcp_servers(entries: &[Entry]) -> IndexMap<String, McpServer> {
    let timeout = mcp_timeout(entries);
    let mut servers: IndexMap<String, McpServer> = IndexMap::new();
    for (_, info) in documents(entries) {
        for (name, server) in info.mcp.iter().flat_map(|m| m.servers.iter().flatten()) {
            servers.insert(name.clone(), server.clone());
        }
    }
    for server in servers.values_mut() {
        let mut merged = timeout.clone();
        if let Some(own) = server.timeout() {
            merged.assign(own);
        }
        server.set_timeout(Some(merged));
    }
    servers
}

// ---------------------------------------------------------------------------------------------
// Agents and permissions
// ---------------------------------------------------------------------------------------------

/// Actions whose resources are filesystem paths and get `~`/`$HOME` expansion.
pub const PATH_ACTIONS: [&str; 3] = ["external_directory", "read", "edit"];

/// `path.posix.normalize`: `.` and `..` segments and repeated slashes resolved; a trailing slash is kept.
fn posix_normalize(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|p| *p != "..") => {
                parts.pop();
            }
            ".." if absolute => {}
            part => parts.push(part),
        }
    }
    let mut out = format!("{}{}", if absolute { "/" } else { "" }, parts.join("/"));
    if out.is_empty() {
        out.push('.');
    }
    if path.ends_with('/') && !out.ends_with('/') {
        out.push('/');
    }
    out
}

/// `expandHome`: `~`, `$HOME`, `~/…`, `$HOME/…`, `$HOME\…`.
pub fn expand_home(resource: &str, home: &Path) -> String {
    if resource == "~" || resource == "$HOME" {
        return home.to_string_lossy().to_string();
    }
    let relative = resource
        .strip_prefix("~/")
        .or_else(|| resource.strip_prefix("$HOME/"))
        .or_else(|| resource.strip_prefix("$HOME\\"));
    match relative {
        Some(rel) => {
            let home_str = home.to_string_lossy();
            if home_str.starts_with('/') {
                // `path.posix.join`, on every platform.
                posix_normalize(&format!("{home_str}/{rel}"))
            } else {
                // path.win32.join
                let joined = format!("{}\\{}", home_str.trim_end_matches(['\\', '/']), rel.replace('/', "\\"));
                joined
            }
        }
        None => resource.to_string(),
    }
}

/// Expand path-like permission resources.
pub fn expand_permissions(rules: &[PermissionRule], home: &Path) -> Ruleset {
    rules
        .iter()
        .map(|r| {
            if PATH_ACTIONS.contains(&r.action.as_str()) {
                PermissionRule { resource: expand_home(&r.resource, home), ..r.clone() }
            } else {
                r.clone()
            }
        })
        .collect()
}

/// Top-level `permissions` concatenated across documents and expanded.
pub fn permissions(entries: &[Entry], home: &Path) -> Ruleset {
    let rules: Vec<PermissionRule> =
        documents(entries).flat_map(|(_, i)| i.permissions.iter().flatten().cloned()).collect();
    expand_permissions(&rules, home)
}

/// Mutable agent state edited by the agent fold (mirrors core's `Agent.Info` fields).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AgentState {
    pub model: Option<ModelSelection>,
    pub headers: IndexMap<String, String>,
    pub body: IndexMap<String, Value>,
    pub system: Option<String>,
    /// Added to the prompt while this agent is selected (string or `{selected, unselected}`).
    pub instructions: Option<AgentInstructions>,
    pub description: Option<String>,
    pub mode: Option<AgentMode>,
    pub hidden: Option<bool>,
    pub color: Option<String>,
    pub steps: Option<u64>,
    pub permissions: Ruleset,
}

impl AgentState {
    /// Overlay one configured agent item (fields replace; request headers/body `Object.assign`;
    /// permissions appended after expansion).
    pub fn apply(&mut self, item: &Agent, home: &Path) {
        if let Some(m) = &item.model {
            self.model = Some(m.clone());
        }
        if let Some(r) = &item.request {
            self.headers.extend(r.headers.clone().unwrap_or_default());
            self.body.extend(r.body.clone().unwrap_or_default());
        }
        if item.system.is_some() {
            self.system = item.system.clone();
        }
        if item.instructions.is_some() {
            self.instructions = item.instructions.clone();
        }
        if item.description.is_some() {
            self.description = item.description.clone();
        }
        if item.mode.is_some() {
            self.mode = item.mode;
        }
        if item.hidden.is_some() {
            self.hidden = item.hidden;
        }
        if item.color.is_some() {
            self.color = item.color.clone();
        }
        if item.steps.is_some() {
            self.steps = item.steps;
        }
        if let Some(p) = &item.permissions {
            self.permissions.extend(expand_permissions(p, home));
        }
    }
}

/// Result of the agent fold.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentFold {
    pub default_agent: Option<String>,
    pub agents: IndexMap<String, AgentState>,
}

/// The agent plugin transform: `existing` are agents registered before config (built-ins).
/// Every existing agent gets the top-level permissions appended; then each document's agents are
/// applied in order (`disabled: true` removes; new agents start with the top-level permissions).
/// Pass [`crate::sources::agent_documents`] to include Markdown agents.
pub fn agents(documents_: &[Entry], home: &Path, existing: IndexMap<String, AgentState>) -> AgentFold {
    let global = permissions(documents_, home);
    let mut agents = existing;
    for agent in agents.values_mut() {
        agent.permissions.extend(global.iter().cloned());
    }
    for (_, info) in documents(documents_) {
        for (id, item) in info.agents.iter().flatten() {
            if item.disabled == Some(true) {
                agents.shift_remove(id);
                continue;
            }
            let agent = agents.entry(id.clone()).or_insert_with(|| AgentState {
                permissions: global.clone(),
                ..Default::default()
            });
            agent.apply(item, home);
        }
    }
    AgentFold { default_agent: default_agent(documents_).map(str::to_string), agents }
}

// ---------------------------------------------------------------------------------------------
// References
// ---------------------------------------------------------------------------------------------

/// A resolved reference source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ReferenceSource {
    Local {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hidden: Option<bool>,
    },
    Git {
        repository: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hidden: Option<bool>,
    },
}

/// Alias must be non-empty and not contain `/`, whitespace, backtick or comma.
pub fn valid_alias(name: &str) -> bool {
    !name.is_empty() && !name.chars().any(|c| c == '/' || c == '`' || c == ',' || c.is_whitespace())
}

/// `references`: per name last replaces; insertion order = first appearance. Local paths: `~/` →
/// home; relative → the declaring document's directory (or the location directory).
pub fn references(entries: &[Entry], home: &Path, location: &Path) -> IndexMap<String, ReferenceSource> {
    let mut out = IndexMap::new();
    for (path, info) in documents(entries) {
        let directory = path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf).unwrap_or(location.to_path_buf());
        for (name, entry) in info.references.iter().flatten() {
            if !valid_alias(name) {
                continue;
            }
            let local_path = |value: &str| match value.strip_prefix("~/") {
                Some(rest) => home.join(rest),
                None if Path::new(value).has_root() => PathBuf::from(value),
                None => crate::discovery::lexical(&directory.join(value)),
            };
            let source = match entry {
                Reference::Text(s) if s.starts_with('.') || s.starts_with('/') || s.starts_with('~') => {
                    ReferenceSource::Local { path: local_path(s), description: None, hidden: None }
                }
                Reference::Text(s) => {
                    ReferenceSource::Git { repository: s.clone(), branch: None, description: None, hidden: None }
                }
                Reference::Local(l) => ReferenceSource::Local {
                    path: local_path(&l.path),
                    description: l.description.clone(),
                    hidden: l.hidden,
                },
                Reference::Git(g) => ReferenceSource::Git {
                    repository: g.repository.clone(),
                    branch: g.branch.clone(),
                    description: g.description.clone(),
                    hidden: g.hidden,
                },
            };
            out.insert(name.clone(), source);
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Providers
// ---------------------------------------------------------------------------------------------

/// `configuredProviders`: every `(id, provider)` from all documents in order.
pub fn configured_providers(entries: &[Entry]) -> Vec<(&String, &Provider)> {
    documents(entries).flat_map(|(_, i)| i.providers.iter().flatten()).collect()
}

/// `Provider.mergeOverlay`: records recurse, other values replace.
pub fn merge_overlay(base: Option<&Map<String, Value>>, overlay: Option<&Map<String, Value>>) -> Option<Map<String, Value>> {
    match (base, overlay) {
        (None, o) => o.cloned(),
        (Some(b), None) => Some(b.clone()),
        (Some(b), Some(o)) => {
            let mut out = b.clone();
            for (key, right) in o {
                let merged = match (b.get(key), right) {
                    (Some(Value::Object(l)), Value::Object(r)) => {
                        Value::Object(merge_overlay(Some(l), Some(r)).unwrap_or_default())
                    }
                    _ => right.clone(),
                };
                out.insert(key.clone(), merged);
            }
            Some(out)
        }
    }
}

/// `Provider.mergeHeaders`: case-insensitive; the last spelling and value win, position of the
/// first occurrence is kept.
pub fn merge_headers(
    base: Option<&IndexMap<String, String>>,
    overlay: Option<&IndexMap<String, String>>,
) -> Option<IndexMap<String, String>> {
    match (base, overlay) {
        (None, o) => o.cloned(),
        (Some(b), None) => Some(b.clone()),
        (Some(b), Some(o)) => {
            let mut map: IndexMap<String, (String, String)> = IndexMap::new();
            for (k, v) in b.iter().chain(o.iter()) {
                map.insert(k.to_lowercase(), (k.clone(), v.clone()));
            }
            Some(map.into_values().collect())
        }
    }
}

/// Full capabilities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedCapabilities {
    pub tools: bool,
    pub input: Vec<String>,
    pub output: Vec<String>,
}

impl Default for ResolvedCapabilities {
    fn default() -> Self {
        ResolvedCapabilities { tools: true, input: vec!["text".into(), "image".into()], output: vec!["text".into()] }
    }
}

/// `Model.mergeCapabilities(config, base)`.
pub fn merge_capabilities(config: &Capabilities, base: Option<&ResolvedCapabilities>) -> ResolvedCapabilities {
    let fallback = base.cloned().unwrap_or_default();
    ResolvedCapabilities {
        tools: config.tools.unwrap_or(fallback.tools),
        input: config.input.clone().unwrap_or(fallback.input),
        output: config.output.clone().unwrap_or(fallback.output),
    }
}

/// Configured cost normalized to an array with cache defaults `0`.
pub fn normalize_cost(cost: &crate::schema::CostSetting) -> Vec<Cost> {
    cost.as_slice()
        .iter()
        .map(|c| Cost {
            tier: c.tier.clone(),
            input: c.input.clone(),
            output: c.output.clone(),
            cache: Some(CostCache {
                read: Some(c.cache.as_ref().and_then(|x| x.read.clone()).unwrap_or((-1).into())),
                write: Some(c.cache.as_ref().and_then(|x| x.write.clone()).unwrap_or((-1).into())),
            }),
        })
        .collect()
}

fn settings_map<T: Serialize>(v: &Option<T>) -> Option<Map<String, Value>> {
    v.as_ref().and_then(|s| serde_json::to_value(s).ok()).and_then(|v| v.as_object().cloned())
}

fn json_map(v: &Option<IndexMap<String, Value>>) -> Option<Map<String, Value>> {
    v.as_ref().map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
}

/// Composite overlay of all documents' provider entries per id (field rules of
/// `config/plugin/provider.ts`, without catalog inheritance which needs the registry):
/// scalars replace, `settings`/`body` deep-merge, `headers` merge case-insensitively, models
/// overlay per field (compatibility shallow, capabilities field-wise, variants by id, cost/limit
/// as configured).
pub fn providers(entries: &[Entry]) -> IndexMap<String, Provider> {
    let mut out: IndexMap<String, Provider> = IndexMap::new();
    for (id, item) in configured_providers(entries) {
        let current = out.entry(id.clone()).or_default();
        if item.canonical.is_some() {
            current.canonical = item.canonical.clone();
        }
        if item.name.is_some() {
            current.name = item.name.clone();
        }
        if item.env.is_some() {
            current.env = item.env.clone();
        }
        if item.package.is_some() {
            current.package = item.package.clone();
        }
        if let Some(c) = &item.compatibility {
            let mut merged = current.compatibility.clone().unwrap_or_default();
            merged.0.overlay(&c.0);
            current.compatibility = Some(merged);
        }
        if item.settings.is_some() {
            let merged = merge_overlay(settings_map(&current.settings).as_ref(), settings_map(&item.settings).as_ref());
            current.settings = merged.and_then(|m| crate::decode::Decode::decode(&Value::Object(m)));
        }
        if item.headers.is_some() {
            current.headers = merge_headers(current.headers.as_ref(), item.headers.as_ref());
        }
        if item.body.is_some() {
            current.body = merge_overlay(json_map(&current.body).as_ref(), json_map(&item.body).as_ref())
                .map(|m| m.into_iter().collect());
        }
        for (model_id, config) in item.models.iter().flatten() {
            let models = current.models.get_or_insert_with(IndexMap::new);
            let model = models.entry(model_id.clone()).or_default();
            overlay_model(model, config);
        }
    }
    out
}

/// Overlay one configured model onto an accumulated model definition.
pub fn overlay_model(model: &mut ProviderModel, config: &ProviderModel) {
    if config.family.is_some() {
        model.family = config.family.clone();
    }
    if config.name.is_some() {
        model.name = config.name.clone();
    }
    if config.model_id.is_some() {
        model.model_id = config.model_id.clone();
    }
    if config.release_date.is_some() {
        model.release_date = config.release_date.clone();
    }
    if let Some(c) = &config.compatibility {
        let mut merged = model.compatibility.clone().unwrap_or_else(Compatibility::default);
        merged.overlay(c);
        model.compatibility = Some(merged);
    }
    if config.package.is_some() {
        model.package = config.package.clone();
    }
    if config.settings.is_some() {
        let merged = merge_overlay(settings_map(&model.settings).as_ref(), settings_map(&config.settings).as_ref());
        model.settings = merged.and_then(|m| crate::decode::Decode::decode(&Value::Object(m)));
    }
    if config.headers.is_some() {
        model.headers = merge_headers(model.headers.as_ref(), config.headers.as_ref());
    }
    if config.body.is_some() {
        model.body =
            merge_overlay(json_map(&model.body).as_ref(), json_map(&config.body).as_ref()).map(|m| m.into_iter().collect());
    }
    if let Some(c) = &config.capabilities {
        let base = model.capabilities.clone().unwrap_or_default();
        model.capabilities = Some(Capabilities {
            tools: c.tools.or(base.tools),
            freeform: c.freeform.clone().or(base.freeform),
            input: c.input.clone().or(base.input),
            output: c.output.clone().or(base.output),
            temperature: c.temperature.or(base.temperature),
            reasoning: c.reasoning.clone().or(base.reasoning),
        });
    }
    if let Some(variants) = &config.variants {
        let list = model.variants.get_or_insert_with(Vec::new);
        for variant in variants {
            let existing = match list.iter().position(|v| v.id == variant.id) {
                Some(i) => &mut list[i],
                None => {
                    list.push(Variant { id: variant.id.clone(), settings: None, headers: None, body: None });
                    list.last_mut().unwrap()
                }
            };
            if variant.settings.is_some() {
                let merged =
                    merge_overlay(settings_map(&existing.settings).as_ref(), settings_map(&variant.settings).as_ref());
                existing.settings = merged.and_then(|m| crate::decode::Decode::decode(&Value::Object(m)));
            }
            if variant.headers.is_some() {
                existing.headers = merge_headers(existing.headers.as_ref(), variant.headers.as_ref());
            }
            if variant.body.is_some() {
                existing.body = merge_overlay(json_map(&existing.body).as_ref(), json_map(&variant.body).as_ref())
                    .map(|m| m.into_iter().collect());
            }
        }
    }
    if let Some(cost) = &config.cost {
        model.cost = Some(crate::schema::CostSetting::Tiers(normalize_cost(cost)));
    }
    if config.disabled.is_some() {
        model.disabled = config.disabled;
    }
    if let Some(limit) = &config.limit {
        let mut merged = model.limit.clone().unwrap_or_default();
        if limit.context.is_some() {
            merged.context = limit.context;
        }
        if limit.input.is_some() {
            merged.input = limit.input;
        }
        if limit.output.is_some() {
            merged.output = limit.output;
        }
        model.limit = Some(merged);
    }
}

// ---------------------------------------------------------------------------------------------
// Plugins, skills
// ---------------------------------------------------------------------------------------------

/// Configured `plugins` items from all documents in order.
pub fn plugins(entries: &[Entry]) -> Vec<&crate::schema::Plugin> {
    documents(entries).flat_map(|(_, i)| i.plugins.iter().flatten()).collect()
}

/// Configured `skills` items: union, deduplicated.
pub fn skills(entries: &[Entry]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in documents(entries).flat_map(|(_, i)| i.skills.iter().flatten()) {
        if !out.contains(item) {
            out.push(item.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::Decode;
    use serde_json::json;

    #[test]
    fn agent_fold_carries_instructions() {
        let info = Info::decode(&json!({
            "agents": {
                "custom": {"instructions": {"selected": "S", "unselected": "U"}},
                "plain": {"instructions": "Be kind."}
            }
        }))
        .unwrap();
        let entries = vec![Entry::Document { path: None, info, integration: None, wellknown: None }];
        let folded = agents(&entries, std::path::Path::new("/"), IndexMap::new());
        assert_eq!(
            folded.agents["custom"].instructions,
            Some(AgentInstructions::Selected { selected: "S".into(), unselected: "U".into() })
        );
        assert_eq!(folded.agents["plain"].instructions, Some(AgentInstructions::Text("Be kind.".into())));
    }

    /// `experimental.subagent_triage` decodes through `Info`, folds per field, and defaults to `true`
    /// when no document sets it — the opposite of [`subagent_claim_enforce`]'s default.
    #[test]
    fn subagent_triage_defaults_on_and_folds_per_field() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            vec![Entry::Document { path: None, info, integration: None, wellknown: None }]
        };
        // Unset: the guard is on.
        assert!(subagent_triage(&[]));
        assert!(subagent_triage(&doc(json!({ "experimental": { "subagent_depth": 2 } }))));
        // Explicit values decode and win.
        for triage in [false, true] {
            let entries = doc(json!({ "experimental": { "subagent_triage": triage } }));
            assert_eq!(entries[0].info().unwrap().experimental.as_ref().unwrap().subagent_triage, Some(triage));
            assert_eq!(subagent_triage(&entries), triage);
        }
        // A later document that sets only `subagent_depth` does not hide an earlier opt-out.
        let low = Info::decode(&json!({ "experimental": { "subagent_triage": false } })).unwrap();
        let high = Info::decode(&json!({ "experimental": { "subagent_depth": 3 } })).unwrap();
        let entries = vec![
            Entry::Document { path: None, info: low, integration: None, wellknown: None },
            Entry::Document { path: None, info: high, integration: None, wellknown: None },
        ];
        assert!(!subagent_triage(&entries));
    }

    /// `experimental.subagent_max_active` is `None` when no document sets it (no ceiling) and keeps
    /// an explicit number as the cap.
    #[test]
    fn subagent_max_active_is_none_unset_and_keeps_an_explicit_number() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            vec![Entry::Document { path: None, info, integration: None, wellknown: None }]
        };
        // Unset: unlimited.
        assert_eq!(subagent_max_active(&[]), None);
        assert_eq!(subagent_max_active(&doc(json!({ "experimental": { "subagent_depth": 2 } }))), None);
        // An explicit number is the cap; zero is still an explicit value.
        for limit in [0u64, 1, 24] {
            assert_eq!(subagent_max_active(&doc(json!({ "experimental": { "subagent_max_active": limit } }))), Some(limit));
        }
    }

    #[test]
    fn subagent_concurrency_cap_is_opt_in_and_resource_aware() {
        let gib = 1024 * 1024 * 1024;
        assert_eq!(subagent_concurrency_cap(None, None, Some(16 * gib)), None);
        assert_eq!(subagent_concurrency_cap(None, Some("auto"), Some(16 * gib)), Some(64));
        assert_eq!(subagent_concurrency_cap(None, Some("auto"), Some(4 * gib)), Some(32));
        assert_eq!(subagent_concurrency_cap(None, Some("auto"), None), Some(64));
        assert_eq!(subagent_concurrency_cap(None, Some("12"), Some(16 * gib)), Some(12));
        assert_eq!(subagent_concurrency_cap(None, Some("0"), Some(16 * gib)), None);
        assert_eq!(subagent_concurrency_cap(None, Some("off"), Some(16 * gib)), None);
        // Config wins over env.
        assert_eq!(subagent_concurrency_cap(Some(8), Some("auto"), Some(16 * gib)), Some(8));
    }

    /// `experimental.subagent_models` is `None` when no document sets it (any model), decodes a list, and
    /// folds per field like [`subagent_triage`].
    #[test]
    fn subagent_models_is_none_unset_and_folds_per_field() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            vec![Entry::Document { path: None, info, integration: None, wellknown: None }]
        };
        // Unset: no bound.
        assert_eq!(subagent_models(&[]), None);
        assert_eq!(subagent_models(&doc(json!({ "experimental": { "subagent_depth": 2 } }))), None);
        // Decoded through `Info`, in order.
        let entries = doc(json!({ "experimental": { "subagent_models": ["a/", "b/c"] } }));
        assert_eq!(
            entries[0].info().unwrap().experimental.as_ref().unwrap().subagent_models,
            Some(vec!["a/".to_string(), "b/c".to_string()])
        );
        assert_eq!(subagent_models(&entries), Some(["a/".to_string(), "b/c".to_string()].as_slice()));
        // A later document that sets only `subagent_depth` does not hide an earlier bound.
        let low = Info::decode(&json!({ "experimental": { "subagent_models": ["p/"] } })).unwrap();
        let high = Info::decode(&json!({ "experimental": { "subagent_depth": 3 } })).unwrap();
        let entries = vec![
            Entry::Document { path: None, info: low, integration: None, wellknown: None },
            Entry::Document { path: None, info: high, integration: None, wellknown: None },
        ];
        assert_eq!(subagent_models(&entries), Some(["p/".to_string()].as_slice()));
        // An empty list decodes too: set, and meaning any model.
        assert_eq!(subagent_models(&doc(json!({ "experimental": { "subagent_models": [] } }))), Some([].as_slice()));
    }

    /// `experimental.subagent_ladders` is `None` when no document sets it and folds per field: the later
    /// document's map wins, and one that sets another experimental option does not hide it.
    #[test]
    fn subagent_ladders_is_none_unset_and_folds_per_field() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            vec![Entry::Document { path: None, info, integration: None, wellknown: None }]
        };
        // Unset: the built-in ladder.
        assert_eq!(subagent_ladders(&[]), None);
        assert_eq!(subagent_ladders(&doc(json!({ "experimental": { "subagent_depth": 2 } }))), None);
        // Decoded through `Info`.
        let entries = doc(json!({ "experimental": { "subagent_ladders": { "p/m": ["p/x"] } } }));
        let map = entries[0].info().unwrap().experimental.as_ref().unwrap().subagent_ladders.clone().unwrap();
        assert_eq!(map, std::collections::BTreeMap::from([("p/m".to_string(), vec!["p/x".to_string()])]));
        assert_eq!(subagent_ladders(&entries), Some(&map));
        // An earlier document's ladder survives a later one that sets only `subagent_depth`.
        let low = Info::decode(&json!({ "experimental": { "subagent_ladders": { "p/m": ["p/x"] } } })).unwrap();
        let high = Info::decode(&json!({ "experimental": { "subagent_depth": 3 } })).unwrap();
        let entries = vec![
            Entry::Document { path: None, info: low, integration: None, wellknown: None },
            Entry::Document { path: None, info: high, integration: None, wellknown: None },
        ];
        assert_eq!(subagent_ladders(&entries).and_then(|m| m.get("p/m")).cloned(), Some(vec!["p/x".to_string()]));
    }

    /// `features.*` is primary, `experimental.*` the legacy alias below it, folded per
    /// key: a later document setting other keys never shadows an earlier opt-out, and
    /// `part_rows` defaults on.
    #[test]
    fn features_beats_experimental_per_key_and_part_rows_defaults_on() {
        let entry = |value: serde_json::Value| {
            Entry::Document { path: None, info: Info::decode(&value).unwrap(), integration: None, wellknown: None }
        };
        assert!(part_rows(&[]));
        assert_eq!(part_rows_value(&[]), None);
        let entries = vec![
            entry(json!({ "features": { "part_rows": false, "subagent_depth": 3, "image_generate": false } })),
            entry(json!({ "experimental": { "part_rows": true, "subagent_triage": false } })),
            entry(json!({ "features": { "todo": true } })),
        ];
        assert!(!part_rows(&entries), "features opt-out beats a later experimental true");
        assert_eq!(subagent_depth(&entries), 3);
        assert!(!subagent_triage(&entries), "experimental still read when features is silent");
        assert!(matches!(image_generate(&entries), Some(crate::schema::ImageGenerate::Enabled(false))));
        assert_eq!(flag_value(&entries, "todo"), Some(true));
        assert_eq!(flag_value(&entries, "sandbox"), None);
        // Legacy-only documents keep working exactly as before.
        let legacy = vec![entry(json!({ "experimental": { "part_rows": false, "subagent_claim_enforce": true } }))];
        assert!(!part_rows(&legacy));
        assert!(subagent_claim_enforce(&legacy));
        assert!(!subagent_claim_enforce(&[]), "safety exception stays off by default");
    }
}
