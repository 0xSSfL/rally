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

use crate::host::{
    SessionSummary, TeamClaimOperation, TeamMember, ToolHost, TEAM_MAX_MEMBERS, TEAM_MAX_MESSAGE_CHARS,
    TEAM_MESSAGE_BUDGET_DEFAULT, TEAM_WAKEUP_BUDGET_DEFAULT,
};
use crate::tool::{DefinitionContext, ErrorCause, Tool, ToolContext, ToolDefinition, ToolError, ToolOptions, ToolResult, decode};

pub const LIST_DESCRIPTION: &str =
    "List the agents in your own subtree (all descendants, not siblings or ancestors): each agent's name, sessionID, agent, model, running/idle status, directory and claimed paths. Reports how many are running and the active-agent limit. Read-only.";
pub const CLAIM_DESCRIPTION: &str =
    "Atomically acquire or renew exclusive write claims for paths in an open team generation. Claims are checked by write/edit/patch and expire after 10 minutes by default. Transfer is Lead-only and requires targetSessionID. Outside a team generation, acquire/release retain the lightweight advisory claim behavior.";
pub const RELEASE_DESCRIPTION: &str =
    "Atomically release claims you own on the given paths. In a team generation, foreign claims are never removed; only the Lead can transfer one to another admitted member.";
pub const CLAIMS_DESCRIPTION: &str =
    "List live generation-scoped claims (or legacy task-worktree claims outside a generation). Expired claims are never reported as held. Read-only.";
pub const SEND_DESCRIPTION: &str =
    "Send a short, directed message. Teammates should use the generationID provided in the Lead-authenticated onboarding message to message another explicitly admitted teammate or the Lead. Without generationID, only a Lead may message a descendant as before. Messages are budgeted, do not grant authority or control, and carry host-authenticated sender metadata.";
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

/// The ancestor at depth 0. Claims and task worktrees are keyed to this session so every agent in
/// one team sees the same records, whoever made the call.
pub async fn root_session(host: &dyn ToolHost, session_id: &str) -> Result<String, ToolError> {
    let mut current = session_id.to_string();
    let mut seen = std::collections::HashSet::new();
    while seen.insert(current.clone()) {
        let session = host.session_get(&current).await.map_err(|m| {
            ToolError::with_cause(format!("Unable to find the root session of {session_id}"), ErrorCause::Error(m))
        })?;
        match session.parent_id {
            Some(parent) => current = parent,
            None => return Ok(current),
        }
    }
    Err(ToolError::new("Subagent lineage contains a cycle; cannot resolve the task root"))
}

/// A claim record as stored in kv. `expires` is epoch milliseconds; the tools render ISO-8601.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Claim {
    pub owner: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    pub expires: u64,
}

impl Claim {
    pub fn to_json(&self, path: &str) -> Value {
        json!({
            "path": path,
            "owner": self.owner,
            "sessionID": self.session_id,
            "expires": iso_utc(self.expires),
        })
    }
}

/// ISO-8601 UTC timestamp from epoch milliseconds, using only the standard library.
pub fn iso_utc(ms: u64) -> String {
    // Days → civil date (Howard Hinnant's algorithm); no chrono dependency needed in rally-tools.
    let secs = (ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(month <= 2);
    format!(
        "{year:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        month,
        day,
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    )
}

/// The refusal `write` / `edit` / `patch` return when another subagent holds a live claim on the
/// path. Built here, next to [`iso_utc`], so the format has one owner and is testable without a
/// host or a database.
pub fn claimed_by_message(owner: &str, expires_ms: u64) -> String {
    format!("FILE_CLAIMED_BY: {owner} (expires {})", iso_utc(expires_ms))
}

/// Claims held by `session_id` in `directory`, straight from kv (used by `list_agents`).
pub async fn claims_for(host: &dyn ToolHost, root: &str, session_id: &str) -> Vec<String> {
    let now = crate::util::now_ms();
    let mut out = Vec::new();
    let Ok(records) = host.claim_scan(root).await else { return out };
    for (key, value) in records {
        let path = key.rsplit_once(':').map(|(_, p)| p).unwrap_or(&key).to_string();
        let Ok(claim) = serde_json::from_value::<Claim>(value) else { continue };
        if claim.session_id == session_id && claim.expires > now {
            out.push(path);
        }
    }
    out.sort();
    out
}

pub struct ListAgentsTool;
pub struct SendMessageTool;
pub struct InterruptAgentTool;
pub struct WaitAgentTool;
pub struct ClaimTool;
pub struct ReleaseTool;
pub struct ClaimsTool;
pub struct TeamOpenTool;
pub struct TeamMembersTool;
pub struct TeamCloseTool;

#[async_trait]
impl Tool for TeamOpenTool {
    fn name(&self) -> &str { "team_open" }
    fn options(&self) -> ToolOptions { ToolOptions::direct() }
    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }
    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("team_open", TEAM_OPEN_DESCRIPTION, include_str!("../../schemas/subagent_control_team_open.json"))
    }
    fn advertised(&self, ctx: &DefinitionContext) -> bool { lead_only(ctx) }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let _: serde_json::Map<String, Value> = decode(input)?;
        let root = root_session(ctx.host.as_ref(), &ctx.session_id).await?;
        if root != ctx.session_id {
            return Err(ToolError::new("TEAM_OPEN_DENIED: only the team root Lead can open a generation"));
        }
        if ctx.host.team_session(&ctx.session_id).await.map_err(ToolError::new)?.is_some() {
            return Err(ToolError::new("TEAM_OPEN_DENIED: close the current generation before opening another"));
        }
        let generation = ctx.host.team_open(
            &root,
            &ctx.session_id,
            TEAM_MESSAGE_BUDGET_DEFAULT,
            TEAM_WAKEUP_BUDGET_DEFAULT,
        ).await
            .map_err(|m| ToolError::new(format!("TEAM_OPEN_FAILED: {m}")))?;
        Ok(ToolResult::default().with_output(json!({
            "generationID": generation.id,
            "status": generation.status,
            "messagesMax": TEAM_MESSAGE_BUDGET_DEFAULT,
            "wakeupsMax": TEAM_WAKEUP_BUDGET_DEFAULT,
            "messageMaxChars": TEAM_MAX_MESSAGE_CHARS,
            "memberMax": TEAM_MAX_MEMBERS,
        })))
    }
}

const TEAM_OPEN_DESCRIPTION: &str =
    "Open a durable collaboration generation before spawning workers. Only the root Lead can open it. Pass the returned generationID to each `subagent` spawn; the host admits that new child and durably queues a trusted onboarding message before its first prompt. Do not spawn ordinary workers first and enroll them after they start. Up to 8 members, 64 messages, 16 wakeups and 4,000 characters per message; budgets persist across idle/restart. Messages do not grant permissions, interrupt/control rights, or task ownership.";

const TEAM_MEMBERS_DESCRIPTION: &str =
    "Discover the Lead and teammates in an open generation you belong to. Provide generationID. Never reveals other sessions.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GenerationInput {
    #[serde(rename = "generationID")]
    generation_id: String,
}

#[async_trait]
impl Tool for TeamMembersTool {
    fn name(&self) -> &str { "team_members" }
    fn options(&self) -> ToolOptions { ToolOptions::direct() }
    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }
    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("team_members", TEAM_MEMBERS_DESCRIPTION, include_str!("../../schemas/subagent_control_team_members.json"))
    }
    fn advertised(&self, _ctx: &DefinitionContext) -> bool { true }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: GenerationInput = decode(input)?;
        let root = root_session(ctx.host.as_ref(), &ctx.session_id).await?;
        let members = ctx.host.team_members(&root, &input.generation_id, &ctx.session_id).await
            .map_err(|m| ToolError::new(format!("TEAM_MEMBER_DENIED: {m}")))?;
        Ok(ToolResult::default().with_output(json!({"generationID": input.generation_id, "members": members})))
    }
}

const TEAM_CLOSE_DESCRIPTION: &str =
    "Close a collaboration generation permanently. Only its Lead may close it. Idle does not close a generation; closing prevents further messages or peer wakeups.";

#[async_trait]
impl Tool for TeamCloseTool {
    fn name(&self) -> &str { "team_close" }
    fn options(&self) -> ToolOptions { ToolOptions::direct() }
    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }
    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("team_close", TEAM_CLOSE_DESCRIPTION, include_str!("../../schemas/subagent_control_team_close.json"))
    }
    fn advertised(&self, ctx: &DefinitionContext) -> bool { lead_only(ctx) }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: GenerationInput = decode(input)?;
        let root = root_session(ctx.host.as_ref(), &ctx.session_id).await?;
        ctx.host.team_close(&root, &input.generation_id, &ctx.session_id).await
            .map_err(|m| ToolError::new(format!("TEAM_CLOSE_DENIED: {m}")))?;
        Ok(ToolResult::default().with_output(json!({"generationID": input.generation_id, "status": "closed"})))
    }
}

#[async_trait]
impl Tool for ListAgentsTool {
    fn name(&self) -> &str {
        "list_agents"
    }

    fn options(&self) -> ToolOptions {
        // Direct, like `subagent`: a Lead calls these one at a time, not from generated code.
        ToolOptions::direct()
    }

    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }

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
        let root = root_session(ctx.host.as_ref(), &ctx.session_id).await?;
        let claim_futures = list.iter().map(|d| claims_for(ctx.host.as_ref(), &root, &d.summary.id));
        let claim_lists = futures::future::join_all(claim_futures).await;
        let mut agents = Vec::with_capacity(list.len());
        let mut running = 0u64;
        for ((d, is_running), claims) in list.iter().zip(running_flags).zip(claim_lists) {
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
                "claims": claims,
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
    #[serde(rename = "generationID")]
    generation_id: Option<String>,
}

#[async_trait]
impl Tool for SendMessageTool {
    fn name(&self) -> &str {
        "send_message"
    }

    fn options(&self) -> ToolOptions {
        ToolOptions::direct()
    }

    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("send_message", SEND_DESCRIPTION, include_str!("../../schemas/subagent_control_send_message.json"))
    }

    fn advertised(&self, _ctx: &DefinitionContext) -> bool {
        // Team members need to ask peers and their Lead. The runtime still requires a generation
        // and the host enforces explicit membership; this does not advertise interrupt/control.
        true
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: MessageInput = decode(input)?;
        let active_team = ctx.host.team_session(&ctx.session_id).await
            .map_err(|m| ToolError::new(format!("TEAM_MESSAGE_DENIED: {m}")))?;
        match (&active_team, input.generation_id.as_deref()) {
            (Some(team), Some(generation)) if team.generation_id == generation => {}
            (Some(_), _) => return Err(ToolError::new("TEAM_MESSAGE_DENIED: active team members must use their current generationID")),
            (None, Some(_)) => return Err(ToolError::new("TEAM_MESSAGE_DENIED: generationID is stale or caller is not an active member")),
            (None, None) => {}
        }
        if let Some(generation_id) = input.generation_id.as_deref() {
            let root = root_session(ctx.host.as_ref(), &ctx.session_id).await?;
            let members = ctx.host.team_members(&root, generation_id, &ctx.session_id).await
                .map_err(|m| ToolError::new(format!("TEAM_MESSAGE_DENIED: {m}")))?;
            let matches: Vec<&TeamMember> = members.iter()
                .filter(|m| m.session_id == input.target || m.name.as_deref() == Some(input.target.as_str()))
                .collect();
            let target = match matches.as_slice() {
                [one] => one.session_id.as_str(),
                [] => return Err(ToolError::new(format!("TEAM_MESSAGE_DENIED: unknown team member \"{}\"", input.target))),
                many => return Err(ToolError::new(format!("TEAM_MESSAGE_AMBIGUOUS: {} members match \"{}\"; use sessionID", many.len(), input.target))),
            };
            if target == ctx.session_id {
                return Err(ToolError::new("TEAM_MESSAGE_SELF: cannot message yourself"));
            }
            if input.text.trim().is_empty() || input.text.chars().count() > TEAM_MAX_MESSAGE_CHARS {
                return Err(ToolError::new(format!(
                    "TEAM_MESSAGE_INVALID: text must contain 1 to {TEAM_MAX_MESSAGE_CHARS} characters"
                )));
            }
            let sender = members.iter().find(|m| m.session_id == ctx.session_id)
                .ok_or_else(|| ToolError::new("TEAM_MESSAGE_DENIED: caller is not a generation member"))?;
            let target_member = members.iter().find(|m| m.session_id == target)
                .expect("target resolved from this member list");
            if sender.role == "reviewer" || target_member.role == "reviewer" {
                return Err(ToolError::new("TEAM_REVIEWER_ISOLATED: reviewers do not participate in team messages"));
            }
            let receipt = ctx.host.team_message_send(&root, generation_id, &ctx.session_id, target, &input.text).await
                .map_err(|m| ToolError::new(m))?;
            return Ok(ToolResult::default().with_output(json!({
                "status": "sent",
                "sessionID": target,
                "delivery": receipt.delivery,
                "messageID": receipt.message_id,
                "messagesUsed": receipt.messages_used,
                "wakeupsUsed": receipt.wakeups_used,
            })));
        }
        let list = descendants(ctx.host.as_ref(), &ctx.session_id).await?;
        let found = resolve(&list, &input.target)?;
        // A running child picks the text up on its next step (steer). A child that has finished has no
        // run to steer, so the message must start one: `resume = Some(true)` wakes the session. Sending
        // it without the wake would queue the message forever behind a run that never comes.
        let running = ctx.host.subagent_running(&found.summary.id).await;
        let resume = (!running).then_some(true);
        ctx.host
            .session_prompt(&found.summary.id, &input.text, resume)
            .await
            .map_err(|m| ToolError::with_cause(format!("Unable to message {}", input.target), ErrorCause::Error(m)))?;
        let delivery = if running { "steered" } else { "resumed" };
        Ok(ToolResult::default().with_output(json!({
            "status": "sent",
            "sessionID": found.summary.id,
            "delivery": delivery,
        })))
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

    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }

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

    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }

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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClaimInput {
    paths: Vec<String>,
    #[serde(rename = "ttl_ms", default)]
    ttl_ms: Option<u64>,
    #[serde(default = "default_claim_operation")]
    operation: String,
    #[serde(rename = "targetSessionID", default)]
    target_session_id: Option<String>,
}

fn default_claim_operation() -> String { "acquire".into() }

/// Resolve a declared path to the canonical absolute target, including existing symlink ancestors.
fn absolute_claim_path(ctx: &ToolContext, path: &str) -> Result<std::path::PathBuf, ToolError> {
    let resolved = crate::file_access::resolve_path(&ctx.directory, path, &ctx.global.home);
    crate::file_access::canonical_write_path(&resolved)
        .map_err(|e| ToolError::new(format!("Unable to resolve claim path safely: {e}")))
}

#[async_trait]
impl Tool for ClaimTool {
    fn name(&self) -> &str { "claim" }
    fn options(&self) -> ToolOptions { ToolOptions::direct() }
    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }
    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("claim", CLAIM_DESCRIPTION, include_str!("../../schemas/subagent_control_claim.json"))
    }
    fn advertised(&self, _ctx: &DefinitionContext) -> bool { true }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: ClaimInput = decode(input)?;
        let root = root_session(ctx.host.as_ref(), &ctx.session_id).await?;
        let ttl = input.ttl_ms.unwrap_or(600_000).clamp(1, 3_600_000);
        let operation = match input.operation.as_str() {
            "acquire" => TeamClaimOperation::Acquire,
            "renew" => TeamClaimOperation::Renew,
            "release" => TeamClaimOperation::Release,
            "transfer" => TeamClaimOperation::Transfer,
            other => return Err(ToolError::new(format!("TEAM_CLAIM_INVALID: unsupported operation {other:?}"))),
        };
        if let Some(team) = ctx.host.team_session(&ctx.session_id).await.map_err(ToolError::new)? {
            if team.root_session_id != root {
                return Err(ToolError::new("TEAM_CLAIM_DENIED: active generation does not match this task root"));
            }
            if operation == TeamClaimOperation::Transfer && input.target_session_id.is_none() {
                return Err(ToolError::new("TEAM_CLAIM_INVALID: transfer requires targetSessionID"));
            }
            let mut claims = Vec::new();
            for path in &input.paths {
                let canonical = absolute_claim_path(&ctx, path)?;
                let claim = ctx.host.team_claim_mutate(
                    &root,
                    &team.generation_id,
                    &ctx.session_id,
                    &canonical,
                    operation,
                    input.target_session_id.as_deref(),
                    ttl,
                ).await.map_err(|m| ToolError::new(m))?;
                if let Some(claim) = claim {
                    claims.push(claim);
                }
            }
            return Ok(ToolResult::default().with_output(json!({"claims": claims})));
        }
        if operation == TeamClaimOperation::Transfer || operation == TeamClaimOperation::Renew {
            return Err(ToolError::new("TEAM_CLAIM_INVALID: renew and transfer require an open collaboration generation"));
        }
        if operation == TeamClaimOperation::Release {
            for path in &input.paths {
                let absolute = absolute_claim_path(&ctx, path)?.to_string_lossy().into_owned();
                let existing = ctx.host.claim_get(&root, &absolute).await.map_err(ToolError::new)?;
                let owned = existing.as_ref().and_then(|v| serde_json::from_value::<Claim>(v.clone()).ok())
                    .is_some_and(|c| c.session_id == ctx.session_id);
                if owned {
                    ctx.host.claim_remove(&root, &absolute).await.map_err(ToolError::new)?;
                }
            }
            return Ok(ToolResult::default().with_output(json!({"claims": []})));
        }
        let owner = ctx.agent.clone();
        let mut claims = Vec::new();
        for path in &input.paths {
            let absolute = absolute_claim_path(&ctx, path)?.to_string_lossy().into_owned();
            let key = absolute.clone();
            let now = crate::util::now_ms();
            let existing = ctx.host.claim_get(&root, &key).await.map_err(|m| {
                ToolError::with_cause(format!("Unable to read the claim on {absolute}"), ErrorCause::Error(m))
            })?;
            let held = existing.as_ref().and_then(|v| serde_json::from_value::<Claim>(v.clone()).ok())
                .filter(|c| c.expires > now && c.session_id != ctx.session_id);
            if let Some(held) = held {
                claims.push(held.to_json(&absolute));
                continue;
            }
            let record = Claim { owner: owner.clone(), session_id: ctx.session_id.clone(), expires: now.saturating_add(ttl) };
            ctx.host.claim_set(&root, &key, serde_json::to_value(&record).unwrap()).await.map_err(|m| {
                ToolError::with_cause(format!("Unable to claim {absolute}"), ErrorCause::Error(m))
            })?;
            claims.push(record.to_json(&absolute));
        }
        Ok(ToolResult::default().with_output(json!({"claims": claims})))
    }
}

#[derive(Deserialize)]
struct ReleaseInput {
    paths: Vec<String>,
}

#[async_trait]
impl Tool for ReleaseTool {
    fn name(&self) -> &str { "release" }
    fn options(&self) -> ToolOptions { ToolOptions::direct() }
    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }
    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("release", RELEASE_DESCRIPTION, include_str!("../../schemas/subagent_control_release.json"))
    }
    fn advertised(&self, _ctx: &DefinitionContext) -> bool { true }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: ReleaseInput = decode(input)?;
        let root = root_session(ctx.host.as_ref(), &ctx.session_id).await?;
        if let Some(team) = ctx.host.team_session(&ctx.session_id).await.map_err(ToolError::new)? {
            if team.root_session_id != root {
                return Err(ToolError::new("TEAM_CLAIM_DENIED: active generation does not match this task root"));
            }
            let mut released = Vec::new();
            for path in &input.paths {
                let canonical = absolute_claim_path(&ctx, path)?;
                let claim = ctx.host.team_claim_mutate(
                    &root,
                    &team.generation_id,
                    &ctx.session_id,
                    &canonical,
                    TeamClaimOperation::Release,
                    None,
                    0,
                ).await.map_err(ToolError::new)?;
                if claim.is_some() {
                    released.push(canonical.to_string_lossy().into_owned());
                }
            }
            return Ok(ToolResult::default().with_output(json!({"released": released})));
        }
        let mut released = Vec::new();
        for path in &input.paths {
            let absolute = absolute_claim_path(&ctx, path)?.to_string_lossy().into_owned();
            let existing = ctx.host.claim_get(&root, &absolute).await.map_err(|m| {
                ToolError::with_cause(format!("Unable to read the claim on {absolute}"), ErrorCause::Error(m))
            })?;
            let owned = existing.as_ref().and_then(|v| serde_json::from_value::<Claim>(v.clone()).ok())
                .is_some_and(|c| c.session_id == ctx.session_id);
            if owned {
                ctx.host.claim_remove(&root, &absolute).await.map_err(|m| {
                    ToolError::with_cause(format!("Unable to release {absolute}"), ErrorCause::Error(m))
                })?;
                released.push(absolute);
            }
        }
        Ok(ToolResult::default().with_output(json!({"released": released})))
    }
}

#[async_trait]
impl Tool for ClaimsTool {
    fn name(&self) -> &str { "claims" }
    fn options(&self) -> ToolOptions { ToolOptions::direct() }
    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }
    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("claims", CLAIMS_DESCRIPTION, include_str!("../../schemas/subagent_control_claims.json"))
    }
    fn advertised(&self, _ctx: &DefinitionContext) -> bool { true }

    async fn execute(&self, _input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let root = root_session(ctx.host.as_ref(), &ctx.session_id).await?;
        let now = crate::util::now_ms();
        let directory = crate::file_access::canonical_write_path(&ctx.directory)
            .map_err(|e| ToolError::new(format!("Unable to resolve work directory: {e}")))?;
        if let Some(team) = ctx.host.team_session(&ctx.session_id).await.map_err(ToolError::new)? {
            if team.root_session_id != root {
                return Err(ToolError::new("TEAM_CLAIM_DENIED: active generation does not match this task root"));
            }
            let records = ctx.host.team_claim_scan(&root, &team.generation_id, &ctx.session_id)
                .await.map_err(ToolError::new)?;
            let mut claims = Vec::new();
            for (path, value) in records {
                if !std::path::Path::new(&path).starts_with(&directory) {
                    continue;
                }
                let Ok(claim) = serde_json::from_value::<Claim>(value) else { continue };
                if claim.expires > now {
                    claims.push(claim.to_json(&path));
                }
            }
            claims.sort_by(|a, b| a["path"].as_str().unwrap_or_default().cmp(b["path"].as_str().unwrap_or_default()));
            return Ok(ToolResult::default().with_output(json!({"claims": claims})));
        }
        let mut claims = Vec::new();
        let records = ctx.host.claim_scan(&root).await.map_err(|m| {
            ToolError::with_cause("Unable to list claims", ErrorCause::Error(m))
        })?;
        for (key, value) in records {
            let Some(path) = key.strip_prefix(&format!("subagent-claim:{root}:")).map(str::to_string) else { continue };
            // Only claims in the caller's task worktree are visible.
            if !std::path::Path::new(&path).starts_with(&directory) {
                continue;
            }
            let Ok(claim) = serde_json::from_value::<Claim>(value) else { continue };
            if claim.expires > now {
                claims.push(claim.to_json(&path));
            }
        }
        claims.sort_by(|a, b| a["path"].as_str().unwrap_or_default().cmp(b["path"].as_str().unwrap_or_default()));
        Ok(ToolResult::default().with_output(json!({"claims": claims})))
    }
}

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ListAgentsTool),
        Arc::new(SendMessageTool),
        Arc::new(TeamOpenTool),
        Arc::new(TeamMembersTool),
        Arc::new(TeamCloseTool),
        Arc::new(InterruptAgentTool),
        Arc::new(WaitAgentTool),
        Arc::new(ClaimTool),
        Arc::new(ReleaseTool),
        Arc::new(ClaimsTool),
    ]
}
