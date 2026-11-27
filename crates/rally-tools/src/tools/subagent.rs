//! `subagent` (`core/src/tool/plugin/subagent.ts`). Session/job work is delegated to `ToolHost`.

use async_trait::async_trait;
use rally_schema::ModelRef;
use serde::Deserialize;
use serde_json::{Value, json};

use super::subagent_backend::{Backend, Dispatch, IN_PROCESS, IN_PROCESS_FORK, Seed};
use crate::host::JobRecovery;
use crate::tool::{DefinitionContext, ErrorCause, Tool, ToolContext, ToolDefinition, ToolError, ToolOptions, ToolResult, decode, meta};
use crate::util::js;

pub const DESCRIPTION: &str = "Spawns an agent in a child session to work on the specified task.\nSubagents always run in the background: the call returns immediately with a sessionID, and you receive a `<subagent>` message each time the child goes idle, including after later work.\nKeep working on non-overlapping tasks, or briefly tell the user what you launched and end your response. Do not sleep, poll, or proactively check on the child's progress.\nNew child sessions start with fresh context unless `context` is \"fork\", which seeds the parent's completed turns into the child; either way, include all relevant context and instructions when you don't pass a sessionID.\nPass the returned sessionID to continue that specific child conversation. A follow-up to a running child joins its current run.";

/// Description after the session hook (`Available subagents:` list, sorted by id).
pub fn description(subagents: Option<&[crate::tool::SubagentSummary]>) -> String {
    let Some(list) = subagents.filter(|l| !l.is_empty()) else { return DESCRIPTION.into() };
    let mut sorted = list.to_vec();
    sorted.sort_by(|a, b| js::locale_compare(&a.id, &b.id));
    let mut lines = vec![DESCRIPTION.to_string(), String::new(), "Available subagents:".into()];
    for agent in sorted {
        lines.push(format!(
            "- {}: {}",
            agent.id,
            agent.description.unwrap_or_else(|| "This subagent should only be called when explicitly requested.".into())
        ));
    }
    lines.join("\n")
}

pub fn background_text(session_id: &str) -> String {
    [
        format!("The subagent is working in the background (sessionID: {session_id}). You will receive a <subagent> message when it goes idle, and again after each later round of work."),
        "DO NOT sleep, poll, proactively check on its progress, or duplicate this subagent's work.".into(),
        "Work on non-overlapping tasks, or briefly tell the user what you launched and end your response.".into(),
        "To send it follow-ups or change its instructions while it runs, call subagent again with this sessionID.".into(),
    ]
    .join("\n")
}

/// `Model.Ref.parse`.
pub fn parse_model(input: &str) -> Option<ModelRef> {
    let provider_end = input.find('/').filter(|i| *i > 0)?;
    let provider = &input[..provider_end];
    let rest = &input[provider_end + 1..];
    let (id, variant) = match rest.find('#') {
        Some(i) => (&rest[..i], Some(&rest[i + 1..])),
        None => (rest, None),
    };
    if id.is_empty() || provider.contains('#') || variant.is_some_and(|v| v.is_empty() || v.contains('#')) {
        return None;
    }
    Some(ModelRef { id: id.into(), provider_id: provider.into(), variant: variant.map(String::from) })
}

/// How a new child is seeded (`context` in the schema).
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
enum Context {
    /// A one-line prefix plus the prompt.
    #[default]
    Fresh,
    /// The parent's completed turns, then the prompt.
    Fork,
}

#[derive(Deserialize)]
struct Input {
    agent: String,
    description: String,
    prompt: String,
    model: Option<String>,
    #[serde(rename = "sessionID")]
    session_id: Option<String>,
    #[serde(default)]
    context: Option<Context>,
}

/// What `execute` does about seeding. A pure decision, so the "a follow-up never re-seeds" rule is
/// testable without a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    /// New child, seeded with the one-line prefix.
    Fresh,
    /// New child, seeded with the parent's completed turns.
    Fork,
    /// Existing child: its prompt as written, whatever `context` says.
    FollowUp,
}

fn plan(context: Context, existing: bool) -> Plan {
    match (context, existing) {
        (_, true) => Plan::FollowUp,
        (Context::Fork, false) => Plan::Fork,
        (Context::Fresh, false) => Plan::Fresh,
    }
}

pub struct SubagentTool;

impl SubagentTool {
    pub(crate) async fn resolve_model(&self, ctx: &ToolContext, input: &str) -> Result<ModelRef, ToolError> {
        let reference = parse_model(input).ok_or_else(|| {
            ToolError::new(format!("Invalid model \"{input}\". Use \"providerID/modelID\" or \"providerID/modelID#variant\"."))
        })?;
        let unable = |m: String| ToolError::with_cause("Unable to list models", ErrorCause::Error(m));
        let matches = |m: &crate::host::ModelSummary| m.provider_id == reference.provider_id && m.id == reference.id;
        let models = ctx.host.models_available().await.map_err(unable)?;
        let Some(model) = models.iter().find(|m| matches(m)) else {
            // `models.available(["image", "decision"])`: image models are listed first.
            let mut other = None;
            for (kind, article) in [("image", "an image"), ("decision", "a decision")] {
                if ctx.host.models_list(&[kind.to_string()]).await.map_err(unable)?.iter().any(matches) {
                    other = Some(article);
                    break;
                }
            }
            return Err(ToolError::new(match other {
                Some(article) => format!(
                    "Model \"{}/{}\" is {article} model; subagents need a chat model. Use the models tool to find one.",
                    reference.provider_id, reference.id
                ),
                None => format!(
                    "Model \"{}/{}\" is not available. Use the models tool to see what is available.",
                    reference.provider_id, reference.id
                ),
            }));
        };
        if let Some(variant) = &reference.variant {
            if !model.variants.iter().any(|v| v == variant) {
                return Err(ToolError::new(if model.variants.is_empty() {
                    format!("Model \"{}/{}\" has no variants. Omit the variant.", reference.provider_id, reference.id)
                } else {
                    format!(
                        "Variant \"{variant}\" is not available for \"{}/{}\". Available: {}.",
                        reference.provider_id,
                        reference.id,
                        model.variants.join(", ")
                    )
                }));
            }
        }
        Ok(reference)
    }
}

#[async_trait]
impl Tool for SubagentTool {
    fn name(&self) -> &str {
        "subagent"
    }

    fn options(&self) -> ToolOptions {
        ToolOptions::direct()
    }

    fn definition(&self, ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("subagent", description(ctx.subagents.as_deref()), include_str!("../../schemas/subagent.json"))
    }

    /// `tool.execute.before`: strip empty `model` / `sessionID`.
    fn prepare_input(&self, input: Value) -> Value {
        let Value::Object(mut map) = input else { return input };
        if map.get("model") == Some(&json!("")) {
            map.remove("model");
        }
        if map.get("sessionID") == Some(&json!("")) {
            map.remove("sessionID");
        }
        Value::Object(map)
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: Input = decode(input)?;
        let host = &ctx.host;
        let parent = host
            .session_get(&ctx.session_id)
            .await
            .map_err(|m| ToolError::with_cause(format!("Parent session not found: {}", ctx.session_id), ErrorCause::Error(m)))?;
        let mut current = parent.clone();
        let mut depth = 0u64;
        while let Some(parent_id) = current.parent_id.clone() {
            depth += 1;
            current = host
                .session_get(&parent_id)
                .await
                .map_err(|m| ToolError::with_cause(format!("Parent session not found: {parent_id}"), ErrorCause::Error(m)))?;
        }
        let limit = ctx.config.subagent_depth.unwrap_or(1);
        if depth >= limit {
            return Err(ToolError::new(format!(
                "Subagent depth limit reached ({limit}). Increase \"experimental.subagent_depth\" to allow nested subagents."
            )));
        }
        let agent = host
            .agent_resolve(&input.agent)
            .await
            .map_err(|m| ToolError::with_cause(format!("Unknown agent: {}", input.agent), ErrorCause::Error(m)))?
            .ok_or_else(|| ToolError::new(format!("Unknown agent: {}", input.agent)))?;
        if agent.mode == "primary" {
            return Err(ToolError::new(format!("Agent {} cannot run as a subagent", input.agent)));
        }
        super::assert(&ctx, "subagent", vec![agent.id.clone()], Some(vec![agent.id.clone()]), None)
            .await
            .map_err(super::perm(format!("Subagent denied: {}", agent.id)))?;
        let existing = match &input.session_id {
            None => None,
            Some(id) => Some(
                host.session_get(id)
                    .await
                    .map_err(|m| ToolError::with_cause(format!("Subagent session not found: {id}"), ErrorCause::Error(m)))?,
            ),
        };
        if let Some(existing) = &existing {
            if existing.parent_id.as_deref() != Some(ctx.session_id.as_str()) {
                return Err(ToolError::new(format!("Session {} is not a child of the current session", existing.id)));
            }
        }
        let override_model = match &input.model {
            Some(m) => Some(self.resolve_model(&ctx, m).await?),
            None => None,
        };
        if let Some(existing) = &existing {
            let switched = existing.agent.as_deref() != Some(agent.id.as_str());
            let model = override_model.clone().or_else(|| if switched { agent.model.clone() } else { None });
            let fail = |m: String| ToolError::with_cause(format!("Failed to switch subagent session: {}", existing.id), ErrorCause::Error(m));
            if switched {
                host.session_switch_agent(&existing.id, &agent.id).await.map_err(fail)?;
            }
            if let Some(model) = model {
                host.session_switch_model(&existing.id, model).await.map_err(fail)?;
            }
        }
        // A child that is not draining yet must be admitted without waking: the job's resume owns the start, so the
        // period cannot run before its boundary is registered.
        let running = match &existing {
            Some(existing) => host.subagent_running(&existing.id).await,
            None => false,
        };
        // `context: "fork"` seeds a *new* child with this session's completed turns. A follow-up already holds its
        // own history, so it never re-seeds, whatever `context` says.
        let plan = plan(input.context.unwrap_or_default(), existing.is_some());
        let transcript = match plan {
            Plan::Fork => Some(
                host.session_transcript(&ctx.session_id)
                    .await
                    .map_err(|m| ToolError::with_cause("Failed to read the parent transcript", ErrorCause::Error(m)))?,
            ),
            Plan::Fresh | Plan::FollowUp => None,
        };
        let model = match &existing {
            Some(_) => None,
            None => override_model.clone().or_else(|| agent.model.clone()).or_else(|| parent.model.clone()),
        };
        let seed = match &transcript {
            Some(transcript) => Seed::Fork { transcript },
            None => Seed::Fresh,
        };
        let dispatch = Dispatch {
            parent_session_id: &ctx.session_id,
            description: &input.description,
            agent: &input.agent,
            model,
            existing: existing.as_ref(),
            prompt: &input.prompt,
            resume: (!running).then_some(false),
            seed,
        };
        let backend: &dyn Backend = match plan {
            Plan::Fork => &IN_PROCESS_FORK,
            Plan::Fresh | Plan::FollowUp => &IN_PROCESS,
        };
        let child = backend.dispatch(&ctx, dispatch).await?;
        let recovery = JobRecovery::Subagent {
            parent_session_id: ctx.session_id.clone(),
            child_session_id: child.id.clone(),
            agent: agent.name.clone(),
            description: input.description.clone(),
            outstanding: None,
        };
        host.subagent_job_start(recovery).await.map_err(|m| ToolError::with_cause(format!("Failed to prompt subagent: {}", child.id), ErrorCause::Error(m)))?;
        let output = background_text(&child.id);
        Ok(ToolResult::text(output.clone())
            .with_output(json!({"sessionID": child.id, "status": "running", "output": output}))
            .with_metadata(meta(vec![("sessionID", json!(child.id)), ("status", json!("running"))])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::SubagentSummary;
    use crate::tools::subagent_backend;
    use rally_schema::Message;
    use rally_schema::message::{AssistantContent, CompactionReason, CompactionStatus, ToolState};
    use rally_schema::types::FinishReason;

    #[test]
    fn model_refs() {
        assert_eq!(parse_model("openai/gpt-5#high").unwrap(), ModelRef { id: "gpt-5".into(), provider_id: "openai".into(), variant: Some("high".into()) });
        assert_eq!(parse_model("a/b/c").unwrap().id, "b/c");
        assert!(parse_model("/x").is_none());
        assert!(parse_model("nope").is_none());
        assert!(parse_model("a/b#").is_none());
        assert!(parse_model("a/#v").is_none());
    }

    #[test]
    fn hook_description() {
        let list = vec![
            SubagentSummary { id: "review".into(), description: Some("Reviews code".into()) },
            SubagentSummary { id: "explore".into(), description: None },
        ];
        assert_eq!(
            description(Some(&list)),
            format!("{DESCRIPTION}\n\nAvailable subagents:\n- explore: This subagent should only be called when explicitly requested.\n- review: Reviews code")
        );
        assert_eq!(description(Some(&[])), DESCRIPTION);
    }

    #[test]
    fn strips_empty_strings() {
        let out = SubagentTool.prepare_input(json!({"agent": "a", "model": "", "sessionID": ""}));
        assert_eq!(out, json!({"agent": "a"}));
    }

    /// The old prefix, verbatim, so `context: "fresh"` cannot drift from today's spawn.
    const FRESH: &str = "You are a subagent spawned by another session.\nDo the thing";

    fn user(text: &str) -> Message {
        Message::User {
            id: "msg_user".into(),
            metadata: None,
            time: rally_schema::message::Created::default(),
            text: text.into(),
            files: None,
            agents: None,
            skills: None,
        }
    }

    fn assistant(content: Vec<AssistantContent>, finish: Option<FinishReason>) -> Message {
        Message::Assistant(Box::new(rally_schema::message::Assistant {
            id: "msg_assistant".into(),
            metadata: None,
            time: Default::default(),
            agent: "build".into(),
            model: ModelRef { id: "m".into(), provider_id: "p".into(), variant: None },
            content,
            snapshot: None,
            finish,
            raw_finish: None,
            native: None,
            cost: None,
            tokens: None,
            error: None,
            retry: None,
        }))
    }

    fn text(text: &str) -> AssistantContent {
        AssistantContent::Text { text: text.into(), native: None }
    }

    fn tool(name: &str) -> AssistantContent {
        AssistantContent::Tool {
            id: "call_1".into(),
            name: name.into(),
            executed: Some(true),
            native: None,
            state: ToolState::Completed { input: Default::default(), content: Vec::new(), metadata: None },
            time: Default::default(),
        }
    }

    /// One completed turn: the user's ask, then a settled assistant reply.
    fn completed_turn() -> Vec<Message> {
        vec![
            user("Add rate limiting to /api/quote"),
            assistant(vec![text("I'll add a middleware.")], Some(FinishReason::Stop)),
        ]
    }

    #[test]
    fn fork_renders_transcript_and_task() {
        let transcript = subagent_backend::transcript(&completed_turn());
        let out = subagent_backend::fork_text(&transcript, "Write the middleware");
        assert!(out.starts_with("<parent-transcript>\n"), "{out}");
        assert!(out.contains("user: Add rate limiting to /api/quote"), "{out}");
        assert!(out.contains("assistant: I'll add a middleware."), "{out}");
        assert!(out.contains("</parent-transcript>"), "{out}");
        assert!(out.contains("You are a subagent. Continue from the transcript above and do the task below."), "{out}");
        assert!(out.ends_with("<task>Write the middleware</task>"), "{out}");
        // `render` is the same thing straight from messages.
        assert_eq!(subagent_backend::render(&completed_turn(), "Write the middleware"), out);
    }

    #[test]
    fn fresh_keeps_todays_prefix() {
        // `context` omitted and `context: "fresh"` both take the fresh path and produce the old string.
        assert_eq!(plan(Context::default(), false), Plan::Fresh);
        assert_eq!(plan(Context::Fresh, false), Plan::Fresh);
        assert_eq!(subagent_backend::seed_text(&Seed::Fresh, "Do the thing", false), FRESH);
        assert_eq!(subagent_backend::fresh("Do the thing"), FRESH);
        // No transcript is read at all, so an empty one is the same string.
        assert_eq!(subagent_backend::fork_text("", "Do the thing"), FRESH);
        assert_eq!(subagent_backend::fork_text("  \n ", "Do the thing"), FRESH);
    }

    #[test]
    fn empty_transcript_falls_back_to_fresh() {
        // No completed turns: no empty `<parent-transcript></parent-transcript>` block.
        assert_eq!(subagent_backend::render(&[], "Do the thing"), FRESH);
        // An in-flight turn alone is not a completed turn either.
        let in_flight = vec![user("Add rate limiting"), assistant(vec![tool("read")], Some(FinishReason::ToolCalls))];
        assert_eq!(subagent_backend::render(&in_flight, "Do the thing"), FRESH);
    }

    #[test]
    fn transcript_keeps_only_assistant_text() {
        let messages = vec![
            user("Add rate limiting"),
            assistant(
                vec![
                    AssistantContent::Reasoning { text: "secret chain of thought".into(), native: None, time: None },
                    text("I'll add a middleware."),
                    tool("read"),
                    text("Done."),
                ],
                Some(FinishReason::Stop),
            ),
        ];
        let out = subagent_backend::transcript(&messages);
        assert_eq!(out, "user: Add rate limiting\n\nassistant: I'll add a middleware.\nDone.");
        assert!(!out.contains("secret chain of thought"));
        assert!(!out.contains("read"));
    }

    #[test]
    fn transcript_drops_the_in_flight_turn() {
        let mut messages = completed_turn();
        // The parent's current turn: its user message, a tool step, and a partial assistant.
        messages.push(user("now also cover /api/search"));
        messages.push(assistant(vec![tool("grep")], Some(FinishReason::ToolCalls)));
        messages.push(assistant(vec![text("half a sent")], None));
        let out = subagent_backend::transcript(&messages);
        assert_eq!(out, "user: Add rate limiting to /api/quote\n\nassistant: I'll add a middleware.");
        assert!(!out.contains("/api/search"));
        assert!(!out.contains("half a sent"));
    }

    #[test]
    fn follow_up_never_reseeds() {
        // Whatever `context` says, an existing child keeps its own history.
        assert_eq!(plan(Context::Fork, true), Plan::FollowUp);
        assert_eq!(plan(Context::Fresh, true), Plan::FollowUp);
        // And the seed renderer agrees: a follow-up gets the prompt as written.
        assert_eq!(subagent_backend::seed_text(&Seed::Fork { transcript: "user: hi" }, "Do the thing", true), "Do the thing");
        assert_eq!(subagent_backend::seed_text(&Seed::Fresh, "Do the thing", true), "Do the thing");
    }

    #[test]
    fn transcript_renders_a_compaction_checkpoint() {
        let checkpoint = Message::Compaction(Box::new(rally_schema::message::Compaction {
            id: "msg_compaction".into(),
            metadata: None,
            time: Default::default(),
            status: CompactionStatus::Completed {
                reason: CompactionReason::Auto,
                model: None,
                native: None,
                summary: "The parent explored the quote endpoint.".into(),
                cost: None,
                tokens: None,
            },
        }));
        // A loaded window that starts at a checkpoint keeps what the parent compacted away.
        let mut messages = vec![checkpoint];
        messages.extend(completed_turn());
        let out = subagent_backend::transcript(&messages);
        assert!(out.starts_with("user: [Summary of earlier conversation] The parent explored the quote endpoint."), "{out}");
        assert!(out.contains("user: Add rate limiting to /api/quote"), "{out}");
        // And a parent still in its first turn keeps only the checkpoint, not the in-flight turn.
        let first_turn = vec![
            Message::Compaction(Box::new(rally_schema::message::Compaction {
                id: "msg_compaction".into(),
                metadata: None,
                time: Default::default(),
                status: CompactionStatus::Completed {
                    reason: CompactionReason::Auto,
                    model: None,
                    native: None,
                    summary: "Earlier work.".into(),
                    cost: None,
                    tokens: None,
                },
            })),
            user("now do the next thing"),
        ];
        let out = subagent_backend::transcript(&first_turn);
        assert_eq!(out, "user: [Summary of earlier conversation] Earlier work.");
    }

    #[test]
    fn native_compaction_still_renders_its_summary() {
        // A native compaction replays `native.messages` for the parent (`lower.rs`), but the seed becomes the
        // child's first *user message text*, so a provider-signed window cannot be injected. This pins the
        // deliberate fidelity gap: the summary is what the child sees.
        let mut native = rally_schema::Metadata::new();
        native.insert("messages".into(), json!([{"role": "user", "content": "verbatim window"}]));
        let checkpoint = Message::Compaction(Box::new(rally_schema::message::Compaction {
            id: "msg_compaction".into(),
            metadata: None,
            time: Default::default(),
            status: CompactionStatus::Completed {
                reason: CompactionReason::Auto,
                model: None,
                native: Some(native),
                summary: "The parent explored the quote endpoint.".into(),
                cost: None,
                tokens: None,
            },
        }));
        let out = subagent_backend::transcript(&[checkpoint]);
        assert_eq!(out, "user: [Summary of earlier conversation] The parent explored the quote endpoint.");
    }

    #[test]
    fn context_parses_from_input() {
        let parse = |value: Value| -> Context {
            let input: Input = decode(value).unwrap();
            input.context.unwrap_or_default()
        };
        assert_eq!(parse(json!({"agent": "a", "description": "d", "prompt": "p"})), Context::Fresh);
        assert_eq!(parse(json!({"agent": "a", "description": "d", "prompt": "p", "context": "fresh"})), Context::Fresh);
        assert_eq!(parse(json!({"agent": "a", "description": "d", "prompt": "p", "context": "fork"})), Context::Fork);
        assert!(decode::<Input>(json!({"agent": "a", "description": "d", "prompt": "p", "context": "nope"})).is_err());
    }

    #[test]
    fn schema_declares_context() {
        let (input, _) = crate::tool::schema_json(include_str!("../../schemas/subagent.json"));
        let context = &input["properties"]["context"];
        assert_eq!(context["enum"], json!(["fresh", "fork"]));
        assert_eq!(context["default"], json!("fresh"));
        // Optional: adding it must not change the required set.
        assert_eq!(input["required"], json!(["agent", "description", "prompt"]));
    }
}
