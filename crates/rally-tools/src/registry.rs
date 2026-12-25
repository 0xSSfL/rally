//! Tool registry, request snapshots and execution (`core/src/tool.ts`, `core/src/tool/runtime.ts`).

use std::collections::{HashMap, HashSet};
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
        if self.execute_enabled {
            if let Some(execute) = execute {
                out.push(execute);
            }
        }
        out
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
}

/// Validate, execute, apply `execute.after`, normalize content and images, and enforce the
/// aggregate research publication budget.
pub async fn execute_tool(tool: &dyn Tool, name: &str, input: Value, ctx: ToolContext, hooks: &dyn ExecuteHooks) -> Result<ToolResult, ToolError> {
    ctx.host.team_tool_authorize(
        &ctx.session_id,
        "plugin.execute_hooks",
        hooks.team_capability(),
    ).await.map_err(|m| ToolError::new(format!("TEAM_TOOL_DENIED: {m}")))?;
    let limits = ctx.config.image;
    let hook_ctx = ctx.clone();
    let dispatch = tool.research_dispatch(name, &input);
    let mut result = run(tool, name, input.clone(), ctx).await;
    let before_hook_bytes = match &result {
        Ok(ok) => text_bytes(&ok.content),
        Err(_) => 0,
    };
    hooks.after(name, &input, &mut result, &hook_ctx).await;
    let mut result = result?;
    result.content = crate::image::normalize_content(normalize_content(result.content, result.output.as_ref()), &limits);
    let nested = hook_ctx.host.research_nested(&hook_ctx.call_id);
    if !nested {
        if dispatch.is_research() {
            // A direct research after-hook may rewrite the already-bounded content. Only the
            // growth beyond what was charged is new publication; nested program calls are
            // excluded because their payload stays internal to the JS.
            let grown = text_bytes(&result.content).saturating_sub(before_hook_bytes);
            if grown > 0 {
                let grant = hook_ctx
                    .host
                    .research_publish(crate::research::ResearchPublication {
                        session_id: hook_ctx.session_id.clone(),
                        message_id: hook_ctx.message_id.clone(),
                        call_id: hook_ctx.call_id.clone(),
                        inline_bytes: grown,
                    })
                    .await;
                if !grant.unbounded && grant.granted < grown {
                    result.content.retain(|part| !matches!(part, ToolContent::Text { .. }));
                    result.content.push(ToolContent::Text { text: crate::research::publication_omission(grown) });
                }
            }
        } else if name == CODEMODE_EXECUTE {
            // The outermost Code Mode result is where a program publishes whatever it derived
            // from nested research (structured hits, raw fetch bodies, plugin rewrites).
            bound_publication(&mut result, hook_ctx.host.as_ref(), &hook_ctx.session_id, &hook_ctx.message_id, &hook_ctx.call_id).await;
        }
    }
    Ok(result)
}

/// Text bytes of a tool result's content.
fn text_bytes(content: &[ToolContent]) -> usize {
    content
        .iter()
        .map(|part| match part {
            ToolContent::Text { text } => text.len(),
            _ => 0,
        })
        .sum()
}

/// The reserved CodeMode tool name: its result is the model-visible publication of a program.
const CODEMODE_EXECUTE: &str = "execute";

/// Charge one outermost publication against the turn's aggregate evidence and, when it does not
/// fit, replace the text payload with an explicit recoverable omission. Non-text parts, IDs and
/// the structured `output` are preserved.
async fn bound_publication(result: &mut ToolResult, host: &dyn crate::host::ToolHost, session_id: &str, message_id: &str, call_id: &str) {
    let inline_bytes = text_bytes(&result.content);
    if inline_bytes == 0 {
        return;
    }
    let grant = host
        .research_publish(crate::research::ResearchPublication {
            session_id: session_id.to_string(),
            message_id: message_id.to_string(),
            call_id: call_id.to_string(),
            inline_bytes,
        })
        .await;
    if grant.unbounded || grant.granted >= inline_bytes {
        return;
    }
    // Never a blind prefix trim: a program's JSON or a quotation would lose meaning. Drop the
    // whole text payload and point at the stored sources instead.
    result.content.retain(|part| !matches!(part, ToolContent::Text { .. }));
    result.content.push(ToolContent::Text { text: crate::research::publication_omission(inline_bytes) });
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
    // Nested calls run inside a program: their full structured output must stay available to
    // the JS that filters it, and their evidence is accounted at the outer publication.
    let nested = ctx.host.research_nested(&ctx.call_id);
    // The actual disposition, after hooks/aliases/renames and for nested Code Mode calls too:
    // admission and evidence accounting must not trust the model's surface name. A tool that
    // answers locally still gets bounded evidence, but no network attempt or round.
    let dispatch = tool.research_dispatch(name, &input);
    // Settles the call exactly once even if this future is dropped (task abort) or panics.
    let mut settle = dispatch.is_research().then(|| SettleCall::new(ctx.host.clone(), ctx.session_id.clone(), ctx.call_id.clone()));
    let admission = match dispatch {
        crate::research::ResearchDispatch::None => None,
        crate::research::ResearchDispatch::Local(operation)
        | crate::research::ResearchDispatch::Network(operation) => {
            let local = !dispatch.is_network();
            let request = crate::research::ResearchRequest {
                session_id: ctx.session_id.clone(),
                message_id: ctx.message_id.clone(),
                call_id: ctx.call_id.clone(),
                operation,
                local,
            };
            let cancel = ctx.cancel.clone();
            let admission = tokio::select! {
                admission = ctx.host.research_admit(request) => admission,
                _ = cancel.cancelled() => {
                    if let Some(settle) = settle.as_mut() {
                        settle.finish(crate::research::ResearchOutcome::Cancelled);
                    }
                    return Err(ToolError::interrupted());
                }
            };
            match admission {
                crate::research::ResearchAdmission::Admitted(permit) => Some(permit),
                crate::research::ResearchAdmission::Deferred { limit, detail } => {
                    // A deferred call is already terminal: the guard's settle is a no-op for it.
                    return Err(not_executed(limit, &detail, operation));
                }
            }
        }
    };
    let cancel = ctx.cancel.clone();
    let host = ctx.host.clone();
    let (session_id, call_id) = (ctx.session_id.clone(), ctx.call_id.clone());
    let mut result = tokio::select! {
        result = tool.execute(input, ctx) => result,
        _ = cancel.cancelled() => Err(ToolError::interrupted()),
    };
    if dispatch.is_research() {
        if !nested
            && let Ok(ok) = &mut result
        {
            let inline_bytes: usize = ok
                .content
                .iter()
                .map(|part| match part {
                    ToolContent::Text { text } => text.len(),
                    _ => 0,
                })
                .sum();
            let research_metadata = ok
                .metadata
                .as_ref()
                .and_then(crate::research::ResearchMetadata::from_metadata);
            let source = research_metadata.as_ref().and_then(|metadata| metadata.source());
            let declared_envelope = research_metadata
                .as_ref()
                .and_then(|metadata| metadata.envelope_bytes)
                .map(|bytes| usize::try_from(bytes).unwrap_or(usize::MAX));
            let grant = host
                .research_evidence(crate::research::EvidenceRequest {
                    session_id: session_id.clone(),
                    call_id: call_id.clone(),
                    operation: dispatch.operation().expect("research operation"),
                    inline_bytes,
                    source: source.clone(),
                })
                .await;
            if !grant.unbounded {
                ok.content = bound_content(
                    std::mem::take(&mut ok.content),
                    grant.granted,
                    grant.envelope,
                    declared_envelope,
                    source.as_ref(),
                );
            }
        }
        if let Some(settle) = settle.as_mut() {
            settle.finish(match &result {
                Ok(_) => crate::research::ResearchOutcome::Completed,
                Err(error) if error.kind == crate::tool::ToolErrorKind::Interrupted => crate::research::ResearchOutcome::Cancelled,
                Err(_) => crate::research::ResearchOutcome::Failed,
            });
        }
    }
    drop(admission);
    result.map(|result| ToolResult { content: normalize_content(result.content, result.output.as_ref()), ..result })
}

/// One explicit terminal outcome for a call that was not executed: never an empty success, and
/// never a silently omitted ID.
fn not_executed(limit: crate::research::ResearchLimit, detail: &str, operation: crate::research::ResearchOperation) -> ToolError {
    let mut message = limit.message(operation);
    if !detail.is_empty() {
        message.push(' ');
        message.push_str(detail);
    }
    ToolError::new(message).with_metadata(crate::research::not_executed_metadata(limit, Some(operation)))
}

/// Settles one admitted call exactly once, even when the execution task is aborted or panics.
struct SettleCall {
    host: Arc<dyn crate::host::ToolHost>,
    session_id: String,
    call_id: String,
    outcome: crate::research::ResearchOutcome,
}

impl SettleCall {
    fn new(host: Arc<dyn crate::host::ToolHost>, session_id: String, call_id: String) -> Self {
        Self { host, session_id, call_id, outcome: crate::research::ResearchOutcome::Interrupted }
    }

    fn finish(&mut self, outcome: crate::research::ResearchOutcome) {
        self.outcome = outcome;
    }
}

impl Drop for SettleCall {
    fn drop(&mut self) {
        self.host.research_settle(crate::research::ResearchSettlement {
            session_id: self.session_id.clone(),
            call_id: self.call_id.clone(),
            outcome: self.outcome,
        });
    }
}

/// Trim inline text to the aggregate evidence budget, keeping every non-text part and appending
/// the explicit omission marker. The envelope allowance is accounted separately. With a stored
/// source, only the mandatory envelope is kept and the rest is pointed at by source ID: a
/// half quotation that loses its qualifier is worse than no inline evidence.
fn bound_content(
    content: Vec<ToolContent>,
    granted: usize,
    envelope: usize,
    declared_envelope: Option<usize>,
    source: Option<&crate::research::ResearchSource>,
) -> Vec<ToolContent> {
    let total: usize = content
        .iter()
        .map(|part| match part {
            ToolContent::Text { text } => text.len(),
            _ => 0,
        })
        .sum();
    let allowance = granted.saturating_add(envelope);
    if total <= allowance {
        return content;
    }
    let keep = if source.is_some() {
        // Without a declared envelope length nothing is known to be mandatory: drop all
        // inline evidence rather than cut a quotation whose qualifier may follow.
        declared_envelope.map(|declared| envelope.min(declared)).unwrap_or(0)
    } else {
        allowance
    };
    let mut remaining = keep;
    let mut kept = 0usize;
    let mut out = Vec::new();
    for part in content {
        match part {
            ToolContent::Text { text } => {
                if remaining == 0 {
                    continue;
                }
                if text.len() <= remaining {
                    remaining -= text.len();
                    kept += text.len();
                    out.push(ToolContent::Text { text });
                } else {
                    let cut = floor_char_boundary(&text, remaining);
                    remaining = 0;
                    kept += cut;
                    out.push(ToolContent::Text { text: text[..cut].to_string() });
                }
            }
            other => out.push(other),
        }
    }
    out.push(ToolContent::Text { text: crate::research::omission_marker(kept, total - kept, source) });
    out
}

/// The largest char boundary at or below `index`.
fn floor_char_boundary(text: &str, index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    let mut end = index;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    end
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

#[cfg(test)]
mod research_tests {
    use super::*;

    #[test]
    fn bound_content_cuts_on_a_char_boundary_and_keeps_the_marker() {
        // Two bytes per `é`: a five-byte grant keeps two whole characters, never half of one.
        let content = vec![ToolContent::Text { text: "é".repeat(10) }];
        let bounded = bound_content(content, 5, 0, None, None);
        match &bounded[0] {
            ToolContent::Text { text } => assert_eq!(text, "éé"),
            other => panic!("expected text, got {other:?}"),
        }
        assert!(bounded.iter().any(|part| matches!(part, ToolContent::Text { text } if text.contains("evidence omitted"))));
    }

    #[test]
    fn bound_content_keeps_non_text_parts() {
        let content = vec![
            ToolContent::Text { text: "abcdef".into() },
            ToolContent::File { uri: "data:text/plain;base64,AA==".into(), mime: "text/plain".into(), name: None },
        ];
        let bounded = bound_content(content, 2, 0, None, None);
        assert!(bounded.iter().any(|part| matches!(part, ToolContent::File { .. })));
    }

    #[test]
    fn bound_content_with_a_source_never_publishes_a_partial_quotation() {
        let source = crate::research::ResearchSource { source_id: "src_x".into(), ..Default::default() };
        // Header is six bytes, then a quotation whose qualifier would be cut.
        let content = vec![ToolContent::Text { text: "HEADER the author does not say this, except in the footnote".into() }];
        let bounded = bound_content(content, 4, 6, Some(6), Some(&source));
        let text: String = bounded
            .iter()
            .filter_map(|part| match part {
                ToolContent::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(text.starts_with("HEADER"), "{text}");
        assert!(!text.contains("the author does not"), "partial quotation survived: {text}");
        assert!(text.contains("src_x"), "the source handle must survive: {text}");
        assert!(text.contains("webfetch"), "{text}");
    }

    #[test]
    fn bound_content_bounds_a_long_header() {
        let source = crate::research::ResearchSource { source_id: "src_h".into(), ..Default::default() };
        let content = vec![ToolContent::Text { text: format!("{}evidence", "H".repeat(600)) }];
        let bounded = bound_content(content, 0, 512, Some(600), Some(&source));
        let text: String = bounded
            .iter()
            .filter_map(|part| match part {
                ToolContent::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(text.matches('H').count() <= 512, "the envelope bound holds for a long header");
        assert!(text.contains("src_h"));
    }
}
