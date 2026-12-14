//! Tool registry, request snapshots and execution (`core/src/tool.ts`, `core/src/tool/runtime.ts`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use rally_schema::{PermissionRule, ToolContent};
use serde_json::Value;

use crate::tool::{DefinitionContext, Namespace, Tool, ToolContext, ToolDefinition, ToolError, ToolResult, effective_name, normalized_name};
use crate::util::wildcard;
use crate::validate;

/// `Tool.RegistrationError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationError {
    pub name: String,
    pub message: String,
}

impl std::fmt::Display for RegistrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RegistrationError {}

fn segment_ok(segment: &str) -> bool {
    !segment.is_empty() && segment.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn namespace_error(name: &str) -> Option<RegistrationError> {
    if name.split('.').all(segment_ok) {
        return None;
    }
    Some(RegistrationError { name: name.to_string(), message: format!("Invalid tool namespace: {}", crate::util::js::quote(name)) })
}

/// Validate a registration (`registrationError`).
pub fn registration_error(tool: &dyn Tool) -> Option<RegistrationError> {
    let options = tool.options();
    if let Some(namespace) = &options.namespace {
        if let Some(error) = namespace_error(namespace) {
            return Some(error);
        }
    }
    let name = normalized_name(tool.name());
    if !segment_ok(&name) {
        return Some(RegistrationError { message: format!("Invalid tool name: {name}"), name });
    }
    let id = effective_name(tool.name(), options.namespace.as_deref());
    if !options.codemode && id == "execute" {
        return Some(RegistrationError { name: id, message: "Tool name \"execute\" is reserved for CodeMode".into() });
    }
    let definition = tool.definition(&DefinitionContext::default());
    if !definition.input_schema.is_object() && !definition.input_schema.is_boolean() {
        return Some(RegistrationError {
            message: format!("Invalid tool definition {id}: Expected JsonSchema object"),
            name: id,
        });
    }
    None
}

/// `whollyDisabled(action, rules)`.
pub fn wholly_disabled(action: &str, rules: &[PermissionRule]) -> bool {
    rules
        .iter()
        .rev()
        .find(|rule| wildcard::matches(action, &rule.action))
        .is_some_and(|rule| rule.resource == "*" && rule.effect == rally_schema::Effect::Deny)
}

/// Location-scoped registry. Last valid registration for an effective name wins and keeps
/// the first registration's position (JS `Map.set` semantics).
#[derive(Default, Clone)]
pub struct Registry {
    tools: Vec<(String, Arc<dyn Tool>)>,
    namespaces: Vec<Namespace>,
    errors: Vec<RegistrationError>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// `editor.add`. Invalid registrations are logged (`Skipping invalid tool registration`) and skipped.
    pub fn add(&mut self, tool: Arc<dyn Tool>) -> Result<(), RegistrationError> {
        if let Some(error) = registration_error(tool.as_ref()) {
            tracing::error!(name = tool.name(), namespace = ?tool.options().namespace, error = %error.message, "Skipping invalid tool registration");
            self.errors.push(error.clone());
            return Err(error);
        }
        let id = effective_name(tool.name(), tool.options().namespace.as_deref());
        match self.tools.iter_mut().find(|(name, _)| *name == id) {
            Some(slot) => slot.1 = tool,
            None => self.tools.push((id, tool)),
        }
        Ok(())
    }

    /// [`Registry::add`] at `index` (clamped): a plugin whose tools register between built-ins. An
    /// existing tool of the same name is replaced in place.
    pub fn insert(&mut self, index: usize, tool: Arc<dyn Tool>) -> Result<(), RegistrationError> {
        if let Some(error) = registration_error(tool.as_ref()) {
            tracing::error!(name = tool.name(), namespace = ?tool.options().namespace, error = %error.message, "Skipping invalid tool registration");
            self.errors.push(error.clone());
            return Err(error);
        }
        let id = effective_name(tool.name(), tool.options().namespace.as_deref());
        match self.tools.iter_mut().find(|(name, _)| *name == id) {
            Some(slot) => slot.1 = tool,
            None => self.tools.insert(index.min(self.tools.len()), (id, tool)),
        }
        Ok(())
    }

    /// `editor.namespace`.
    pub fn namespace(&mut self, namespace: Namespace) -> Result<(), RegistrationError> {
        if let Some(error) = namespace_error(&namespace.name) {
            tracing::error!(name = %namespace.name, error = %error.message, "Skipping invalid namespace registration");
            self.errors.push(error.clone());
            return Err(error);
        }
        match self.namespaces.iter_mut().find(|n| n.name == namespace.name) {
            Some(slot) => *slot = namespace,
            None => self.namespaces.push(namespace),
        }
        Ok(())
    }

    /// [`Registry::namespace`] at `index` (clamped): a plugin whose namespace registers before others'. An existing
    /// namespace of the same name is replaced in place.
    pub fn insert_namespace(&mut self, index: usize, namespace: Namespace) -> Result<(), RegistrationError> {
        if self.namespaces.iter().any(|n| n.name == namespace.name) {
            return self.namespace(namespace);
        }
        if let Some(error) = namespace_error(&namespace.name) {
            tracing::error!(name = %namespace.name, error = %error.message, "Skipping invalid namespace registration");
            self.errors.push(error.clone());
            return Err(error);
        }
        let index = index.min(self.namespaces.len());
        self.namespaces.insert(index, namespace);
        Ok(())
    }

    pub fn remove(&mut self, id: &str) {
        self.tools.retain(|(name, _)| name != id);
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn Tool>> {
        self.tools.iter().find(|(name, _)| name == id).map(|(_, t)| t.clone())
    }

    /// Registered tools in registration order, keyed by effective name.
    pub fn list(&self) -> Vec<(String, Arc<dyn Tool>)> {
        self.tools.clone()
    }

    pub fn namespaces(&self) -> &[Namespace] {
        &self.namespaces
    }

    pub fn errors(&self) -> &[RegistrationError] {
        &self.errors
    }

    /// `Tool.snapshot(permissions)`.
    pub fn snapshot(&self, rules: &[PermissionRule]) -> Snapshot {
        self.snapshot_with(rules, None)
    }

    /// [`Registry::snapshot`] with HO-08 deferred disclosure. When `search` is set and `execute`
    /// is not advertised, MCP/plugin tools (tools that declare a namespace) are kept out of the
    /// direct list and reachable through the `tool_search` bridge instead; core built-ins stay
    /// eager. With `execute` advertised the CodeMode catalog already discloses them, so the
    /// bridge is not added (no second manifest).
    pub fn snapshot_with(&self, rules: &[PermissionRule], search: Option<ToolSearchConfig>) -> Snapshot {
        let active: Vec<(String, Arc<dyn Tool>)> = self
            .tools
            .iter()
            .filter(|(name, tool)| {
                let action = tool.options().permission.unwrap_or_else(|| name.clone());
                !wholly_disabled(&action, rules)
            })
            .cloned()
            .collect();
        let execute_enabled = !wholly_disabled("execute", rules);
        // Without Code Mode its tools would be unreachable, so expose them as direct tools instead.
        let mut direct: Vec<(String, Arc<dyn Tool>)> = if execute_enabled {
            active.iter().filter(|(_, t)| !t.options().codemode).cloned().collect()
        } else {
            active.clone()
        };
        let mut search_state = None;
        if let Some(config) = search.filter(|_| !execute_enabled) {
            let (deferred, eager): (Vec<_>, Vec<_>) = active.iter().cloned().partition(|(_, tool)| tool.options().namespace.is_some());
            // The bridge names are reserved while the bridge is on.
            direct = eager.into_iter().filter(|(name, _)| !BRIDGE_NAMES.contains(&name.as_str())).collect();
            let mut deferred: Vec<(String, Arc<dyn Tool>)> =
                deferred.into_iter().filter(|(name, _)| !BRIDGE_NAMES.contains(&name.as_str())).collect();
            // Sorted like the direct list: the manifest and the index are deterministic.
            deferred.sort_by(|a, b| a.0.cmp(&b.0));
            search_state = Some(ToolSearch::build(deferred, &self.namespaces, config.manifest_tokens));
        }
        // Plain code-unit comparison (`<`/`>`).
        direct.sort_by(|a, b| {
            let a16: Vec<u16> = a.0.encode_utf16().collect();
            let b16: Vec<u16> = b.0.encode_utf16().collect();
            a16.cmp(&b16)
        });
        let codemode: Vec<(String, Arc<dyn Tool>)> = active.iter().filter(|(_, t)| t.options().codemode).cloned().collect();
        Snapshot {
            direct,
            codemode,
            namespaces: self.namespaces.clone(),
            execute_enabled,
            registered: self.tools.clone(),
            search: search_state,
        }
    }
}

/// Plugin `tool.execute.before/after` hooks (owned by core).
#[async_trait]
pub trait ExecuteHooks: Send + Sync {
    /// Extension hooks are arbitrary code and default to opaque. Active teams require a sandbox
    /// before hooks may execute; `NoHooks` is the only built-in safe implementation.
    fn team_capability(&self) -> crate::host::TeamToolCapability {
        crate::host::TeamToolCapability::OpaqueWrite
    }

    /// May rewrite the tool name and input, or reject the call with a `Tool.Error`.
    async fn before(&self, _tool: &mut String, _input: &mut Value, _ctx: &ToolContext) -> Result<(), ToolError> {
        Ok(())
    }
    /// May rewrite the result or error.
    async fn after(&self, _tool: &str, _input: &Value, _result: &mut Result<ToolResult, ToolError>, _ctx: &ToolContext) {}
}

pub struct NoHooks;

impl ExecuteHooks for NoHooks {
    fn team_capability(&self) -> crate::host::TeamToolCapability {
        crate::host::TeamToolCapability::ReadOnly
    }
}

/// Definitions and executors captured for one model request.
#[derive(Clone)]
pub struct Snapshot {
    /// Direct tools sorted by effective name.
    pub direct: Vec<(String, Arc<dyn Tool>)>,
    /// CodeMode tools in registration order (catalog inventory).
    pub codemode: Vec<(String, Arc<dyn Tool>)>,
    pub namespaces: Vec<Namespace>,
    /// `execute` is not wholly disabled (and there is a CodeMode tool to advertise).
    pub execute_enabled: bool,
    /// Every registered tool, permissions aside (`Tool.list()`), in registration order.
    pub registered: Vec<(String, Arc<dyn Tool>)>,
    /// HO-08 deferred-disclosure state; `None` is the classic eager advertisement.
    pub search: Option<ToolSearch>,
}

impl Snapshot {
    /// Definitions for the request: direct tools (sorted), after session hooks remove/describe
    /// them, then the CodeMode `execute` definition (supplied by core/codemode) last.
    pub fn definitions(&self, ctx: &DefinitionContext, execute: Option<ToolDefinition>) -> Vec<ToolDefinition> {
        let mut out: Vec<ToolDefinition> = self
            .direct
            .iter()
            .filter(|(_, tool)| tool.advertised(ctx))
            .map(|(name, tool)| {
                let mut definition = tool.definition(ctx);
                definition.name = name.clone();
                definition
            })
            .collect();
        if let Some(search) = &self.search {
            out.push(search.search_definition());
            out.push(search.describe_definition());
            out.push(search.call_definition());
        }
        if self.execute_enabled {
            if let Some(execute) = execute {
                out.push(execute);
            }
        }
        out
    }

    /// [`Snapshot::definitions`] filtered by an agent's tool preset (HO-09). A tool the
    /// preset hides is also refused at call time through the advertised-name set.
    pub fn definitions_selected(
        &self,
        ctx: &DefinitionContext,
        execute: Option<ToolDefinition>,
        selection: Option<&crate::tool::ToolSelection>,
    ) -> Vec<ToolDefinition> {
        let definitions = self.definitions(ctx, execute);
        match selection {
            None => definitions,
            Some(selection) => definitions.into_iter().filter(|definition| selection.allows(&definition.name)).collect(),
        }
    }

    /// Registered (pre-hook) definitions.
    pub fn registered_definitions(&self) -> Vec<ToolDefinition> {
        self.definitions(&DefinitionContext::default(), None)
    }

    /// CodeMode tool definitions (for the catalog).
    pub fn codemode_definitions(&self) -> Vec<(ToolDefinition, crate::tool::ToolOptions)> {
        self.codemode
            .iter()
            .map(|(name, tool)| {
                let mut definition = tool.definition(&DefinitionContext::default());
                definition.name = name.clone();
                (definition, tool.options())
            })
            .collect()
    }

    pub fn direct_tool(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.direct.iter().find(|(n, _)| n == name).map(|(_, t)| t.clone())
    }

    pub fn codemode_tool(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.codemode.iter().find(|(n, _)| n == name).map(|(_, t)| t.clone())
    }

    /// Tool names models carry over from other harnesses (`plugin/tool-input-repair.ts` `aliases`), used only when
    /// no registered tool has the called name: the registered tool the call runs as.
    pub fn alias(&self, name: &str) -> Option<&'static str> {
        const ALIASES: &[(&str, &str)] = &[("bash", "shell")];
        if name == "execute" || self.registered.iter().any(|(n, _)| n == name) {
            return None;
        }
        let (_, target) = ALIASES.iter().find(|(from, _)| *from == name)?;
        self.registered.iter().any(|(n, _)| n == target).then_some(*target)
    }

    /// The `opencode.tool.input.repair` hook (`plugin/tool-input-repair.ts`): `input` repaired
    /// against the registered input schema of the tool named `name`. The outer CodeMode `execute`
    /// tool is not registered, so its input (and an unknown tool's) is left alone.
    pub fn repair_input(&self, name: &str, input: &mut Value) {
        if name == "execute" {
            return;
        }
        let Some((_, tool)) = self.registered.iter().find(|(n, _)| n == name) else { return };
        let schema = tool.definition(&DefinitionContext::default()).input_schema;
        *input = crate::repair::repair_input(input, &schema);
    }

    /// `Snapshot.execute` for a direct tool call. `advertised` = names that survived the
    /// session hooks for this request. The CodeMode `execute` tool is handled by core.
    pub async fn execute(
        &self,
        name: &str,
        input: Value,
        ctx: ToolContext,
        advertised: Option<&HashSet<String>>,
        hooks: &dyn ExecuteHooks,
    ) -> Result<ToolResult, ToolError> {
        if let Some(search) = self.search.clone() {
            match name {
                TOOL_SEARCH => return search.execute_search(&input),
                TOOL_DESCRIBE => return search.execute_describe(&input),
                TOOL_CALL => return self.execute_bridged(&search, input, ctx, hooks).await,
                _ => {}
            }
        }
        ctx.host.team_tool_authorize(
            &ctx.session_id,
            "plugin.execute_hooks",
            hooks.team_capability(),
        ).await.map_err(|m| ToolError::new(format!("TEAM_TOOL_DENIED: {m}")))?;
        let mut tool_name = name.to_string();
        let mut input = input;
        if let Some(tool) = self.direct_tool(&tool_name) {
            input = tool.prepare_input(input);
        }
        hooks.before(&mut tool_name, &mut input, &ctx).await?;
        if let Some(advertised) = advertised {
            if !advertised.contains(&tool_name) && self.direct_tool(&tool_name).is_some() {
                return Err(ToolError::new(format!("Tool is not available for this request: {tool_name}")));
            }
        }
        let Some(tool) = self.direct_tool(&tool_name) else {
            return Err(ToolError::new(format!(
                "No tool named \"{tool_name}\" is currently available. Please use a tool from the available tool list."
            )));
        };
        execute_tool(tool.as_ref(), &tool_name, input, ctx, hooks).await
    }

    /// `tool_call`: run each named deferred tool through the normal execution path, so its
    /// permission asserts, plugin hooks and team capability checks see the real tool name.
    async fn execute_bridged(
        &self,
        search: &ToolSearch,
        input: Value,
        ctx: ToolContext,
        hooks: &dyn ExecuteHooks,
    ) -> Result<ToolResult, ToolError> {
        #[derive(serde::Deserialize)]
        struct Calls {
            calls: Vec<Call>,
        }
        #[derive(serde::Deserialize)]
        struct Call {
            name: String,
            #[serde(default)]
            arguments: Value,
        }
        let calls: Calls = crate::tool::decode(input)?;
        if calls.calls.is_empty() {
            return Err(ToolError::new("calls must not be empty"));
        }
        let mut texts = Vec::new();
        let mut outputs = Vec::new();
        for call in calls.calls {
            let mut name = call.name;
            let mut arguments = call.arguments;
            let tool = search
                .tool(&name)
                .map(|deferred| deferred.tool.clone())
                .or_else(|| self.direct_tool(&name));
            let Some(tool) = tool else {
                return Err(ToolError::new(format!(
                    "No tool named \"{name}\" is available to tool_call. Search the deferred tools first."
                )));
            };
            arguments = tool.prepare_input(arguments);
            // The hooks run on the real name, exactly as a direct call's would.
            hooks.before(&mut name, &mut arguments, &ctx).await?;
            let result = execute_tool(tool.as_ref(), &name, arguments, ctx.clone(), hooks).await?;
            let text = result.text_content();
            texts.push(format!("{name}:\n{text}"));
            outputs.push(result.output.unwrap_or(Value::String(text)));
        }
        Ok(ToolResult::text(texts.join("\n\n")).with_output(Value::Array(outputs)))
    }
}

/// Validate, execute, apply `execute.after`, normalize content and images.
pub async fn execute_tool(tool: &dyn Tool, name: &str, input: Value, ctx: ToolContext, hooks: &dyn ExecuteHooks) -> Result<ToolResult, ToolError> {
    ctx.host.team_tool_authorize(
        &ctx.session_id,
        "plugin.execute_hooks",
        hooks.team_capability(),
    ).await.map_err(|m| ToolError::new(format!("TEAM_TOOL_DENIED: {m}")))?;
    let limits = ctx.config.image;
    let hook_ctx = ctx.clone();
    let mut result = run(tool, name, input.clone(), ctx).await;
    hooks.after(name, &input, &mut result, &hook_ctx).await;
    let mut result = result?;
    result.content = crate::image::normalize_content(normalize_content(result.content, result.output.as_ref()), &limits);
    Ok(result)
}

/// `runtime.execute`: decode input, run, normalize content (no hooks, no image normalization).
pub async fn run(tool: &dyn Tool, name: &str, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
    let issues = tool.validate(&input);
    if !issues.is_empty() {
        return Err(ToolError::new(validate::format_input_issues(name, &issues, &input)));
    }
    ctx.host
        .team_tool_authorize(&ctx.session_id, name, tool.team_capability())
        .await
        .map_err(|message| ToolError::new(format!("TEAM_TOOL_DENIED: {message}")))?;
    let cancel = ctx.cancel.clone();
    let result = tokio::select! {
        result = tool.execute(input, ctx) => result,
        _ = cancel.cancelled() => Err(ToolError::interrupted()),
    }?;
    Ok(ToolResult { content: normalize_content(result.content, result.output.as_ref()), ..result })
}

/// `normalizeContent`: empty content becomes the stringified output.
pub fn normalize_content(content: Vec<ToolContent>, output: Option<&Value>) -> Vec<ToolContent> {
    if !content.is_empty() {
        return content;
    }
    let text = match output {
        Some(Value::String(s)) => s.clone(),
        Some(value) => serde_json::to_string(value).unwrap_or_default(),
        None => String::new(),
    };
    vec![ToolContent::Text { text }]
}

/// Effective names of the definitions advertised to a request.
pub fn advertised_names(definitions: &[ToolDefinition]) -> HashSet<String> {
    definitions.iter().map(|d| d.name.clone()).collect()
}

/// Convenience map of effective name → tool.
pub fn by_name(tools: &[(String, Arc<dyn Tool>)]) -> HashMap<String, Arc<dyn Tool>> {
    tools.iter().cloned().collect()
}

// ---------------------------------------------------------------------------------------------
// Deferred tool disclosure (HO-08)
// ---------------------------------------------------------------------------------------------

/// Bridge tool names, reserved while deferred disclosure is on.
pub const TOOL_SEARCH: &str = "tool_search";
pub const TOOL_DESCRIBE: &str = "tool_describe";
pub const TOOL_CALL: &str = "tool_call";
const BRIDGE_NAMES: [&str; 3] = [TOOL_SEARCH, TOOL_DESCRIBE, TOOL_CALL];

/// Default token budget of the manifest attached to `tool_search`.
pub const TOOL_SEARCH_MANIFEST_TOKENS: usize = 1_200;

/// `tools.tool_search`: the deferred-disclosure settings of one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolSearchConfig {
    /// Token budget of the manifest attached to `tool_search`.
    pub manifest_tokens: usize,
}

impl Default for ToolSearchConfig {
    fn default() -> Self {
        Self { manifest_tokens: TOOL_SEARCH_MANIFEST_TOKENS }
    }
}

/// One deferred tool: everything the search, the description and the call need.
#[derive(Clone)]
pub struct DeferredTool {
    pub name: String,
    /// The namespace/server it belongs to.
    pub server: String,
    pub description: String,
    pub parameters: Vec<String>,
    pub schema: Value,
    pub tool: Arc<dyn Tool>,
}

/// The deferred-disclosure state of one request: the index, the tiered manifest and the bridge.
#[derive(Clone)]
pub struct ToolSearch {
    pub tools: Vec<DeferredTool>,
    /// The manifest text attached to `tool_search`'s description.
    pub manifest: String,
    pub manifest_tokens: usize,
    pub budget: usize,
    index: SearchIndex,
}

impl ToolSearch {
    /// Build the index and the manifest from the tools a snapshot deferred. `namespaces` is the
    /// existing namespace tree (its descriptions are the per-server lines of the last tier).
    pub fn build(tools: Vec<(String, Arc<dyn Tool>)>, namespaces: &[Namespace], budget: usize) -> ToolSearch {
        let tools: Vec<DeferredTool> = tools
            .into_iter()
            .map(|(name, tool)| {
                let definition = tool.definition(&DefinitionContext::default());
                let parameters: Vec<String> = definition
                    .input_schema
                    .get("properties")
                    .and_then(Value::as_object)
                    .map(|properties| properties.keys().cloned().collect())
                    .unwrap_or_default();
                DeferredTool {
                    server: tool.options().namespace.unwrap_or_else(|| "other".into()),
                    name,
                    description: definition.description,
                    parameters,
                    schema: definition.input_schema,
                    tool,
                }
            })
            .collect();
        let index = SearchIndex::build(&tools);
        let manifest = deferred_manifest(&tools, namespaces, budget);
        let manifest_tokens = estimate_tokens(&manifest);
        ToolSearch { tools, manifest, manifest_tokens, budget, index }
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// BM25 hits over the deferred tools: `(tool index, score)`, best first, ties by name.
    pub fn search(&self, queries: &[String], limit: usize) -> Vec<(usize, f64)> {
        let limit = limit.clamp(1, 20);
        let mut best = vec![0.0f64; self.tools.len()];
        for query in queries {
            let terms = tokenize(query);
            if terms.is_empty() {
                continue;
            }
            for (index, score) in best.iter_mut().enumerate() {
                let score_here = self.index.score(index, &terms);
                if score_here > *score {
                    *score = score_here;
                }
            }
        }
        let mut hits: Vec<(usize, f64)> = best.into_iter().enumerate().filter(|(_, score)| *score > 0.0).collect();
        hits.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| self.tools[a.0].name.cmp(&self.tools[b.0].name)));
        hits.truncate(limit);
        hits
    }

    pub fn tool(&self, name: &str) -> Option<&DeferredTool> {
        self.tools.iter().find(|tool| tool.name == name)
    }

    fn search_definition(&self) -> ToolDefinition {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "queries": {"type": "array", "items": {"type": "string"}, "minItems": 1,
                    "description": "Search terms: tool name, server, description words or parameter names."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 20, "description": "Maximum results (default 5)."}
            },
            "required": ["queries"],
            "additionalProperties": false
        });
        ToolDefinition::new(
            TOOL_SEARCH,
            format!("Find a deferred tool by name, server, description or parameter name, then call it with `tool_call`.\n\n{}", self.manifest),
            schema,
        )
    }

    fn describe_definition(&self) -> ToolDefinition {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {"names": {"type": "array", "items": {"type": "string"}, "minItems": 1,
                "description": "Effective tool names returned by tool_search."}},
            "required": ["names"],
            "additionalProperties": false
        });
        ToolDefinition::new(TOOL_DESCRIBE, "Show the description and input schema of deferred tools by name.", schema)
    }

    fn call_definition(&self) -> ToolDefinition {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {"calls": {"type": "array", "minItems": 1, "items": {
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "Effective tool name."},
                    "arguments": {"type": "object", "additionalProperties": {}, "description": "The tool's input."}
                },
                "required": ["name"],
                "additionalProperties": false
            }}},
            "required": ["calls"],
            "additionalProperties": false
        });
        ToolDefinition::new(
            TOOL_CALL,
            "Call deferred tools by name. Each runs with its normal permissions, hooks and guards, as if it had been advertised directly.",
            schema,
        )
    }

    fn execute_search(&self, input: &Value) -> Result<ToolResult, ToolError> {
        #[derive(serde::Deserialize)]
        struct Input {
            queries: Vec<String>,
            #[serde(default)]
            limit: Option<usize>,
        }
        let input: Input = crate::tool::decode(input.clone())?;
        if input.queries.is_empty() {
            return Err(ToolError::new("queries must not be empty"));
        }
        let hits = self.search(&input.queries, input.limit.unwrap_or(5));
        if hits.is_empty() {
            return Ok(ToolResult::text(
                "No deferred tool matches. Try a server name, a tool name or a parameter name.",
            ));
        }
        let text = hits
            .iter()
            .map(|(index, score)| {
                let tool = &self.tools[*index];
                format!("{} ({}) [{:.2}]\n{}", tool.name, tool.server, score, first_line(&tool.description))
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let output = Value::Array(
            hits.iter()
                .map(|(index, score)| {
                    let tool = &self.tools[*index];
                    serde_json::json!({"name": tool.name, "server": tool.server, "score": score, "description": first_line(&tool.description)})
                })
                .collect(),
        );
        Ok(ToolResult::text(text).with_output(output))
    }

    fn execute_describe(&self, input: &Value) -> Result<ToolResult, ToolError> {
        #[derive(serde::Deserialize)]
        struct Input {
            names: Vec<String>,
        }
        let input: Input = crate::tool::decode(input.clone())?;
        if input.names.is_empty() {
            return Err(ToolError::new("names must not be empty"));
        }
        let mut blocks = Vec::new();
        let mut missing = Vec::new();
        for name in &input.names {
            match self.tool(name) {
                Some(tool) => blocks.push(format!(
                    "{} ({})\n{}\nInput schema:\n{}",
                    tool.name,
                    tool.server,
                    first_line(&tool.description),
                    serde_json::to_string_pretty(&tool.schema).unwrap_or_default()
                )),
                None => missing.push(name.clone()),
            }
        }
        if !missing.is_empty() {
            blocks.push(format!("Not a deferred tool: {}", missing.join(", ")));
        }
        Ok(ToolResult::text(blocks.join("\n\n")))
    }
}

/// The token estimate used for manifest budgets: four characters per token, rounded up.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.chars().count() <= 120 {
        line.to_string()
    } else {
        format!("{}...", line.chars().take(117).collect::<String>())
    }
}

/// The tiered manifest: names + descriptions while they fit, then names only, then one line per
/// server. The last tier is cut to the budget rather than ever exceeding it.
fn deferred_manifest(tools: &[DeferredTool], namespaces: &[Namespace], budget: usize) -> String {
    let mut by_server: BTreeMap<&str, Vec<&DeferredTool>> = BTreeMap::new();
    for tool in tools {
        by_server.entry(tool.server.as_str()).or_default().push(tool);
    }
    let intro = "Deferred tools are not advertised directly.";
    let descriptions = format!(
        "{intro}\nAvailable (name: description):\n{}",
        tools.iter().map(|tool| format!("- {}: {}\n", tool.name, first_line(&tool.description))).collect::<String>()
    );
    let names = format!(
        "{intro}\nAvailable (names only):\n{}",
        tools.iter().map(|tool| format!("- {}\n", tool.name)).collect::<String>()
    );
    let servers = format!(
        "{intro}\nServers:\n{}",
        by_server
            .iter()
            .map(|(server, tools)| {
                let description = namespaces
                    .iter()
                    .find(|namespace| namespace.name == *server)
                    .map(|namespace| first_line(&namespace.description))
                    .unwrap_or_default();
                if description.is_empty() {
                    format!("- {server}: {} tools\n", tools.len())
                } else {
                    format!("- {server}: {} tools ({description})\n", tools.len())
                }
            })
            .collect::<String>()
    );
    for tier in [&descriptions, &names, &servers] {
        if estimate_tokens(tier) <= budget {
            return tier.clone();
        }
    }
    servers.chars().take(budget.saturating_mul(4)).collect()
}

/// Split text into lowercase search terms: on non-alphanumerics and at camel-case boundaries.
fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut previous_lower = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if c.is_uppercase() && previous_lower && !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            previous_lower = c.is_lowercase() || c.is_ascii_digit();
            current.push(c.to_ascii_lowercase());
        } else {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            previous_lower = false;
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out.retain(|term| term.chars().count() >= 2);
    out
}

#[derive(Clone, Default)]
struct SearchDoc {
    terms: Vec<String>,
    length: usize,
}

/// BM25 (k1 = 1.2, b = 0.75) over name, server, description and parameter names.
#[derive(Clone, Default)]
struct SearchIndex {
    docs: Vec<SearchDoc>,
    document_frequency: HashMap<String, usize>,
    average_length: f64,
}

impl SearchIndex {
    fn build(tools: &[DeferredTool]) -> SearchIndex {
        let docs: Vec<SearchDoc> = tools
            .iter()
            .map(|tool| {
                let text = format!("{} {} {} {}", tool.name, tool.server, tool.description, tool.parameters.join(" "));
                let terms = tokenize(&text);
                SearchDoc { length: terms.len(), terms }
            })
            .collect();
        let mut document_frequency: HashMap<String, usize> = HashMap::new();
        for doc in &docs {
            let unique: HashSet<&String> = doc.terms.iter().collect();
            for term in unique {
                *document_frequency.entry(term.clone()).or_default() += 1;
            }
        }
        let average_length =
            if docs.is_empty() { 0.0 } else { docs.iter().map(|doc| doc.length).sum::<usize>() as f64 / docs.len() as f64 };
        SearchIndex { docs, document_frequency, average_length }
    }

    fn score(&self, index: usize, query: &[String]) -> f64 {
        const K1: f64 = 1.2;
        const B: f64 = 0.75;
        let n = self.docs.len() as f64;
        let doc = &self.docs[index];
        let mut score = 0.0;
        for term in query {
            let frequency = doc.terms.iter().filter(|candidate| *candidate == term).count() as f64;
            if frequency == 0.0 {
                continue;
            }
            let frequency_in_documents = *self.document_frequency.get(term).unwrap_or(&0) as f64;
            let idf = (1.0 + (n - frequency_in_documents + 0.5) / (frequency_in_documents + 0.5)).ln();
            let length_norm = 1.0 - B + B * doc.length as f64 / self.average_length.max(1.0);
            score += idf * frequency * (K1 + 1.0) / (frequency + K1 * length_norm);
        }
        score
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{PermissionError, PermissionRequest, ToolHost};
    use crate::tool::{CORE_TOOLS, ToolConfig, ToolContext, ToolOptions};
    use async_trait::async_trait;
    use serde_json::json;

    struct Fake {
        name: String,
        namespace: Option<String>,
        description: String,
        schema: Value,
        /// `(action, resource)` the tool asked the host for, when it runs.
        permissions: Option<Arc<std::sync::Mutex<Vec<(String, String)>>>>,
    }

    #[async_trait]
    impl Tool for Fake {
        fn name(&self) -> &str {
            &self.name
        }
        fn options(&self) -> ToolOptions {
            ToolOptions { namespace: self.namespace.clone(), permission: None, codemode: self.namespace.is_some(), pinned: false }
        }
        fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
            ToolDefinition::new(self.name.clone(), self.description.clone(), self.schema.clone())
        }
        async fn execute(&self, _input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
            if let Some(recorded) = &self.permissions {
                let resource = format!("res-{}", self.name);
                let request = ctx.permission("fake_action", vec![resource.clone()], Some(vec!["*".into()]), None);
                ctx.host.ask_permission(request).await.map_err(|error| ToolError::new(format!("{error:?}")))?;
                recorded.lock().unwrap().push(("fake_action".into(), resource));
            }
            Ok(ToolResult::text(format!("ran {}", self.name)))
        }
    }

    fn fake(name: &str, namespace: Option<&str>, description: &str) -> Arc<dyn Tool> {
        Arc::new(Fake {
            name: name.into(),
            namespace: namespace.map(String::from),
            description: description.into(),
            schema: json!({"type": "object", "properties": {"query": {"type": "string"}}}),
            permissions: None,
        })
    }

    fn registry() -> Registry {
        let mut registry = Registry::new();
        registry.add(fake("read", None, "Read a file")).unwrap();
        registry.add(fake("search", Some("github"), "Search issues and pull requests")).unwrap();
        registry.add(fake("post", Some("slack"), "Post a message to a channel")).unwrap();
        registry.add(fake("query", Some("database"), "Run a SQL query")).unwrap();
        registry
    }

    /// The bridge targets the direct case: CodeMode's `execute` is not advertised.
    fn no_execute() -> Vec<PermissionRule> {
        vec![PermissionRule { action: "execute".into(), resource: "*".into(), effect: rally_schema::Effect::Deny }]
    }

    fn search() -> ToolSearch {
        registry().snapshot_with(&no_execute(), Some(ToolSearchConfig::default())).search.unwrap()
    }

    #[test]
    fn core_builtins_stay_eager_and_namespaced_tools_are_deferred() {
        let snapshot = registry().snapshot_with(&no_execute(), Some(ToolSearchConfig::default()));
        let direct: Vec<&str> = snapshot.direct.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(direct, ["read"]);
        let deferred: Vec<&str> = snapshot.search.as_ref().unwrap().tools.iter().map(|tool| tool.name.as_str()).collect();
        assert_eq!(deferred, ["database_query", "github_search", "slack_post"]);
        // The deferred schemas are not in the request: only the eager tool and the three bridge tools.
        let definitions = snapshot.definitions(&DefinitionContext::default(), None);
        let names: Vec<&str> = definitions.iter().map(|definition| definition.name.as_str()).collect();
        assert_eq!(names, ["read", TOOL_SEARCH, TOOL_DESCRIBE, TOOL_CALL]);
        assert!(!names.contains(&"github_search"));
    }

    #[test]
    fn disabling_search_restores_the_eager_behaviour() {
        let eager = registry().snapshot(&no_execute());
        assert!(eager.search.is_none());
        // Without search (and without CodeMode's execute) the MCP tools are direct, as before.
        assert!(eager.direct.iter().any(|(name, _)| name == "github_search"));
        let searched = registry().snapshot_with(&no_execute(), Some(ToolSearchConfig::default()));
        assert!(searched.search.is_some());
        assert!(!searched.direct.iter().any(|(name, _)| name == "github_search"));
    }

    #[test]
    fn the_manifest_falls_back_by_tier_within_its_budget() {
        let tools: Vec<(String, Arc<dyn Tool>)> = vec![
            ("github_search".into(), fake("github_search", Some("github"), "Search issues and pull requests")),
            ("slack_post".into(), fake("slack_post", Some("slack"), "Post a message to a channel")),
        ];
        let mut previous = 0;
        for budget in [1usize, 5, 10, 20, 40, 80, 160, 1_000] {
            let search = ToolSearch::build(tools.clone(), &[], budget);
            assert!(estimate_tokens(&search.manifest) <= budget, "budget {budget}: {}", search.manifest);
            assert!(search.manifest.len() >= previous, "budget {budget} shrinks the manifest");
            previous = search.manifest.len();
        }
        let rich = ToolSearch::build(tools.clone(), &[], 1_000);
        assert!(rich.manifest.contains("Search issues and pull requests"), "{}", rich.manifest);
        let middle = ToolSearch::build(tools.clone(), &[], 30);
        assert!(middle.manifest.contains("github_search"), "{}", middle.manifest);
        assert!(!middle.manifest.contains("Search issues and pull requests"), "{}", middle.manifest);
    }

    #[test]
    fn bm25_finds_by_name_server_description_and_parameter() {
        let search = search();
        let top = |query: &str| search.search(&[query.to_string()], 1).first().map(|(index, _)| search.tools[*index].name.clone());
        assert_eq!(top("github"), Some("github_search".into()), "server name");
        assert_eq!(top("slack"), Some("slack_post".into()), "server name");
        assert_eq!(top("message"), Some("slack_post".into()), "description");
        assert_eq!(top("SQL"), Some("database_query".into()), "description, case-insensitive");
        assert_eq!(top("query"), Some("database_query".into()), "parameter and name");
        assert!(search.search(&["nothing-matches-this".into()], 5).is_empty());
    }

    #[test]
    fn a_preset_agent_advertises_a_smaller_schema_total() {
        use crate::tool::{ToolPreset, ToolSelection};
        let snapshot = registry().snapshot(&no_execute());
        let ctx = DefinitionContext::default();
        let full = snapshot.definitions(&ctx, None);
        let selection = ToolSelection { preset: ToolPreset::Core, ..Default::default() };
        let core = snapshot.definitions_selected(&ctx, None, Some(&selection));
        let bytes = |definitions: &[ToolDefinition]| {
            definitions.iter().map(|definition| serde_json::to_vec(&definition.input_schema).unwrap().len()).sum::<usize>()
        };
        assert!(bytes(&core) < bytes(&full), "{} vs {}", bytes(&core), bytes(&full));
        assert!(core.iter().all(|definition| CORE_TOOLS.contains(&definition.name.as_str())), "{:?}", core.iter().map(|d| &d.name).collect::<Vec<_>>());
        assert!(full.len() > core.len());
    }

    #[derive(Default)]
    struct Recording {
        seen: Arc<std::sync::Mutex<Vec<(String, Vec<String>)>>>,
    }

    #[async_trait]
    impl ToolHost for Recording {
        async fn ask_permission(&self, request: PermissionRequest) -> Result<(), PermissionError> {
            self.seen.lock().unwrap().push((request.action.clone(), request.resources.clone()));
            Ok(())
        }
    }

    fn context(dir: &std::path::Path, host: Arc<dyn ToolHost>) -> ToolContext {
        let mut global = rally_util::Global::resolve();
        global.data = dir.join(".data");
        global.bin = dir.join(".bin");
        global.home = dir.join(".home");
        ToolContext {
            session_id: "ses_test".into(),
            message_id: "msg_test".into(),
            call_id: "call_1".into(),
            agent: "build".into(),
            directory: dir.to_path_buf(),
            worktree: dir.to_path_buf(),
            project_id: "prj".into(),
            workspace_id: None,
            global: Arc::new(global),
            cancel: tokio_util::sync::CancellationToken::new(),
            stop: Default::default(),
            progress: Arc::new(|_| {}),
            config: Arc::new(ToolConfig::default()),
            host,
        }
    }

    #[tokio::test]
    async fn tool_call_unwraps_to_the_real_tool_and_its_permission() {
        let dir = tempfile::tempdir().unwrap();
        let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
        let host = Arc::new(Recording::default());
        let mut registry = Registry::new();
        registry
            .add(Arc::new(Fake {
                name: "search".into(),
                namespace: Some("github".into()),
                description: "Search issues".into(),
                schema: json!({"type": "object", "properties": {}}),
                permissions: Some(recorded.clone()),
            }))
            .unwrap();
        let snapshot = registry.snapshot_with(&no_execute(), Some(ToolSearchConfig::default()));
        let advertised = advertised_names(&snapshot.definitions(&DefinitionContext::default(), None));
        let ctx = context(dir.path(), host.clone());
        let result = snapshot
            .execute(
                TOOL_CALL,
                json!({"calls": [{"name": "github_search", "arguments": {}}]}),
                ctx,
                Some(&advertised),
                &NoHooks,
            )
            .await
            .unwrap();
        assert!(result.text_content().contains("ran search"), "{result:?}");
        assert_eq!(*recorded.lock().unwrap(), [("fake_action".to_string(), "res-search".to_string())]);
        let seen = host.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, "fake_action", "the host sees the real tool's permission, not tool_call's");
        assert_eq!(seen[0].1, ["res-search".to_string()]);
    }

    #[tokio::test]
    async fn a_search_and_describe_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(Recording::default());
        let snapshot = registry().snapshot_with(&no_execute(), Some(ToolSearchConfig::default()));
        let ctx = context(dir.path(), host);
        let found = snapshot.execute(TOOL_SEARCH, json!({"queries": ["github"]}), ctx.clone(), None, &NoHooks).await.unwrap();
        assert!(found.text_content().contains("github_search"), "{}", found.text_content());
        let described = snapshot.execute(TOOL_DESCRIBE, json!({"names": ["github_search"]}), ctx, None, &NoHooks).await.unwrap();
        assert!(described.text_content().contains("Search issues and pull requests"), "{}", described.text_content());
    }
}
