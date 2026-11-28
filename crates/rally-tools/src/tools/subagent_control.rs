//! Control tools for a Lead managing its own subtree: `list_agents`, `send_message`,
//! `interrupt_agent`, `wait_agent`.
//!
//! Every tool here is **upward-authorized**: the caller must be an ancestor of the target, and
//! `list_agents` reveals only the caller's own subtree. The schemas and `advertised()` are hints to
//! the model, not security — the runtime ancestor check in [`descendants`] is the enforcement.
//!
//! Authority placement: Phase C in the plan said it "depends on A's `Backend` seam". A's seam is
//! about *spawn dispatch*, not control; the four tools below own their authority directly, and the
//! only new host surface is [`crate::host::ToolHost::session_event_subscribe`] for `wait_agent`.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use rally_schema::event::Envelope;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::host::{SessionSummary, ToolHost};
use crate::tool::{DefinitionContext, ErrorCause, Tool, ToolContext, ToolDefinition, ToolError, ToolOptions, ToolResult, decode};

pub const LIST_DESCRIPTION: &str =
    "List the agents in your own subtree (all descendants, not siblings or ancestors): each agent's name, sessionID, agent, model, running/idle status and directory. Reports how many are running and the active-agent limit. Read-only.";
pub const SEND_DESCRIPTION: &str =
    "Send a message to one of your descendant agents by name or sessionID. Steers a running child; resumes an idle one. Targets outside your subtree are refused.";
pub const INTERRUPT_DESCRIPTION: &str =
    "Interrupt one of your descendant agents by name or sessionID. Stops its current turn; queued messages survive. Targets outside your subtree are refused.";
pub const WAIT_DESCRIPTION: &str =
    "Wait for a message delivered to your own inbox (a child's completion notice or a steer). Returns the notice or a timeout result, never an error, so you can decide to end your turn. Cancellable.";

/// The default active-agent ceiling, the same one `subagent` uses when
/// `experimental.subagent_max_active` is unset.
const DEFAULT_LIMIT: u64 = 8;

/// `wait_agent` bounds, mirrored in `schemas/subagent_control_wait_agent.json`.
const TIMEOUT_MIN_MS: u64 = 10_000;
const TIMEOUT_MAX_MS: u64 = 3_600_000;
const TIMEOUT_DEFAULT_MS: u64 = 60_000;

/// A session the caller may control: a descendant by `parent_id`, anywhere below the caller.
#[derive(Debug, Clone)]
struct Descendant {
    summary: SessionSummary,
}

/// Breadth-first walk of the caller's subtree, caller excluded.
///
/// `session_children` already drops archived children. The `seen` set prevents a host that reports
/// a cycle from hanging the walk; the caller is always seeded into it so a cycle back to itself is
/// ignored. Breadth-first order puts direct children before grandchildren.
async fn descendants(host: &dyn ToolHost, caller: &str) -> Result<Vec<Descendant>, ToolError> {
    let mut seen = std::collections::HashSet::from([caller.to_string()]);
    let mut queue = std::collections::VecDeque::from([caller.to_string()]);
    let mut out = Vec::new();
    while let Some(id) = queue.pop_front() {
        let children = host.session_children(&id).await.map_err(|m| {
            ToolError::with_cause(format!("Unable to list agents under {id}"), ErrorCause::Error(m))
        })?;
        for child in children {
            if !seen.insert(child.id.clone()) {
                continue;
            }
            out.push(Descendant { summary: child.clone() });
            queue.push_back(child.id);
        }
    }
    Ok(out)
}

/// Resolve `target` by agent name or raw session id among the caller's descendants only.
///
/// A name is only unique among *siblings* (Phase B's rule), so two descendants in different
/// branches can share one. An ambiguous name is refused with the same typed error as an unknown
/// target — guessing which branch the Lead meant is worse than asking it to use a sessionID.
fn resolve<'a>(list: &'a [Descendant], target: &str) -> Result<&'a Descendant, ToolError> {
    let matches: Vec<&Descendant> = list
        .iter()
        .filter(|d| d.summary.id == target || d.summary.name.as_deref() == Some(target))
        .collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(ToolError::new(format!("Unknown agent \"{target}\": it is not in this session's subtree."))),
        many => Err(ToolError::new(format!(
            "Ambiguous agent name \"{target}\": {} descendants use it. Pass a sessionID instead.",
            many.len()
        ))),
    }
}

fn model_text(model: Option<&rally_schema::ModelRef>) -> String {
    match model {
        Some(m) => match &m.variant {
            Some(v) => format!("{}/{}#{v}", m.provider_id, m.id),
            None => format!("{}/{}", m.provider_id, m.id),
        },
        None => String::new(),
    }
}

fn lead_only(ctx: &DefinitionContext) -> bool {
    ctx.session_is_task_root
}

pub struct ListAgentsTool;
pub struct SendMessageTool;
pub struct InterruptAgentTool;
pub struct WaitAgentTool;

#[async_trait]
impl Tool for ListAgentsTool {
    fn name(&self) -> &str {
        "list_agents"
    }

    fn options(&self) -> ToolOptions {
        // Direct, like `subagent`: a Lead calls these one at a time, not from generated code.
        ToolOptions::direct()
    }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("list_agents", LIST_DESCRIPTION, include_str!("../../schemas/subagent_control_list_agents.json"))
    }

    fn advertised(&self, ctx: &DefinitionContext) -> bool {
        lead_only(ctx)
    }

    async fn execute(&self, _input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let list = descendants(ctx.host.as_ref(), &ctx.session_id).await?;
        let limit = ctx.config.subagent_max_active.unwrap_or(DEFAULT_LIMIT);
        let running_futures = list.iter().map(|d| ctx.host.subagent_running(&d.summary.id));
        let running_flags = futures::future::join_all(running_futures).await;
        let mut agents = Vec::with_capacity(list.len());
        let mut running = 0u64;
        for (d, is_running) in list.iter().zip(running_flags) {
            let status = if is_running {
                running += 1;
                "running"
            } else {
                "idle"
            };
            agents.push(json!({
                "name": d.summary.name.clone().unwrap_or_default(),
                "sessionID": d.summary.id.clone(),
                "agent": d.summary.agent.clone().unwrap_or_default(),
                "model": model_text(d.summary.model.as_ref()),
                "status": status,
                "directory": d.summary.directory.clone(),
            }));
        }
        Ok(ToolResult::default().with_output(json!({"running": running, "limit": limit, "agents": agents})))
    }
}

#[derive(Deserialize)]
struct TargetInput {
    target: String,
}

#[derive(Deserialize)]
struct MessageInput {
    target: String,
    text: String,
}

#[async_trait]
impl Tool for SendMessageTool {
    fn name(&self) -> &str {
        "send_message"
    }

    fn options(&self) -> ToolOptions {
        ToolOptions::direct()
    }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("send_message", SEND_DESCRIPTION, include_str!("../../schemas/subagent_control_send_message.json"))
    }

    fn advertised(&self, ctx: &DefinitionContext) -> bool {
        lead_only(ctx)
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: MessageInput = decode(input)?;
        let list = descendants(ctx.host.as_ref(), &ctx.session_id).await?;
        let found = resolve(&list, &input.target)?;
        ctx.host
            .session_prompt(&found.summary.id, &input.text, Some(true))
            .await
            .map_err(|m| ToolError::with_cause(format!("Unable to message {}", input.target), ErrorCause::Error(m)))?;
        Ok(ToolResult::default().with_output(json!({"status": "sent", "sessionID": found.summary.id})))
    }
}

#[async_trait]
impl Tool for InterruptAgentTool {
    fn name(&self) -> &str {
        "interrupt_agent"
    }

    fn options(&self) -> ToolOptions {
        ToolOptions::direct()
    }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("interrupt_agent", INTERRUPT_DESCRIPTION, include_str!("../../schemas/subagent_control_interrupt_agent.json"))
    }

    fn advertised(&self, ctx: &DefinitionContext) -> bool {
        lead_only(ctx)
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: TargetInput = decode(input)?;
        let list = descendants(ctx.host.as_ref(), &ctx.session_id).await?;
        let found = resolve(&list, &input.target)?;
        // The host stops the current turn only; it does not clear the target's inbox.
        ctx.host
            .session_interrupt(&found.summary.id)
            .await
            .map_err(|m| ToolError::with_cause(format!("Unable to interrupt {}", input.target), ErrorCause::Error(m)))?;
        Ok(ToolResult::default().with_output(json!({"status": "interrupted", "sessionID": found.summary.id})))
    }
}

#[derive(Deserialize)]
struct WaitInput {
    #[serde(rename = "timeout_ms")]
    timeout_ms: Option<u64>,
}

/// Whether an envelope is a `session.inbox.delivered` event for `session_id`.
pub fn is_delivery(env: &Envelope, session_id: &str) -> Option<String> {
    if env.kind != "session.inbox.delivered" || env.data.get("sessionID").and_then(Value::as_str) != Some(session_id) {
        return None;
    }
    Some(
        env.data
            .get("inboxID")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

#[async_trait]
impl Tool for WaitAgentTool {
    fn name(&self) -> &str {
        "wait_agent"
    }

    fn options(&self) -> ToolOptions {
        ToolOptions::direct()
    }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("wait_agent", WAIT_DESCRIPTION, include_str!("../../schemas/subagent_control_wait_agent.json"))
    }

    fn advertised(&self, ctx: &DefinitionContext) -> bool {
        lead_only(ctx)
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: WaitInput = decode(input)?;
        let timeout_ms = input.timeout_ms.unwrap_or(TIMEOUT_DEFAULT_MS).clamp(TIMEOUT_MIN_MS, TIMEOUT_MAX_MS);
        let Some(mut receiver) = ctx.host.session_event_subscribe() else {
            // No bus on this host: report a benign timeout rather than a capability error.
            return Ok(wait_timeout(&ctx.session_id));
        };
        let wait = async {
            loop {
                match receiver.recv().await {
                    Ok(env) => {
                        if let Some(inbox_id) = is_delivery(&env, &ctx.session_id) {
                            let mut out = json!({"status": "delivered", "sessionID": ctx.session_id});
                            if !inbox_id.is_empty() {
                                out["inboxID"] = json!(inbox_id);
                            }
                            return ToolResult::default().with_output(out);
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracing::debug!(skipped = n, "wait_agent missed bus events");
                    }
                    Err(broadcast::error::RecvError::Closed) => return wait_timeout(&ctx.session_id),
                }
            }
        };
        let wait = tokio::time::timeout(Duration::from_millis(timeout_ms), wait);
        tokio::select! {
            result = wait => match result {
                Ok(result) => Ok(result),
                Err(_) => Ok(wait_timeout(&ctx.session_id)),
            },
            _ = ctx.cancel.cancelled() => Err(ToolError::interrupted()),
        }
    }
}

fn wait_timeout(session_id: &str) -> ToolResult {
    ToolResult::default().with_output(json!({"status": "timeout", "sessionID": session_id}))
}

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ListAgentsTool),
        Arc::new(SendMessageTool),
        Arc::new(InterruptAgentTool),
        Arc::new(WaitAgentTool),
    ]
}
