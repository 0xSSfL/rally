//! Per-key fold helpers over the entry list (spec 01 §6.6). Entries are folded from lowest to
//! highest priority; each function reproduces the corresponding domain plugin's rule.

use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use rally_schema::types::PermissionRule;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::schema::{
    Agent, AgentInstructions, AgentMode, Capabilities, Compatibility, ContextEstimator, Cost, CostCache, Experimental,
    FormatterEntry, Info, McpServer, McpTimeout, ModelSelection, Provider, ProviderModel, Reference, ReviewIndependence,
    Ruleset, TeamBudget, ToolOutput, Variant, Warming, WebSearch,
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

/// `tools`: latest defined object (not field-merged).
pub fn tools(entries: &[Entry]) -> Option<&crate::schema::Tools> {
    latest(entries, |i| i.tools.as_ref())
}

/// `tools.tool_search`: deferred MCP/plugin disclosure is opt-in (HO-08).
pub fn tool_search(entries: &[Entry]) -> bool {
    tools(entries).and_then(|tools| tools.tool_search).unwrap_or(false)
}

/// Default token budget of the `tool_search` manifest.
pub const TOOL_SEARCH_MANIFEST_TOKENS: usize = 1_200;

/// `tools.tool_search_manifest_tokens`.
pub fn tool_search_manifest_tokens(entries: &[Entry]) -> usize {
    tools(entries).and_then(|tools| tools.tool_search_manifest_tokens).map(|v| v as usize).unwrap_or(TOOL_SEARCH_MANIFEST_TOKENS)
}

/// `context`: latest defined object (not field-merged).
pub fn context(entries: &[Entry]) -> Option<&crate::schema::Context> {
    latest(entries, |i| i.context.as_ref())
}

/// `context.estimator`: `legacy` unless a document selects the calibrated formula (HO-01).
pub fn context_estimator(entries: &[Entry]) -> ContextEstimator {
    context(entries).and_then(|context| context.estimator).unwrap_or(ContextEstimator::Legacy)
}

/// `knowledge`: latest defined object, not field-merged (HO-41). One project has one
/// vault scope; a later document that sets `knowledge` replaces the whole object so a
/// project override cannot inherit an unrelated root from the global document.
pub fn knowledge(entries: &[Entry]) -> Option<&crate::schema::Knowledge> {
    latest(entries, |i| i.knowledge.as_ref())
}

/// `instructions.budget`: folded per source (HO-04). A later document that sets one source does not
/// clear the others, so a project override of `skill_body` keeps the global `agents_md` budget.
pub fn instruction_budget(entries: &[Entry]) -> crate::schema::InstructionBudgetConfig {
    let mut out = crate::schema::InstructionBudgetConfig::default();
    for info in entries.iter().filter_map(Entry::info) {
        if let Some(budget) = info.instructions.as_ref().and_then(|c| c.budget.as_ref()) {
            out.merge(budget);
        }
    }
    out
}

/// `repo_map`: folded field by field (HO-19/HO-20). A later document that sets only
/// `budget` keeps the earlier `enabled`.
pub fn repo_map(entries: &[Entry]) -> crate::schema::RepoMap {
    let mut out = crate::schema::RepoMap::default();
    for info in entries.iter().filter_map(Entry::info) {
        if let Some(map) = info.repo_map.as_ref() {
            out.merge(map);
        }
    }
    out
}

/// `skill_lifecycle`: folded field by field (HO-26). A later document that sets only `trust`
/// keeps the earlier re-attach budgets and trusted directories.
pub fn skill_lifecycle(entries: &[Entry]) -> crate::schema::SkillLifecycle {
    let mut out = crate::schema::SkillLifecycle::default();
    for info in entries.iter().filter_map(Entry::info) {
        if let Some(lifecycle) = info.skill_lifecycle.as_ref() {
            out.merge(lifecycle);
        }
    }
    out
}

/// `telemetry.request_accounting`: whether the harness writes one `RequestAccounting` record per
/// model request. Default **on**; `telemetry.request_accounting: false` is the documented rollback
/// (HO-37). Folded per field: a later document that defines other `telemetry` keys cannot
/// re-enable it after an earlier `false`. Read per request, so a config reload applies without a
/// restart.
pub fn request_accounting(entries: &[Entry]) -> bool {
    entries
        .iter()
        .rev()
        .filter_map(Entry::info)
        .find_map(|i| i.telemetry.as_ref().and_then(|t| t.request_accounting))
        .unwrap_or(true)
}

/// Defaults for `memory` (HO-21). The store is off unless a document enables it.
pub const MEMORY_FACTS_BUDGET_TOKENS: u64 = 1_000;
pub const MEMORY_MAX_ENTRY_CHARS: u64 = 8_000;
pub const MEMORY_MAX_SCOPE_CHARS: u64 = 200_000;

/// The last document that sets a `memory` field wins, like every other folded key.
fn memory_field<T>(entries: &[Entry], f: impl Fn(&crate::schema::Memory) -> Option<T>) -> Option<T> {
    entries.iter().rev().filter_map(Entry::info).find_map(|i| i.memory.as_ref().and_then(&f))
}

/// `memory.enabled`: whether rally-owned memory is on. Default **false**.
pub fn memory_enabled(entries: &[Entry]) -> bool {
    memory_field(entries, |m| m.enabled).unwrap_or(false)
}

/// `memory.facts_budget_tokens`: token budget of the always-in-context facts block.
pub fn memory_facts_budget_tokens(entries: &[Entry]) -> u64 {
    memory_field(entries, |m| m.facts_budget_tokens).unwrap_or(MEMORY_FACTS_BUDGET_TOKENS)
}

/// `memory.max_entry_chars`: hard cap on one entry (title + content).
pub fn memory_max_entry_chars(entries: &[Entry]) -> u64 {
    memory_field(entries, |m| m.max_entry_chars).unwrap_or(MEMORY_MAX_ENTRY_CHARS)
}

/// `memory.max_scope_chars`: hard cap on one scope, all entries together.
pub fn memory_max_scope_chars(entries: &[Entry]) -> u64 {
    memory_field(entries, |m| m.max_scope_chars).unwrap_or(MEMORY_MAX_SCOPE_CHARS)
}

/// `team.budget`: the collaboration generation budget (HO-29), folded per field so a later
/// document that sets one limit keeps the others.
pub fn team_budget(entries: &[Entry]) -> Option<TeamBudget> {
    let mut out = TeamBudget::default();
    let mut any = false;
    for info in entries.iter().filter_map(Entry::info) {
        if let Some(budget) = info.team.as_ref().and_then(|team| team.budget.as_ref()) {
            out.merge(budget);
            any = true;
        }
    }
    any.then_some(out)
}

/// `team.require_review`: whether completion needs an approved review or a
/// recorded waiver (HO-30). Read per field like the other team settings;
/// default true, and `false` is the documented rollback.
pub fn team_require_review(entries: &[Entry]) -> bool {
    latest(entries, |i| i.team.as_ref().and_then(|team| team.require_review.as_ref())).copied().unwrap_or(true)
}

/// `team.review_independence`: what a same-model review does (HO-30). Read per
/// field; default `warn`.
pub fn team_review_independence(entries: &[Entry]) -> ReviewIndependence {
    latest(entries, |i| i.team.as_ref().and_then(|team| team.review_independence.as_ref())).copied().unwrap_or_default()
}

/// Web search default selection: `None` = unchanged, `Some(None)` = disabled, `Some(Some(id))`.
pub fn websearch(entries: &[Entry]) -> Option<Option<&str>> {
    latest(entries, |i| i.websearch.as_ref()).map(|w| match w {
        WebSearch::Disabled => None,
        WebSearch::Provider(p) => Some(p.as_str()),
    })
}

/// Warming defaults (`core/src/plugin/warming.ts`).
pub const WARMING_PROMPT: &str =
    "This is a keep-alive request. Do not perform any work or use tools. Reply with exactly: OK";

/// `Config.latest(entries, "warming")`: the latest defined top-level `warming`. The warming plugin
/// (`rally_core::warming`) merges it with the request model's `cache.warming` and resolves `"auto"` from its `cache.ttl`.
pub fn warming(entries: &[Entry]) -> Option<&Warming> {
    latest(entries, |i| i.warming.as_ref())
}

/// `experimental`: latest document that has `experimental` (whole object).
pub fn experimental(entries: &[Entry]) -> Option<&Experimental> {
    latest(entries, |i| i.experimental.as_ref())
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

/// `experimental.image_generate`, read per field: the latest document that sets it, so a later config that
/// sets other experimental options doesn't hide it.
pub fn image_generate(entries: &[Entry]) -> Option<&crate::schema::ImageGenerate> {
    latest(entries, |i| i.experimental.as_ref().and_then(|e| e.image_generate.as_ref()))
}

/// `experimental.subagent_depth ?? 1`.
pub fn subagent_depth(entries: &[Entry]) -> u64 {
    experimental(entries).and_then(|e| e.subagent_depth).unwrap_or(1)
}

/// `experimental.subagent_max_active`: the caller's live-tree ceiling. `None` when no document sets
/// it, which means no ceiling at all; an explicit number is the cap.
pub fn subagent_max_active(entries: &[Entry]) -> Option<u64> {
    experimental(entries).and_then(|e| e.subagent_max_active)
}

/// `experimental.subagent_claim_enforce`: read per field, so a later document that sets a different
/// experimental option does not hide an opt-in from an earlier one. `false` when no document sets it.
pub fn subagent_claim_enforce(entries: &[Entry]) -> bool {
    latest(entries, |i| i.experimental.as_ref().and_then(|e| e.subagent_claim_enforce.as_ref())).copied().unwrap_or(false)
}

/// `experimental.subagent_claim_ttl_ms`: read per field like [`subagent_claim_enforce`]. `None` when
/// no document sets it; the claim tool applies its 600000 ms default.
pub fn subagent_claim_ttl_ms(entries: &[Entry]) -> Option<u64> {
    latest(entries, |i| i.experimental.as_ref().and_then(|e| e.subagent_claim_ttl_ms.as_ref())).copied()
}

/// `experimental.subagent_triage`: when true, a team spawn on a trivially small task is refused.
/// Read per field like [`subagent_claim_enforce`]; `true` when no document sets it.
pub fn subagent_triage(entries: &[Entry]) -> bool {
    latest(entries, |i| i.experimental.as_ref().and_then(|e| e.subagent_triage.as_ref())).copied().unwrap_or(true)
}

/// `experimental.subagent_models`: the hard bound on the models a `subagent` may be spawned on, read per
/// field like [`subagent_triage`]. `None` when no document sets it; an empty list means any model.
pub fn subagent_models(entries: &[Entry]) -> Option<&[String]> {
    latest(entries, |i| i.experimental.as_ref().and_then(|e| e.subagent_models.as_ref())).map(Vec::as_slice)
}

/// `experimental.subagent_ladders`: the explicit per-parent ladder override, model lists keyed by the
/// parent's `"providerID/modelID"`, read per field like [`subagent_models`]. `None` when no document sets
/// it.
pub fn subagent_ladders(entries: &[Entry]) -> Option<&std::collections::BTreeMap<String, Vec<String>>> {
    latest(entries, |i| i.experimental.as_ref().and_then(|e| e.subagent_ladders.as_ref()))
}

/// Compaction settings overlaid field-wise (defaults: auto true, background true, keep 15000, buffer unset).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CompactionSettings {
    pub auto: Option<bool>,
    pub background: Option<bool>,
    pub buffer: Option<crate::schema::CompactionBuffer>,
    pub keep: Option<u64>,
    pub checkpoint_schema: Option<bool>,
    pub reload_contract: Option<bool>,
    pub prune_tool_results: Option<bool>,
    pub precompute: Option<crate::schema::CompactionPrecompute>,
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
        if c.checkpoint_schema.is_some() {
            out.checkpoint_schema = c.checkpoint_schema;
        }
        if c.reload_contract.is_some() {
            out.reload_contract = c.reload_contract;
        }
        if c.prune_tool_results.is_some() {
            out.prune_tool_results = c.prune_tool_results;
        }
        if c.precompute.is_some() {
            out.precompute = c.precompute;
        }
    }
    out
}

/// `handoff.enabled`: the rollback for HO-17. Unset means enabled.
pub fn handoff_enabled(entries: &[Entry]) -> bool {
    latest(entries, |i| i.handoff.as_ref().and_then(|h| h.enabled.as_ref())).copied().unwrap_or(true)
}

/// `models.utility`: per-role utility model pins (HO-34), folded per role so a project override
/// of one role keeps the global pins of the others. Unset leaves today's behaviour.
pub fn utility_models(entries: &[Entry]) -> crate::schema::UtilityModels {
    let mut out = crate::schema::UtilityModels::default();
    for (_, info) in documents(entries) {
        let Some(utility) = info.models.as_ref().and_then(|m| m.utility.as_ref()) else { continue };
        for (target, value) in [
            (&mut out.compaction, &utility.compaction),
            (&mut out.title, &utility.title),
            (&mut out.warming, &utility.warming),
            (&mut out.vision, &utility.vision),
            (&mut out.summary, &utility.summary),
        ] {
            if value.is_some() {
                *target = value.clone();
            }
        }
    }
    out
}

/// `experimental.subagent_default_rung`: whether the host recommends the cheapest eligible rung
/// for a helper (HO-33). Off by default: the measured policy has no outcome data yet.
pub fn subagent_default_rung(entries: &[Entry]) -> bool {
    experimental(entries).and_then(|e| e.subagent_default_rung).unwrap_or(false)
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
    /// The agent's advertised-tool preset (HO-09); `None` keeps the full set.
    pub tools: Option<crate::schema::AgentTools>,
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
        if item.tools.is_some() {
            self.tools = item.tools.clone();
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
                read: Some(c.cache.as_ref().and_then(|x| x.read.clone()).unwrap_or(0.into())),
                write: Some(c.cache.as_ref().and_then(|x| x.write.clone()).unwrap_or(0.into())),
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

    /// HO-41: `knowledge` decodes through `Info`, folds as one latest object, and is absent
    /// until configured. A later document replaces the object whole, so a project override
    /// cannot inherit a root from the global one.
    #[test]
    fn knowledge_folds_as_an_optional_object() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            Entry::Document { path: None, info, integration: None, wellknown: None }
        };
        assert!(knowledge(&[]).is_none());
        assert!(knowledge(&[doc(json!({"memory": {"enabled": true}}))]).is_none());

        let global = doc(json!({
            "knowledge": {"vault": "/vault/alpha", "vault_roots": ["/vault"], "budget_tokens": 1000}
        }));
        let project = doc(json!({"knowledge": {"vault": "/other/beta"}}));
        let both = vec![global.clone(), project.clone()];
        let folded = knowledge(&both).unwrap();
        assert_eq!(folded.vault.as_deref(), Some("/other/beta"));
        assert_eq!(folded.vault_roots, None, "the project override does not inherit the global root");
        let only = vec![global];
        let only_global = knowledge(&only).unwrap();
        assert_eq!(only_global.vault_roots.as_deref(), Some(["/vault".to_string()].as_slice()));
        assert_eq!(only_global.budget_tokens, Some(1000));
    }

    /// HO-08/HO-09: the tool-advertisement switches and the per-agent preset.
    #[test]
    fn tool_advertisement_switches_fold_with_documented_defaults() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            Entry::Document { path: None, info, integration: None, wellknown: None }
        };
        assert!(!tool_search(&[]), "deferred disclosure is opt-in");
        assert_eq!(tool_search_manifest_tokens(&[]), TOOL_SEARCH_MANIFEST_TOKENS);
        let entries = vec![doc(json!({"tools": {"tool_search": true, "tool_search_manifest_tokens": 300}}))];
        assert!(tool_search(&entries));
        assert_eq!(tool_search_manifest_tokens(&entries), 300);
        assert!(Info::decode(&json!({"tools": {"tool_search_manifest_tokens": 0}})).is_none(), "a zero budget is refused");

        let entries = vec![doc(json!({"agents": {"build": {"tools": {"preset": "core", "include": ["webfetch"], "exclude": ["shell"]}}}}))];
        let folded = agents(&crate::sources::agent_documents(&entries), Path::new("/home/u"), IndexMap::new());
        let tools = folded.agents["build"].tools.clone().unwrap();
        assert_eq!(tools.preset, Some(crate::schema::ToolPreset::Core));
        assert_eq!(tools.include, Some(vec!["webfetch".into()]));
        assert_eq!(tools.exclude, Some(vec!["shell".into()]));
        assert!(Info::decode(&json!({"agents": {"build": {"tools": {"preset": "everything"}}}})).is_none());
        assert!(folded.agents["build"].tools.is_some(), "apply keeps the preset");
    }

    /// HO-01/HO-05/HO-07/HO-12: the optimization switches decode through `Info` with their
    /// documented defaults and strict value types.
    #[test]
    fn optimization_switches_fold_with_documented_defaults() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            Entry::Document { path: None, info, integration: None, wellknown: None }
        };
        // Nothing configured: legacy estimator, no tool-output or warming overrides.
        assert_eq!(context_estimator(&[]), ContextEstimator::Legacy);
        assert!(tool_output(&[]).is_none());
        assert!(warming(&[]).is_none());
        // context.estimator selects the calibrated formula; an unknown value is rejected.
        let entries = vec![doc(json!({"context": {"estimator": "calibrated"}}))];
        assert_eq!(context_estimator(&entries), ContextEstimator::Calibrated);
        assert!(Info::decode(&json!({"context": {"estimator": "guesswork"}})).is_none());
        // tool_output carries the HO-05 and HO-07 switches; 0 is allowed for the grep cap.
        let entries = vec![doc(json!({"tool_output": {"grep_max_bytes": 0, "legacy_truncated": true}}))];
        let folded = tool_output(&entries).unwrap();
        assert_eq!(folded.grep_max_bytes, Some(0));
        assert_eq!(folded.legacy_truncated, Some(true));
        assert!(Info::decode(&json!({"tool_output": {"grep_max_bytes": -1}})).is_none());
        assert!(Info::decode(&json!({"tool_output": {"legacy_truncated": "yes"}})).is_none());
        // warming thresholds validate their ranges.
        let entries = vec![doc(json!({"warming": {"min_hit_ratio": 0.5, "max_spend_usd": 2.0}}))];
        let Some(Warming::Settings(info)) = warming(&entries) else { panic!() };
        assert_eq!((info.min_hit_ratio, info.max_spend_usd), (Some(0.5), Some(2.0)));
        assert!(Info::decode(&json!({"warming": {"min_hit_ratio": 1.5}})).is_none());
        assert!(Info::decode(&json!({"warming": {"max_spend_usd": -1}})).is_none());
    }

    /// The `knowledge` block is additive: a document that never mentions it still decodes,
    /// and a malformed one is rejected rather than guessed at.
    #[test]
    fn knowledge_decodes_strictly() {
        assert!(Info::decode(&json!({})).unwrap().knowledge.is_none());
        let ok = Info::decode(&json!({
            "knowledge": {"enabled": false, "vault": "~/V/alpha", "vault_roots": ["~/V"], "stale_after_days": 30}
        }))
        .unwrap();
        assert_eq!(ok.knowledge.unwrap().stale_after_days, Some(30));
        // `vault_roots` must be a list of strings; a map or a number is a decode failure.
        assert!(Info::decode(&json!({"knowledge": {"vault_roots": {"a": "b"}}})).is_none());
        assert!(Info::decode(&json!({"knowledge": {"vault_roots": [1]}})).is_none());
        // `budget_tokens` is a positive integer.
        assert!(Info::decode(&json!({"knowledge": {"budget_tokens": 0}})).is_none());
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

    /// `telemetry.request_accounting` defaults to on (HO-37) and an explicit `false` in any document
    /// turns it off; a later document that sets another telemetry field does not hide it.
    #[test]
    fn request_accounting_defaults_on_and_can_be_disabled() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            vec![Entry::Document { path: None, info, integration: None, wellknown: None }]
        };
        assert!(request_accounting(&[]));
        assert!(request_accounting(&doc(json!({ "telemetry": {} }))));
        assert!(!request_accounting(&doc(json!({ "telemetry": { "request_accounting": false } }))));
        assert!(request_accounting(&doc(json!({ "telemetry": { "request_accounting": true } }))));
        // Per-field: a later document that defines other telemetry keys does not re-enable it.
        let mut entries = doc(json!({ "telemetry": { "request_accounting": false } }));
        entries.extend(doc(json!({ "telemetry": {} })));
        assert!(!request_accounting(&entries));
        // Later documents win when they set it.
        let mut entries = doc(json!({ "telemetry": { "request_accounting": false } }));
        entries.extend(doc(json!({ "telemetry": { "request_accounting": true } })));
        assert!(request_accounting(&entries));
    }

    /// HO-21: memory is off by default and every limit folds per field.
    #[test]
    fn memory_defaults_off_and_folds_explicit_limits() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            vec![Entry::Document { path: None, info, integration: None, wellknown: None }]
        };
        assert!(!memory_enabled(&[]));
        assert_eq!(memory_facts_budget_tokens(&[]), MEMORY_FACTS_BUDGET_TOKENS);
        assert_eq!(memory_max_entry_chars(&[]), MEMORY_MAX_ENTRY_CHARS);
        assert_eq!(memory_max_scope_chars(&[]), MEMORY_MAX_SCOPE_CHARS);

        let explicit = doc(json!({ "memory": { "enabled": true, "facts_budget_tokens": 500, "max_entry_chars": 1000, "max_scope_chars": 2000 } }));
        assert!(memory_enabled(&explicit));
        assert_eq!(memory_facts_budget_tokens(&explicit), 500);
        assert_eq!(memory_max_entry_chars(&explicit), 1000);
        assert_eq!(memory_max_scope_chars(&explicit), 2000);

        // Per field: a later document that sets one limit does not reset the others.
        let mut entries = doc(json!({ "memory": { "enabled": true, "facts_budget_tokens": 500 } }));
        entries.extend(doc(json!({ "memory": { "max_entry_chars": 100 } })));
        assert!(memory_enabled(&entries));
        assert_eq!(memory_facts_budget_tokens(&entries), 500);
        assert_eq!(memory_max_entry_chars(&entries), 100);
        // And an explicit false later wins.
        entries.extend(doc(json!({ "memory": { "enabled": false } })));
        assert!(!memory_enabled(&entries));
    }

    /// HO-04: the instruction budget folds per source, so a project override of one source keeps
    /// the global budget of the others.
    #[test]
    fn instruction_budget_folds_per_source() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            vec![Entry::Document { path: None, info, integration: None, wellknown: None }]
        };
        assert!(instruction_budget(&[]).is_empty());

        let mut entries = doc(json!({ "instructions": { "budget": { "agents_md": { "limit": 4096 } } } }));
        entries.extend(doc(json!({ "instructions": { "entries": ["AGENTS.md"], "budget": { "skill_body": { "limit": 1024 } } } })));
        let folded = instruction_budget(&entries);
        assert_eq!(folded.agents_md.as_ref().unwrap().limit, 4096);
        assert_eq!(folded.skill_body.as_ref().unwrap().limit, 1024);

        // A later document that only restates one source replaces that one.
        entries.extend(doc(json!({ "instructions": { "budget": { "agents_md": { "limit": 8192 } } } })));
        let folded = instruction_budget(&entries);
        assert_eq!(folded.agents_md.unwrap().limit, 8192);
        assert_eq!(folded.skill_body.unwrap().limit, 1024);
    }

    /// HO-20: the repository map is off by default, has a small budget, and folds per field.
    #[test]
    fn repo_map_folds_per_field() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            vec![Entry::Document { path: None, info, integration: None, wellknown: None }]
        };
        assert!(!repo_map(&[]).enabled(), "off by default");
        assert_eq!(repo_map(&[]).budget_tokens(), crate::schema::RepoMap::DEFAULT_BUDGET_TOKENS);
        let mut entries = doc(json!({ "repo_map": { "enabled": true } }));
        entries.extend(doc(json!({ "repo_map": { "budget": 2048 } })));
        let folded = repo_map(&entries);
        assert!(folded.enabled(), "a later document that sets only budget keeps enabled");
        assert_eq!(folded.budget_tokens(), 2048);
    }

    /// HO-26: skill lifecycle settings fold field by field.
    #[test]
    fn skill_lifecycle_folds_per_field() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            vec![Entry::Document { path: None, info, integration: None, wellknown: None }]
        };
        assert_eq!(skill_lifecycle(&[]).trust(), crate::schema::SkillTrustPolicy::Ask);
        // HO-27: approval is on by default, and a later document can only turn it off explicitly.
        assert!(skill_lifecycle(&[]).write_approval());
        assert!(skill_lifecycle(&[]).agent_authored());
        let mut entries = doc(json!({ "skill_lifecycle": { "reattach": { "per_skill": 1000 } } }));
        entries.extend(doc(json!({ "skill_lifecycle": { "trust": "deny" } })));
        entries.extend(doc(json!({ "skill_lifecycle": { "write_approval": false, "agent_authored": false } })));
        let folded = skill_lifecycle(&entries);
        assert_eq!(folded.trust(), crate::schema::SkillTrustPolicy::Deny);
        assert_eq!(folded.reattach.as_ref().unwrap().per_skill(), 1000);
        assert!(!folded.write_approval());
        assert!(!folded.agent_authored());
    }

    /// HO-29: `team.budget` folds per field, so a later document that sets one limit keeps the
    /// others, and an absent budget stays absent (no budget on an older generation).
    #[test]
    fn team_budget_folds_per_field() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            vec![Entry::Document { path: None, info, integration: None, wellknown: None }]
        };
        let mut entries = doc(json!({ "team": { "budget": { "max_tokens": 1000, "max_cost": 2.5 } } }));
        entries.extend(doc(json!({ "team": { "budget": { "max_tokens": 500, "enabled": false } } })));
        let budget = team_budget(&entries).unwrap();
        assert_eq!(budget.max_tokens, Some(500));
        assert_eq!(budget.max_cost, Some(2.5));
        assert_eq!(budget.enabled, Some(false));
        assert!(team_budget(&doc(json!({ "model": "a/b" }))).is_none());
    }

    #[test]
    fn team_review_settings_fold_per_field() {
        let doc = |value: serde_json::Value| {
            let info = Info::decode(&value).unwrap();
            vec![Entry::Document { path: None, info, integration: None, wellknown: None }]
        };
        // Unset: the gate is on and a same-model review only warns.
        assert!(team_require_review(&doc(json!({ "model": "a/b" }))));
        assert_eq!(team_review_independence(&doc(json!({ "model": "a/b" }))), ReviewIndependence::Warn);
        // A later document wins per field and keeps the other value.
        let mut entries = doc(json!({ "team": { "require_review": false, "review_independence": "enforce" } }));
        entries.extend(doc(json!({ "team": { "require_review": true } })));
        assert!(team_require_review(&entries));
        assert_eq!(team_review_independence(&entries), ReviewIndependence::Enforce);
        let off = doc(json!({ "team": { "require_review": false, "review_independence": "off" } }));
        assert!(!team_require_review(&off));
        assert_eq!(team_review_independence(&off), ReviewIndependence::Off);
    }
}

#[cfg(test)]
mod integration_key_fold_tests {
    use super::*;
    use crate::decode::Decode;
    use serde_json::json;

    fn doc(value: serde_json::Value) -> Vec<Entry> {
        let info = Info::decode(&value).unwrap();
        vec![Entry::Document { path: None, info, integration: None, wellknown: None }]
    }

    #[test]
    fn handoff_and_compaction_keys_fold() {
        assert!(handoff_enabled(&[]), "unset means enabled");
        assert!(!handoff_enabled(&doc(json!({ "handoff": { "enabled": false } }))));
        let settings = compaction(&doc(json!({
            "compaction": { "precompute": "legacy", "prune_tool_results": false, "reload_contract": false }
        })));
        assert_eq!(settings.precompute, Some(crate::schema::CompactionPrecompute::Legacy));
        assert_eq!(settings.prune_tool_results, Some(false));
        assert_eq!(settings.reload_contract, Some(false));
    }
}
