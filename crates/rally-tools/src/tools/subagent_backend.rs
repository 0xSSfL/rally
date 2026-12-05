//! The delegation backend seam for `subagent` (`plan/subagent-idea/subagent-teams.md`, Phase A).
//!
//! A *seam* is a definition (the [`Backend`] trait), providers (the impls) and a consumer
//! (`subagent::execute`). Today there is one hardcoded in-process impl; Phase A adds a second one
//! that seeds the child with the parent's completed turns, so a later out-of-process backend
//! (Codex, Claude Code, ...) is one more impl instead of a rewrite.

use async_trait::async_trait;
use rally_schema::Message;
use rally_schema::message::{AssistantContent, CompactionStatus};
use rally_schema::types::{FinishReason, ModelRef};
use serde_json::{Value, json};

use crate::host::{SessionSummary, SubagentSpawnReservation};
use crate::tool::{ErrorCause, ToolContext, ToolError, meta};

/// The one-line prefix a fresh child's prompt carries (upstream's `SUBAGENT_PREFIX`).
pub const FRESH_PREFIX: &str = "You are a subagent spawned by another session.";

/// What follows a forked child's transcript.
pub const FORK_INSTRUCTION: &str = "You are a subagent. Continue from the transcript above and do the task below.";

/// How a child is seeded when it is created.
pub enum Seed<'a> {
    /// Today: a one-line prefix plus the prompt.
    Fresh,
    /// Phase A: the parent's completed turns, then the prompt.
    Fork { transcript: &'a str },
}

/// Everything `execute` resolved before handing the call to a backend.
///
/// These are exactly the arguments today's inline code built for `session_create` and
/// `session_prompt`. The authority checks (depth, agent mode, permission, `JobRecovery`) stay in
/// `execute`: this seam wraps the two session calls, it does not replace them.
pub struct Dispatch<'a> {
    /// The parent session (`session_create`'s parent).
    pub parent_session_id: &'a str,
    /// The child's title (`session_create`'s title).
    pub description: &'a str,
    /// The agent as the model gave it: today's `session_create` receives the raw input, not the resolved id.
    pub agent: &'a str,
    /// The resolved model of a new child.
    pub model: Option<ModelRef>,
    /// The child of a follow-up; `None` creates a new session.
    pub existing: Option<&'a SessionSummary>,
    /// The prompt text, as the model wrote it.
    pub prompt: &'a str,
    /// `session_prompt`'s `resume` flag.
    pub resume: Option<bool>,
    /// How a new child is seeded. A follow-up is never re-seeded, whatever this says.
    pub seed: Seed<'a>,
    /// Host reservation covering the new child slot until the initial prompt is accepted.
    pub spawn_reservation: Option<&'a SubagentSpawnReservation>,
}

/// The created-or-existing child.
pub type Child = SessionSummary;

/// The delegation backend seam.
#[async_trait]
pub trait Backend: Send + Sync {
    fn name(&self) -> &str;
    async fn dispatch(&self, ctx: &ToolContext, req: Dispatch<'_>) -> Result<Child, ToolError>;
}

/// Today's spawn: the one-line prefix plus the prompt.
pub fn fresh(prompt: &str) -> String {
    format!("{FRESH_PREFIX}\n{prompt}")
}

/// The first message a child receives.
///
/// A follow-up (`existing`) never re-seeds: it gets the prompt as written, so a child that already
/// holds its own history is not handed the parent's transcript a second time.
pub fn seed_text(seed: &Seed<'_>, prompt: &str, existing: bool) -> String {
    if existing {
        return prompt.to_string();
    }
    match seed {
        Seed::Fresh => fresh(prompt),
        Seed::Fork { transcript } => fork_text(transcript, prompt),
    }
}

/// Wrap an already-rendered transcript and the task. An empty transcript falls back to the fresh
/// prefix rather than sending the child an empty `<parent-transcript></parent-transcript>` block.
pub fn fork_text(transcript: &str, prompt: &str) -> String {
    if transcript.trim().is_empty() {
        return fresh(prompt);
    }
    format!(
        "<parent-transcript>\n{}\n</parent-transcript>\n\n{FORK_INSTRUCTION}\n<task>{prompt}</task>",
        transcript.trim()
    )
}

/// The fork seed from decoded history: [`transcript`] plus [`fork_text`].
pub fn render(messages: &[Message], prompt: &str) -> String {
    fork_text(&transcript(messages), prompt)
}

/// A plain `user`/`assistant` transcript of the parent's **completed** turns.
///
/// Only user text and assistant text parts are kept: reasoning and tool parts are the parent's own
/// private working, and the other message kinds (synthetic, shell, ...) are not turns.
///
/// A turn is completed by an assistant message with a terminal finish (`Stop`, `Length`, ...). A turn
/// still in flight has only tool-call steps, whose `finish` is `ToolCalls`, and a trailing partial
/// assistant with no `finish` at all — a subagent is spawned *during* a parent turn. Everything after
/// the last terminal finish is therefore dropped, including the in-flight turn's own user message.
///
/// A compaction checkpoint opens a loaded window; it is rendered as a user-role historical block,
/// because skipping it would silently drop everything the parent compacted away. The checkpoint is
/// rendered from its `summary` even when it is a *native* compaction: the seed becomes the child's
/// first **user message text**, and a native window is provider-signed content that cannot be
/// injected as text. The parent itself replays that window verbatim (`lower.rs`), so this is a
/// deliberate, known fidelity gap for native compactions, not parity with the parent's view.
pub fn transcript(messages: &[Message]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for message in completed(messages) {
        match message {
            Message::User { text, .. } => push(&mut lines, "user", text),
            Message::Assistant(assistant) => {
                let text = assistant
                    .content
                    .iter()
                    .filter_map(|part| match part {
                        AssistantContent::Text { text, .. } => Some(text.as_str()),
                        AssistantContent::Reasoning { .. } | AssistantContent::Tool { .. } => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                push(&mut lines, "assistant", &text);
            }
            Message::Compaction(c) => {
                let CompactionStatus::Completed { summary, .. } = &c.status else { continue };
                let recent = c.metadata.as_ref().and_then(|m| m.get("recent")).and_then(Value::as_str).unwrap_or("");
                let mut text = format!("[Summary of earlier conversation] {summary}");
                if !recent.is_empty() {
                    text.push_str("\n\n[Earlier messages]\n");
                    text.push_str(recent);
                }
                push(&mut lines, "user", &text);
            }
            _ => {}
        }
    }
    lines.join("\n\n")
}

fn push(lines: &mut Vec<String>, role: &str, text: &str) {
    let text = text.trim();
    if !text.is_empty() {
        lines.push(format!("{role}: {text}"));
    }
}

/// Whether the assistant message ends its turn. `ToolCalls` only ends a step, not the turn.
fn turn_end(message: &Message) -> bool {
    matches!(message, Message::Assistant(a) if matches!(a.finish, Some(f) if f != FinishReason::ToolCalls))
}

/// The messages up to the end of the last completed turn.
///
/// With no completed turn at all (the parent is still in its first turn), only the leading
/// non-turn context is kept — a compaction checkpoint, which is history the parent already has.
fn completed(messages: &[Message]) -> &[Message] {
    if let Some(i) = messages.iter().rposition(turn_end) {
        return &messages[..=i];
    }
    let first = messages.iter().position(|m| matches!(m, Message::User { .. } | Message::Assistant(_)));
    &messages[..first.unwrap_or(messages.len())]
}

/// Admit and prompt a reserved child. Failure before the first prompt aborts the reservation and
/// removes any unstarted child/member state; success releases the reservation after prompt enqueue.
pub async fn start_reserved(
    ctx: &ToolContext,
    reservation: Option<&SubagentSpawnReservation>,
    child: &Child,
    text: &str,
    resume: Option<bool>,
) -> Result<(), ToolError> {
    let host = &ctx.host;
    if let Some(reservation) = reservation {
        if let Err(error) = host.subagent_spawn_admit(reservation, &child.id).await {
            let _ = host.subagent_spawn_abort(reservation.clone(), Some(&child.id)).await;
            return Err(ToolError::new(format!("TEAM_MEMBER_ADMISSION_FAILED: {error}")));
        }
    }
    if let Err(error) = host.session_prompt(&child.id, text, resume).await {
        if let Some(reservation) = reservation {
            let _ = host.subagent_spawn_abort(reservation.clone(), Some(&child.id)).await;
        }
        return Err(ToolError::with_cause(
            format!("Failed to prompt subagent: {}", child.id),
            ErrorCause::Error(error),
        ));
    }
    if let Some(reservation) = reservation {
        if let Err(error) = host.subagent_spawn_finish(reservation.clone(), &child.id).await {
            // The prompt is already accepted: release the pending slot without retiring the now
            // running child, and preserve the host error for diagnosis.
            let _ = host.subagent_spawn_abort(reservation.clone(), None).await;
            return Err(ToolError::with_cause(
                format!("Failed to finalize subagent spawn: {}", child.id),
                ErrorCause::Error(error),
            ));
        }
    }
    Ok(())
}

/// `session_create` then reserved admission/prompt, the calls both in-process impls make.
async fn spawn(ctx: &ToolContext, req: &Dispatch<'_>, text: String) -> Result<Child, ToolError> {
    let host = &ctx.host;
    let child = match req.existing {
        Some(existing) => existing.clone(),
        None => match host
            .session_create(req.parent_session_id, req.description, req.agent, req.model.clone())
            .await {
                Ok(child) => child,
                Err(error) => {
                    if let Some(reservation) = req.spawn_reservation {
                        let _ = host.subagent_spawn_abort(reservation.clone(), None).await;
                    }
                    return Err(ToolError::with_cause(
                        format!("Parent session not found: {}", ctx.session_id),
                        ErrorCause::Error(error),
                    ));
                }
            },
    };
    ctx.progress(meta(vec![("sessionID", json!(child.id)), ("status", json!("running"))]));
    start_reserved(ctx, req.spawn_reservation, &child, &text, req.resume).await?;
    Ok(child)
}

/// Today's behaviour, byte for byte: a new child gets [`fresh`], a follow-up gets its prompt.
pub struct InProcess;

pub static IN_PROCESS: InProcess = InProcess;

#[async_trait]
impl Backend for InProcess {
    fn name(&self) -> &str {
        "in-process"
    }

    async fn dispatch(&self, ctx: &ToolContext, req: Dispatch<'_>) -> Result<Child, ToolError> {
        let text = seed_text(&Seed::Fresh, req.prompt, req.existing.is_some());
        spawn(ctx, &req, text).await
    }
}

/// Phase A's spawn: a new child is seeded with the parent's completed turns.
pub struct InProcessFork;

pub static IN_PROCESS_FORK: InProcessFork = InProcessFork;

#[async_trait]
impl Backend for InProcessFork {
    fn name(&self) -> &str {
        "in-process-fork"
    }

    async fn dispatch(&self, ctx: &ToolContext, req: Dispatch<'_>) -> Result<Child, ToolError> {
        let text = seed_text(&req.seed, req.prompt, req.existing.is_some());
        spawn(ctx, &req, text).await
    }
}
